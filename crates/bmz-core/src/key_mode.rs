//! A play has one source and one applied transformation. Keep lane geometry
//! separate from the profile, scoring rules and chart identity it serves.

use crate::lane::{KeyMode, LANE_COUNT, Lane};

macro_rules! key_mode {
    ($(#[$attr:meta])* $name:ident) => {
        $(#[$attr])*
        #[repr(transparent)]
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub struct $name(KeyMode);

        impl $name {
            // Named values for matches and fixed defaults, never an implicit
            // conversion from a different role or a runtime KeyMode.
            pub const K4: Self = Self(KeyMode::K4);
            pub const K5: Self = Self(KeyMode::K5);
            pub const K6: Self = Self(KeyMode::K6);
            pub const K7: Self = Self(KeyMode::K7);
            pub const K8: Self = Self(KeyMode::K8);
            pub const K9: Self = Self(KeyMode::K9);
            pub const K10: Self = Self(KeyMode::K10);
            pub const K14: Self = Self(KeyMode::K14);
            pub const K24: Self = Self(KeyMode::K24);
            pub const K48: Self = Self(KeyMode::K48);

            pub const fn is_double(self) -> bool {
                self.0.is_double()
            }

            pub const fn is_keyboard(self) -> bool {
                self.0.is_keyboard()
            }

            pub fn as_str(self) -> &'static str {
                self.0.as_str()
            }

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

    pub fn from_str_opt(value: &str) -> Option<Self> {
        KeyMode::from_str_opt(value).map(Self)
    }

    pub const fn supports_battle(self) -> bool {
        self.0.battle_mode().is_some()
    }

    pub const fn supports_local_battle(self) -> bool {
        matches!(self, Self::K5 | Self::K7)
    }
}

impl Default for InputKeyMode {
    fn default() -> Self {
        Self::K7
    }
}

impl InputKeyMode {
    /// The two SP profiles share the host's physical DP bindings.
    pub const fn local_battle_bindings(self) -> Self {
        match self {
            Self::K5 => Self::K10,
            Self::K7 => Self::K14,
            _ => self,
        }
    }

    pub fn active_lanes(self) -> &'static [Lane] {
        self.0.active_lanes()
    }

    pub const fn is_second_player(self, lane: Lane) -> bool {
        self.0.is_second_player(lane)
    }

    pub const fn side_key(self, lane: Lane) -> usize {
        self.0.side_key(lane)
    }

    pub const fn flipped_lane(self, lane: Lane) -> Lane {
        self.0.flipped_lane(lane)
    }

    /// Size of a lane-indexed table, including unused legacy lane IDs.
    pub const fn pattern_len(self) -> usize {
        self.0.pattern_len()
    }

    pub fn play_map_key(self) -> &'static str {
        self.0.play_map_key()
    }
}

impl LayoutKeyMode {
    pub fn lane_count(self) -> usize {
        self.0.lane_count()
    }

    pub fn active_lanes(self) -> &'static [Lane] {
        self.0.active_lanes()
    }

    pub fn map_active_lanes<T: Copy + Default>(
        self,
        value: impl FnMut(usize) -> T,
    ) -> [T; LANE_COUNT] {
        self.0.map_active_lanes(value)
    }

    pub const fn is_second_player(self, lane: Lane) -> bool {
        self.0.is_second_player(lane)
    }

    pub const fn side_key(self, lane: Lane) -> usize {
        self.0.side_key(lane)
    }

    pub const fn flipped_lane(self, lane: Lane) -> Lane {
        self.0.flipped_lane(lane)
    }

    pub const fn legacy_extra_lanes(self) -> &'static [Lane] {
        self.0.legacy_extra_lanes()
    }

    pub const fn pattern_len(self) -> usize {
        self.0.pattern_len()
    }
}

/// A change in key modes, not a request from a profile. FLIP only permutes lanes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KeyTransformation {
    Native,
    OpponentBattle,
    /// Combined presentation and controls only. Each judge sees a native SP chart.
    LocalBattle {
        auto_scratch: bool,
    },
    DoubleBattle {
        auto_scratch: bool,
    },
    SpToDp,
    SevenToNine {
        keep_seven_key_rules: bool,
    },
    SevenToSix,
    SevenToEight,
}

impl KeyTransformation {
    const fn layout_for(self, source: SourceKeyMode) -> Option<KeyMode> {
        match (self, source.raw()) {
            (Self::Native, mode) => Some(mode),
            (Self::OpponentBattle | Self::DoubleBattle { .. }, mode)
            | (Self::SpToDp | Self::LocalBattle { .. }, mode @ (KeyMode::K5 | KeyMode::K7)) => {
                mode.battle_mode()
            }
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
        if self.has_opponent_lanes() {
            InputKeyMode(self.source.raw())
        } else {
            InputKeyMode(self.layout().raw())
        }
    }

    /// Device maps can span two human players, each with their own SP settings.
    pub const fn bindings(self) -> InputKeyMode {
        match self.transformation {
            KeyTransformation::LocalBattle { .. } => self.input().local_battle_bindings(),
            _ => self.input(),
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

    /// Lane indices used by the fixed RANDOM pattern. The player's lanes are
    /// shuffled before a display-only copy or 7→9, and after the other conversions.
    pub const fn arrangement_layout(self) -> LayoutKeyMode {
        match self.transformation {
            KeyTransformation::OpponentBattle | KeyTransformation::SevenToNine { .. } => {
                LayoutKeyMode(self.source.raw())
            }
            KeyTransformation::Native
            | KeyTransformation::LocalBattle { .. }
            | KeyTransformation::DoubleBattle { .. }
            | KeyTransformation::SpToDp
            | KeyTransformation::SevenToSix
            | KeyTransformation::SevenToEight => self.layout(),
        }
    }

    /// Neither a ghost nor a second human inherits the player's scratch assist.
    pub const fn auto_scratch_lanes(self) -> &'static [Lane] {
        self.layout().raw().auto_scratch_lanes(self.has_opponent_lanes())
    }

    /// The right lanes have their own judgements, unlike a single player's DP layout.
    pub const fn has_opponent_lanes(self) -> bool {
        matches!(
            self.transformation,
            KeyTransformation::OpponentBattle | KeyTransformation::LocalBattle { .. }
        )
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
    fn local_battle_only_expands_bindings_and_presentation_for_five_and_seven_keys() {
        for source in [K4, K5, K6, K7, K8, K9, K10, K14, K24, K48] {
            let mode = SourceKeyMode::new(source);
            let local = PlayKeyModes::try_new(mode, LocalBattle { auto_scratch: false });
            assert_eq!(local.is_some(), mode.supports_local_battle());
            if let Some(local) = local {
                let dp = if source == K5 { K10 } else { K14 };
                assert_eq!(local.layout().raw(), dp);
                assert_eq!(local.arrangement_layout().raw(), dp);
                assert_eq!(local.bindings().raw(), dp);
                assert_eq!(local.rule().raw(), source);
                assert_eq!(local.input().raw(), source);
                assert!(local.has_opponent_lanes());
                assert!(!local.has_display_only_opponent());
            } else {
                assert!(!matches!(source, K5 | K7));
            }
        }
    }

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
