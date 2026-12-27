//! A play: its start values, the periodic state and the final result.

use crate::Sha256Hex;
use crate::chart::{ChartInfo, LayoutNote};
use crate::ids::PlayId;
use crate::rules::{PlayExtras, PlayOptions, PlayedLn};
use serde::{Deserialize, Serialize};

/// Start of a play: the values the play was registered with.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlayStart {
    pub play_id: PlayId,
    pub chart: ChartInfo,
    /// Number of score-target notes.
    pub total_notes: u32,
    /// `"off"`, `"mirror"`, `"random"` ... (the spelling of the player's settings).
    pub arrange: String,
    pub arrange_2p: String,
    pub double_option: String,
    /// The seed the arrangement was decided with.
    pub seed: u64,
    pub ln_policy: String,
    pub rule_mode: String,
    pub gauge: String,
    /// Set only when S-RANDOM was used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub srandom_algorithm: Option<String>,
    /// The applied value of CONSTANT.
    #[serde(default)]
    pub constant: bool,
    /// The applied values: the assists are the ones in effect on this chart.
    #[serde(default, skip_serializing_if = "PlayExtras::is_default")]
    pub extras: PlayExtras,
    #[serde(default, skip_serializing_if = "PlayedLn::is_no_ln")]
    pub played_ln: PlayedLn,
    /// The sides the play uses, after the DOUBLE option and the key mode conversion: 1 = one
    /// side, 2 = both 1P and 2P, 0 = not sent.
    #[serde(default)]
    pub sides: u8,
    pub end_time_us: i64,
    /// Lane count for display (max lane + 1).
    pub lane_count: u8,
    pub scratch_lanes: Vec<u8>,
    /// See [`crate::layout_hash`].
    pub layout_hash: Sha256Hex,
    /// See [`crate::lane_hash`]. Independent of time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lane_hash: Option<Sha256Hex>,
    /// See [`crate::branch_hash`]. Empty when an old device did not send it (the host refuses it).
    #[serde(default)]
    pub branch_hash: Sha256Hex,
    /// Ascending by `time_us`, ties ascending by lane.
    pub notes: Vec<LayoutNote>,
}

impl PlayStart {
    /// The options this play was started with, in the form the room rules check.
    pub fn applied_options(&self) -> PlayOptions {
        PlayOptions {
            arrange: self.arrange.clone(),
            arrange_2p: self.arrange_2p.clone(),
            double_option: self.double_option.clone(),
            rule_mode: self.rule_mode.clone(),
            ln_mode: self.ln_policy.clone(),
            srandom_algorithm: self.srandom_algorithm.clone(),
            constant: self.constant,
            extras: self.extras,
            sides: self.sides,
        }
    }
}

/// Periodic state (at most 30 per second).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tick {
    pub play_id: PlayId,
    pub time_us: i64,
    pub ex: u32,
    pub combo: u32,
    pub max_combo: u32,
    pub past_notes: u32,
    pub gauge: f32,
    /// Pressed lanes, bit n = lane n.
    pub keys: u32,
    /// Currently selected gauge type. Changes on gauge auto shift.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gauge_type: Option<String>,
}

/// Final values of a play.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlayResult {
    pub play_id: PlayId,
    pub ex: u32,
    pub max_combo: u32,
    pub bp: u32,
    pub counts: [u32; 6],
    /// Clear lamp 0..=10.
    pub clear: u8,
    pub gauge: f32,
    /// 0..=100.
    pub score_rate: f32,
}

/// How a play ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlayEndReason {
    /// Played to the end, or quit after every note was handled. A `Result` follows.
    Finished,
    /// The gauge ran out. A `Result` follows (a normal result).
    Failed,
    /// Quit by hand before every note was handled. No `Result` follows.
    Aborted,
    #[serde(other)]
    Unknown,
}
