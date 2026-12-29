//! Key-related skin values travel together. Only Select exposes raw settings.
//! Once the chart exists a planned value can no longer replace its actual modes.

use bmz_core::key_mode::{
    InputKeyMode, KeyTransformation, LayoutKeyMode, PlayKeyModes, RuleKeyMode, SourceKeyMode,
};
use bmz_core::lane::KeyMode;

/// The four conversion buttons (355, 356, 360, 361).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SkinConversionButtons {
    pub index: u8,
    pub auto_scratch: bool,
    pub pattern: u8,
    pub scratch_type: u8,
}

/// FLIP and the 7K→9K pattern do not change the key modes themselves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SkinPlayKeys {
    pub modes: PlayKeyModes,
    pub flip: bool,
    pub seven_to_nine_pattern: u8,
    pub seven_to_nine_type: u8,
}

impl SkinPlayKeys {
    pub fn new(modes: PlayKeyModes) -> Self {
        Self { modes, flip: false, seven_to_nine_pattern: 0, seven_to_nine_type: 0 }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SkinKeyState {
    #[default]
    Unknown,
    /// Settings are available even on a folder or an incompatible chart.
    Select {
        planned: Option<PlayKeyModes>,
        buttons: SkinConversionButtons,
        double_option_index: usize,
    },
    Planned(SkinPlayKeys),
    Resolved(SkinPlayKeys),
}

impl SkinKeyState {
    pub fn modes(self) -> Option<PlayKeyModes> {
        match self {
            Self::Unknown => None,
            Self::Select { planned, .. } => planned,
            Self::Planned(keys) | Self::Resolved(keys) => Some(keys.modes),
        }
    }

    /// Chartless placeholders use the legacy 7K board and windows. This
    /// fallback must not supply a source identity to Select, scores or IR.
    pub fn layout_key_mode(self) -> LayoutKeyMode {
        self.modes().map_or(LayoutKeyMode::K7, PlayKeyModes::layout)
    }

    pub fn input_key_mode(self) -> InputKeyMode {
        self.modes().map_or(InputKeyMode::K7, PlayKeyModes::input)
    }

    pub fn arrangement_layout(self) -> LayoutKeyMode {
        self.modes().map_or(LayoutKeyMode::K7, PlayKeyModes::arrangement_layout)
    }

    pub fn rule_key_mode(self) -> RuleKeyMode {
        self.modes().map_or(RuleKeyMode::K7, PlayKeyModes::rule)
    }

    /// The chart establishes the modes but does not encode FLIP or scratch
    /// placement. Preserve those details only for the matching play attempt.
    pub fn resolve_chart(self, modes: PlayKeyModes) -> Self {
        Self::Resolved(match self {
            Self::Planned(keys) | Self::Resolved(keys) if keys.modes == modes => keys,
            _ => SkinPlayKeys::new(modes),
        })
    }

    /// Only key-related load properties matter for reusing a planned skin.
    pub fn matches_play(self, other: Self) -> bool {
        self.modes() == other.modes()
            && self.buttons() == other.buttons()
            && self.double_option_index() == other.double_option_index()
    }

    pub fn source_key_mode(self) -> Option<SourceKeyMode> {
        self.modes().map(PlayKeyModes::source)
    }

    /// Select previews the profile slot. Attempt refs describe the actual rules.
    pub fn effective_key_mode(self) -> Option<KeyMode> {
        match self {
            Self::Select { planned, .. } => planned.map(|modes| modes.input().raw()),
            _ => self.modes().map(|modes| modes.rule().raw()),
        }
    }

    pub fn seven_to_six(self) -> bool {
        self.modes().is_some_and(|m| m.transformation() == KeyTransformation::SevenToSix)
    }

    pub fn seven_to_eight(self) -> bool {
        self.modes().is_some_and(|m| m.transformation() == KeyTransformation::SevenToEight)
    }

    pub fn buttons(self) -> SkinConversionButtons {
        match self {
            Self::Unknown => SkinConversionButtons::default(),
            Self::Select { buttons, .. } => buttons,
            Self::Planned(keys) | Self::Resolved(keys) => {
                let mut buttons = SkinConversionButtons {
                    scratch_type: keys.seven_to_nine_type,
                    ..Default::default()
                };
                match keys.modes.transformation() {
                    KeyTransformation::SevenToNine { .. } => {
                        buttons.index = 1;
                        buttons.pattern = keys.seven_to_nine_pattern;
                    }
                    KeyTransformation::DoubleBattle { auto_scratch } => {
                        buttons.index = 2;
                        buttons.auto_scratch = auto_scratch;
                    }
                    KeyTransformation::LocalBattle { auto_scratch } => {
                        buttons.index = 3;
                        buttons.auto_scratch = auto_scratch;
                    }
                    _ => {}
                }
                buttons
            }
        }
    }

    pub fn double_option_index(self) -> Option<usize> {
        match self {
            Self::Unknown => None,
            Self::Select { double_option_index, .. } => Some(double_option_index),
            Self::Planned(keys) | Self::Resolved(keys) => Some(match keys.modes.transformation() {
                KeyTransformation::DoubleBattle { auto_scratch: false } => 2,
                KeyTransformation::DoubleBattle { auto_scratch: true } => 3,
                KeyTransformation::Native if keys.flip && keys.modes.source().is_double() => 1,
                _ => 0,
            }),
        }
    }
}
