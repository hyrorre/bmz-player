use std::io::{Read, Write};
use std::path::Path;

use super::common::hash_to_hex;
use anyhow::{Result, bail};
use bmz_chart::kaleid::KaleidPlayEvidence;
use bmz_core::clear::GaugeType;
use bmz_core::replay::{ReplayEvent, ReplayScorePosition};
use bmz_gameplay::gauge::{GaugeAutoShiftMode, LegacyCourseType};
use bmz_gameplay::judge::model::JudgeAlgorithm;
use bmz_gameplay::judge::window::DxPopJudgeRevision;
use bmz_gameplay::replay::ReplayPlayer;
use bmz_gameplay::rule::RuleMode;
use serde::{Deserialize, Serialize};

pub use crate::assist::beatoraja::RecordedChartModifiers;
use crate::config::profile_config::{
    AssistLongNoteMode, AssistMineMode, AssistOptionConfig, AssistScrollMode, SevenToNinePattern,
    SevenToNineType,
};
use crate::ln_policy::{LnPolicySetting, LnScorePolicy};
use crate::screens::play_session::SRandomScheme;
use crate::select_options::{ArrangeOption, DoubleOption, DoubleOptionScoreBucket};

pub const REPLAY_FILE_VERSION: u32 = 9;
/// Only imported 7→9 recordings use PMS input lanes on a 7K source chart.
/// Keep v9 for recordings without incompatible playback features.
const SEVEN_TO_NINE_REPLAY_VERSION: u32 = 10;
/// Readers that ignore chart modifiers would play a different set of notes.
const CHART_MODIFIERS_REPLAY_VERSION: u32 = 11;
/// Older clients would silently play the wrong gauge with the harder option.
const ASSIST_EASY_DAMAGE_REPLAY_VERSION: u32 = 12;
/// Native chart modifications can be combined with ASSIST EASY equal damage.
const BMZ_MODIFIERS_REPLAY_VERSION: u32 = 13;
/// Revision 1 updated DX POP windows. Revision 2 updates scoring and passage judgement.
/// Revision 3 applies the HCN EmptyPoor policy in the shared judge before recording history.
/// Revision 4 applies HCN and HLN gauge changes in chart order at chart and input
/// boundaries, delays passive scoring for negative human input offsets on all charts,
/// records the scoring boundary for inputs that arrive after it, and records the
/// scoring position at each branch evaluation.
/// Revision 5 extends DX POP early-release windows and the re-press margin.
/// Revision 6 treats BMSON judge_rank 0..=4 as BMS rank indices.
/// Revision 7 resolves rank commands in active source order and honors BMSON defaults.
/// Revision 8 reads the branches of a dynamic `#CONDITIONAL` chart with OpenLR2's clock under
/// LR2 (older replays play them on BMZ's clock).
/// Revision 9 matches beatoraja 0.9.0 recovery precision, FiveKeys EX-HARD and GAUGE_LR2 damage.
/// Revision 10 uses LR2's nine-key chart reader for native PMS and DSC.
/// Revision 11 scores LR2 courses with OpenLR2's course gauges.
pub const REPLAY_JUDGE_REVISION: u32 = 11;
const LR2_NINE_KEY_REVISION: u32 = 10;
const LR2_COURSE_GAUGE_REVISION: u32 = 11;

/// The first judge revision that reads the branches of a dynamic `#CONDITIONAL` chart with
/// OpenLR2's clock under LR2.
pub const CONDITIONAL_LR2_CLOCK_REVISION: u32 = 8;
pub const SEED_SCHEME_BEATORAJA_24BIT_V1: &str = "beatoraja_24bit_v1";
pub const SEED_SCHEME_LEGACY_SHARED_V3: &str = "legacy_shared_v3";
pub const S_RANDOM_SCHEME_LEGACY_40MS_V1: &str = SRandomScheme::LEGACY_40MS_V1;
pub const S_RANDOM_SCHEME_LM_120HZ_V1: &str = SRandomScheme::LM_120HZ_V1;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReplayFile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kaleid: Option<bmz_chart::kaleid::KaleidPlayEvidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch_decisions: Option<Vec<bmz_core::replay::BranchDecision>>,
    /// Unlike BMZ's timestamped decisions, ED-rian stores indices in block order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conditional_branches: Option<Vec<usize>>,
    pub version: u32,
    /// Primary rule actually scored by BMZ. Older files may obtain it from a slot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule_mode: Option<RuleMode>,
    /// The source .brd explicitly identified beatoraja as its effective
    /// scoring rule. Older and native recordings keep their rule selection.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub recorded_beatoraja_rule: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub recorded_judge_assist: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub judge_window_rates: Option<bmz_gameplay::judge::window::JudgeWindowRates>,
    /// DX records its effective rates above and any different user settings here.
    /// Older readers can ignore this field without changing the primary score.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub configured_judge_window_rates: Option<bmz_gameplay::judge::window::JudgeWindowRates>,
    pub chart_sha256: String,
    #[serde(default)]
    pub ln_policy: String,
    pub played_at: i64,
    #[serde(default)]
    pub random_seed: Option<i64>,
    #[serde(default = "default_arrange")]
    pub arrange: String,
    #[serde(default = "default_arrange")]
    pub arrange_2p: String,
    #[serde(default = "default_double_option")]
    pub double_option: String,
    /// DP option actually applied to the chart. `double_option` remains the
    /// score bucket, where FLIP intentionally shares Off.
    #[serde(default)]
    pub applied_double_option: String,
    /// Gauge selected when the replay was recorded, before any auto-shift.
    /// Replay v6-v8 wrote the result gauge, which differs only when auto-shift
    /// moved it. Empty on Replay v1-v5.
    #[serde(default)]
    pub gauge_type: String,
    /// Gauge auto-shift policy of the play. Absent before Replay v9.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gauge_auto_shift: Option<String>,
    /// Lowest gauge auto-shift may move to. Absent before Replay v9.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bottom_shiftable_gauge: Option<String>,
    /// Missing on older native and imported replays: preserve standard damage.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub assist_easy_equal_damage: bool,
    /// Set when `gauge_type` was an LR2 course gauge: `grade` or `other`.
    /// Readers that do not know the field or the value play the single gauge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lr2_course_gauge: Option<String>,
    /// beatoraja H-RANDOM/ALL-SCR key-lane threshold. The source `.brd`
    /// does not carry it, so importers may recover it from config_player.json.
    #[serde(default)]
    pub h_random_threshold_ms: Option<u32>,
    /// beatoraja recorded inputs *after* the 7K chart was converted to PMS.
    /// Native BMZ replays instead project their original 7K inputs at playback.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seven_to_nine: Option<RecordedSevenToNine>,
    /// Only present on imports with an active 0.9.0 chart modifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub beatoraja_chart_modifiers: Option<RecordedChartModifiers>,
    /// BMZ uses its own chart traversal and random stream. Missing on older
    /// recordings and imports, distinct from an explicit all-off recording.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bmz_chart_modifiers: Option<RecordedBmzModifiers>,
    /// LR2 FREQ semitones the play ran at. Omitted for FREQ 0, so replays
    /// from before FREQ and FREQ 0 plays share one layout and play at 100%.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub freq_semitones: Option<i8>,
    #[serde(default)]
    pub freq_audio_mode: bmz_core::freq::FreqAudioMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub judge_algorithm: Option<JudgeAlgorithm>,
    /// See [`REPLAY_JUDGE_REVISION`].
    #[serde(default)]
    pub judge_revision: u32,
    /// beatoraja input timestamps omit the chart's runtime start-note margin.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub input_excludes_start_margin: bool,
    #[serde(default)]
    pub arrange_seed: Option<i64>,
    #[serde(default)]
    pub arrange_seed_2p: Option<i64>,
    /// BMS branch resolution uses LR2 syntax and PRNG when this seed is present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lr2_seed: Option<u32>,
    #[serde(default)]
    pub bms_random_choices: Option<Vec<i32>>,
    #[serde(default)]
    pub bms_switch_choices: Option<Vec<u64>>,
    #[serde(default)]
    pub seed_scheme: String,
    #[serde(default)]
    pub s_random_scheme: String,
    #[serde(default)]
    pub s_random_scheme_2p: String,
    #[serde(default)]
    pub lane_shuffle_pattern: Option<Vec<u8>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ready_holds: Vec<bmz_core::replay::ReplayReadyHold>,
    pub events: Vec<ReplayEvent>,
    /// Zero-based indices into `events` followed by `post_settlement_events`.
    /// LR2 polls late batches at the same scoring boundary separately.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub late_batch_starts: Vec<usize>,
    /// Passive scoring clock before late inputs that arrived in the delivery allowance.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub input_grace: Vec<ReplayScorePosition>,
    /// Inputs after primary settlement are only consumed by comparisons.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub post_settlement_events: Vec<ReplayEvent>,
}

/// Only the steps sharing the native SCROLL → LN → MINE random stream.
/// Overlay, judge, and extra-note settings must not be restored from here.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RecordedBmzModifiers {
    pub seed: i64,
    scroll_mode: AssistScrollMode,
    scroll_section: u16,
    scroll_rate: f64,
    long_note_mode: AssistLongNoteMode,
    long_note_rate: f64,
    mine_mode: AssistMineMode,
}

impl RecordedBmzModifiers {
    pub fn capture(assist: AssistOptionConfig, seed: i64) -> Self {
        Self {
            seed,
            scroll_mode: assist.scroll_mode,
            scroll_section: assist.scroll_section,
            scroll_rate: assist.scroll_rate,
            long_note_mode: assist.long_note_mode,
            long_note_rate: assist.long_note_rate,
            mine_mode: assist.mine_mode,
        }
    }

    pub fn restore(self, assist: &mut AssistOptionConfig) {
        assist.scroll_mode = self.scroll_mode;
        assist.scroll_section = self.scroll_section;
        assist.scroll_rate = self.scroll_rate;
        assist.long_note_mode = self.long_note_mode;
        assist.long_note_rate = self.long_note_rate;
        assist.mine_mode = self.mine_mode;
    }

    /// Whether a setting here rebuilds the chart even where it has nothing to do. LN and mine
    /// removal leave a chart without them as it was, and count as an assist where they do not.
    pub(crate) fn changes_unassisted_chart(self) -> bool {
        self.scroll_mode != AssistScrollMode::Off
            || !matches!(self.long_note_mode, AssistLongNoteMode::Off | AssistLongNoteMode::Remove)
            || !matches!(self.mine_mode, AssistMineMode::Off | AssistMineMode::Remove)
    }

    pub(crate) fn active(self) -> bool {
        self.scroll_mode != AssistScrollMode::Off
            || self.long_note_mode != AssistLongNoteMode::Off
            || self.mine_mode != AssistMineMode::Off
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordedSevenToNine {
    pub pattern: SevenToNinePattern,
    pub scratch: SevenToNineType,
    /// The conversion's own threshold, independent of H-RANDOM on the source.
    pub threshold_ms: u32,
}

/// Additional placement rules needed to play or retry an imported layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BeatorajaReplayLayout {
    Modified { modifiers: RecordedChartModifiers },
    SevenToNine { threshold_ms: u32, modifiers: Option<RecordedChartModifiers> },
    DoubleMirror { modifiers: Option<RecordedChartModifiers> },
}

impl BeatorajaReplayLayout {
    pub(crate) const fn auto_scratch_before_random(
        layout: Option<Self>,
        double: DoubleOption,
    ) -> bool {
        matches!(
            (layout, double),
            (Some(Self::DoubleMirror { .. }), DoubleOption::BattleAutoScratch)
        )
    }

    pub(crate) const fn modifiers(self) -> Option<RecordedChartModifiers> {
        match self {
            Self::Modified { modifiers } => Some(modifiers),
            Self::SevenToNine { modifiers, .. } | Self::DoubleMirror { modifiers } => modifiers,
        }
    }

    pub(crate) const fn disables_saving(layout: Option<Self>, double: DoubleOption) -> bool {
        if let Some(layout) = layout
            && layout.modifiers().is_some()
        {
            return true;
        }
        Self::auto_scratch_before_random(layout, double)
    }
}

fn default_arrange() -> String {
    "Normal".to_string()
}

fn default_double_option() -> String {
    "Off".to_string()
}

#[derive(Default)]
pub struct ReplayInputs {
    pub ready_holds: Vec<bmz_core::replay::ReplayReadyHold>,
    pub events: Vec<ReplayEvent>,
    pub late_batch_starts: Vec<usize>,
    pub input_grace: Vec<ReplayScorePosition>,
    pub post_settlement_events: Vec<ReplayEvent>,
    pub kaleid: Option<KaleidPlayEvidence>,
}

impl From<Vec<ReplayEvent>> for ReplayInputs {
    fn from(events: Vec<ReplayEvent>) -> Self {
        Self { events, ..Default::default() }
    }
}

pub(crate) fn validate_conditional_branches(
    branches: &[usize],
    chart: &bmz_chart::model::PlayableChart,
) -> Result<()> {
    let blocks = chart.metadata.conditional.as_ref().map_or(&[][..], |p| p.blocks.as_slice());
    if branches.len() != blocks.len() {
        bail!("conditionalBranches count does not match the recorded chart");
    }
    for (i, (&branch, block)) in branches.iter().zip(blocks).enumerate() {
        if branch > block.conditions.len() {
            bail!("conditionalBranches[{i}] is out of range");
        }
    }
    Ok(())
}

impl ReplayFile {
    pub(crate) fn playback_assists(
        &self,
        current: AssistOptionConfig,
    ) -> (AssistOptionConfig, Option<i64>) {
        let mut assist = current.replay_display_options();
        let seed = self.bmz_chart_modifiers.map(|settings| {
            settings.restore(&mut assist);
            settings.seed
        });
        (assist, seed)
    }

    pub(crate) fn beatoraja_replay_layout(&self) -> Option<BeatorajaReplayLayout> {
        let modifiers = self.beatoraja_chart_modifiers;
        if let Some(recorded) = self.seven_to_nine {
            Some(BeatorajaReplayLayout::SevenToNine {
                threshold_ms: recorded.threshold_ms,
                modifiers,
            })
        } else if self.input_excludes_start_margin && self.double_option().is_battle() {
            // Older imports also used this flag to distinguish beatoraja's
            // unshifted key log from BMZ recordings (see player()).
            Some(BeatorajaReplayLayout::DoubleMirror { modifiers })
        } else {
            modifiers.map(|modifiers| BeatorajaReplayLayout::Modified { modifiers })
        }
    }

    pub(super) fn with_seven_to_nine(mut self, conversion: RecordedSevenToNine) -> Self {
        self.version = self.version.max(SEVEN_TO_NINE_REPLAY_VERSION);
        self.seven_to_nine = Some(conversion);
        self
    }

    pub(super) fn with_chart_modifiers(mut self, settings: RecordedChartModifiers) -> Self {
        self.version = CHART_MODIFIERS_REPLAY_VERSION;
        self.beatoraja_chart_modifiers = Some(settings);
        self
    }

    pub fn with_bmz_modifiers(mut self, settings: RecordedBmzModifiers) -> Self {
        if settings.active() {
            self.version = BMZ_MODIFIERS_REPLAY_VERSION;
        }
        self.bmz_chart_modifiers = Some(settings);
        self
    }

    pub(crate) fn supported_version(&self) -> bool {
        match self.version {
            BMZ_MODIFIERS_REPLAY_VERSION => {
                self.bmz_chart_modifiers.is_some_and(RecordedBmzModifiers::active)
            }
            ASSIST_EASY_DAMAGE_REPLAY_VERSION => self.assist_easy_equal_damage,
            CHART_MODIFIERS_REPLAY_VERSION => self.beatoraja_chart_modifiers.is_some(),
            SEVEN_TO_NINE_REPLAY_VERSION => self.seven_to_nine.is_some(),
            version => version <= REPLAY_FILE_VERSION,
        }
    }

    /// See `PlaySessionOptions::lr2_read_version`.
    pub fn lr2_read_version(&self) -> bmz_chart::import::Lr2ReadVersion {
        use bmz_chart::import::Lr2ReadVersion::{BeforeConditionalClock, BeforeNineKeys, Current};
        if self.judge_revision < CONDITIONAL_LR2_CLOCK_REVISION {
            BeforeConditionalClock
        } else if self.judge_revision < LR2_NINE_KEY_REVISION {
            BeforeNineKeys
        } else {
            Current
        }
    }

    /// Old replay files without this field inherit the playback profile.
    pub(crate) fn recorded_ln_setting(&self) -> Result<Option<LnPolicySetting>> {
        if self.ln_policy.is_empty() {
            return Ok(None);
        }
        let Some(policy) = LnScorePolicy::from_str_opt(&self.ln_policy) else {
            bail!("unsupported replay long note policy");
        };
        Ok(Some(policy.as_setting()))
    }

    /// Imported layouts and explicit 0.9.0 scoring metadata keep their rule
    /// even if the replay was filed in a different score bucket.
    pub(crate) fn playback_rule(&self) -> Option<RuleMode> {
        if self.recorded_beatoraja_rule || self.beatoraja_replay_layout().is_some() {
            Some(RuleMode::Beatoraja)
        } else {
            self.rule_mode
        }
    }

    pub fn player(&self) -> ReplayPlayer {
        ReplayPlayer {
            ready_holds: self.ready_holds.clone(),
            kaleid: self.kaleid.clone(),
            events: self.events.clone(),
            late_batch_starts: self.late_batch_starts.clone(),
            input_grace: self.input_grace.clone(),
            post_settlement_events: self.post_settlement_events.clone(),
            judge_algorithm: self.judge_algorithm,
            // Imported beatoraja replays already used rank indices, including revision 0.
            legacy_bmson_rank: self.judge_revision < 6 && !self.input_excludes_start_margin,
            legacy_rank_headers: self.judge_revision < 7 && !self.input_excludes_start_margin,
            legacy_beatoraja_gauge: self.judge_revision < 9,
            legacy_lr2_course_gauge: self.judge_revision < LR2_COURSE_GAUGE_REVISION,
            assist_easy_equal_damage: self.assist_easy_equal_damage,
            recorded_lr2_course: self.recorded_lr2_course(),
            recorded_lr2_course_auto_shift: self
                .recorded_lr2_course()
                .and_then(|_| self.recorded_gauge_auto_shift())
                .map(|recorded| (recorded.mode, recorded.bottom_shiftable_gauge)),
            dx_pop_judge_revision: match self.judge_revision {
                0 => DxPopJudgeRevision::Legacy,
                1..=4 => DxPopJudgeRevision::V1ToV4,
                _ => DxPopJudgeRevision::Current,
            },
            input_excludes_start_margin: self.input_excludes_start_margin,
            branch_decisions: self.branch_decisions.clone(),
            conditional_branches: self.conditional_branches.clone(),
            next_index: 0,
            next_post_settlement_index: 0,
            next_scoring_time: None,
            display_presses: None,
            practice_section: None,
            recorded_rule_mode: self.playback_rule(),
            recorded_judge_assist: self.recorded_judge_assist,
            judge_window_rates: self.judge_window_rates,
            configured_judge_window_rates: self.configured_judge_window_rates,
        }
    }

    pub fn with_judge_window_rates(
        mut self,
        rates: Option<bmz_gameplay::judge::window::JudgeWindowRates>,
    ) -> Self {
        self.judge_window_rates = rates;
        self
    }

    pub fn with_branch_decisions(
        mut self,
        decisions: Option<Vec<bmz_core::replay::BranchDecision>>,
    ) -> Self {
        self.branch_decisions = decisions;
        self
    }
    pub fn new(
        chart_sha256: [u8; 32],
        played_at: i64,
        random_seed: Option<i64>,
        arrange: ArrangeOption,
        arrange_seed: Option<i64>,
        lane_shuffle_pattern: Option<Vec<u8>>,
        events: Vec<ReplayEvent>,
    ) -> Self {
        Self::new_with_policy(
            chart_sha256,
            LnScorePolicy::ForceLn,
            DoubleOptionScoreBucket::Off,
            played_at,
            random_seed,
            arrange,
            ArrangeOption::Normal,
            arrange_seed,
            lane_shuffle_pattern,
            events,
        )
    }

    pub fn new_with_policy(
        chart_sha256: [u8; 32],
        ln_policy: LnScorePolicy,
        double_option: DoubleOptionScoreBucket,
        played_at: i64,
        random_seed: Option<i64>,
        arrange: ArrangeOption,
        arrange_2p: ArrangeOption,
        arrange_seed: Option<i64>,
        lane_shuffle_pattern: Option<Vec<u8>>,
        inputs: impl Into<ReplayInputs>,
    ) -> Self {
        let ReplayInputs {
            mut events,
            ready_holds,
            kaleid,
            mut input_grace,
            mut late_batch_starts,
            mut post_settlement_events,
        } = inputs.into();
        sort_recorded_inputs(
            &mut events,
            kaleid.as_ref(),
            0,
            &mut late_batch_starts,
            &mut input_grace,
        );
        sort_recorded_inputs(
            &mut post_settlement_events,
            None,
            events.len(),
            &mut late_batch_starts,
            &mut input_grace,
        );
        Self {
            kaleid,
            branch_decisions: None,
            conditional_branches: None,
            version: REPLAY_FILE_VERSION,
            rule_mode: None,
            judge_revision: REPLAY_JUDGE_REVISION,
            recorded_beatoraja_rule: false,
            recorded_judge_assist: false,
            judge_window_rates: None,
            configured_judge_window_rates: None,
            chart_sha256: hash_to_hex(&chart_sha256),
            ln_policy: ln_policy.as_str().to_string(),
            played_at,
            random_seed,
            arrange: arrange.to_persistent_str().to_string(),
            arrange_2p: arrange_2p.to_persistent_str().to_string(),
            double_option: double_option.as_str().to_string(),
            applied_double_option: double_option.as_double_option().to_persistent_str().to_string(),
            gauge_type: String::new(),
            gauge_auto_shift: None,
            bottom_shiftable_gauge: None,
            assist_easy_equal_damage: false,
            lr2_course_gauge: None,
            h_random_threshold_ms: None,
            seven_to_nine: None,
            beatoraja_chart_modifiers: None,
            bmz_chart_modifiers: None,
            freq_semitones: None,
            freq_audio_mode: Default::default(),
            judge_algorithm: None,
            input_excludes_start_margin: false,
            arrange_seed,
            arrange_seed_2p: None,
            lr2_seed: None,
            bms_random_choices: Some(Vec::new()),
            bms_switch_choices: Some(Vec::new()),
            seed_scheme: SEED_SCHEME_BEATORAJA_24BIT_V1.to_string(),
            s_random_scheme: S_RANDOM_SCHEME_LM_120HZ_V1.to_string(),
            s_random_scheme_2p: String::new(),
            lane_shuffle_pattern,
            ready_holds,
            events,
            late_batch_starts,
            input_grace,
            post_settlement_events,
        }
    }

    pub fn with_randomization(
        mut self,
        arrange_seed_2p: Option<i64>,
        bms_random_choices: Vec<i32>,
        bms_switch_choices: Vec<u64>,
    ) -> Self {
        self.arrange_seed_2p = arrange_seed_2p;
        self.bms_random_choices = Some(bms_random_choices);
        self.bms_switch_choices = Some(bms_switch_choices);
        self
    }

    pub fn with_seed_scheme(mut self, seed_scheme: impl Into<String>) -> Self {
        self.seed_scheme = seed_scheme.into();
        self
    }

    pub fn with_s_random_scheme(mut self, s_random_scheme: SRandomScheme) -> Self {
        self.s_random_scheme = s_random_scheme.as_str().to_string();
        self.s_random_scheme_2p.clear();
        self
    }

    pub fn with_s_random_schemes(
        mut self,
        s_random_scheme: SRandomScheme,
        s_random_scheme_2p: Option<SRandomScheme>,
    ) -> Self {
        self.s_random_scheme = s_random_scheme.as_str().to_string();
        self.s_random_scheme_2p = s_random_scheme_2p
            .filter(|&scheme| scheme != s_random_scheme)
            .map(|scheme| scheme.as_str().to_string())
            .unwrap_or_default();
        self
    }

    pub fn with_playback_metadata(
        mut self,
        applied_double_option: DoubleOption,
        gauge_type: GaugeType,
        h_random_threshold_ms: Option<u32>,
    ) -> Self {
        self.applied_double_option = applied_double_option.to_persistent_str().to_string();
        self.gauge_type = gauge_type.as_str().to_string();
        self.h_random_threshold_ms = h_random_threshold_ms;
        self
    }

    pub fn with_freq_semitones(mut self, freq_semitones: i8) -> Self {
        self.freq_semitones = (freq_semitones != 0).then_some(freq_semitones);
        self
    }

    /// FREQ to restore on playback. Replays without the field play at 0 (100%).
    pub fn recorded_freq_semitones(&self) -> i8 {
        self.freq_semitones.map_or(0, crate::config::play::clamp_freq_semitones)
    }

    pub fn effective_seed_scheme(&self) -> &str {
        if self.version < 4 || self.seed_scheme.is_empty() {
            SEED_SCHEME_LEGACY_SHARED_V3
        } else {
            &self.seed_scheme
        }
    }

    pub fn uses_legacy_seed_scheme(&self) -> bool {
        self.effective_seed_scheme() == SEED_SCHEME_LEGACY_SHARED_V3
    }

    pub fn effective_s_random_scheme(&self) -> Result<SRandomScheme> {
        let declared = if self.s_random_scheme.is_empty() {
            None
        } else {
            Some(SRandomScheme::from_persistent_str(&self.s_random_scheme)?)
        };
        match (self.version >= 5, declared) {
            (true, Some(scheme)) => Ok(scheme),
            _ => Ok(SRandomScheme::Legacy40MsV1),
        }
    }

    pub fn effective_s_random_scheme_2p(&self) -> Result<SRandomScheme> {
        let declared = if self.s_random_scheme_2p.is_empty() {
            None
        } else {
            Some(SRandomScheme::from_persistent_str(&self.s_random_scheme_2p)?)
        };
        match (self.version >= 5, declared) {
            (true, Some(scheme)) => Ok(scheme),
            _ => self.effective_s_random_scheme(),
        }
    }

    pub fn arrange_option(&self) -> ArrangeOption {
        ArrangeOption::from_persistent_str(&self.arrange)
    }

    pub fn arrange_2p_option(&self) -> ArrangeOption {
        ArrangeOption::from_persistent_str(&self.arrange_2p)
    }

    pub fn double_option(&self) -> DoubleOption {
        if !self.applied_double_option.is_empty() {
            return DoubleOption::from_persistent_str(&self.applied_double_option);
        }
        match DoubleOptionScoreBucket::from_str_or_off(&self.double_option) {
            DoubleOptionScoreBucket::Off => DoubleOption::Off,
            DoubleOptionScoreBucket::Battle => DoubleOption::Battle,
            DoubleOptionScoreBucket::BattleAutoScratch => DoubleOption::BattleAutoScratch,
        }
    }

    pub fn double_option_bucket(&self) -> DoubleOptionScoreBucket {
        DoubleOptionScoreBucket::from_str_or_off(&self.double_option)
    }

    pub fn recorded_gauge_type(&self) -> Option<GaugeType> {
        gauge_type_from_str(&self.gauge_type)
    }

    pub fn with_lr2_course_gauge(mut self, course: Option<LegacyCourseType>) -> Self {
        self.lr2_course_gauge = course.map(|course| {
            match course {
                LegacyCourseType::Grade => "grade",
                LegacyCourseType::Other => "other",
            }
            .to_string()
        });
        self
    }

    fn recorded_lr2_course(&self) -> Option<(LegacyCourseType, GaugeType)> {
        let course = match self.lr2_course_gauge.as_deref()? {
            "grade" => LegacyCourseType::Grade,
            "other" => LegacyCourseType::Other,
            _ => return None,
        };
        let gauge = self.recorded_gauge_type()?;
        // A course has no other gauges; ignore an inconsistent (edited) file.
        let offered = matches!(gauge, GaugeType::Normal | GaugeType::Hard | GaugeType::Hazard)
            || (gauge == GaugeType::Easy && course == LegacyCourseType::Other);
        offered.then_some((course, gauge))
    }

    pub fn with_gauge_auto_shift(mut self, auto_shift: RecordedGaugeAutoShift) -> Self {
        self.gauge_auto_shift = Some(gauge_auto_shift_as_str(auto_shift.mode).to_string());
        self.bottom_shiftable_gauge = Some(auto_shift.bottom_shiftable_gauge.as_str().to_string());
        self
    }

    pub fn with_assist_easy_equal_damage(mut self, enabled: bool) -> Self {
        self.assist_easy_equal_damage = enabled;
        if enabled {
            self.version = self.version.max(ASSIST_EASY_DAMAGE_REPLAY_VERSION);
        }
        self
    }

    /// Auto-shift policy to play back with. `None` before Replay v9, whose
    /// playback keeps the current setting.
    pub fn recorded_gauge_auto_shift(&self) -> Option<RecordedGaugeAutoShift> {
        if self.version < 9 {
            return None;
        }
        let mode = gauge_auto_shift_from_str(self.gauge_auto_shift.as_deref()?)?;
        let bottom_shiftable_gauge = match self.bottom_shiftable_gauge.as_deref()? {
            "AssistEasy" => GaugeType::AssistEasy,
            "Easy" => GaugeType::Easy,
            "Normal" => GaugeType::Normal,
            _ => return None,
        };
        Some(RecordedGaugeAutoShift { mode, bottom_shiftable_gauge })
    }
}

/// Gauge auto-shift settings a play ran with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecordedGaugeAutoShift {
    pub mode: GaugeAutoShiftMode,
    pub bottom_shiftable_gauge: GaugeType,
}

impl Default for RecordedGaugeAutoShift {
    fn default() -> Self {
        Self { mode: GaugeAutoShiftMode::Off, bottom_shiftable_gauge: GaugeType::AssistEasy }
    }
}

fn gauge_type_from_str(value: &str) -> Option<GaugeType> {
    match value {
        "AssistEasy" => Some(GaugeType::AssistEasy),
        "Easy" => Some(GaugeType::Easy),
        "Normal" => Some(GaugeType::Normal),
        "Hard" => Some(GaugeType::Hard),
        "ExHard" => Some(GaugeType::ExHard),
        "Hazard" => Some(GaugeType::Hazard),
        "Class" => Some(GaugeType::Class),
        "ExClass" => Some(GaugeType::ExClass),
        "ExHardClass" => Some(GaugeType::ExHardClass),
        _ => None,
    }
}

const fn gauge_auto_shift_as_str(mode: GaugeAutoShiftMode) -> &'static str {
    match mode {
        GaugeAutoShiftMode::Off => "Off",
        GaugeAutoShiftMode::Continue => "Continue",
        GaugeAutoShiftMode::HardToGroove => "HardToGroove",
        GaugeAutoShiftMode::BestClear => "BestClear",
        GaugeAutoShiftMode::SelectToUnder => "SelectToUnder",
    }
}

fn gauge_auto_shift_from_str(value: &str) -> Option<GaugeAutoShiftMode> {
    match value {
        "Off" => Some(GaugeAutoShiftMode::Off),
        "Continue" => Some(GaugeAutoShiftMode::Continue),
        "HardToGroove" => Some(GaugeAutoShiftMode::HardToGroove),
        "BestClear" => Some(GaugeAutoShiftMode::BestClear),
        "SelectToUnder" => Some(GaugeAutoShiftMode::SelectToUnder),
        _ => None,
    }
}

/// An LR2 repoll can have an earlier delivery time than a stroke in
/// the original poll. Move the recorded positions with their events.
fn sort_recorded_inputs(
    events: &mut [ReplayEvent],
    kaleid: Option<&KaleidPlayEvidence>,
    base: usize,
    splits: &mut [usize],
    grace: &mut [ReplayScorePosition],
) {
    if events.is_sorted_by_key(ReplayEvent::delivery_time) {
        return;
    }
    if splits.is_empty() && grace.is_empty() {
        return sort_replay_events(events, kaleid);
    }
    let mut ordered: Vec<_> = events.iter().copied().enumerate().collect();
    sort_within_branches(&mut ordered, kaleid, |(_, event)| event.delivery_time());
    let mut positions = vec![0; events.len()];
    for (new, (old, event)) in ordered.into_iter().enumerate() {
        events[new] = event;
        positions[old] = base + new;
    }
    for index in splits.iter_mut().chain(grace.iter_mut().map(|p| &mut p.input_count)) {
        if let Some(&new) = index.checked_sub(base).and_then(|old| positions.get(old)) {
            *index = new;
        }
    }
    splits.sort_unstable();
    grace.sort_unstable_by_key(|p| p.input_count);
}

pub(crate) fn sort_replay_events(events: &mut [ReplayEvent], kaleid: Option<&KaleidPlayEvidence>) {
    sort_within_branches(events, kaleid, ReplayEvent::delivery_time);
}

fn sort_within_branches<T>(
    events: &mut [T],
    kaleid: Option<&KaleidPlayEvidence>,
    delivery_time: impl Fn(&T) -> bmz_core::time::TimeUs,
) {
    // Each recorded count identifies the input prefix already applied at a
    // branch. Sort by delivery time only within those boundaries.
    // External replays can store evaluations out of order.
    let mut boundaries: Vec<_> = kaleid
        .into_iter()
        .flat_map(|evidence| &evidence.evaluations)
        .filter_map(|evaluation| evaluation.score_position)
        .map(|position| position.input_count.min(events.len()))
        .collect();
    boundaries.sort_unstable();
    let mut start = 0;
    for end in boundaries {
        events[start..end].sort_by_key(&delivery_time);
        start = end;
    }
    events[start..].sort_by_key(delivery_time);
}

pub fn save_replay(path: &Path, replay: &ReplayFile) -> Result<()> {
    save_replay_with_hash(path, replay)?;
    Ok(())
}

/// リプレイを保存し、書き込んだバイト列の SHA256 (hex) を返す。
/// 保存直後にファイルを読み直して hash を取るのを避けるため、
/// 圧縮済みのバイト列から直接計算する。
pub fn save_replay_with_hash(path: &Path, replay: &ReplayFile) -> Result<String> {
    Ok(save_replay_with_hash_and_size(path, replay)?.0)
}

pub(super) fn save_replay_with_hash_and_size(
    path: &Path,
    replay: &ReplayFile,
) -> Result<(String, ReplaySizes)> {
    save_replay_with_durability(path, replay, true)
}

/// Bulk imports remain recoverable from their source files, so they keep the
/// atomic temp-file rename but avoid forcing every individual replay to disk.
pub(crate) fn save_replay_for_import(path: &Path, replay: &ReplayFile) -> Result<()> {
    save_replay_with_durability(path, replay, false)?;
    Ok(())
}

pub const PLAIN_FORMAT: &str = "bmz-replay-v1";
pub const GZIP_FORMAT: &str = "bmz-replay-gzip-v1";
const LOCAL_FILE_LIMIT: usize = 256 * 1024 * 1024;
const LOCAL_TOML_LIMIT: usize = 256 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ReplaySizes {
    pub file: usize,
    pub toml: usize,
}

pub fn replay_format(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(&[0x1f, 0x8b]) { GZIP_FORMAT } else { PLAIN_FORMAT }
}

#[derive(Debug)]
pub(crate) struct ReplayTomlTooLarge(pub usize);

impl std::fmt::Display for ReplayTomlTooLarge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "replay TOML exceeds {} bytes", self.0)
    }
}

impl std::error::Error for ReplayTomlTooLarge {}

pub(crate) fn replay_toml(bytes: &[u8], limit: usize) -> Result<std::borrow::Cow<'_, [u8]>> {
    if replay_format(bytes) == PLAIN_FORMAT {
        anyhow::ensure!(bytes.len() <= limit, ReplayTomlTooLarge(limit));
        return Ok(bytes.into());
    }
    let mut decoder = flate2::bufread::GzDecoder::new(bytes);
    let mut text = Vec::new();
    decoder.by_ref().take(limit as u64 + 1).read_to_end(&mut text)?;
    anyhow::ensure!(text.len() <= limit, ReplayTomlTooLarge(limit));
    anyhow::ensure!(decoder.into_inner().is_empty(), "trailing bytes after gzip member");
    Ok(text.into())
}

pub(crate) fn decode_replay(bytes: &[u8], limit: usize) -> Result<ReplayFile> {
    parse_replay(std::str::from_utf8(&replay_toml(bytes, limit)?)?)
}

fn read_local_replay(path: &Path) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)?.take(LOCAL_FILE_LIMIT as u64 + 1).read_to_end(&mut bytes)?;
    anyhow::ensure!(
        bytes.len() <= LOCAL_FILE_LIMIT,
        std::io::Error::new(std::io::ErrorKind::FileTooLarge, "replay file too large")
    );
    Ok(bytes)
}

pub(super) fn saved_replay_info(
    path: &Path,
    expected: &ReplayFile,
) -> Result<(String, ReplaySizes)> {
    let bytes = read_local_replay(path)?;
    let text = replay_toml(&bytes, LOCAL_TOML_LIMIT)?;
    anyhow::ensure!(
        text.as_ref() == toml::to_string_pretty(expected)?.as_bytes(),
        "changed stage replay"
    );
    Ok(replay_info(&bytes, text.len()))
}

fn replay_info(bytes: &[u8], toml: usize) -> (String, ReplaySizes) {
    use sha2::{Digest, Sha256};
    (hash_to_hex(&Sha256::digest(bytes)), ReplaySizes { file: bytes.len(), toml })
}

fn save_replay_with_durability(
    path: &Path,
    replay: &ReplayFile,
    sync_file: bool,
) -> Result<(String, ReplaySizes)> {
    let (bytes, toml_len) = encode_local_replay(replay)?;
    write_replay_bytes(path, &bytes, sync_file)?;
    Ok(replay_info(&bytes, toml_len))
}

/// History has no slot row. Compare the actual converted output so reimports
/// also repair damaged files and pick up option and converter changes.
pub(super) fn save_imported_history_if_changed(
    path: &Path,
    replay: &ReplayFile,
    previous_len: Option<u64>,
) -> Result<bool> {
    let (bytes, _) = encode_local_replay(replay)?;
    if previous_len == Some(bytes.len() as u64) && read_local_replay(path)? == bytes {
        return Ok(false);
    }
    write_replay_bytes(path, &bytes, false)?;
    Ok(true)
}

pub(super) fn encode_local_replay(replay: &ReplayFile) -> Result<(Vec<u8>, usize)> {
    let text = toml::to_string_pretty(replay)?;
    anyhow::ensure!(text.len() <= LOCAL_TOML_LIMIT, "replay TOML too large");
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::new(6));
    encoder.write_all(text.as_bytes())?;
    let bytes = encoder.finish()?;
    anyhow::ensure!(bytes.len() <= LOCAL_FILE_LIMIT, "replay file too large");
    Ok((bytes, text.len()))
}

pub(crate) fn cache_download(path: &Path, bytes: &[u8]) -> Result<()> {
    write_replay_bytes(path, bytes, true)
}

fn write_replay_bytes(path: &Path, bytes: &[u8], sync_file: bool) -> Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    tmp.write_all(bytes)?;
    if sync_file {
        tmp.as_file().sync_all()?;
    }
    crate::atomic_file::persist(tmp, path).map_err(|error| error.error)?;
    Ok(())
}

/// Route dropped files and bare CLI paths. The decoder detects gzip from the contents.
pub(crate) fn is_replay_file_path(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("bmzreplay"))
}

pub fn load_replay(path: &Path) -> Result<ReplayFile> {
    decode_replay(&read_local_replay(path)?, LOCAL_TOML_LIMIT)
}

pub(crate) fn load_verified_history_replay(path: &Path, hash: &str) -> Result<ReplayFile> {
    let bytes = read_local_replay(path)?;
    anyhow::ensure!(replay_info(&bytes, 0).0 == hash, "play history replay changed");
    decode_replay(&bytes, LOCAL_TOML_LIMIT)
}

/// Parse a replay received from local storage or a trusted IR transport.
pub fn parse_replay(text: &str) -> Result<ReplayFile> {
    let mut replay: ReplayFile = toml::from_str(text)?;
    if replay.version != BMZ_MODIFIERS_REPLAY_VERSION
        && replay.assist_easy_equal_damage != (replay.version == ASSIST_EASY_DAMAGE_REPLAY_VERSION)
    {
        bail!("invalid ASSIST EASY damage replay version or option");
    }
    if let Some(settings) = replay.bmz_chart_modifiers {
        if replay.input_excludes_start_margin
            || !matches!(
                replay.version,
                REPLAY_FILE_VERSION
                    | ASSIST_EASY_DAMAGE_REPLAY_VERSION
                    | BMZ_MODIFIERS_REPLAY_VERSION
            )
            || settings.active() != (replay.version == BMZ_MODIFIERS_REPLAY_VERSION)
            || !(1..=1024).contains(&settings.scroll_section)
            || !(0.0..=1.0).contains(&settings.scroll_rate)
            || !(0.0..=1.0).contains(&settings.long_note_rate)
        {
            bail!("invalid BMZ chart modifiers");
        }
    } else if replay.version == BMZ_MODIFIERS_REPLAY_VERSION {
        bail!("missing BMZ chart modifiers");
    }
    if let Some(settings) = replay.beatoraja_chart_modifiers {
        if replay.version != CHART_MODIFIERS_REPLAY_VERSION
            || !replay.input_excludes_start_margin
            || !settings.active()
        {
            bail!("invalid beatoraja chartModifiers replay");
        }
        settings.validate()?;
    } else if replay.version == CHART_MODIFIERS_REPLAY_VERSION {
        bail!("missing beatoraja chartModifiers");
    }
    if replay.version == SEVEN_TO_NINE_REPLAY_VERSION || replay.seven_to_nine.is_some() {
        let lanes = bmz_core::lane::KeyMode::K9.active_lanes();
        if !matches!(replay.version, SEVEN_TO_NINE_REPLAY_VERSION | CHART_MODIFIERS_REPLAY_VERSION)
            || replay.seven_to_nine.is_none()
            || replay.double_option() != DoubleOption::Off
            || replay.double_option_bucket() != DoubleOptionScoreBucket::Off
            || replay.arrange_2p_option() != ArrangeOption::Normal
            || replay
                .events
                .iter()
                .chain(&replay.post_settlement_events)
                .any(|event| !lanes.contains(&event.lane) || event.scratch_direction.is_some())
            || replay
                .ready_holds
                .iter()
                .any(|hold| !lanes.contains(&hold.lane) || hold.alternate_scratch)
        {
            bail!("invalid 7-to-9 replay layout");
        }
    }
    if replay.conditional_branches.is_some()
        && (!replay.input_excludes_start_margin || replay.branch_decisions.is_some())
    {
        bail!("invalid ED-rian conditional branches");
    }
    if let Some(decisions) = &replay.branch_decisions {
        if replay.version < 8 {
            bail!("conditional replay requires format version 8 or later");
        }
        let mut seen = std::collections::HashSet::new();
        if decisions.iter().any(|d| !seen.insert(d.block) || d.time.0 < 0)
            || decisions.windows(2).any(|w| w[0].time > w[1].time)
        {
            bail!("invalid conditional replay decisions");
        }
    }
    if replay.ln_policy == "ForceHln" && replay.version < 8 {
        bail!("HLN replay requires format version 8 or later");
    }
    replay.effective_s_random_scheme()?;
    replay.effective_s_random_scheme_2p()?;
    // Validate the stored indices before reordering the suffix. The remap
    // sorts both tables, including entries that refer to the main stream.
    if !replay.late_batch_starts.is_sorted_by(|a, b| a < b) {
        bail!("invalid replay late input batch index order");
    }
    if !replay.input_grace.is_sorted_by(|a, b| a.input_count < b.input_count) {
        bail!("invalid replay input delivery allowance order");
    }
    sort_recorded_inputs(
        &mut replay.post_settlement_events,
        None,
        replay.events.len(),
        &mut replay.late_batch_starts,
        &mut replay.input_grace,
    );
    for &start in &replay.late_batch_starts {
        if !bmz_gameplay::replay::valid_late_batch_start(
            &replay.events,
            &replay.post_settlement_events,
            start,
        ) {
            bail!("invalid replay late input batch index or delivery boundary");
        }
    }
    for position in &replay.input_grace {
        let index = position.input_count;
        let event = replay
            .events
            .get(index)
            .or_else(|| replay.post_settlement_events.get(index - replay.events.len()));
        if !event.and_then(|e| e.applied_after).is_some_and(|at| {
            bmz_gameplay::replay::in_delivery_allowance(
                position.time,
                at,
                index < replay.events.len() && replay.rule_mode == Some(RuleMode::Lr2),
            )
        }) {
            bail!("invalid replay input delivery allowance");
        }
    }
    Ok(replay)
}

pub fn load_replay_player(path: &Path) -> Result<ReplayPlayer> {
    let replay = load_replay(path)?;
    Ok(replay.player())
}

pub fn load_replay_player_for_chart(path: &Path, chart_sha256: [u8; 32]) -> Result<ReplayPlayer> {
    let replay = load_replay_for_chart(path, chart_sha256)?;
    Ok(replay.player())
}

pub fn load_replay_for_chart(path: &Path, chart_sha256: [u8; 32]) -> Result<ReplayFile> {
    let replay = load_replay(path)?;
    if replay.chart_sha256_bytes()? != chart_sha256 {
        bail!("replay chart hash does not match selected chart");
    }
    Ok(replay)
}

pub fn load_replay_for_chart_and_policy(
    path: &Path,
    chart_sha256: [u8; 32],
    ln_policy: LnScorePolicy,
) -> Result<ReplayFile> {
    let replay = load_replay_for_chart(path, chart_sha256)?;
    if !replay.ln_policy.is_empty()
        && LnScorePolicy::from_str_opt(&replay.ln_policy) != Some(ln_policy)
    {
        bail!("replay long note policy does not match selected chart policy");
    }
    Ok(replay)
}

pub(crate) fn load_replay_slot(
    path: &Path,
    slot: &super::score_db::ReplaySlotRecord,
) -> Result<ReplayFile> {
    let mut file = load_replay_for_chart_policy_and_double_option(
        path,
        slot.chart_sha256,
        slot.ln_policy,
        slot.double_option,
    )?;
    file.rule_mode.get_or_insert(slot.rule_mode);
    Ok(file)
}

pub fn load_replay_for_chart_policy_and_double_option(
    path: &Path,
    chart_sha256: [u8; 32],
    ln_policy: LnScorePolicy,
    double_option: DoubleOptionScoreBucket,
) -> Result<ReplayFile> {
    let replay = load_replay_for_chart_and_policy(path, chart_sha256, ln_policy)?;
    if replay.double_option_bucket() != double_option {
        bail!("replay double option does not match selected score bucket");
    }
    Ok(replay)
}

pub fn replay_file_name(chart_sha256: [u8; 32], played_at: i64, id: uuid::Uuid) -> String {
    format!("{}-{played_at}-{id}.bmzreplay", hash_to_hex(&chart_sha256))
}

/// One queued replay inside a course attempt: keeps the current chart id, the
/// per-chart replay file (events + arrange info), and the chart sha256 the
/// replay was recorded against so callers can verify before launch.
#[derive(Debug, Clone)]
pub struct QueuedCourseReplay {
    pub position: i64,
    pub chart_id: i64,
    pub chart_sha256: [u8; 32],
    pub replay: ReplayFile,
}

/// Load every replay file referenced by a `course_scores` row.
///
/// `entries` is the list of `(position, chart_sha256, replay_path)` rows from
/// `course_replays` (already ordered by position).  `lookup_chart_id` resolves
/// a chart sha256 to the current library row id.
/// `replay_root` is the directory that relative replay paths are joined onto
/// (matches `ProfilePaths.root_dir`).
///
/// Returns the queued replays in order.  Returns an error if any file is
/// missing, malformed, or refers to a chart that is no longer in the library.
pub fn load_course_replays(
    entries: &[(i64, [u8; 32], String)],
    replay_root: &Path,
    lookup_chart_id: impl Fn([u8; 32]) -> Result<Option<i64>>,
) -> Result<Vec<QueuedCourseReplay>> {
    let mut out = Vec::with_capacity(entries.len());
    for (position, sha, rel_path) in entries {
        let Some(chart_id) = lookup_chart_id(*sha)? else {
            bail!("chart {} is no longer in the library", hash_to_hex(sha));
        };
        let abs = replay_root.join(rel_path);
        let replay = load_replay_for_chart(&abs, *sha)?;
        out.push(QueuedCourseReplay { position: *position, chart_id, chart_sha256: *sha, replay });
    }
    Ok(out)
}

pub fn replay_slot_file_name(
    chart_sha256: [u8; 32],
    ln_policy: LnScorePolicy,
    double_option: DoubleOptionScoreBucket,
    rule_mode: RuleMode,
    slot: u8,
) -> String {
    let double_suffix = match double_option {
        DoubleOptionScoreBucket::Off => String::new(),
        other => format!("-{}", other.as_str()),
    };
    let rule_suffix = match rule_mode {
        RuleMode::Beatoraja => String::new(),
        other => format!("-{}", other.as_str()),
    };
    format!(
        "{}-{}{}{}-slot{slot}.bmzreplay",
        hash_to_hex(&chart_sha256),
        ln_policy.as_str(),
        double_suffix,
        rule_suffix
    )
}

pub fn imported_course_replay_file_name(
    course_hash: &str,
    ln_policy: LnScorePolicy,
    rule_mode: RuleMode,
    slot: u8,
    position: usize,
) -> String {
    let rule_suffix = match rule_mode {
        RuleMode::Beatoraja => String::new(),
        other => format!("-{}", other.as_str()),
    };
    format!(
        "course-{course_hash}-{}{}-slot{slot}-stage{position}.bmzreplay",
        ln_policy.as_str(),
        rule_suffix,
    )
}

impl ReplayFile {
    pub fn chart_sha256_bytes(&self) -> Result<[u8; 32]> {
        hex_decode_32(&self.chart_sha256)
    }
}

fn hex_decode_32(value: &str) -> Result<[u8; 32]> {
    if value.len() != 64 {
        bail!("expected 64 hex characters");
    }

    let mut out = [0_u8; 32];
    for (index, chunk) in value.as_bytes().as_chunks::<2>().0.iter().enumerate() {
        out[index] = (hex_digit(chunk[0])? << 4) | hex_digit(chunk[1])?;
    }
    Ok(out)
}

fn hex_digit(byte: u8) -> Result<u8> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        _ => bail!("invalid hex digit"),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn lr2_course_gauge_is_restored_only_with_a_gauge_of_that_course() {
        use GaugeType as G;
        let replay = ReplayFile::new([1; 32], 1, None, ArrangeOption::Normal, None, None, vec![]);
        for gauge in [
            G::AssistEasy,
            G::Easy,
            G::Normal,
            G::Hard,
            G::ExHard,
            G::Hazard,
            G::Class,
            G::ExClass,
            G::ExHardClass,
        ] {
            for course in [LegacyCourseType::Grade, LegacyCourseType::Other] {
                let recorded = replay
                    .clone()
                    .with_playback_metadata(DoubleOption::Off, gauge, None)
                    .with_lr2_course_gauge(Some(course))
                    .player()
                    .recorded_lr2_course;
                let offered = matches!(gauge, G::Normal | G::Hard | G::Hazard)
                    || (gauge == G::Easy && course == LegacyCourseType::Other);
                assert_eq!(recorded, offered.then_some((course, gauge)), "{course:?} {gauge:?}");
            }
        }
    }

    #[test]
    fn replay_revision_selects_lr2_course_gauge() {
        let mut replay =
            ReplayFile::new([1; 32], 1, None, ArrangeOption::Normal, None, None, vec![]);
        assert!(!replay.player().legacy_lr2_course_gauge);
        for (revision, legacy) in [(0, true), (10, true), (REPLAY_JUDGE_REVISION, false)] {
            replay.judge_revision = revision;
            assert_eq!(replay.player().legacy_lr2_course_gauge, legacy, "revision {revision}");
        }
    }

    #[test]
    fn conditional_clock_follows_the_judge_revision() {
        let mut replay =
            ReplayFile::new([1; 32], 1, None, ArrangeOption::Normal, None, None, vec![]);
        use bmz_chart::import::Lr2ReadVersion::{BeforeConditionalClock, BeforeNineKeys, Current};
        assert_eq!(replay.lr2_read_version(), Current);
        for (revision, expected) in [
            (0, BeforeConditionalClock),
            (6, BeforeConditionalClock),
            (7, BeforeConditionalClock),
            (8, BeforeNineKeys),
            (9, BeforeNineKeys),
            (REPLAY_JUDGE_REVISION, Current),
        ] {
            replay.judge_revision = revision;
            assert_eq!(replay.lr2_read_version(), expected, "revision {revision}");
        }
    }

    #[test]
    fn judge_revision_and_recorded_rates_survive_round_trip() {
        use bmz_gameplay::judge::window::JudgeWindowRates;

        let rates = JudgeWindowRates { keys: [100, 100, 0], ..Default::default() };
        let replay = ReplayFile::new([1; 32], 1, None, ArrangeOption::Normal, None, None, vec![])
            .with_judge_window_rates(Some(rates));
        let text = toml::to_string(&replay).unwrap();
        assert!(!text.contains("configured_judge_window_rates"));
        let current = parse_replay(&text).unwrap();
        assert_eq!(current.player().configured_judge_window_rates, None);
        assert_eq!(current.judge_revision, REPLAY_JUDGE_REVISION);
        assert_eq!(current.player().dx_pop_judge_revision, DxPopJudgeRevision::Current);
        assert_eq!(current.player().judge_window_rates.unwrap().keys, [100, 100, 0]);
    }

    use bmz_core::clear::GaugeType;
    use bmz_core::input::{InputDeviceKind, InputKind, ScratchDirection};
    use bmz_core::lane::Lane;
    use bmz_core::time::TimeUs;

    use super::*;

    #[test]
    fn failed_replay_rename_cleans_up_only_its_own_temp_file() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("test.toml");
        std::fs::create_dir(&target).unwrap();
        let neighbor = target.with_extension("tmp");
        std::fs::write(&neighbor, b"keep").unwrap();
        let replay = ReplayFile::new([1; 32], 1, None, ArrangeOption::Normal, None, None, vec![]);
        assert!(save_replay(&target, &replay).is_err());
        assert_eq!(std::fs::read(&neighbor).unwrap(), b"keep");
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 2);
    }

    #[test]
    fn conditional_replay_roundtrip_and_duplicate_rejection() {
        let decision = bmz_core::replay::BranchDecision { block: 2, branch: 1, time: TimeUs(123) };
        let evaluation = bmz_core::replay::BranchEvaluation {
            decision,
            score_position: Some(bmz_core::replay::ReplayScorePosition {
                time: TimeUs(100),
                input_count: 0,
            }),
            values: Default::default(),
            calculated_branch: 1,
            from_replay: false,
        };
        let replay = ReplayFile::new_with_policy(
            [1; 32],
            LnScorePolicy::ForceLn,
            DoubleOptionScoreBucket::Off,
            1,
            None,
            ArrangeOption::Normal,
            ArrangeOption::Normal,
            None,
            None,
            ReplayInputs {
                ready_holds: Vec::new(),
                events: Vec::new(),
                kaleid: Some(KaleidPlayEvidence {
                    evaluations: vec![evaluation.clone()],
                    ..Default::default()
                }),
                ..Default::default()
            },
        )
        .with_branch_decisions(Some(vec![decision]));
        let parsed = parse_replay(&toml::to_string(&replay).unwrap()).unwrap();
        assert_eq!(parsed.player().branch_decisions, Some(vec![decision]));
        assert_eq!(parsed.player().kaleid.unwrap().evaluations, [evaluation]);
        let duplicate = replay.with_branch_decisions(Some(vec![decision, decision]));
        assert!(parse_replay(&toml::to_string(&duplicate).unwrap()).is_err());
    }

    #[test]
    fn replay_events_stably_sort_between_multiple_branch_positions() {
        use bmz_core::replay::{BranchDecision, BranchEvaluation, ReplayScorePosition};

        let event = |lane, time| ReplayEvent {
            applied_after: None,
            lane,
            kind: InputKind::Press,
            time: TimeUs(time),
            device_kind: InputDeviceKind::Keyboard,
            scratch_direction: None,
        };
        let mut events = [
            event(Lane::Key1, 30),
            event(Lane::Key2, 20),
            event(Lane::Key3, 20),
            event(Lane::Key4, 15),
            event(Lane::Key5, 12),
            event(Lane::Key6, 6),
            event(Lane::Key7, 5),
        ];
        let mut evidence = KaleidPlayEvidence {
            evaluations: [3, 3, 5]
                .into_iter()
                .enumerate()
                .map(|(block, input_count)| {
                    let time = TimeUs(40 + block as i64);
                    BranchEvaluation {
                        decision: BranchDecision { block, branch: 0, time },
                        score_position: Some(ReplayScorePosition { time, input_count }),
                        values: Default::default(),
                        calculated_branch: 0,
                        from_replay: false,
                    }
                })
                .collect(),
            ..Default::default()
        };

        let mut reversed = events;
        sort_replay_events(&mut events, Some(&evidence));
        evidence.evaluations.reverse();
        sort_replay_events(&mut reversed, Some(&evidence));
        assert_eq!(reversed, events);

        assert_eq!(
            events.map(|event| event.lane),
            [Lane::Key2, Lane::Key3, Lane::Key1, Lane::Key5, Lane::Key4, Lane::Key7, Lane::Key6],
        );
    }

    #[test]
    fn replay_rejects_invalid_late_batch_starts() {
        let press = ReplayEvent {
            applied_after: None,
            lane: Lane::Key1,
            kind: InputKind::Press,
            time: TimeUs(10),
            device_kind: InputDeviceKind::Keyboard,
            scratch_direction: None,
        };
        let late = ReplayEvent { applied_after: Some(TimeUs(20)), ..press };
        let later = ReplayEvent { applied_after: Some(TimeUs(30)), ..press };
        let mut replay = ReplayFile::new(
            [1; 32],
            1,
            None,
            ArrangeOption::Normal,
            None,
            None,
            vec![press, press, late, late, late, later],
        );
        for starts in [vec![0], vec![1], vec![2], vec![5], vec![6], vec![3, 3], vec![4, 3]] {
            replay.late_batch_starts = starts;
            assert!(parse_replay(&toml::to_string(&replay).unwrap()).is_err());
        }
        replay.late_batch_starts = vec![3];
        let grace = |input_count, time| bmz_core::replay::ReplayScorePosition {
            time: TimeUs(time),
            input_count,
        };
        for invalid in [
            vec![grace(0, 0)],
            vec![grace(3, 20)],
            vec![grace(6, 0)],
            vec![grace(3, 5), grace(3, 6)],
            vec![grace(4, 5), grace(2, 6)],
        ] {
            replay.input_grace = invalid;
            assert!(parse_replay(&toml::to_string(&replay).unwrap()).is_err());
        }
        replay.input_grace = vec![grace(2, 15)];
        assert!(parse_replay(&toml::to_string(&replay).unwrap()).is_ok());
        replay.events[3].time = TimeUs(21);
        assert!(parse_replay(&toml::to_string(&replay).unwrap()).is_err());
    }

    #[test]
    fn replay_checks_delivery_indices_before_sorting_post_settlement_events() {
        let late = ReplayEvent {
            applied_after: Some(TimeUs(20)),
            lane: Lane::Key1,
            kind: InputKind::Press,
            time: TimeUs(10),
            device_kind: InputDeviceKind::Keyboard,
            scratch_direction: None,
        };
        let mut replay =
            ReplayFile::new([1; 32], 1, None, ArrangeOption::Normal, None, None, vec![late; 3]);
        let earlier = ReplayEvent { applied_after: Some(TimeUs(30)), ..late };
        let later = ReplayEvent { applied_after: Some(TimeUs(40)), ..late };
        let grace = |input_count, time| ReplayScorePosition { input_count, time: TimeUs(time) };
        replay.post_settlement_events = vec![later, earlier, earlier];

        // An unsorted suffix must not repair reversed indices in the main stream.
        replay.late_batch_starts = vec![2, 1];
        assert!(parse_replay(&toml::to_string(&replay).unwrap()).is_err());
        replay.late_batch_starts = vec![1, 5];
        replay.input_grace = vec![grace(2, 15), grace(1, 16)];
        assert!(parse_replay(&toml::to_string(&replay).unwrap()).is_err());

        // Valid indices still follow the corresponding events after sorting.
        replay.input_grace = vec![grace(3, 35), grace(4, 25)];
        let parsed = parse_replay(&toml::to_string(&replay).unwrap()).unwrap();
        assert_eq!(parsed.post_settlement_events, [earlier, earlier, later]);
        assert_eq!(parsed.late_batch_starts, [1, 4]);
        assert_eq!(parsed.input_grace, [grace(3, 25), grace(5, 35)]);
    }

    #[test]
    fn replay_constructor_stably_orders_input_events() {
        let event = |lane, time| ReplayEvent {
            applied_after: None,
            lane,
            kind: InputKind::Press,
            time: TimeUs(time),
            device_kind: InputDeviceKind::Keyboard,
            scratch_direction: None,
        };

        let replay = ReplayFile::new(
            [1; 32],
            1,
            None,
            ArrangeOption::Normal,
            None,
            None,
            vec![
                ReplayEvent { applied_after: Some(TimeUs(40)), ..event(Lane::Key4, 10) },
                event(Lane::Key1, 30),
                event(Lane::Key2, 20),
                event(Lane::Key3, 20),
            ],
        );

        assert_eq!(
            replay.events.iter().map(|event| event.time.0).collect::<Vec<_>>(),
            vec![20, 20, 30, 10]
        );
        assert_eq!(replay.events[0].lane, Lane::Key2);
        assert_eq!(replay.events[1].lane, Lane::Key3);
        let encoded = toml::to_string(&replay).unwrap();
        assert!(!encoded.contains("late_batch_starts"));
        assert!(!encoded.contains("input_grace"));
        assert!(!encoded.contains("post_settlement_events"));
        assert_eq!(encoded.matches("applied_after").count(), 1);
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("play.bmzreplay");
        save_replay(&path, &replay).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let plain = toml::to_string_pretty(&replay).unwrap();
        assert_eq!(&bytes[..8], &[31, 139, 8, 0, 0, 0, 0, 0]);
        assert_eq!(replay_toml(&bytes, plain.len()).unwrap().as_ref(), plain.as_bytes());
        assert!(replay_toml(&bytes, plain.len() - 1).is_err());
        let mut corrupt = bytes.clone();
        corrupt[bytes.len() - 8] ^= 1;
        for invalid in [
            corrupt,
            bytes[..bytes.len() - 1].to_vec(),
            [bytes.as_slice(), &[0]].concat(),
            bytes.repeat(2),
        ] {
            assert!(decode_replay(&invalid, LOCAL_TOML_LIMIT).is_err());
        }
        for name in ["old.toml", "old.bin", "download.bmzreplay"] {
            let legacy = tmp.path().join(name);
            std::fs::write(&legacy, &plain).unwrap();
            assert_eq!(load_replay(&legacy).unwrap().events, replay.events);
        }
        let loaded = load_replay(&path).unwrap();
        assert_eq!(loaded.events, replay.events);
        assert!(loaded.post_settlement_events.is_empty());
        let mut player = loaded.player();
        assert!(player.late_batch_starts.is_empty());
        assert!(player.input_grace.is_empty());
        player.skip_before(TimeUs(35));
        assert!(player.poll_until(TimeUs(39)).is_empty());
        assert_eq!(player.poll_until(TimeUs(40))[0].time, TimeUs(10));
    }

    #[test]
    fn hln_replay_v8_policy_round_trip_and_legacy_rejection() {
        let replay = ReplayFile::new_with_policy(
            [4; 32],
            LnScorePolicy::ForceHln,
            DoubleOptionScoreBucket::Off,
            1,
            None,
            ArrangeOption::Normal,
            ArrangeOption::Normal,
            None,
            None,
            vec![],
        );
        let text = toml::to_string(&replay).unwrap();
        let parsed = parse_replay(&text).unwrap();
        assert_eq!(parsed.version, REPLAY_FILE_VERSION);
        assert_eq!(parsed.ln_policy, "ForceHln");
        let legacy = text.replace(&format!("version = {REPLAY_FILE_VERSION}"), "version = 7");
        assert!(parse_replay(&legacy).is_err());
    }

    #[test]
    fn save_and_load_replay_file() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("bmz-replay.toml");
        let replay = ReplayFile::new(
            [1; 32],
            1_700_000_050,
            Some(123),
            ArrangeOption::Normal,
            None,
            None,
            vec![ReplayEvent {
                applied_after: None,
                lane: Lane::Key1,
                kind: InputKind::Press,
                time: TimeUs(1_000),
                device_kind: InputDeviceKind::Keyboard,
                scratch_direction: None,
            }],
        );

        save_replay(&path, &replay).unwrap();
        let loaded = load_replay(&path).unwrap();

        assert_eq!(loaded.version, REPLAY_FILE_VERSION);
        assert_eq!(
            loaded.chart_sha256,
            "0101010101010101010101010101010101010101010101010101010101010101"
        );
        assert_eq!(loaded.ln_policy, "ForceLn");
        assert_eq!(loaded.s_random_scheme, S_RANDOM_SCHEME_LM_120HZ_V1);
        assert_eq!(loaded.effective_s_random_scheme().unwrap(), SRandomScheme::Lm120HzV1);
        assert_eq!(loaded.events, replay.events);
    }

    #[test]
    fn replay_v7_round_trip_preserves_playback_metadata_and_scratch_direction() {
        let replay = ReplayFile::new_with_policy(
            [9; 32],
            LnScorePolicy::ForceHcn,
            DoubleOptionScoreBucket::Off,
            1_700_000_090,
            None,
            ArrangeOption::HRandom,
            ArrangeOption::Normal,
            Some(0x12_3456),
            None,
            vec![ReplayEvent {
                applied_after: None,
                lane: Lane::Scratch,
                kind: InputKind::Press,
                time: TimeUs(5_000),
                device_kind: InputDeviceKind::Controller,
                scratch_direction: Some(ScratchDirection::Up),
            }],
        )
        .with_playback_metadata(DoubleOption::Flip, GaugeType::Hard, Some(125));

        let text = toml::to_string(&replay).unwrap();
        let loaded: ReplayFile = toml::from_str(&text).unwrap();

        assert_eq!(loaded.version, REPLAY_FILE_VERSION);
        assert_eq!(loaded.double_option_bucket(), DoubleOptionScoreBucket::Off);
        assert_eq!(loaded.double_option(), DoubleOption::Flip);
        assert_eq!(loaded.recorded_gauge_type(), Some(GaugeType::Hard));
        assert_eq!(loaded.h_random_threshold_ms, Some(125));
        assert_eq!(loaded.events[0].scratch_direction, Some(ScratchDirection::Up));
    }

    #[test]
    fn replay_v5_defaults_new_playback_metadata() {
        let replay: ReplayFile = toml::from_str(
            r#"
version = 5
chart_sha256 = "0101010101010101010101010101010101010101010101010101010101010101"
played_at = 1700000060
double_option = "Battle"
events = []
"#,
        )
        .unwrap();

        assert!(replay.applied_double_option.is_empty());
        assert_eq!(replay.double_option(), DoubleOption::Battle);
        assert_eq!(replay.recorded_gauge_type(), None);
        assert_eq!(replay.recorded_gauge_auto_shift(), None);
        assert_eq!(replay.h_random_threshold_ms, None);
        assert_eq!(replay.freq_semitones, None);
        assert_eq!(replay.recorded_freq_semitones(), 0);
        assert_eq!(replay.freq_audio_mode, bmz_core::freq::FreqAudioMode::Frequency);
    }

    #[test]
    fn replay_v9_round_trips_gauge_auto_shift_including_off() {
        for recorded in [
            RecordedGaugeAutoShift::default(),
            RecordedGaugeAutoShift {
                mode: GaugeAutoShiftMode::HardToGroove,
                bottom_shiftable_gauge: GaugeType::Normal,
            },
        ] {
            let replay =
                ReplayFile::new([3; 32], 1, None, ArrangeOption::Normal, None, None, vec![])
                    .with_playback_metadata(DoubleOption::Off, GaugeType::Hard, None)
                    .with_gauge_auto_shift(recorded);

            let text = toml::to_string(&replay).unwrap();
            let loaded = parse_replay(&text).unwrap();

            assert_eq!(loaded.version, 9);
            assert_eq!(loaded.recorded_gauge_type(), Some(GaugeType::Hard));
            assert_eq!(loaded.recorded_gauge_auto_shift(), Some(recorded));
        }
    }

    #[test]
    fn bmz_chart_settings_distinguish_unrecorded_off_and_zero_seed() {
        let old = ReplayFile::new([4; 32], 1, None, ArrangeOption::Random, Some(42), None, vec![]);
        let read = |file: &ReplayFile| parse_replay(&toml::to_string(file).unwrap()).unwrap();
        assert_eq!(read(&old).bmz_chart_modifiers, None);
        let off = RecordedBmzModifiers::capture(AssistOptionConfig::default(), 0);
        let current = read(&old.clone().with_bmz_modifiers(off));
        assert_eq!(current.version, REPLAY_FILE_VERSION);
        assert_eq!(current.bmz_chart_modifiers, Some(off));

        let settings = RecordedBmzModifiers { long_note_mode: AssistLongNoteMode::AddLn, ..off };
        for equal_damage in [false, true] {
            let current = read(
                &old.clone()
                    .with_bmz_modifiers(settings)
                    .with_assist_easy_equal_damage(equal_damage),
            );
            assert_eq!(current.bmz_chart_modifiers, Some(settings));
            assert_eq!(current.arrange_seed, Some(42));
            assert_eq!(current.version, BMZ_MODIFIERS_REPLAY_VERSION);
            assert!(current.supported_version());
            assert_eq!(current.assist_easy_equal_damage, equal_damage);
            assert_eq!(current.beatoraja_replay_layout(), None);
        }

        let text = toml::to_string(&old.with_bmz_modifiers(settings)).unwrap();
        for bad in [
            text.replace("seed = 0\n", ""),
            text.replace("version = 13", "version = 9"),
            text.replace("long_note_mode = \"AddLn\"", "long_note_mode = \"Off\""),
            text.replace("scroll_rate = 0.5", "scroll_rate = nan"),
            text.replace("scroll_section = 4", "scroll_section = 0"),
            format!("input_excludes_start_margin = true\n{text}"),
            text.split_once("[bmz_chart_modifiers]").unwrap().0.to_string(),
        ] {
            assert!(parse_replay(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn assist_easy_equal_damage_replay_format_requires_the_option() {
        let file = ReplayFile::new([1; 32], 1, None, ArrangeOption::Normal, None, None, Vec::new());
        let old = toml::to_string(&file).unwrap();
        assert!(!old.contains("assist_easy_equal_damage"));
        assert!(!parse_replay(&old).unwrap().player().assist_easy_equal_damage);
        let new = file.with_assist_easy_equal_damage(true);
        assert_eq!(new.version, ASSIST_EASY_DAMAGE_REPLAY_VERSION);
        let encoded = toml::to_string(&new).unwrap();
        assert!(parse_replay(&encoded).unwrap().player().assist_easy_equal_damage);
        assert!(
            parse_replay(
                &encoded
                    .replace("assist_easy_equal_damage = true", "assist_easy_equal_damage = false")
            )
            .is_err()
        );
        assert!(parse_replay(&encoded.replace("version = 12", "version = 9")).is_err());
    }

    #[test]
    fn replay_v8_and_unknown_gauge_auto_shift_values_keep_the_current_setting() {
        let replay = |fields: &str| {
            parse_replay(&format!(
                r#"
version = 9
chart_sha256 = "0101010101010101010101010101010101010101010101010101010101010101"
played_at = 1700000060
gauge_type = "Hard"
{fields}
events = []
"#
            ))
            .unwrap()
        };

        assert_eq!(replay("").recorded_gauge_auto_shift(), None);
        let mut legacy = replay("gauge_auto_shift = \"Off\"\nbottom_shiftable_gauge = \"Easy\"");
        legacy.version = 8;
        assert_eq!(legacy.recorded_gauge_auto_shift(), None);
        assert_eq!(legacy.recorded_gauge_type(), Some(GaugeType::Hard));
        assert_eq!(
            replay("gauge_auto_shift = \"Sometimes\"\nbottom_shiftable_gauge = \"Easy\"")
                .recorded_gauge_auto_shift(),
            None
        );
        assert_eq!(
            replay("gauge_auto_shift = \"BestClear\"\nbottom_shiftable_gauge = \"Hard\"")
                .recorded_gauge_auto_shift(),
            None
        );
    }

    #[test]
    fn replay_judge_revision_selects_the_dx_pop_windows() {
        let replay = ReplayFile::new([7; 32], 1, None, ArrangeOption::Normal, None, None, vec![]);
        let text = toml::to_string(&replay).unwrap();
        let revision_line = format!("judge_revision = {REPLAY_JUDGE_REVISION}\n");
        let legacy = parse_replay(&text.replace(&revision_line, "")).unwrap();
        assert_eq!(legacy.judge_revision, 0);
        assert_eq!(legacy.player().dx_pop_judge_revision, DxPopJudgeRevision::Legacy);
        for revision in 1..=4 {
            let old = text.replace(&revision_line, &format!("judge_revision = {revision}\n"));
            let old = parse_replay(&old).unwrap();
            assert_eq!(old.judge_revision, revision);
            assert_eq!(old.player().dx_pop_judge_revision, DxPopJudgeRevision::V1ToV4);
        }
    }

    #[test]
    fn replay_judge_algorithm_uses_stable_serialized_names() {
        let mut replay =
            ReplayFile::new([1; 32], 1, None, ArrangeOption::Normal, None, None, Vec::new());
        for (algorithm, name) in [
            (JudgeAlgorithm::Combo, "Combo"),
            (JudgeAlgorithm::Duration, "Duration"),
            (JudgeAlgorithm::Lowest, "Lowest"),
            (JudgeAlgorithm::Score, "Score"),
        ] {
            replay.judge_algorithm = Some(algorithm);
            let text = toml::to_string(&replay).unwrap();
            let serialized = format!("judge_algorithm = \"{name}\"");
            assert!(text.lines().any(|line| line == serialized));
            assert_eq!(parse_replay(&text).unwrap().judge_algorithm, Some(algorithm));
        }
    }

    #[test]
    fn replay_records_nonzero_freq_and_omits_freq_zero() {
        let replay =
            ReplayFile::new([1; 32], 1, None, ArrangeOption::Normal, None, None, Vec::new());

        let neutral = replay.clone().with_freq_semitones(0);
        let text = toml::to_string(&neutral).unwrap();
        assert!(!text.contains("freq_semitones"));
        assert_eq!(text, toml::to_string(&replay).unwrap());

        let raised = replay.with_freq_semitones(7);
        let loaded: ReplayFile = toml::from_str(&toml::to_string(&raised).unwrap()).unwrap();
        assert_eq!(loaded.freq_semitones, Some(7));
        assert_eq!(loaded.recorded_freq_semitones(), 7);
        for mode in bmz_core::freq::FreqAudioMode::ALL {
            let mut replay = raised.clone();
            replay.freq_audio_mode = mode;
            let loaded = parse_replay(&toml::to_string(&replay).unwrap()).unwrap();
            assert_eq!(loaded.freq_audio_mode, mode);
        }
    }

    #[test]
    fn replay_file_name_uses_hash_play_time_and_unique_id() {
        assert_eq!(
            replay_file_name([0xab; 32], 12, uuid::Uuid::nil()),
            "abababababababababababababababababababababababababababababababab-12-00000000-0000-0000-0000-000000000000.bmzreplay"
        );
    }

    #[test]
    fn replay_slot_file_name_uses_hash_policy_and_slot_index() {
        assert_eq!(
            replay_slot_file_name(
                [0xab; 32],
                LnScorePolicy::ForceCn,
                DoubleOptionScoreBucket::Off,
                RuleMode::Beatoraja,
                2
            ),
            "abababababababababababababababababababababababababababababababab-ForceCn-slot2.bmzreplay"
        );
        assert_eq!(
            replay_slot_file_name(
                [0xab; 32],
                LnScorePolicy::ForceCn,
                DoubleOptionScoreBucket::Battle,
                RuleMode::Beatoraja,
                2
            ),
            "abababababababababababababababababababababababababababababababab-ForceCn-Battle-slot2.bmzreplay"
        );
        assert_eq!(
            replay_slot_file_name(
                [0xab; 32],
                LnScorePolicy::ForceCn,
                DoubleOptionScoreBucket::Battle,
                RuleMode::Dx,
                2
            ),
            "abababababababababababababababababababababababababababababababab-ForceCn-Battle-Dx-slot2.bmzreplay"
        );
    }

    #[test]
    fn load_replay_player_builds_replay_player() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("bmz-replay-player.toml");
        let replay = ReplayFile::new(
            [2; 32],
            1_700_000_051,
            None,
            ArrangeOption::Normal,
            None,
            None,
            vec![ReplayEvent {
                applied_after: None,
                lane: Lane::Key2,
                kind: InputKind::Release,
                time: TimeUs(2_000),
                device_kind: InputDeviceKind::Keyboard,
                scratch_direction: None,
            }],
        );
        save_replay(&path, &replay).unwrap();

        let player = load_replay_player(&path).unwrap();

        assert_eq!(player.next_index, 0);
        assert_eq!(player.events, replay.events);
    }

    #[test]
    fn load_replay_player_for_chart_rejects_mismatched_hash() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("bmz-replay-player-mismatch.toml");
        let replay = ReplayFile::new(
            [2; 32],
            1_700_000_052,
            None,
            ArrangeOption::Normal,
            None,
            None,
            Vec::new(),
        );
        save_replay(&path, &replay).unwrap();

        assert!(load_replay_player_for_chart(&path, [3; 32]).is_err());
        assert!(load_replay_player_for_chart(&path, [2; 32]).is_ok());
    }

    #[test]
    fn load_replay_for_chart_and_policy_rejects_mismatched_ln_policy() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("bmz-replay-policy-mismatch.toml");
        let replay = ReplayFile::new_with_policy(
            [4; 32],
            LnScorePolicy::ForceCn,
            DoubleOptionScoreBucket::Off,
            1_700_000_052,
            None,
            ArrangeOption::Normal,
            ArrangeOption::Normal,
            None,
            None,
            Vec::new(),
        );
        save_replay(&path, &replay).unwrap();

        assert!(load_replay_for_chart_and_policy(&path, [4; 32], LnScorePolicy::ForceLn).is_err());
        assert!(load_replay_for_chart_and_policy(&path, [4; 32], LnScorePolicy::ForceCn).is_ok());
    }

    #[test]
    fn load_replay_for_chart_and_policy_accepts_legacy_replay_without_ln_policy() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("bmz-replay-policy-legacy.toml");
        std::fs::write(
            &path,
            r#"
version = 1
chart_sha256 = "0505050505050505050505050505050505050505050505050505050505050505"
played_at = 1700000053
events = []
"#,
        )
        .unwrap();

        let replay =
            load_replay_for_chart_and_policy(&path, [5; 32], LnScorePolicy::ForceHcn).unwrap();

        assert!(replay.ln_policy.is_empty());
    }

    #[test]
    fn replay_file_round_trip_with_arrange_random() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("bmz-replay-arrange.toml");
        let pattern = vec![0, 3, 2, 1, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
        let replay = ReplayFile::new(
            [5; 32],
            1_700_000_055,
            Some(7777),
            ArrangeOption::Random,
            Some(7777),
            Some(pattern.clone()),
            Vec::new(),
        )
        .with_randomization(Some(1234), vec![2, 1], vec![2_000_000_000_000])
        .with_seed_scheme(SEED_SCHEME_LEGACY_SHARED_V3);

        save_replay(&path, &replay).unwrap();
        let loaded = load_replay(&path).unwrap();

        assert_eq!(loaded.arrange, "Random");
        assert_eq!(loaded.arrange_option(), ArrangeOption::Random);
        assert_eq!(loaded.arrange_seed, Some(7777));
        assert_eq!(loaded.arrange_seed_2p, Some(1234));
        assert_eq!(loaded.bms_random_choices, Some(vec![2, 1]));
        assert_eq!(loaded.bms_switch_choices, Some(vec![2_000_000_000_000]));
        assert_eq!(loaded.effective_seed_scheme(), SEED_SCHEME_LEGACY_SHARED_V3);
        assert_eq!(loaded.lane_shuffle_pattern, Some(pattern));
    }

    #[test]
    fn replay_file_v1_back_compat_defaults_arrange_to_normal() {
        let v1_toml = r#"
version = 1
chart_sha256 = "0101010101010101010101010101010101010101010101010101010101010101"
played_at = 1700000060
events = []
"#;

        let loaded: ReplayFile = toml::from_str(v1_toml).unwrap();

        assert_eq!(loaded.version, 1);
        assert_eq!(loaded.arrange, "Normal");
        assert_eq!(loaded.arrange_seed, None);
        assert_eq!(loaded.lane_shuffle_pattern, None);
        assert_eq!(loaded.random_seed, None);
        assert_eq!(loaded.arrange_seed_2p, None);
        assert_eq!(loaded.bms_random_choices, None);
        assert_eq!(loaded.bms_switch_choices, None);
        assert_eq!(loaded.effective_seed_scheme(), SEED_SCHEME_LEGACY_SHARED_V3);
        assert_eq!(loaded.effective_s_random_scheme().unwrap(), SRandomScheme::Legacy40MsV1);
        assert_eq!(loaded.events.len(), 0);
    }

    #[test]
    fn replay_s_random_scheme_defaults_old_or_missing_fields_to_legacy() {
        for version in [4, 5] {
            let replay: ReplayFile = toml::from_str(&format!(
                r#"
version = {version}
chart_sha256 = "0101010101010101010101010101010101010101010101010101010101010101"
played_at = 1700000060
arrange = "SRandom"
seed_scheme = "beatoraja_24bit_v1"
events = []
"#
            ))
            .unwrap();

            assert!(replay.s_random_scheme.is_empty());
            assert_eq!(replay.effective_s_random_scheme().unwrap(), SRandomScheme::Legacy40MsV1);
        }
    }

    #[test]
    fn replay_s_random_and_rng_schemes_are_independent() {
        for (legacy_rng, s_random_scheme) in [
            (true, SRandomScheme::Legacy40MsV1),
            (true, SRandomScheme::Lm120HzV1),
            (false, SRandomScheme::Legacy40MsV1),
            (false, SRandomScheme::Lm120HzV1),
        ] {
            let replay = ReplayFile::new(
                [7; 32],
                1_700_000_061,
                Some(42),
                ArrangeOption::SRandom,
                Some(42),
                None,
                Vec::new(),
            )
            .with_seed_scheme(if legacy_rng {
                SEED_SCHEME_LEGACY_SHARED_V3
            } else {
                SEED_SCHEME_BEATORAJA_24BIT_V1
            })
            .with_s_random_scheme(s_random_scheme);

            assert_eq!(replay.uses_legacy_seed_scheme(), legacy_rng);
            assert_eq!(replay.effective_s_random_scheme().unwrap(), s_random_scheme);
        }
    }

    #[test]
    fn replay_s_random_scheme_round_trip_preserves_mixed_dp_generations() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("bmz-replay-s-random-scheme.toml");
        let replay = ReplayFile::new(
            [8; 32],
            1_700_000_062,
            Some(42),
            ArrangeOption::SRandom,
            Some(42),
            None,
            Vec::new(),
        )
        .with_s_random_schemes(SRandomScheme::Lm120HzV1, Some(SRandomScheme::Legacy40MsV1));

        save_replay(&path, &replay).unwrap();
        let loaded = load_replay(&path).unwrap();

        assert_eq!(loaded.version, REPLAY_FILE_VERSION);
        assert_eq!(loaded.s_random_scheme, S_RANDOM_SCHEME_LM_120HZ_V1);
        assert_eq!(loaded.s_random_scheme_2p, S_RANDOM_SCHEME_LEGACY_40MS_V1);
        assert_eq!(loaded.effective_s_random_scheme().unwrap(), SRandomScheme::Lm120HzV1);
        assert_eq!(loaded.effective_s_random_scheme_2p().unwrap(), SRandomScheme::Legacy40MsV1);
    }

    #[test]
    fn replay_rejects_unknown_non_empty_s_random_scheme() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("bmz-replay-unknown-s-random-scheme.toml");
        let mut replay = ReplayFile::new(
            [9; 32],
            1_700_000_063,
            Some(42),
            ArrangeOption::SRandom,
            Some(42),
            None,
            Vec::new(),
        );
        replay.s_random_scheme = "future_240hz_v2".to_string();
        std::fs::write(&path, toml::to_string(&replay).unwrap()).unwrap();

        let error = load_replay(&path).unwrap_err();
        assert!(error.to_string().contains("unsupported S-RANDOM scheme: future_240hz_v2"));
    }

    #[test]
    fn load_course_replays_loads_all_files_in_position_order() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().to_path_buf();
        let replay_subdir = dir.join("replay");
        std::fs::create_dir_all(&replay_subdir).unwrap();

        // Two charts: id=1 (sha=[1;32]) at position 0, id=2 (sha=[2;32]) at position 1.
        let r0 = ReplayFile::new(
            [1; 32],
            1,
            None,
            ArrangeOption::Normal,
            None,
            None,
            vec![ReplayEvent {
                applied_after: None,
                lane: Lane::Key1,
                kind: InputKind::Press,
                time: TimeUs(10),
                device_kind: InputDeviceKind::Keyboard,
                scratch_direction: None,
            }],
        );
        let r1 = ReplayFile::new(
            [2; 32],
            2,
            None,
            ArrangeOption::Mirror,
            None,
            None,
            vec![ReplayEvent {
                applied_after: None,
                lane: Lane::Key2,
                kind: InputKind::Release,
                time: TimeUs(20),
                device_kind: InputDeviceKind::Keyboard,
                scratch_direction: None,
            }],
        );
        let p0 = replay_subdir.join("c0.toml");
        let p1 = replay_subdir.join("c1.toml");
        save_replay(&p0, &r0).unwrap();
        save_replay(&p1, &r1).unwrap();

        let entries = vec![
            (0_i64, [1; 32], "replay/c0.toml".to_string()),
            (1_i64, [2; 32], "replay/c1.toml".to_string()),
        ];
        let queued = load_course_replays(&entries, &dir, |chart_sha256| {
            Ok(if chart_sha256 == [1; 32] {
                Some(1)
            } else if chart_sha256 == [2; 32] {
                Some(2)
            } else {
                None
            })
        })
        .unwrap();

        assert_eq!(queued.len(), 2);
        assert_eq!(queued[0].position, 0);
        assert_eq!(queued[0].chart_id, 1);
        assert_eq!(queued[0].chart_sha256, [1; 32]);
        assert_eq!(queued[0].replay.events.len(), 1);
        assert_eq!(queued[1].chart_id, 2);
        assert_eq!(queued[1].replay.arrange_option(), ArrangeOption::Mirror);
    }

    #[test]
    fn load_course_replays_rejects_when_chart_sha_no_longer_matches() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().to_path_buf();
        let replay_subdir = dir.join("replay");
        std::fs::create_dir_all(&replay_subdir).unwrap();
        let replay =
            ReplayFile::new([1; 32], 1, None, ArrangeOption::Normal, None, None, Vec::new());
        let p = replay_subdir.join("c0.toml");
        save_replay(&p, &replay).unwrap();

        // Chart was re-imported and now hashes as [9;32]; verification must fail.
        let entries = vec![(0_i64, [9; 32], "replay/c0.toml".to_string())];
        let err = load_course_replays(&entries, &dir, |_| Ok(Some(9))).unwrap_err();
        assert!(err.to_string().contains("replay chart hash"));

        // And missing chart bails out with a clear error.
        let entries = vec![(0_i64, [1; 32], "replay/c0.toml".to_string())];
        let err = load_course_replays(&entries, &dir, |_| Ok(None)).unwrap_err();
        assert!(err.to_string().contains("no longer in the library"));
    }

    #[test]
    fn load_replay_for_chart_returns_full_replay() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("bmz-replay-load-full.toml");
        let pattern = vec![1, 0, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
        let replay = ReplayFile::new(
            [9; 32],
            1_700_000_070,
            Some(42),
            ArrangeOption::Mirror,
            Some(42),
            Some(pattern.clone()),
            Vec::new(),
        );
        save_replay(&path, &replay).unwrap();

        let loaded = load_replay_for_chart(&path, [9; 32]).unwrap();

        assert_eq!(loaded.arrange, "Mirror");
        assert_eq!(loaded.lane_shuffle_pattern, Some(pattern));
    }
}
