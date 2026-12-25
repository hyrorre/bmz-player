use std::io::{Read, Take};
use std::path::Path;

use anyhow::{Context, Result, bail};
use base64::Engine;
use base64::engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD};
use bmz_core::clear::GaugeType;
use bmz_core::course::CourseJudgeConstraint;
use bmz_core::input::{InputDeviceKind, InputKind, ScratchDirection};
use bmz_core::key_mode::SourceKeyMode;
use bmz_core::lane::{KeyMode, Lane};
use bmz_core::replay::ReplayEvent;
use bmz_core::time::TimeUs;
use bmz_gameplay::gauge::GaugeAutoShiftMode;
use bmz_gameplay::judge::model::JudgeAlgorithm;
use bmz_gameplay::rule::RuleMode;
use flate2::read::GzDecoder;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::config::profile_config::{AssistOptionConfig, SevenToNinePattern, SevenToNineType};
use crate::ln_policy::LnScorePolicy;
use crate::screens::play_session::SRandomScheme;
use crate::select_options::{ArrangeOption, DoubleOption};

use super::replay::{
    REPLAY_JUDGE_REVISION, RecordedChartModifiers, RecordedGaugeAutoShift, RecordedSevenToNine,
    ReplayFile,
};

const MAX_OUTER_JSON_BYTES: u64 = 64 * 1024 * 1024;
// Bound the input before hashing as well, allowing for gzip overhead.
const MAX_BRD_BYTES: u64 = MAX_OUTER_JSON_BYTES + 1024 * 1024;
const MAX_KEY_INPUT_BYTES: u64 = 16 * 1024 * 1024;
const KEY_INPUT_RECORD_BYTES: usize = 9;
const MAX_REPLAY_EVENTS: usize = MAX_KEY_INPUT_BYTES as usize / KEY_INPUT_RECORD_BYTES;
const RANDOM_SEED_MAX: i64 = (1 << 24) - 1;

#[derive(Debug, Clone, Deserialize)]
struct BeatorajaReplayData {
    #[serde(default)]
    sha256: String,
    #[serde(default)]
    mode: i64,
    #[serde(default)]
    keylog: Vec<LegacyKeyInput>,
    #[serde(default)]
    keyinput: Option<String>,
    #[serde(default, rename = "keyboardEventKeys")]
    keyboard_keys: Option<Vec<i32>>,
    #[serde(default, rename = "controllerEventKeys")]
    controller_keys: Option<Vec<i32>>,
    #[serde(default, rename = "mouseScratchEventKeys")]
    mouse_scratch_keys: Option<Vec<i32>>,
    #[serde(default)]
    gauge: i64,
    #[serde(default)]
    pattern: Option<Vec<serde_json::Value>>,
    #[serde(default, rename = "laneShufflePattern")]
    lane_shuffle_pattern: Option<Vec<Option<Vec<i64>>>>,
    #[serde(default)]
    rand: Vec<i32>,
    #[serde(default, rename = "conditionalBranches")]
    conditional_branches: Option<Vec<usize>>,
    #[serde(default)]
    date: i64,
    // libGDX omits the initial -1. An explicit 0 means no conversion, even
    // when a replay still contains fields from the legacy layout.
    #[serde(default, rename = "keyModeConvert")]
    key_mode_convert: Option<i32>,
    #[serde(default, rename = "doubleMirrorScratch")]
    double_mirror_scratch: Option<i32>,
    #[serde(default, rename = "sevenToNinePattern")]
    seven_to_nine_pattern: i64,
    #[serde(default, rename = "sevenToNineType")]
    seven_to_nine_type: Option<i32>,
    #[serde(default, rename = "sevenToNineHranThresholdBPM")]
    seven_to_nine_hran_threshold_bpm: Option<i32>,
    #[serde(default)]
    randomoption: i64,
    #[serde(default)]
    randomoptionseed: i64,
    #[serde(default)]
    randomoption2: i64,
    #[serde(default)]
    randomoption2seed: i64,
    #[serde(default)]
    doubleoption: i64,
    #[serde(default)]
    config: Option<BeatorajaPlayConfig>,
    #[serde(default, rename = "primaryScoringRuleId")]
    primary_scoring_rule_id: Option<String>,
    #[serde(default, rename = "requestedPrimaryScoringRuleId")]
    requested_primary_scoring_rule_id: Option<String>,
    #[serde(default, rename = "scoringRuleVersion")]
    scoring_rule_version: Option<i32>,
    #[serde(default, rename = "scoringFrameUs")]
    scoring_frame_us: Option<i64>,
    #[serde(default, rename = "judgeAlgorithm")]
    judge_algorithm: Option<String>,
    /// Recorded since upstream 0def25a; older replays play with current settings.
    #[serde(default, rename = "scoringSettings")]
    scoring_settings: Option<BeatorajaScoringSettings>,
    #[serde(default, rename = "chartModifiers")]
    chart_modifiers: Option<RecordedChartModifiers>,
}

impl BeatorajaReplayData {
    // ReplayData.validate limits each assignment list to 256 entries and
    // ignores keys outside 0..256. Mouse scratch uses the keyboard processor.
    fn input_devices(&self) -> Result<[Option<InputDeviceKind>; 256]> {
        const KEYBOARD: u8 = 1;
        const CONTROLLER: u8 = 2;
        let mut devices = [0; 256];
        for (keys, mask) in [
            (&self.keyboard_keys, KEYBOARD),
            (&self.mouse_scratch_keys, KEYBOARD),
            (&self.controller_keys, CONTROLLER),
        ] {
            let keys = keys.as_deref().unwrap_or_default();
            anyhow::ensure!(keys.len() <= 256, "too many beatoraja replay device keys");
            for index in keys.iter().filter_map(|&v| u8::try_from(v).ok()) {
                devices[usize::from(index)] |= mask;
            }
        }
        Ok(devices.map(|mask| match mask {
            KEYBOARD => Some(InputDeviceKind::Keyboard),
            CONTROLLER => Some(InputDeviceKind::Controller),
            // No assignment or a key shared by both devices.
            _ => None,
        }))
    }

    fn validate_scoring_rule(&self) -> Result<()> {
        // BMSPlayer records the effective rule even if the requested rule
        // fell back to beatoraja. A different effective rule cannot be
        // reproduced by a BMZ beatoraja replay or stored in its slots.
        let rule = self.primary_scoring_rule_id.as_deref().unwrap_or("beatoraja");
        if rule != "beatoraja" {
            bail!("unsupported beatoraja replay primaryScoringRuleId: {rule:?}");
        }
        if let Some(version) = self.scoring_rule_version
            && version != 1
        {
            bail!("unsupported beatoraja replay scoringRuleVersion: {version}");
        }
        if let Some(period) = self.scoring_frame_us
            && period != 0
        {
            bail!("unsupported beatoraja replay scoringFrameUs: {period}");
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct BeatorajaScoringSettings {
    custom_judge: bool,
    key_perfect_great: i32,
    key_great: i32,
    key_good: i32,
    scratch_perfect_great: i32,
    scratch_great: i32,
    scratch_good: i32,
    longnote_margin: i32,
    gauge_auto_shift: i64,
    bottom_shiftable_gauge: i64,
}

// libGDX omits default values. Even {} records custom judge OFF,
// gauge auto-shift NONE and bottom ASSISTEASY.
impl Default for BeatorajaScoringSettings {
    fn default() -> Self {
        Self {
            custom_judge: false,
            key_perfect_great: 100,
            key_great: 100,
            key_good: 100,
            scratch_perfect_great: 100,
            scratch_great: 100,
            scratch_good: 100,
            longnote_margin: 100,
            gauge_auto_shift: 0,
            bottom_shiftable_gauge: 0,
        }
    }
}

impl BeatorajaScoringSettings {
    fn judge_options(&self) -> Result<AssistOptionConfig> {
        let rate = |name: &str, value: i32, min: i32| -> Result<u16> {
            if !self.custom_judge {
                return Ok(100);
            }
            if !(min..=400).contains(&value) {
                bail!("invalid beatoraja scoringSettings.{name}: {value} (expected {min}..=400)");
            }
            Ok(value as u16)
        };
        // In 0.9.0 AbstractJudgeManager builds the grading windows for
        // all note types from the key rates. The separate scratch rates
        // only enter a search bounded by the unscaled BAD / MISS windows.
        Ok(AssistOptionConfig {
            expand_judge: self.custom_judge,
            key_pgreat_rate: rate("keyPerfectGreat", self.key_perfect_great, 25)?,
            key_great_rate: rate("keyGreat", self.key_great, 0)?,
            key_good_rate: rate("keyGood", self.key_good, 0)?,
            scratch_pgreat_rate: rate("scratchPerfectGreat", self.scratch_perfect_great, 25)?,
            scratch_great_rate: rate("scratchGreat", self.scratch_great, 0)?,
            scratch_good_rate: rate("scratchGood", self.scratch_good, 0)?,
            long_note_margin_rate: rate("longnoteMargin", self.longnote_margin, 0)?,
            ..Default::default()
        })
    }

    fn gauge_auto_shift(&self) -> Option<RecordedGaugeAutoShift> {
        let mode = match self.gauge_auto_shift {
            0 => GaugeAutoShiftMode::Off,
            1 => GaugeAutoShiftMode::Continue,
            2 => GaugeAutoShiftMode::HardToGroove,
            3 => GaugeAutoShiftMode::BestClear,
            4 => GaugeAutoShiftMode::SelectToUnder,
            _ => return None,
        };
        let bottom_shiftable_gauge = match self.bottom_shiftable_gauge {
            0 => GaugeType::AssistEasy,
            1 => GaugeType::Easy,
            2 => GaugeType::Normal,
            _ => return None,
        };
        Some(RecordedGaugeAutoShift { mode, bottom_shiftable_gauge })
    }
}

#[derive(Debug, Clone, Deserialize)]
struct BeatorajaPlayConfig {
    // libGDX omits fields with their default values, including Combo.
    #[serde(default)]
    judgetype: Option<String>,
}

fn judge_algorithm(name: &str) -> Option<JudgeAlgorithm> {
    match name {
        "Combo" => Some(JudgeAlgorithm::Combo),
        "Duration" => Some(JudgeAlgorithm::Duration),
        "Lowest" => Some(JudgeAlgorithm::Lowest),
        "Score" => Some(JudgeAlgorithm::Score),
        _ => None,
    }
}

#[derive(Debug, Clone, Deserialize)]
struct LegacyKeyInput {
    #[serde(default)]
    presstime: i64,
    #[serde(default)]
    keycode: i64,
    #[serde(default)]
    pressed: bool,
    #[serde(default)]
    time: i64,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum BeatorajaReplayDocumentData {
    Single(Box<BeatorajaReplayData>),
    Course(Vec<BeatorajaReplayData>),
}

impl LegacyKeyInput {
    fn time_us(&self) -> Result<i64> {
        if self.presstime != 0 {
            Ok(self.presstime)
        } else {
            self.time.checked_mul(1_000).context("legacy beatoraja key input time overflow")
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct BeatorajaReplayConversion {
    pub key_mode: SourceKeyMode,
    pub ln_policy: LnScorePolicy,
    pub judge_constraint: CourseJudgeConstraint,
    pub device_kind: InputDeviceKind,
    pub h_random_threshold_ms: Option<u32>,
    /// Fallback from config_player.json for legacy 7→9 recordings.
    pub seven_to_nine_type: SevenToNineType,
}

#[derive(Debug, Clone)]
pub struct BeatorajaReplay {
    data: BeatorajaReplayData,
    key_inputs: Vec<DecodedKeyInput>,
}

#[derive(Debug, Clone)]
pub enum BeatorajaReplayDocument {
    Single(Box<BeatorajaReplay>),
    Course(Vec<BeatorajaReplay>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DecodedKeyInput {
    time_us: i64,
    keycode: usize,
    pressed: bool,
    device: Option<InputDeviceKind>,
}

pub fn load_beatoraja_replay(path: &Path) -> Result<BeatorajaReplay> {
    let (document, _) = load_beatoraja_replay_document_with_fingerprint(path)?;
    match document {
        BeatorajaReplayDocument::Single(replay) => Ok(*replay),
        BeatorajaReplayDocument::Course(replays) => {
            bail!("beatoraja course replay contains {} stages", replays.len())
        }
    }
}

pub(crate) fn load_beatoraja_replay_document_with_fingerprint(
    path: &Path,
) -> Result<(BeatorajaReplayDocument, String)> {
    let file = std::fs::File::open(path)
        .with_context(|| format!("failed to open beatoraja replay: {}", path.display()))?;
    let len = file.metadata()?.len();
    anyhow::ensure!(
        len <= MAX_BRD_BYTES,
        "beatoraja replay exceeds the {MAX_BRD_BYTES}-byte limit"
    );
    let mut bytes = Vec::with_capacity(len as usize);
    file.take(MAX_BRD_BYTES + 1).read_to_end(&mut bytes)?;
    anyhow::ensure!(
        bytes.len() as u64 <= MAX_BRD_BYTES,
        "beatoraja replay exceeds the {MAX_BRD_BYTES}-byte limit"
    );
    let fingerprint = super::common::hash_to_hex(&Sha256::digest(&bytes));
    let replay = decode_beatoraja_replay_document(bytes.as_slice())
        .with_context(|| format!("failed to decode beatoraja replay: {}", path.display()))?;
    Ok((replay, fingerprint))
}

pub fn decode_beatoraja_replay(reader: impl Read) -> Result<BeatorajaReplay> {
    match decode_beatoraja_replay_document(reader)? {
        BeatorajaReplayDocument::Single(replay) => Ok(*replay),
        BeatorajaReplayDocument::Course(replays) => {
            bail!("beatoraja course replay contains {} stages", replays.len())
        }
    }
}

pub fn decode_beatoraja_replay_document(reader: impl Read) -> Result<BeatorajaReplayDocument> {
    let outer = read_gzip_limited(reader, MAX_OUTER_JSON_BYTES, "beatoraja replay JSON")?;
    let document: BeatorajaReplayDocumentData =
        serde_json::from_slice(&outer).context("invalid beatoraja replay JSON")?;

    match document {
        BeatorajaReplayDocumentData::Single(data) => {
            Ok(BeatorajaReplayDocument::Single(Box::new(decode_replay_data(*data)?)))
        }
        BeatorajaReplayDocumentData::Course(stages) => Ok(BeatorajaReplayDocument::Course(
            stages
                .into_iter()
                .enumerate()
                .map(|(index, stage)| {
                    decode_replay_data(stage)
                        .with_context(|| format!("course replay stage {}", index + 1))
                })
                .collect::<Result<Vec<_>>>()?,
        )),
    }
}

fn decode_replay_data(data: BeatorajaReplayData) -> Result<BeatorajaReplay> {
    if data.sha256.len() != 64 || !data.sha256.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        bail!("beatoraja replay has an invalid SHA256");
    }
    if data.pattern.as_ref().is_some_and(|pattern| !pattern.is_empty()) {
        bail!("legacy beatoraja PatternModifyLog replays are not supported");
    }
    data.validate_scoring_rule()?;
    let devices = data.input_devices()?;
    let mut key_inputs = match data.keyinput.as_deref() {
        Some(encoded) if !encoded.is_empty() => decode_packed_key_input(encoded)?,
        _ => decode_legacy_key_input(&data.keylog)?,
    };
    validate_key_input_order(&key_inputs)?;
    for input in &mut key_inputs {
        input.device = devices.get(input.keycode).copied().flatten();
    }

    Ok(BeatorajaReplay { data, key_inputs })
}

impl BeatorajaReplay {
    pub(super) fn has_recorded_devices(&self) -> bool {
        self.key_inputs.iter().any(|input| input.device.is_some())
    }

    pub fn chart_sha256(&self) -> Result<[u8; 32]> {
        super::common::hex_to_hash::<32>(&self.data.sha256)
            .map_err(anyhow::Error::from)
            .context("invalid beatoraja replay SHA256")
    }

    pub const fn ln_mode(&self) -> i64 {
        self.data.mode
    }

    pub const fn played_at(&self) -> i64 {
        self.data.date
    }

    pub fn has_key_input(&self) -> bool {
        !self.key_inputs.is_empty()
    }

    pub(super) fn uses_custom_judge(&self) -> bool {
        self.data.scoring_settings.as_ref().is_some_and(|settings| settings.custom_judge)
    }

    // There is no file version in .brd. The old sevenToNinePattern and
    // doubleoption fields alone do not establish a 0.9.0 recording.
    pub(super) fn has_090_metadata(&self) -> bool {
        let data = &self.data;
        data.judge_algorithm.is_some()
            || data.scoring_settings.is_some()
            || data.primary_scoring_rule_id.is_some()
            || data.requested_primary_scoring_rule_id.is_some()
            || data.scoring_rule_version.is_some()
            || data.scoring_frame_us.is_some()
            || data.chart_modifiers.is_some()
            || data.key_mode_convert.is_some()
            || data.double_mirror_scratch.is_some()
            || data.seven_to_nine_type.is_some()
            || data.seven_to_nine_hran_threshold_bpm.is_some()
    }

    pub(super) fn has_chart_modifiers(&self) -> bool {
        self.data.chart_modifiers.as_ref().is_some_and(RecordedChartModifiers::active)
    }

    pub(super) fn conditional_branches(&self) -> Option<&[usize]> {
        self.data.conditional_branches.as_deref()
    }

    pub(super) fn needs_shuffle_upgrade(&self, source: SourceKeyMode) -> bool {
        // SP recordings may include the player's unused DP option.
        let second =
            source.is_double() || (self.key_mode_convert() == 2 && source.supports_battle());
        let timed = |option| matches!(option, 4 | 6 | 7 | 9);
        timed(self.data.randomoption) || (second && timed(self.data.randomoption2))
    }

    pub(super) fn has_key_mode_settings(&self) -> bool {
        self.data.key_mode_convert == Some(0) || self.key_mode_convert() != 0
    }

    pub(super) fn uses_default_seven_to_nine_type(&self) -> bool {
        self.key_mode_convert() == 1 && self.data.seven_to_nine_type.is_none()
    }

    // KeyModeConvert.Setting.fromReplay() and effective(): older replay data
    // stores DOUBLE MIRROR as doubleoption 2/3, ahead of sevenToNinePattern.
    fn key_mode_convert(&self) -> i32 {
        match self.data.key_mode_convert {
            Some(id) if id >= 0 => id,
            _ if matches!(self.data.doubleoption, 2 | 3) => 2,
            _ if self.data.seven_to_nine_pattern > 0 => 1,
            _ => 0,
        }
    }

    pub(super) fn playback_layout(
        &self,
        conversion: BeatorajaReplayConversion,
    ) -> Result<(DoubleOption, Option<RecordedSevenToNine>)> {
        let data = &self.data;
        let source = conversion.key_mode;
        match self.key_mode_convert() {
            1 if source == SourceKeyMode::K7 => {
                let pattern = u8::try_from(data.seven_to_nine_pattern)
                    .ok()
                    .and_then(|value| SevenToNinePattern::try_from(value).ok())
                    .unwrap_or(SevenToNinePattern::Sc2Key3To9);
                let scratch = data
                    .seven_to_nine_type
                    .map(seven_to_nine_type)
                    .unwrap_or(conversion.seven_to_nine_type);
                let threshold_ms = data
                    .seven_to_nine_hran_threshold_bpm
                    .map(|bpm| if bpm <= 0 { 0 } else { 15_000_u32.div_ceil(bpm as u32) })
                    .or(conversion.h_random_threshold_ms)
                    .unwrap_or(crate::screens::play_session::DEFAULT_H_RANDOM_THRESHOLD_MS);
                Ok((
                    DoubleOption::Off,
                    Some(RecordedSevenToNine { pattern, scratch, threshold_ms }),
                ))
            }
            2 if source.supports_battle() => {
                let auto = if data.key_mode_convert == Some(2) {
                    data.double_mirror_scratch.unwrap_or_default() > 0
                } else {
                    data.doubleoption == 3
                };
                Ok((DoubleOption::Battle.with_auto_scratch(auto), None))
            }
            3 if source.supports_battle() => {
                // This is a two-player match, not the legacy single-player DP option.
                bail!(
                    "beatoraja BATTLE requires independent 1P/2P judgements and gauges; local two-player replays are not supported"
                )
            }
            0..=3 => {
                let double = match data.doubleoption {
                    1 if source.is_double() => DoubleOption::Flip,
                    0..=3 => DoubleOption::Off,
                    value => bail!("unknown beatoraja double option: {value}"),
                };
                Ok((double, None))
            }
            id => bail!("unknown beatoraja keyModeConvert: {id}"),
        }
    }

    pub fn to_replay_file(&self, conversion: BeatorajaReplayConversion) -> Result<ReplayFile> {
        self.convert_with_devices(conversion, false, None)
    }

    pub(super) fn convert_with_devices(
        &self,
        conversion: BeatorajaReplayConversion,
        replace_device: bool,
        previous_history: Option<&ReplayFile>,
    ) -> Result<ReplayFile> {
        let chart_sha256 = self.chart_sha256()?;
        let (double_option, seven_to_nine) = self.playback_layout(conversion)?;
        let modifiers = self.data.chart_modifiers.filter(RecordedChartModifiers::active);
        if let Some(settings) = modifiers {
            settings.validate()?;
            settings.validate_source_mode(conversion.key_mode)?;
        }
        // DOUBLE MIRROR duplicates before RANDOM; 7→9 moves the already
        // arranged 7K notes, while its key log contains the nine PMS buttons.
        let conversion_kind = if seven_to_nine.is_some() {
            crate::config::profile_config::KeyModeConversionConfig::SevenToNine
        } else {
            crate::config::profile_config::KeyModeConversionConfig::Off
        };
        let modes = crate::play_key_modes::PlayKeyOptions::for_profile(
            crate::select_options::SessionMode::Normal,
            false,
            double_option,
            conversion_kind,
        )
        .resolve(conversion.key_mode)
        .modes();
        let arrange_mode =
            if seven_to_nine.is_some() { modes.source().raw() } else { modes.input().raw() };
        let event_key_mode = modes.input().raw();
        ensure_supported_key_mode(event_key_mode)?;

        let arrange = beatoraja_arrange_option(self.data.randomoption, arrange_mode)?;
        let arrange_2p = if arrange_mode.is_double() {
            beatoraja_arrange_option(self.data.randomoption2, arrange_mode)?
        } else {
            ArrangeOption::Normal
        };
        let arrange_seed = checked_seed(self.data.randomoptionseed, "1P")?;
        let arrange_seed_2p = if arrange_mode.is_double() {
            Some(checked_seed(self.data.randomoption2seed, "2P")?)
        } else {
            None
        };
        let gauge_type = beatoraja_gauge_type(self.data.gauge)?;
        let mut events = Vec::with_capacity(self.key_inputs.len());
        for &input in &self.key_inputs {
            let Some(mut event) = replay_event(input, event_key_mode, conversion.device_kind)?
            else {
                continue;
            };
            if !replace_device {
                let previous =
                    previous_history.and_then(|file| file.events.get(events.len())).filter(|old| {
                        old.time == event.time && old.lane == event.lane && old.kind == event.kind
                    });
                event.device_kind = input
                    .device
                    .or_else(|| previous.map(|old| old.device_kind))
                    .unwrap_or(conversion.device_kind);
            }
            events.push(event);
        }
        let lane_shuffle_pattern = replay_lane_shuffle_pattern(
            arrange_mode,
            arrange,
            arrange_2p,
            self.data.lane_shuffle_pattern.as_deref(),
        )?;
        let random_seed = pack_random_seed(arrange_seed, arrange_seed_2p)?;

        let mut file = ReplayFile::new_with_policy(
            chart_sha256,
            conversion.ln_policy,
            double_option.score_bucket(),
            self.data.date,
            Some(random_seed),
            arrange,
            arrange_2p,
            Some(arrange_seed),
            lane_shuffle_pattern,
            events,
        )
        .with_randomization(arrange_seed_2p, self.data.rand.clone(), Vec::new())
        .with_s_random_schemes(
            replay_shuffle(arrange),
            arrange_mode.is_double().then(|| replay_shuffle(arrange_2p)),
        )
        .with_playback_metadata(
            double_option,
            gauge_type,
            Some(
                conversion
                    .h_random_threshold_ms
                    .unwrap_or(crate::screens::play_session::DEFAULT_H_RANDOM_THRESHOLD_MS),
            ),
        );
        file.conditional_branches = self.data.conditional_branches.clone();
        file.judge_algorithm =
            self.data.judge_algorithm.as_deref().and_then(judge_algorithm).or_else(|| {
                let config = self.data.config.as_ref()?;
                judge_algorithm(config.judgetype.as_deref().unwrap_or("Combo"))
            });
        if let Some(recorded) = seven_to_nine {
            file = file.with_seven_to_nine(recorded);
        }
        if let Some(settings) = modifiers {
            file = file.with_chart_modifiers(settings);
        }
        if let Some(settings) = &self.data.scoring_settings {
            let judge = settings.judge_options()?;
            file.recorded_judge_assist = crate::assist::has_expanded_judge(judge);
            file.judge_window_rates = Some(crate::assist::judge_window_rates(
                judge,
                RuleMode::Beatoraja,
                conversion.judge_constraint,
            ));
            if let Some(auto_shift) = settings.gauge_auto_shift() {
                file = file.with_gauge_auto_shift(auto_shift);
            }
        }
        file.input_excludes_start_margin = true;
        file.recorded_beatoraja_rule = self.data.primary_scoring_rule_id.is_some();
        file.judge_revision = if self.has_090_metadata() { REPLAY_JUDGE_REVISION } else { 0 };
        Ok(file)
    }
}

fn read_gzip_limited(reader: impl Read, limit: u64, description: &str) -> Result<Vec<u8>> {
    let decoder = GzDecoder::new(reader);
    let mut limited: Take<_> = decoder.take(limit + 1);
    let mut output = Vec::new();
    limited
        .read_to_end(&mut output)
        .with_context(|| format!("failed to decompress {description}"))?;
    if output.len() as u64 > limit {
        bail!("{description} exceeds the {limit}-byte limit");
    }
    Ok(output)
}

fn decode_packed_key_input(encoded: &str) -> Result<Vec<DecodedKeyInput>> {
    let compressed = URL_SAFE
        .decode(encoded)
        .or_else(|_| URL_SAFE_NO_PAD.decode(encoded))
        .context("invalid base64 in beatoraja keyinput")?;
    let bytes =
        read_gzip_limited(compressed.as_slice(), MAX_KEY_INPUT_BYTES, "beatoraja keyinput")?;
    if bytes.len() % KEY_INPUT_RECORD_BYTES != 0 {
        bail!("beatoraja keyinput has a truncated record");
    }

    let mut inputs = Vec::with_capacity(bytes.len() / KEY_INPUT_RECORD_BYTES);
    for record in bytes.as_chunks::<KEY_INPUT_RECORD_BYTES>().0 {
        let signed_keycode = record[0] as i8;
        if signed_keycode == 0 {
            bail!("beatoraja keyinput contains keycode zero");
        }
        let time_us = i64::from_le_bytes(record[1..].try_into().expect("eight-byte timestamp"));
        inputs.push(DecodedKeyInput {
            time_us,
            keycode: usize::from(signed_keycode.unsigned_abs() - 1),
            pressed: signed_keycode > 0,
            device: None,
        });
    }
    Ok(inputs)
}

fn decode_legacy_key_input(inputs: &[LegacyKeyInput]) -> Result<Vec<DecodedKeyInput>> {
    if inputs.len() > MAX_REPLAY_EVENTS {
        bail!("beatoraja legacy keylog contains too many events");
    }
    inputs
        .iter()
        .map(|input| {
            let time_us = input.time_us()?;
            if input.keycode < 0 {
                bail!("beatoraja legacy keylog contains an invalid event");
            }
            Ok(DecodedKeyInput {
                time_us,
                keycode: usize::try_from(input.keycode)
                    .context("beatoraja keycode does not fit usize")?,
                pressed: input.pressed,
                device: None,
            })
        })
        .collect()
}

fn validate_key_input_order(inputs: &[DecodedKeyInput]) -> Result<()> {
    if inputs.windows(2).any(|pair| pair[0].time_us > pair[1].time_us) {
        bail!("beatoraja key input is not ordered by timestamp");
    }
    Ok(())
}

fn ensure_supported_key_mode(key_mode: KeyMode) -> Result<()> {
    if !matches!(
        key_mode,
        KeyMode::K5
            | KeyMode::K6
            | KeyMode::K7
            | KeyMode::K9
            | KeyMode::K10
            | KeyMode::K14
            | KeyMode::K24
            | KeyMode::K48
    ) {
        bail!("beatoraja replay key mode {} is not supported", key_mode.as_str());
    }
    Ok(())
}

pub(super) fn seven_to_nine_type(value: i32) -> SevenToNineType {
    SevenToNineType::VALUES[value.clamp(0, 2) as usize]
}

fn replay_shuffle(arrange: ArrangeOption) -> SRandomScheme {
    match arrange {
        ArrangeOption::SRandom
        | ArrangeOption::SRandomEx
        | ArrangeOption::HRandom
        | ArrangeOption::AllScratch => SRandomScheme::BeatorajaV1,
        _ => SRandomScheme::Legacy40MsV1,
    }
}

fn beatoraja_arrange_option(value: i64, key_mode: KeyMode) -> Result<ArrangeOption> {
    if key_mode == KeyMode::K9 && matches!(value, 4 | 7 | 8 | 9) {
        bail!("beatoraja PMS random option {value} has no exact BMZ replay representation");
    }
    match value {
        0 => Ok(ArrangeOption::Normal),
        1 => Ok(ArrangeOption::Mirror),
        2 => Ok(ArrangeOption::Random),
        3 => Ok(ArrangeOption::RRandom),
        4 => Ok(ArrangeOption::SRandom),
        5 => Ok(ArrangeOption::Spiral),
        6 => Ok(ArrangeOption::HRandom),
        7 => Ok(ArrangeOption::AllScratch),
        8 => Ok(ArrangeOption::RandomEx),
        9 => Ok(ArrangeOption::SRandomEx),
        _ => bail!("unknown beatoraja random option: {value}"),
    }
}

fn beatoraja_gauge_type(value: i64) -> Result<GaugeType> {
    match value {
        0 => Ok(GaugeType::AssistEasy),
        1 => Ok(GaugeType::Easy),
        2 => Ok(GaugeType::Normal),
        3 => Ok(GaugeType::Hard),
        4 => Ok(GaugeType::ExHard),
        5 => Ok(GaugeType::Hazard),
        6 => Ok(GaugeType::Class),
        7 => Ok(GaugeType::ExClass),
        8 => Ok(GaugeType::ExHardClass),
        _ => bail!("unknown beatoraja gauge type: {value}"),
    }
}

fn checked_seed(value: i64, side: &str) -> Result<i64> {
    if !(0..=RANDOM_SEED_MAX).contains(&value) {
        bail!("beatoraja {side} random seed is outside the 24-bit range: {value}");
    }
    Ok(value)
}

fn pack_random_seed(seed_1p: i64, seed_2p: Option<i64>) -> Result<i64> {
    let packed = i128::from(seed_1p) + i128::from(seed_2p.unwrap_or(0)) * (1_i128 << 24);
    i64::try_from(packed).context("packed beatoraja random seed overflow")
}

fn replay_event(
    input: DecodedKeyInput,
    key_mode: KeyMode,
    device_kind: InputDeviceKind,
) -> Result<Option<ReplayEvent>> {
    let Some((lane, scratch_direction)) = beatoraja_key_lane(key_mode, input.keycode)
        .with_context(|| format!("unsupported beatoraja keycode {}", input.keycode))?
    else {
        return Ok(None);
    };
    Ok(Some(ReplayEvent {
        applied_after: None,
        lane,
        kind: if input.pressed { InputKind::Press } else { InputKind::Release },
        time: TimeUs(input.time_us),
        device_kind,
        scratch_direction,
    }))
}

fn beatoraja_key_lane(
    key_mode: KeyMode,
    keycode: usize,
) -> Result<Option<(Lane, Option<ScratchDirection>)>> {
    let mapped = match key_mode {
        KeyMode::K24 | KeyMode::K48 => (beatoraja_chart_lane(key_mode, keycode)?, None),
        KeyMode::K5 => match keycode {
            0..=4 => (key_lane(1 + keycode)?, None),
            5 => (Lane::Scratch, Some(ScratchDirection::Up)),
            6 => (Lane::Scratch, Some(ScratchDirection::Down)),
            _ => bail!("keycode outside 5K input range"),
        },
        KeyMode::K6 => match keycode {
            0..=2 => (key_lane(1 + keycode)?, None),
            4..=6 => (key_lane(keycode)?, None),
            // U_E 6K omits the center 7K key and both scratch directions.
            3 | 7 | 8 => return Ok(None),
            _ => bail!("keycode outside 6K input range"),
        },
        KeyMode::K7 => match keycode {
            0..=6 => (key_lane(1 + keycode)?, None),
            7 => (Lane::Scratch, Some(ScratchDirection::Up)),
            8 => (Lane::Scratch, Some(ScratchDirection::Down)),
            _ => bail!("keycode outside 7K input range"),
        },
        KeyMode::K9 => match keycode {
            0..=8 => (key_lane(1 + keycode)?, None),
            _ => bail!("keycode outside 9K input range"),
        },
        KeyMode::K10 => match keycode {
            0..=4 => (key_lane(1 + keycode)?, None),
            5 => (Lane::Scratch, Some(ScratchDirection::Up)),
            6 => (Lane::Scratch, Some(ScratchDirection::Down)),
            7..=11 => (key_lane(8 + keycode - 7)?, None),
            12 => (Lane::Scratch2, Some(ScratchDirection::Up)),
            13 => (Lane::Scratch2, Some(ScratchDirection::Down)),
            _ => bail!("keycode outside 10K input range"),
        },
        KeyMode::K14 => match keycode {
            0..=6 => (key_lane(1 + keycode)?, None),
            7 => (Lane::Scratch, Some(ScratchDirection::Up)),
            8 => (Lane::Scratch, Some(ScratchDirection::Down)),
            9..=15 => (key_lane(8 + keycode - 9)?, None),
            16 => (Lane::Scratch2, Some(ScratchDirection::Up)),
            17 => (Lane::Scratch2, Some(ScratchDirection::Down)),
            _ => bail!("keycode outside 14K input range"),
        },
        _ => bail!("unsupported beatoraja key mode"),
    };
    Ok(Some(mapped))
}

fn key_lane(number: usize) -> Result<Lane> {
    Lane::ALL
        .iter()
        .copied()
        .find(|lane| lane.index() == number)
        .context("key lane outside BMZ lane range")
}

fn replay_lane_shuffle_pattern(
    key_mode: KeyMode,
    arrange: ArrangeOption,
    arrange_2p: ArrangeOption,
    rows: Option<&[Option<Vec<i64>>]>,
) -> Result<Option<Vec<u8>>> {
    let players = if key_mode.is_double() { 2 } else { 1 };
    let arrangements = [arrange, arrange_2p];
    if !key_mode.is_keyboard() && arrangements[..players].iter().any(|option| option.is_per_note())
    {
        return Ok(None);
    }
    if arrangements[..players].iter().all(|option| *option == ArrangeOption::Normal)
        && rows.is_none_or(|rows| rows.iter().take(players).all(Option::is_none))
    {
        return Ok(None);
    }
    let side_lanes = beatoraja_side_lane_count(key_mode)?;

    let mut pattern: Vec<u8> = (0..key_mode.pattern_len() as u8).collect();
    let mut copied_recorded_pattern = false;
    for (side, &side_arrange) in arrangements.iter().enumerate().take(players) {
        if side_arrange.is_per_note() {
            continue;
        }
        let row = rows.and_then(|rows| rows.get(side)).and_then(Option::as_deref);
        if let Some(row) = row {
            if row.len() != side_lanes {
                bail!("beatoraja laneShufflePattern has an invalid side length");
            }
            // beatoraja 0.9.0 LaneShuffleModifier.getRandomPattern copies 25 lanes,
            // then writes scratchKey[player]. Keyboard RANDOM/ROTATE actually leave
            // both wheels fixed. Repair only those exact tails before validation.
            let restore_last_wheel = key_mode.is_keyboard()
                && matches!(side_arrange, ArrangeOption::Random | ArrangeOption::RRandom)
                && row.ends_with(if side == 0 { &[24, 24] } else { &[50, 25] });
            let mut seen = vec![false; side_lanes];
            for (local_destination, &source_raw) in row.iter().enumerate() {
                let destination_raw = side * side_lanes + local_destination;
                let source_raw = if restore_last_wheel && local_destination + 1 == side_lanes {
                    destination_raw
                } else {
                    usize::try_from(source_raw)
                        .context("negative beatoraja laneShufflePattern entry")?
                };
                if source_raw / side_lanes != side {
                    bail!("beatoraja laneShufflePattern crosses player sides");
                }
                if std::mem::replace(&mut seen[source_raw % side_lanes], true) {
                    bail!("beatoraja laneShufflePattern has a duplicate source lane");
                }
                let destination = beatoraja_chart_lane(key_mode, destination_raw)?;
                let source = beatoraja_chart_lane(key_mode, source_raw)?;
                pattern[destination.index()] = source.index() as u8;
            }
            copied_recorded_pattern = true;
        } else if side_arrange == ArrangeOption::Mirror {
            apply_mirror_side_to_pattern(&mut pattern, key_mode, side)?;
        } else if !matches!(side_arrange, ArrangeOption::Normal) {
            return Ok(None);
        }
    }
    Ok(copied_recorded_pattern.then_some(pattern))
}

fn beatoraja_side_lane_count(key_mode: KeyMode) -> Result<usize> {
    match key_mode {
        KeyMode::K5 => Ok(6),
        KeyMode::K7 => Ok(8),
        KeyMode::K9 => Ok(9),
        KeyMode::K10 => Ok(6),
        KeyMode::K14 => Ok(8),
        KeyMode::K24 | KeyMode::K48 => Ok(26),
        _ => bail!("unsupported beatoraja key mode"),
    }
}

fn beatoraja_chart_lane(key_mode: KeyMode, raw_lane: usize) -> Result<Lane> {
    let lane = match key_mode {
        KeyMode::K24 | KeyMode::K48 => {
            *key_mode.active_lanes().get(raw_lane).context("lane outside keyboard range")?
        }
        KeyMode::K5 => match raw_lane {
            0..=4 => key_lane(1 + raw_lane)?,
            5 => Lane::Scratch,
            _ => bail!("lane outside 5K range"),
        },
        KeyMode::K7 => match raw_lane {
            0..=6 => key_lane(1 + raw_lane)?,
            7 => Lane::Scratch,
            _ => bail!("lane outside 7K range"),
        },
        KeyMode::K9 => match raw_lane {
            0..=8 => key_lane(1 + raw_lane)?,
            _ => bail!("lane outside 9K range"),
        },
        KeyMode::K10 => match raw_lane {
            0..=4 => key_lane(1 + raw_lane)?,
            5 => Lane::Scratch,
            6..=10 => key_lane(8 + raw_lane - 6)?,
            11 => Lane::Scratch2,
            _ => bail!("lane outside 10K range"),
        },
        KeyMode::K14 => match raw_lane {
            0..=6 => key_lane(1 + raw_lane)?,
            7 => Lane::Scratch,
            8..=14 => key_lane(8 + raw_lane - 8)?,
            15 => Lane::Scratch2,
            _ => bail!("lane outside 14K range"),
        },
        _ => bail!("unsupported beatoraja key mode"),
    };
    Ok(lane)
}

fn apply_mirror_side_to_pattern(pattern: &mut [u8], key_mode: KeyMode, side: usize) -> Result<()> {
    let side_lanes = beatoraja_side_lane_count(key_mode)?;
    let key_count = match key_mode {
        KeyMode::K24 | KeyMode::K48 => 24,
        KeyMode::K9 => 9,
        _ => side_lanes - 1,
    };
    for local_destination in 0..key_count {
        let destination_raw = side * side_lanes + local_destination;
        let source_raw = side * side_lanes + (key_count - 1 - local_destination);
        let destination = beatoraja_chart_lane(key_mode, destination_raw)?;
        let source = beatoraja_chart_lane(key_mode, source_raw)?;
        pattern[destination.index()] = source.index() as u8;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use base64::engine::general_purpose::URL_SAFE;
    use bmz_gameplay::judge::window::JudgeWindowRates;
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use serde_json::json;

    use super::*;

    fn gzip(bytes: &[u8]) -> Vec<u8> {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(bytes).unwrap();
        encoder.finish().unwrap()
    }

    #[test]
    fn oversized_brd_is_rejected_before_reading_the_payload() {
        let file = tempfile::NamedTempFile::new().unwrap();
        file.as_file().set_len(MAX_BRD_BYTES + 1).unwrap();
        let error = load_beatoraja_replay_document_with_fingerprint(file.path()).unwrap_err();
        assert!(error.to_string().contains("byte limit"), "{error:#}");
    }

    fn packed_keyinput(records: &[(i8, i64)]) -> String {
        let mut bytes = Vec::new();
        for &(keycode, time) in records {
            bytes.push(keycode as u8);
            bytes.extend_from_slice(&time.to_le_bytes());
        }
        URL_SAFE.encode(gzip(&bytes))
    }

    fn decode_json(value: serde_json::Value) -> BeatorajaReplay {
        decode_beatoraja_replay(gzip(value.to_string().as_bytes()).as_slice()).unwrap()
    }

    fn base_json() -> serde_json::Value {
        json!({
            "sha256": "0707070707070707070707070707070707070707070707070707070707070707",
            "mode": 1,
            "keyinput": packed_keyinput(&[(1, 10_000), (-1, 20_000)]),
            "gauge": 3,
            "rand": [2, 1],
            "date": 1_700_000_000_i64,
            "randomoption": 0,
            "randomoptionseed": 42,
            "randomoption2": 0,
            "randomoption2seed": 84,
            "doubleoption": 0
        })
    }

    fn conversion(key_mode: KeyMode) -> BeatorajaReplayConversion {
        BeatorajaReplayConversion {
            key_mode: SourceKeyMode::new(key_mode),
            ln_policy: LnScorePolicy::AutoCn,
            judge_constraint: CourseJudgeConstraint::Normal,
            device_kind: InputDeviceKind::Controller,
            h_random_threshold_ms: Some(125),
            seven_to_nine_type: SevenToNineType::Fixed,
        }
    }

    #[test]
    fn scoring_settings_restore_gauge_auto_shift() {
        let convert = |scoring_settings: Option<serde_json::Value>| {
            let mut value = base_json();
            if let Some(settings) = scoring_settings {
                value["scoringSettings"] = settings;
            }
            decode_json(value)
                .to_replay_file(conversion(KeyMode::K7))
                .unwrap()
                .recorded_gauge_auto_shift()
        };

        assert_eq!(
            convert(Some(json!({ "gaugeAutoShift": 2, "bottomShiftableGauge": 1 }))),
            Some(RecordedGaugeAutoShift {
                mode: GaugeAutoShiftMode::HardToGroove,
                bottom_shiftable_gauge: GaugeType::Easy,
            })
        );
        // libGDX omits fields that keep their default values.
        assert_eq!(convert(Some(json!({}))), Some(RecordedGaugeAutoShift::default()));
        assert_eq!(convert(Some(json!({ "gaugeAutoShift": 5 }))), None);
        // Replays from before upstream 0def25a have no scoring settings.
        assert_eq!(convert(None), None);
    }

    #[test]
    fn device_assignments_use_raw_keycodes_and_fall_back_for_shared_or_unknown_keys() {
        use InputDeviceKind::{Controller, Keyboard, Midi};
        let mut value = base_json();
        value["keyinput"] =
            json!(packed_keyinput(&[(1, 1), (-1, 2), (2, 3), (8, 4), (3, 5), (4, 6)]));
        value["keyboardEventKeys"] = json!([-1, 0, 2, 256]);
        value["controllerEventKeys"] = json!([1, 2, 2]);
        value["mouseScratchEventKeys"] = json!([7]);
        let replay = decode_json(value.clone());
        let mut config = conversion(KeyMode::K7);
        config.device_kind = Midi;
        let converted = replay.to_replay_file(config).unwrap();
        assert_eq!(
            converted.events.iter().map(|e| e.device_kind).collect::<Vec<_>>(),
            [Keyboard, Keyboard, Controller, Keyboard, Midi, Midi]
        );
        let forced = replay.convert_with_devices(config, true, None).unwrap();
        assert!(forced.events.iter().all(|e| e.device_kind == Midi));
        value["controllerEventKeys"] = json!(vec![1; 257]);
        assert!(decode_beatoraja_replay(gzip(value.to_string().as_bytes()).as_slice()).is_err());
    }

    #[test]
    fn packed_keyinput_converts_to_bmz_replay_metadata() {
        let replay = decode_json(base_json());
        let converted = replay.to_replay_file(conversion(KeyMode::K7)).unwrap();

        assert_eq!(converted.chart_sha256_bytes().unwrap(), [7; 32]);
        assert_eq!(converted.ln_policy, "AutoCn");
        assert_eq!(converted.recorded_gauge_type(), Some(GaugeType::Hard));
        assert_eq!(converted.h_random_threshold_ms, Some(125));
        assert_eq!(converted.bms_random_choices, Some(vec![2, 1]));
        assert_eq!(converted.events.len(), 2);
        assert_eq!(converted.events[0].lane, Lane::Key1);
        assert_eq!(converted.events[0].kind, InputKind::Press);
        assert_eq!(converted.events[0].time, TimeUs(10_000));
        assert_eq!(converted.events[0].device_kind, InputDeviceKind::Controller);
        assert_eq!(converted.events[1].kind, InputKind::Release);
        assert_eq!(converted.effective_s_random_scheme().unwrap(), SRandomScheme::Legacy40MsV1);
        assert!(converted.input_excludes_start_margin);
        assert_eq!(converted.judge_algorithm, None);
        assert_eq!(converted.judge_window_rates, None);
        assert_eq!(converted.player().recorded_rule_mode, None);
        assert_eq!(converted.judge_revision, 0);
    }

    #[test]
    fn recorded_algorithm_wins_then_falls_back_to_config_then_profile() {
        for (algorithm, config, expected) in [
            ("Combo", json!({"judgetype": "Score"}), Some(JudgeAlgorithm::Combo)),
            ("Duration", json!({}), Some(JudgeAlgorithm::Duration)),
            ("Lowest", json!(null), Some(JudgeAlgorithm::Lowest)),
            ("Score", json!({"judgetype": "Unknown"}), Some(JudgeAlgorithm::Score)),
            ("Other", json!({"judgetype": "Lowest"}), Some(JudgeAlgorithm::Lowest)),
            ("Other", json!({}), Some(JudgeAlgorithm::Combo)),
            ("Other", json!({"judgetype": "Unknown"}), None),
            ("score", json!(null), None),
        ] {
            let mut value = base_json();
            value["judgeAlgorithm"] = json!(algorithm);
            value["config"] = config;
            let file = decode_json(value).to_replay_file(conversion(KeyMode::K7)).unwrap();
            assert_eq!(file.player().judge_algorithm, expected);
            assert_eq!(file.judge_revision, REPLAY_JUDGE_REVISION);
        }
    }

    #[test]
    fn only_the_effective_standard_scoring_rule_is_playable() {
        let mut value = base_json();
        value["primaryScoringRuleId"] = json!("beatoraja");
        value["requestedPrimaryScoringRuleId"] = json!("angolmois");
        value["primaryScoringFallbackReason"] = json!("Single-song play only");
        value["scoringRuleVersion"] = json!(1);
        value["scoringFrameUs"] = json!(0);
        let file = decode_json(value.clone()).to_replay_file(conversion(KeyMode::K7)).unwrap();
        assert_eq!(file.player().recorded_rule_mode, Some(RuleMode::Beatoraja));
        assert_eq!(file.judge_revision, REPLAY_JUDGE_REVISION);
        assert_eq!(file.judge_window_rates, None);

        let reject = |name: &str, invalid: serde_json::Value| {
            let mut invalid_value = value.clone();
            invalid_value[name] = invalid;
            let bytes = gzip(invalid_value.to_string().as_bytes());
            let error = decode_beatoraja_replay(&bytes[..]).unwrap_err();
            assert!(error.to_string().contains(name), "{error:#}");
        };
        for id in ["lr2", "pulsus", "raindrop", "bemuse", "angolmois", "future", ""] {
            reject("primaryScoringRuleId", json!(id));
        }
        reject("scoringRuleVersion", json!(2));
        reject("scoringFrameUs", json!(1000));
        reject("scoringFrameUs", json!(-1));
    }

    #[test]
    fn scoring_settings_apply_recorded_key_rates_to_all_windows_and_course_limits() {
        let convert = |settings: serde_json::Value, constraint| {
            let mut value = base_json();
            value["scoringSettings"] = settings;
            let mut options = conversion(KeyMode::K7);
            options.judge_constraint = constraint;
            let file = decode_json(value).to_replay_file(options).unwrap();
            assert_eq!(file.judge_revision, REPLAY_JUDGE_REVISION);
            file.player().judge_window_rates.unwrap()
        };
        for settings in [
            json!({}),
            json!({"customJudge": false, "keyGreat": 155, "longnoteMargin": 0}),
            json!({"customJudge": true}),
        ] {
            assert_eq!(
                convert(settings, CourseJudgeConstraint::Normal),
                JudgeWindowRates::default()
            );
        }
        let settings = json!({
            "customJudge": true, "keyPerfectGreat": 25, "keyGood": 400,
            "scratchPerfectGreat": 400, "scratchGreat": 0, "scratchGood": 0,
            "longnoteMargin": 0
        });
        for (constraint, expected) in [
            (CourseJudgeConstraint::Normal, [25, 100, 400]),
            (CourseJudgeConstraint::NoGood, [25, 100, 0]),
            (CourseJudgeConstraint::NoGreat, [25, 0, 0]),
        ] {
            let rates = convert(settings.clone(), constraint);
            assert_eq!(rates.keys, expected);
            assert_eq!(rates.scratch, expected);
            assert_eq!(rates.long_note_margin, 0);
        }
        let rates = convert(json!({}), CourseJudgeConstraint::NoGreat);
        assert_eq!(rates.keys, [100, 0, 0]);
        assert_eq!(rates.scratch, rates.keys);
    }

    #[test]
    fn expanded_judge_eligibility_precedes_window_projection_and_course_limits() {
        for (settings, expected) in [
            (json!({"customJudge":true,"keyGreat":125}), true),
            (json!({"customJudge":true,"scratchGreat":150}), true),
            (json!({"customJudge":true,"longnoteMargin":101}), true),
            (json!({"customJudge":true,"keyGreat":100,"scratchGood":90}), false),
            (json!({"customJudge":false,"keyPerfectGreat":200}), false),
        ] {
            let mut value = base_json();
            value["scoringSettings"] = settings.clone();
            let mut options = conversion(KeyMode::K7);
            options.judge_constraint = CourseJudgeConstraint::NoGreat;
            let file = decode_json(value).to_replay_file(options).unwrap();
            let encoded = toml::to_string(&file).unwrap();
            let player = toml::from_str::<ReplayFile>(&encoded).unwrap().player();
            assert_eq!(player.recorded_judge_assist, expected, "{settings}");
            let rates = player.judge_window_rates.unwrap();
            assert_eq!(rates.keys, [100, 0, 0]);
            assert_eq!(rates.scratch, rates.keys);
        }
    }

    #[test]
    fn invalid_active_judge_settings_do_not_silently_change_the_recording() {
        for (field, invalid) in [
            ("keyPerfectGreat", 24),
            ("keyGreat", -1),
            ("keyGood", 401),
            ("scratchPerfectGreat", 0),
            ("scratchGreat", 401),
            ("scratchGood", -1),
            ("longnoteMargin", 401),
        ] {
            let mut value = base_json();
            value["scoringSettings"] = json!({"customJudge": true, (field): invalid});
            let error = decode_json(value).to_replay_file(conversion(KeyMode::K7)).unwrap_err();
            assert!(error.to_string().contains(field), "{error:#}");
        }
    }

    #[test]
    fn judge_algorithm_uses_recorded_judgetype_and_libgdx_default() {
        for (config, expected) in [
            (json!({}), Some(JudgeAlgorithm::Combo)),
            (json!({"judgetype": "Duration"}), Some(JudgeAlgorithm::Duration)),
            (json!({"judgetype": "Lowest"}), Some(JudgeAlgorithm::Lowest)),
            (json!({"judgetype": "Score"}), Some(JudgeAlgorithm::Score)),
            (json!({"judgetype": "Unknown"}), None),
        ] {
            let mut value = base_json();
            value["config"] = config;
            let converted = decode_json(value).to_replay_file(conversion(KeyMode::K7)).unwrap();
            assert_eq!(converted.judge_algorithm, expected);
            assert_eq!(converted.judge_revision, 0);
        }
    }

    #[test]
    fn scratch_keycodes_preserve_direction() {
        let mut value = base_json();
        value["keyinput"] =
            json!(packed_keyinput(&[(8, 1_000), (-8, 2_000), (9, 3_000), (-9, 4_000),]));
        let converted = decode_json(value).to_replay_file(conversion(KeyMode::K7)).unwrap();

        assert!(converted.events.iter().all(|event| event.lane == Lane::Scratch));
        assert_eq!(converted.events[0].scratch_direction, Some(ScratchDirection::Up));
        assert_eq!(converted.events[2].scratch_direction, Some(ScratchDirection::Down));
    }

    #[test]
    fn legacy_millisecond_keylog_is_supported() {
        let mut value = base_json();
        value.as_object_mut().unwrap().remove("keyinput");
        value["keylog"] = json!([
            {"presstime": 0, "time": 12, "keycode": 0, "pressed": true},
            {"presstime": 13_500, "time": 0, "keycode": 0, "pressed": false}
        ]);
        let converted = decode_json(value).to_replay_file(conversion(KeyMode::K5)).unwrap();

        assert_eq!(converted.events[0].time, TimeUs(12_000));
        assert_eq!(converted.events[1].time, TimeUs(13_500));
    }

    #[test]
    fn leading_negative_timestamps_are_preserved() {
        let mut value = base_json();
        value["keyinput"] = json!(packed_keyinput(&[(1, -50_000), (-1, -10_000), (1, 1_000)]));
        let converted = decode_json(value).to_replay_file(conversion(KeyMode::K7)).unwrap();

        assert_eq!(converted.events[0].time, TimeUs(-50_000));
        assert_eq!(converted.events[1].time, TimeUs(-10_000));
        assert_eq!(converted.events[2].time, TimeUs(1_000));
    }

    #[test]
    fn empty_keyinput_is_a_valid_empty_replay() {
        let mut value = base_json();
        value["keyinput"] = json!(packed_keyinput(&[]));
        let replay = decode_json(value);

        assert!(!replay.has_key_input());
        assert!(replay.to_replay_file(conversion(KeyMode::K7)).unwrap().events.is_empty());
    }

    #[test]
    fn six_key_replay_maps_ue_lanes_and_ignores_inactive_inputs() {
        let mut value = base_json();
        value["keyinput"] = json!(packed_keyinput(
            &(1_i8..=9).enumerate().map(|(i, key)| (key, i as i64 * 1_000)).collect::<Vec<_>>()
        ));
        let converted = decode_json(value).to_replay_file(conversion(KeyMode::K6)).unwrap();

        assert_eq!(
            converted.events.iter().map(|event| event.lane).collect::<Vec<_>>(),
            vec![Lane::Key1, Lane::Key2, Lane::Key3, Lane::Key4, Lane::Key5, Lane::Key6,]
        );
    }

    #[test]
    fn keyboard_import_maps_every_key_and_keeps_the_wheel_directions_independent() {
        for mode in [KeyMode::K24, KeyMode::K48] {
            let mut value = base_json();
            let events: Vec<_> = (1..=mode.lane_count() as i8)
                .flat_map(|code| {
                    [(code, i64::from(code) * 1_000), (-code, i64::from(code) * 1_000 + 500)]
                })
                .collect();
            value["keyinput"] = json!(packed_keyinput(&events));
            value["randomoption"] = json!(8);
            value["randomoption2"] = json!(1);
            let row: Vec<_> = (0..26).rev().collect();
            value["laneShufflePattern"] = json!([row, null]);
            let converted = decode_json(value).to_replay_file(conversion(mode)).unwrap();
            let pattern = converted.lane_shuffle_pattern.unwrap();
            assert_eq!(pattern.len(), mode.pattern_len());
            assert_eq!(pattern[Lane::WheelDown.index()], Lane::Key1 as u8);
            if mode.is_double() {
                assert_eq!(pattern[Lane::Key25.index()], Lane::Key48 as u8);
                assert_eq!(pattern[Lane::WheelUp2.index()], Lane::WheelUp2 as u8);
            }
            assert_eq!(converted.events.len(), mode.lane_count() * 2);
            for (pair, &lane) in converted.events.as_chunks::<2>().0.iter().zip(mode.active_lanes())
            {
                assert!(pair.iter().all(|e| e.lane == lane && e.scratch_direction.is_none()));
            }
            assert!(beatoraja_key_lane(mode, mode.lane_count()).is_err());
        }
    }

    #[test]
    fn keyboard_random_restores_both_fixed_wheels_from_beatoraja_090_rows() {
        let left: Vec<_> = (1..24).chain([0, 24, 24]).collect();
        let right: Vec<_> = (27..50).chain([26, 50, 25]).collect();
        for (source, convert, layout) in [
            (KeyMode::K24, 0, KeyMode::K24),
            (KeyMode::K48, 0, KeyMode::K48),
            (KeyMode::K24, 2, KeyMode::K48),
        ] {
            for (one, two) in [(2, 3), (3, 2)] {
                let mut value = base_json();
                value["keyModeConvert"] = json!(convert);
                value["randomoption"] = json!(one);
                value["randomoption2"] = json!(two);
                value["laneShufflePattern"] =
                    if layout.is_double() { json!([left, right]) } else { json!([left]) };
                let file = decode_json(value).to_replay_file(conversion(source)).unwrap();
                let pattern = file.lane_shuffle_pattern.unwrap();
                assert_eq!(pattern.len(), layout.pattern_len());
                let (sides, leftover) = layout.active_lanes().as_chunks::<26>();
                assert!(leftover.is_empty());
                assert_eq!(sides.len(), if layout.is_double() { 2 } else { 1 });
                for side in sides {
                    for (index, &lane) in side.iter().enumerate() {
                        let expected = if index < 24 { (index + 1) % 24 } else { index };
                        assert_eq!(pattern[lane.index()], side[expected] as u8);
                    }
                }
            }
        }
    }

    #[test]
    fn keyboard_wheel_repair_rejects_unrelated_invalid_rows() {
        for side in 0..2 {
            let base = side as i64 * 26;
            let mut row: Vec<_> = (base..base + 26).collect();
            row[25] = 24 + side as i64;
            let import = |row, option| {
                let mut rows = [None, None];
                rows[side] = Some(row);
                let mut options = [ArrangeOption::Normal; 2];
                options[side] = option;
                replay_lane_shuffle_pattern(KeyMode::K48, options[0], options[1], Some(&rows))
            };
            for option in [ArrangeOption::Normal, ArrangeOption::Mirror, ArrangeOption::RandomEx] {
                assert!(import(row.clone(), option).is_err());
            }
            for (index, wrong) in [(0, base + 1), (1, -1), (2, 26 - base), (24, base), (25, base)] {
                let mut invalid = row.clone();
                invalid[index] = wrong;
                assert!(import(invalid, ArrangeOption::Random).is_err());
            }
            row[25] = base + 25;
            assert!(import(row, ArrangeOption::Random).unwrap().is_some());
        }
    }

    #[test]
    fn dp_lane_shuffle_rows_become_one_bmz_permutation() {
        let mut value = base_json();
        value["randomoption"] = json!(2);
        value["randomoption2"] = json!(2);
        value["laneShufflePattern"] =
            json!([[1, 0, 2, 3, 4, 5, 6, 7], [8, 9, 10, 11, 12, 13, 15, 14]]);
        let converted = decode_json(value).to_replay_file(conversion(KeyMode::K14)).unwrap();
        let pattern = converted.lane_shuffle_pattern.unwrap();

        assert_eq!(pattern.len(), 16);
        assert_eq!(pattern[Lane::Key1.index()], Lane::Key2.index() as u8);
        assert_eq!(pattern[Lane::Key2.index()], Lane::Key1.index() as u8);
        assert_eq!(pattern[Lane::Key14.index()], Lane::Scratch2.index() as u8);
        assert_eq!(pattern[Lane::Scratch2.index()], Lane::Key14.index() as u8);
    }

    #[test]
    fn battle_replay_uses_expanded_input_layout() {
        let mut value = base_json();
        value["doubleoption"] = json!(2);
        value["keyinput"] = json!(packed_keyinput(&[(8, 1_000), (-8, 2_000)]));
        let converted = decode_json(value).to_replay_file(conversion(KeyMode::K5)).unwrap();

        assert_eq!(converted.double_option(), DoubleOption::Battle);
        assert_eq!(converted.events[0].lane, Lane::Key8);
    }

    #[test]
    fn seven_to_nine_uses_7k_random_and_pms_keylog_and_survives_round_trip() {
        use crate::storage::replay::parse_replay;

        let mut value = base_json();
        value["keyModeConvert"] = json!(1);
        value["doubleoption"] = json!(3);
        value["sevenToNinePattern"] = json!(6);
        value["sevenToNineType"] = json!(1);
        value["sevenToNineHranThresholdBPM"] = json!(180);
        value["keyinput"] = json!(packed_keyinput(&[(8, 100), (9, 200)]));
        value["randomoption"] = json!(8);
        value["laneShufflePattern"] = json!([[7, 1, 2, 3, 4, 5, 6, 0]]);
        let file = decode_json(value).to_replay_file(conversion(KeyMode::K7)).unwrap();
        assert_eq!(file.double_option(), DoubleOption::Off);
        assert_eq!(file.arrange_option(), ArrangeOption::RandomEx);
        let pattern = file.lane_shuffle_pattern.as_ref().unwrap();
        assert_eq!(pattern[Lane::Scratch.index()], Lane::Key1.index() as u8);
        assert_eq!(file.arrange_seed_2p, None);
        assert_eq!(file.h_random_threshold_ms, Some(125));
        assert_eq!(
            file.seven_to_nine,
            Some(RecordedSevenToNine {
                pattern: SevenToNinePattern::Sc9Key2To8,
                scratch: SevenToNineType::NoMashing,
                threshold_ms: 84,
            })
        );
        assert_eq!(file.events[0].lane, Lane::Key8);
        assert_eq!(file.events[1].lane, Lane::Key9);
        assert!(file.events.iter().all(|e| e.scratch_direction.is_none()));
        assert_eq!(file.version, 10);
        assert!(file.supported_version());
        let round_trip = |file: &ReplayFile| parse_replay(&toml::to_string(file).unwrap());
        let parsed = round_trip(&file).unwrap();
        assert_eq!(parsed.seven_to_nine, file.seven_to_nine);
        assert_eq!(parsed.events, file.events);
        let mut invalid = file.clone();
        invalid.seven_to_nine = None;
        assert!(round_trip(&invalid).is_err());
        invalid = file.clone();
        invalid.version = 9;
        assert!(round_trip(&invalid).is_err());
        invalid = file;
        invalid.events[0].lane = Lane::Scratch;
        assert!(round_trip(&invalid).is_err());
    }

    #[test]
    fn seven_to_nine_normalizes_missing_and_legacy_settings() {
        let mut defaults = conversion(KeyMode::K7);
        defaults.seven_to_nine_type = SevenToNineType::Alternation;
        let mut value = base_json();
        value["sevenToNinePattern"] = json!(4);
        let convert =
            |value| decode_json(value).to_replay_file(defaults).unwrap().seven_to_nine.unwrap();
        let legacy = convert(value.clone());
        assert_eq!(legacy.pattern, SevenToNinePattern::Sc8Key1To7);
        assert_eq!(legacy.scratch, SevenToNineType::Alternation);
        assert_eq!(legacy.threshold_ms, 125);

        value["keyModeConvert"] = json!(1);
        value["sevenToNinePattern"] = json!(0);
        value["sevenToNineType"] = json!(-1);
        value["sevenToNineHranThresholdBPM"] = json!(0);
        let recorded = convert(value.clone());
        assert_eq!(recorded.pattern, SevenToNinePattern::Sc2Key3To9);
        assert_eq!(recorded.scratch, SevenToNineType::Fixed);
        assert_eq!(recorded.threshold_ms, 0);
        value["sevenToNineType"] = json!(3);
        value["sevenToNineHranThresholdBPM"] = json!(-1);
        let clamped = convert(value);
        assert_eq!(clamped.scratch, SevenToNineType::Alternation);
        assert_eq!(clamped.threshold_ms, 0);
    }

    #[test]
    fn double_mirror_precedes_legacy_options_and_maps_both_sides() {
        for (mode, key, lane) in [
            (KeyMode::K5, 8, Lane::Key8),
            (KeyMode::K7, 10, Lane::Key8),
            (KeyMode::K24, 27, Lane::Key25),
        ] {
            for (recorded, legacy, scratch, double) in [
                (Some(2), 3, 0, DoubleOption::Battle),
                (Some(2), 0, 1, DoubleOption::BattleAutoScratch),
                (Some(-1), 2, 1, DoubleOption::Battle),
                (None, 3, 0, DoubleOption::BattleAutoScratch),
            ] {
                let mut value = base_json();
                if let Some(id) = recorded {
                    value["keyModeConvert"] = json!(id);
                }
                value["doubleoption"] = json!(legacy);
                value["doubleMirrorScratch"] = json!(scratch);
                value["sevenToNinePattern"] = json!(2);
                value["randomoption2"] = json!(2);
                value["keyinput"] = json!(packed_keyinput(&[(key, 1_000), (-key, 2_000)]));
                let file = decode_json(value).to_replay_file(conversion(mode)).unwrap();
                assert_eq!(file.double_option(), double);
                assert_eq!(file.double_option_bucket(), double.score_bucket());
                assert_eq!(file.seven_to_nine, None);
                assert_eq!(file.arrange_2p_option(), ArrangeOption::Random);
                assert_eq!(file.arrange_seed_2p, Some(84));
                assert!(file.events.iter().all(|event| event.lane == lane));
            }
        }
    }

    #[test]
    fn explicit_off_and_inapplicable_conversions_keep_the_source_layout() {
        for (mode, id, legacy, expected) in [
            (KeyMode::K7, 0, 2, DoubleOption::Off),
            (KeyMode::K5, 1, 3, DoubleOption::Off),
            (KeyMode::K9, 2, 0, DoubleOption::Off),
            (KeyMode::K10, 3, 1, DoubleOption::Flip),
            (KeyMode::K14, 1, 1, DoubleOption::Flip),
            (KeyMode::K48, 3, 3, DoubleOption::Off),
        ] {
            let mut value = base_json();
            value["keyModeConvert"] = json!(id);
            value["doubleoption"] = json!(legacy);
            value["sevenToNinePattern"] = json!(6);
            let file = decode_json(value).to_replay_file(conversion(mode)).unwrap();
            assert_eq!(file.double_option(), expected);
            assert_eq!(file.seven_to_nine, None);
            assert_eq!(file.version, 9);
        }
    }

    #[test]
    fn only_active_chart_modifiers_require_the_extended_replay_format() {
        let round_trip =
            |file: &ReplayFile| super::super::replay::parse_replay(&toml::to_string(file).unwrap());
        let mut value = base_json();
        value["chartModifiers"] = json!({"seed": 42, "longnoteRate": 1.0, "extranoteType": 1});
        for id in [0, 1, 2] {
            value["keyModeConvert"] = json!(id);
            let inactive =
                decode_json(value.clone()).to_replay_file(conversion(KeyMode::K7)).unwrap();
            assert_eq!(inactive.version, if id == 1 { 10 } else { 9 });
            assert_eq!(inactive.beatoraja_chart_modifiers, None);
            for field in ["scrollMode", "longnoteMode", "mineMode", "extranoteDepth"] {
                let mut modified = value.clone();
                modified["chartModifiers"][field] = json!(1);
                let replay = decode_json(modified);
                let mut file = replay.to_replay_file(conversion(KeyMode::K7)).unwrap();
                assert_eq!(file.version, 11);
                assert!(file.supported_version());
                let parsed = round_trip(&file).unwrap();
                assert!(parsed.beatoraja_chart_modifiers.is_some());
                assert_eq!(parsed.beatoraja_replay_layout(), file.beatoraja_replay_layout());
                assert_eq!(parsed.events, inactive.events);
                assert_eq!(parsed.seven_to_nine, inactive.seven_to_nine);
                assert!(replay.to_replay_file(conversion(KeyMode::K14)).is_ok());
                file.version = inactive.version;
                assert!(round_trip(&file).is_err());
                file.version = 11;
                file.beatoraja_chart_modifiers = None;
                assert!(round_trip(&file).is_err());
            }
        }
    }

    #[test]
    fn invalid_chart_settings_and_unrepresentable_ue_lanes_are_refused() {
        for settings in [
            json!({"scrollMode": -1}),
            json!({"scrollMode": 3}),
            json!({"scrollMode": 2, "scrollSection": 0}),
            json!({"scrollMode": 2, "scrollSection": 1025}),
            json!({"scrollMode": 2, "scrollSection": 1, "scrollRate": 1.001}),
            json!({"longnoteMode": 6}),
            json!({"longnoteMode": 1, "longnoteRate": -0.01}),
            json!({"mineMode": 5}),
            json!({"extranoteDepth": 101}),
        ] {
            let mut value = base_json();
            value["chartModifiers"] = settings;
            let error = decode_json(value).to_replay_file(conversion(KeyMode::K7)).unwrap_err();
            assert!(error.to_string().contains("chartModifiers"), "{error}");
        }
        let mut value = base_json();
        value["chartModifiers"] = json!({"extranoteDepth": 100, "seed": -1234});
        let replay = decode_json(value);
        assert!(replay.to_replay_file(conversion(KeyMode::K6)).is_err());
        let mut file = replay.to_replay_file(conversion(KeyMode::K7)).unwrap();
        let before = file.events.clone();
        assert!(
            crate::screens::play_start::normalize_battle_replay_for_key_mode(
                &mut file,
                bmz_core::key_mode::SourceKeyMode::K7
            )
            .is_err()
        );
        assert_eq!(file.events, before);
        let bad =
            toml::to_string(&file).unwrap().replace("extranoteDepth = 100", "extranoteDepth = -1");
        assert!(super::super::replay::parse_replay(&bad).is_err());
        let nan =
            toml::to_string(&file).unwrap().replace("longnoteRate = 0.0", "longnoteRate = nan");
        assert!(super::super::replay::parse_replay(&nan).is_err());
        file.input_excludes_start_margin = false;
        assert!(super::super::replay::parse_replay(&toml::to_string(&file).unwrap()).is_err());
    }

    #[test]
    fn battle_opponent_rejects_converted_inputs_before_filtering_but_keeps_real_dp() {
        use crate::screens::play_start::normalize_battle_replay_for_key_mode;

        for (source, doubled, second_key) in [
            (KeyMode::K5, KeyMode::K10, 8),
            (KeyMode::K7, KeyMode::K14, 10),
            (KeyMode::K24, KeyMode::K48, 27),
        ] {
            let mut value = base_json();
            value["keyinput"] = json!(packed_keyinput(&[(1, 1000), (second_key, 2000)]));
            value["keyModeConvert"] = json!(2);
            for scratch in [0, 1] {
                value["doubleMirrorScratch"] = json!(scratch);
                let mut converted =
                    decode_json(value.clone()).to_replay_file(conversion(source)).unwrap();
                let before = converted.events.clone();
                let error = normalize_battle_replay_for_key_mode(
                    &mut converted,
                    bmz_core::key_mode::SourceKeyMode::new(source),
                )
                .unwrap_err();
                assert!(error.to_string().contains("DOUBLE MIRROR"));
                assert_eq!(converted.events, before);
            }
            value["doubleoption"] = json!(1);
            for id in [0, 1, 2, 3] {
                value["keyModeConvert"] = json!(id);
                let mut dp =
                    decode_json(value.clone()).to_replay_file(conversion(doubled)).unwrap();
                assert_eq!(dp.double_option(), DoubleOption::Flip);
                let before = dp.events.clone();
                normalize_battle_replay_for_key_mode(
                    &mut dp,
                    bmz_core::key_mode::SourceKeyMode::new(doubled),
                )
                .unwrap();
                assert_eq!(dp.events, before);
            }
        }
    }

    #[test]
    fn local_two_player_battle_is_not_a_single_player_double_mirror() {
        let mut value = base_json();
        value["keyModeConvert"] = json!(3);
        value["doubleoption"] = json!(2);
        let replay = decode_json(value.clone());
        for mode in [KeyMode::K5, KeyMode::K7, KeyMode::K24] {
            let reason = replay.to_replay_file(conversion(mode)).unwrap_err().to_string();
            assert!(reason.contains("independent 1P/2P"), "{reason}");
        }
        value["keyModeConvert"] = json!(99);
        assert!(decode_json(value).to_replay_file(conversion(KeyMode::K7)).is_err());
    }

    #[test]
    fn malformed_and_unsupported_replays_are_rejected() {
        let mut unordered = base_json();
        unordered["keyinput"] = json!(packed_keyinput(&[(1, 2_000), (-1, 1_000)]));
        assert!(
            decode_beatoraja_replay(gzip(unordered.to_string().as_bytes()).as_slice()).is_err()
        );

        let mut old_pattern = base_json();
        old_pattern["pattern"] = json!([{"section": 0.0, "modify": [0]}]);
        assert!(
            decode_beatoraja_replay(gzip(old_pattern.to_string().as_bytes()).as_slice()).is_err()
        );

        let mut pms = base_json();
        pms["randomoption"] = json!(8);
        let replay = decode_json(pms);
        assert!(replay.to_replay_file(conversion(KeyMode::K9)).is_err());
    }
}
