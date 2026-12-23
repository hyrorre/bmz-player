//! A play has one source and one applied transformation. Keep lane geometry
//! separate from the profile, scoring rules and chart identity it serves.

use crate::lane::KeyMode;

macro_rules! key_mode {
    ($(#[$attr:meta])* $name:ident) => {
        $(#[$attr])*
        #[repr(transparent)]
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub struct $name(KeyMode);

        impl $name {
            /// For enum matches, lane tables and existing external formats.
            pub const fn raw(self) -> KeyMode {
                self.0
            }
        }
    };
}

key_mode!(
    /// Chart identity before play options, as reported by the importer or library.
    SourceKeyMode
);
key_mode!(
    /// Judge, gauge and scoring rules for the player.
    RuleKeyMode
);
key_mode!(
    /// Bindings, play profile, scroll settings and play skin slot.
    InputKeyMode
);
key_mode!(
    /// Lanes present in the chart, including display-only opponent lanes.
    LayoutKeyMode
);

impl SourceKeyMode {
    pub const fn new(mode: KeyMode) -> Self {
        Self(mode)
    }
}

/// A change in key modes, not a request from a profile. FLIP only permutes lanes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KeyTransformation {
    Native,
    OpponentBattle,
    DoubleBattle { auto_scratch: bool },
    SpToDp,
    SevenToNine { keep_seven_key_rules: bool },
    SevenToSix,
    SevenToEight,
}

impl KeyTransformation {
    const fn layout_for(self, source: SourceKeyMode) -> Option<KeyMode> {
        match (self, source.raw()) {
            (Self::Native, mode) => Some(mode),
            (Self::OpponentBattle | Self::DoubleBattle { .. }, mode)
            | (Self::SpToDp, mode @ (KeyMode::K5 | KeyMode::K7)) => mode.battle_mode(),
            (Self::SevenToNine { .. }, KeyMode::K7) => Some(KeyMode::K9),
            (Self::SevenToSix, KeyMode::K7) => Some(KeyMode::K6),
            (Self::SevenToEight, KeyMode::K7) => Some(KeyMode::K8),
            _ => None,
        }
    }
}

/// Only valid source/transformation pairs can be constructed. The four views
/// cannot be set independently, even when a session is cloned or retried.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PlayKeyModes {
    source: SourceKeyMode,
    transformation: KeyTransformation,
}

impl PlayKeyModes {
    /// Import boundary. Runtime conversions must retain this source.
    pub const fn from_import(mode: KeyMode) -> Self {
        Self::native(SourceKeyMode::new(mode))
    }

    pub const fn native(source: SourceKeyMode) -> Self {
        Self { source, transformation: KeyTransformation::Native }
    }

    pub const fn try_new(source: SourceKeyMode, transformation: KeyTransformation) -> Option<Self> {
        if transformation.layout_for(source).is_some() {
            Some(Self { source, transformation })
        } else {
            None
        }
    }

    pub const fn source(self) -> SourceKeyMode {
        self.source
    }

    pub const fn transformation(self) -> KeyTransformation {
        self.transformation
    }

    pub const fn layout(self) -> LayoutKeyMode {
        LayoutKeyMode(self.transformation.layout_for(self.source).expect("checked transformation"))
    }

    pub const fn input(self) -> InputKeyMode {
        if self.has_display_only_opponent() {
            InputKeyMode(self.source.raw())
        } else {
            InputKeyMode(self.layout().raw())
        }
    }

    pub const fn rule(self) -> RuleKeyMode {
        match self.transformation {
            KeyTransformation::SevenToNine { keep_seven_key_rules: true } => {
                RuleKeyMode(self.source.raw())
            }
            _ => RuleKeyMode(self.input().raw()),
        }
    }

    pub const fn has_display_only_opponent(self) -> bool {
        matches!(self.transformation, KeyTransformation::OpponentBattle)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use KeyMode::*;
    use KeyTransformation::*;

    #[test]
    fn native_and_battle_matrix_includes_real_dp_and_keyboard() {
        for source in [K4, K5, K6, K7, K8, K9, K10, K14, K24, K48] {
            let mode = SourceKeyMode::new(source);
            let native = PlayKeyModes::native(mode);
            assert_eq!(Some(native), PlayKeyModes::try_new(mode, Native));
            assert_eq!(native.source(), mode);
            assert_eq!(native.rule().raw(), source);
            assert_eq!(native.input().raw(), source);
            assert_eq!(native.layout().raw(), source);
            assert!(!native.has_display_only_opponent());
            for change in [
                OpponentBattle,
                DoubleBattle { auto_scratch: false },
                DoubleBattle { auto_scratch: true },
                SpToDp,
            ] {
                let resolved = PlayKeyModes::try_new(mode, change);
                let layout = match source {
                    K5 => K10,
                    K7 => K14,
                    K24 if change != SpToDp => K48,
                    _ => {
                        assert_eq!(resolved, None, "{source:?} {change:?}");
                        continue;
                    }
                };
                let resolved = resolved.unwrap();
                let opponent = change == OpponentBattle;
                let player = if opponent { source } else { layout };
                assert_eq!(resolved.source(), mode);
                assert_eq!(resolved.transformation(), change);
                assert_eq!(resolved.rule().raw(), player);
                assert_eq!(resolved.input().raw(), player);
                assert_eq!(resolved.layout().raw(), layout);
                assert_eq!(resolved.has_display_only_opponent(), opponent);
            }
        }
    }

    #[test]
    fn seven_key_conversions_can_split_rule_from_input() {
        for (change, rule, input) in [
            (SevenToNine { keep_seven_key_rules: true }, K7, K9),
            (SevenToNine { keep_seven_key_rules: false }, K9, K9),
            (SevenToSix, K6, K6),
            (SevenToEight, K8, K8),
        ] {
            let modes = PlayKeyModes::try_new(SourceKeyMode::new(K7), change).unwrap();
            assert_eq!(modes.rule().raw(), rule);
            assert_eq!(modes.input().raw(), input);
            assert_eq!(modes.layout().raw(), input);
            assert!(!modes.has_display_only_opponent());
            for invalid in [K4, K5, K6, K8, K9, K10, K14, K24, K48] {
                assert!(PlayKeyModes::try_new(SourceKeyMode::new(invalid), change).is_none());
            }
        }
    }
}
