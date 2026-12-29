//! Room rules: what the host restricts, and the check of a player's options against it.

use serde::de::Error as _;
use serde::ser::SerializeStruct as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A restriction of one option.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Restriction {
    /// Any of these values.
    Allowed(Vec<String>),
    /// Only this value.
    Fixed(String),
}

impl Restriction {
    fn accepts(&self, value: &str) -> bool {
        let value = value.trim().to_ascii_lowercase();
        match self {
            Self::Fixed(fixed) => fixed.trim().to_ascii_lowercase() == value,
            Self::Allowed(list) => {
                list.iter().any(|item| item.trim().to_ascii_lowercase() == value)
            }
        }
    }
}

/// The CONSTANT rule. A room can only leave it free (`None`) or fix it to OFF
/// (`Some(ConstantRule::Off)`): ON cannot be fixed, and no value of this type means ON.
///
/// On the wire it is `{"fixed": false}`; `{"fixed": true}` and the array form `[false]` do not
/// deserialize.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ConstantRule {
    #[default]
    Off,
}

impl Serialize for ConstantRule {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut state = serializer.serialize_struct("ConstantRule", 1)?;
        state.serialize_field("fixed", &false)?;
        state.end()
    }
}

impl<'de> Deserialize<'de> for ConstantRule {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct RawVisitor;
        impl<'de> serde::de::Visitor<'de> for RawVisitor {
            type Value = bool;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a map {\"fixed\": false}")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<bool, A::Error> {
                let mut fixed = None;
                while let Some(key) = map.next_key::<String>()? {
                    if key == "fixed" {
                        if fixed.is_some() {
                            return Err(A::Error::duplicate_field("fixed"));
                        }
                        fixed = Some(map.next_value::<bool>()?);
                    } else {
                        map.next_value::<serde::de::IgnoredAny>()?;
                    }
                }
                fixed.ok_or_else(|| A::Error::missing_field("fixed"))
            }
        }
        // Only the map form: a sequence such as `[false]` is refused.
        let fixed = deserializer.deserialize_map(RawVisitor)?;
        if fixed {
            return Err(D::Error::custom("constant cannot be fixed to ON"));
        }
        Ok(Self::Off)
    }
}

/// The options a host restricts. A missing item is free.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleOptions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arrange: Option<Restriction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule_mode: Option<Restriction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ln_mode: Option<Restriction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub srandom_algorithm: Option<Restriction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub constant: Option<ConstantRule>,
}

/// The conditions of a room.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomRules {
    /// Raised every time the rules change.
    pub rules_revision: u32,
    #[serde(default)]
    pub options: RuleOptions,
    #[serde(default)]
    pub require_same_layout: bool,
}

impl Default for RoomRules {
    fn default() -> Self {
        Self { rules_revision: 1, options: RuleOptions::default(), require_same_layout: false }
    }
}

/// Bits of [`PlayExtras::assists`]. Bits 0..=7 are those of the player's assist mask; bits 2
/// and 4 (JUDGE AREA, MARK NOTE) only change the display and are never sent.
pub mod assist {
    pub const EXPAND_JUDGE: u32 = 1 << 0;
    pub const SCROLL_REMOVE: u32 = 1 << 1;
    pub const LONGNOTE_REMOVE: u32 = 1 << 3;
    pub const BPM_GUIDE: u32 = 1 << 5;
    pub const MINE_REMOVE: u32 = 1 << 6;
    pub const EXTRA_NOTE: u32 = 1 << 7;
    pub const AUTO_SCRATCH: u32 = 1 << 8;
    pub const LONGNOTE_ADD: u32 = 1 << 9;
}

/// The key mode conversion of a play.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyConversion {
    #[default]
    Off,
    SpToDp,
    SevenToNine,
    /// 7K to 9K judged by the 9K rule, so the windows differ.
    SevenToNineKeys9,
    SevenToSix,
    SevenToEight,
    #[serde(other)]
    Unknown,
}

/// The kind of long note a play had, after the LN MODE was resolved against its chart.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlayedLn {
    /// The chart has no long note.
    #[default]
    NoLn,
    Ln,
    Cn,
    Hcn,
    Hln,
    #[serde(other)]
    Unknown,
}

impl PlayedLn {
    pub fn is_no_ln(&self) -> bool {
        *self == Self::NoLn
    }
}

/// Lowest and highest FREQ (in semitones) of a room.
pub const FREQ_MIN: i8 = 0;
pub const FREQ_MAX: i8 = 12;

/// Settings that change what a play asks of the player, shown to the opponent. Unknown bits and
/// conversions are kept: they still make two plays differ.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayExtras {
    /// FREQ in semitones.
    #[serde(default)]
    pub freq: i8,
    /// The bits of [`assist`].
    #[serde(default)]
    pub assists: u32,
    #[serde(default)]
    pub key_mode_conversion: KeyConversion,
}

impl PlayExtras {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// The options a player plans to use (when deciding) or used (`PlayStart`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayOptions {
    pub arrange: String,
    #[serde(default)]
    pub arrange_2p: String,
    #[serde(default)]
    pub double_option: String,
    pub rule_mode: String,
    pub ln_mode: String,
    #[serde(default)]
    pub srandom_algorithm: Option<String>,
    #[serde(default)]
    pub constant: bool,
    #[serde(default, skip_serializing_if = "PlayExtras::is_default")]
    pub extras: PlayExtras,
    /// The sides the play uses, after the DOUBLE option and the key mode conversion: 1 = one
    /// side, 2 = both 1P and 2P, 0 = not sent.
    #[serde(default)]
    pub sides: u8,
}

/// An item of the room rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleItem {
    Arrange,
    RuleMode,
    LnMode,
    SrandomAlgorithm,
    Constant,
    Freq,
}

/// The first item of a player's options that the rules refuse.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleViolation {
    pub item: RuleItem,
    pub actual: String,
}

impl PlayOptions {
    /// Whether S-RANDOM or S-RANDOM EX is selected for either side (the spelling of the player's settings).
    pub fn uses_srandom(&self) -> bool {
        let is = |value: &str| {
            let value = value.trim();
            value.eq_ignore_ascii_case("s-random") || value.eq_ignore_ascii_case("s-random-ex")
        };
        is(&self.arrange) || is(&self.arrange_2p)
    }
}

impl RoomRules {
    /// Checks `options` against the restrictions the host set. Items without a restriction are
    /// not compared. `arrange_2p` follows the ARRANGE restriction, except that a play of one side
    /// (`sides == 1`) may send none (empty or `off`); with any other `sides` an empty one is
    /// refused. `double_option` is never restricted. FREQ is limited in every room.
    pub fn check(&self, options: &PlayOptions) -> Result<(), RuleViolation> {
        let rules = &self.options;
        let violation = |item, actual: &str| RuleViolation { item, actual: actual.to_string() };
        if !(FREQ_MIN..=FREQ_MAX).contains(&options.extras.freq) {
            return Err(violation(RuleItem::Freq, &options.extras.freq.to_string()));
        }
        if let Some(restriction) = &rules.arrange {
            if !restriction.accepts(&options.arrange) {
                return Err(violation(RuleItem::Arrange, &options.arrange));
            }
            let second = options.arrange_2p.trim();
            let none = second.is_empty() || second.eq_ignore_ascii_case("off");
            if !(options.sides == 1 && none) {
                if second.is_empty() {
                    return Err(violation(RuleItem::Arrange, ""));
                }
                if !restriction.accepts(second) {
                    return Err(violation(RuleItem::Arrange, &options.arrange_2p));
                }
            }
        }
        if let Some(restriction) = &rules.rule_mode
            && !restriction.accepts(&options.rule_mode)
        {
            return Err(violation(RuleItem::RuleMode, &options.rule_mode));
        }
        if let Some(restriction) = &rules.ln_mode
            && !restriction.accepts(&options.ln_mode)
        {
            return Err(violation(RuleItem::LnMode, &options.ln_mode));
        }
        if let Some(restriction) = &rules.srandom_algorithm {
            match &options.srandom_algorithm {
                Some(algorithm) if !restriction.accepts(algorithm) => {
                    return Err(violation(RuleItem::SrandomAlgorithm, algorithm));
                }
                None if options.uses_srandom() => {
                    return Err(violation(RuleItem::SrandomAlgorithm, ""));
                }
                _ => {}
            }
        }
        if rules.constant.is_some() && options.constant {
            return Err(violation(RuleItem::Constant, "on"));
        }
        Ok(())
    }
}
