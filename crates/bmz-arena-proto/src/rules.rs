//! Room rules: what the host restricts, and the check of a player's options against it.

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize};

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

/// The CONSTANT rule. A room can only leave it free or fix it to OFF, so `fixed` is always
/// `false`; `{"fixed": true}` does not deserialize.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct ConstantRule {
    pub fixed: bool,
}

impl<'de> Deserialize<'de> for ConstantRule {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Raw {
            fixed: bool,
        }
        let raw = Raw::deserialize(deserializer)?;
        if raw.fixed {
            return Err(D::Error::custom("constant cannot be fixed to ON"));
        }
        Ok(Self { fixed: false })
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
    /// not compared. `arrange_2p` follows the ARRANGE restriction when it is not empty;
    /// `double_option` is never restricted.
    pub fn check(&self, options: &PlayOptions) -> Result<(), RuleViolation> {
        let rules = &self.options;
        let violation = |item, actual: &str| RuleViolation { item, actual: actual.to_string() };
        if let Some(restriction) = &rules.arrange {
            if !restriction.accepts(&options.arrange) {
                return Err(violation(RuleItem::Arrange, &options.arrange));
            }
            if !options.arrange_2p.is_empty() && !restriction.accepts(&options.arrange_2p) {
                return Err(violation(RuleItem::Arrange, &options.arrange_2p));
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
