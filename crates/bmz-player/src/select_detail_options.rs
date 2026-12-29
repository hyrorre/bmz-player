//! E2 catalog and registry adapter. No input or rendering code owns settings.
use bmz_core::key_mode::InputKeyMode;
use bmz_render::scene::detail_options::{DetailOptionChoice, DetailOptionRow, DetailValueKind};

use crate::config::play::{FREQ_SEMITONES_MAX, FREQ_SEMITONES_MIN};
use crate::config::profile_config::*;
use crate::config::settings_registry::{
    RULE_MODES, SettingsAvailability, SettingsEntryId, adjust_settings_value, format_settings_value,
};
use crate::i18n::Localizer;
use crate::ir::provider_key::{
    primary_candidates, primary_index, primary_provider_config, select_primary,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DetailContext {
    pub mode: Option<InputKeyMode>,
    pub gas: GaugeAutoShiftConfig,
    pub practice: bool,
    /// Set when a course is selected; true for a dan course.
    pub course: Option<bool>,
}

#[derive(Debug, Clone, Copy)]
pub struct DetailOptionDef {
    pub id: i64,
    pub key: &'static str,
    pub category: i64,
    pub setting: SettingsEntryId,
    /// Requires the resolved input layout. Scoring options use the active source directly.
    pub mode_scoped: bool,
    pub kind: DetailValueKind,
    pub choices: i64,
    pub effects: DetailEffects,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetailEffects {
    Lane,
    GaugeBottom,
    GaugeMode,
    Timing,
    Presentation,
    Judgement,
    ScoreContext,
    PrimaryIr,
    Assist,
}

const fn item(
    id: i64,
    key: &'static str,
    category: i64,
    setting: SettingsEntryId,
    mode_scoped: bool,
    choices: i64,
) -> DetailOptionDef {
    DetailOptionDef {
        id,
        key,
        category,
        setting,
        mode_scoped,
        kind: if choices == 0 { DetailValueKind::Bool } else { DetailValueKind::Enum },
        choices: if choices == 0 { 2 } else { choices },
        effects: match setting {
            SettingsEntryId::BottomShiftableGauge => DetailEffects::GaugeBottom,
            SettingsEntryId::GaugeAutoShift => DetailEffects::GaugeMode,
            SettingsEntryId::VisualOffsetMs | SettingsEntryId::VisualOffsetAutoAdjust => {
                DetailEffects::Timing
            }
            SettingsEntryId::BgaMode
            | SettingsEntryId::HideAutoScratchNotes
            | SettingsEntryId::ShowHiddenNotes
            | SettingsEntryId::ShowReplayInputs => DetailEffects::Presentation,
            SettingsEntryId::JudgeAlgorithm => DetailEffects::Judgement,
            SettingsEntryId::LnModePolicy | SettingsEntryId::RuleMode => {
                DetailEffects::ScoreContext
            }
            SettingsEntryId::PrimaryIr => DetailEffects::PrimaryIr,
            _ if mode_scoped => DetailEffects::Lane,
            _ => DetailEffects::Assist,
        },
    }
}

const fn number(
    id: i64,
    key: &'static str,
    category: i64,
    setting: SettingsEntryId,
    mode_scoped: bool,
    min: i64,
    max: i64,
) -> DetailOptionDef {
    let mut def = item(id, key, category, setting, mode_scoped, 0);
    def.kind = DetailValueKind::Number { min, max, step: 1 };
    def.choices = 0;
    def
}

/// One item for SUDDEN+ / HIDDEN+ / LIFT. Its choice index is a bit set:
/// 1 = SUDDEN+, 2 = HIDDEN+, 4 = LIFT. The three toggles keep their own amounts.
pub const LANE_COVER_ID: i64 = 104;
const LANE_COVER_CHOICES: [&str; 8] =
    ["OFF", "SUDDEN+", "HIDDEN+", "SUD+ & HID+", "LIFT", "LIFT & SUD+", "LIFT & HID+", "ALL"];

/// Display order. Category IDs are stable: LANE and HI-SPEED share 1 and 3 is retired.
/// The separate SUDDEN+ / HIDDEN+ / LIFT items (101..103) are retired in favour of 104.
pub const CATALOG: &[DetailOptionDef] = &[
    item(701, "judge-auto", 7, SettingsEntryId::VisualOffsetAutoAdjust, true, 0),
    number(702, "visual-offset", 7, SettingsEntryId::VisualOffsetMs, true, -500, 500),
    item(703, "judge-algorithm", 7, SettingsEntryId::JudgeAlgorithm, false, 3),
    item(LANE_COVER_ID, "lane-cover", 1, SettingsEntryId::SuddenEnabled, true, 8),
    item(301, "hs-auto", 1, SettingsEntryId::HispeedAutoAdjust, true, 0),
    item(302, "hs-config", 1, SettingsEntryId::HispeedMode, true, 6),
    item(303, "constant", 1, SettingsEntryId::Constant, true, 0),
    number(304, "green-number", 1, SettingsEntryId::TargetGreenNumber, true, 1, 6000),
    item(201, "gas-bottom", 2, SettingsEntryId::BottomShiftableGauge, false, 3),
    item(202, "gas-mode", 2, SettingsEntryId::GaugeAutoShift, false, 5),
    item(401, "ln-mode", 4, SettingsEntryId::LnModePolicy, false, 6),
    item(601, "bga", 6, SettingsEntryId::BgaMode, false, 3),
    item(509, "auto-scratch", 5, SettingsEntryId::AssistAutoScratch, false, 0),
    item(510, "hide-auto-scratch-notes", 5, SettingsEntryId::HideAutoScratchNotes, false, 0),
    item(501, "scroll-modifier", 5, SettingsEntryId::AssistScrollMode, false, 2),
    item(502, "ln-modifier", 5, SettingsEntryId::AssistLongNoteMode, false, 2),
    item(503, "mine-modifier", 5, SettingsEntryId::AssistMineMode, false, 2),
    item(504, "expand-judge", 5, SettingsEntryId::AssistExpandJudge, false, 0),
    item(505, "judge-area", 5, SettingsEntryId::AssistJudgeArea, false, 0),
    item(506, "mark-note", 5, SettingsEntryId::AssistMarkNote, false, 0),
    item(511, "show-hidden-notes", 5, SettingsEntryId::ShowHiddenNotes, false, 0),
    item(512, "show-replay-inputs", 5, SettingsEntryId::ShowReplayInputs, false, 0),
    item(507, "bpm-guide", 5, SettingsEntryId::AssistBpmGuide, false, 0),
    number(
        508,
        "freq",
        5,
        SettingsEntryId::Freq,
        false,
        FREQ_SEMITONES_MIN as i64,
        FREQ_SEMITONES_MAX as i64,
    ),
    item(801, "primary-rule", 8, SettingsEntryId::RuleMode, false, RULE_MODES.len() as i64),
    item(
        802,
        "primary-ir",
        8,
        SettingsEntryId::PrimaryIr,
        false,
        bmz_render::skin::SKIN_DETAIL_OPTIONS_CHOICES as i64,
    ),
];

/// Pure stepping contract also used by future numeric rows. Unknown enum values
/// enter the offered set at the first/last choice, without modifying on read.
pub fn stepped_value(kind: DetailValueKind, value: i64, choices: i64, direction: i32) -> i64 {
    if direction == 0 {
        return value;
    }
    match kind {
        DetailValueKind::Number { min, max, step } => {
            value.saturating_add(step.saturating_mul(i64::from(direction.signum()))).clamp(min, max)
        }
        DetailValueKind::Bool | DetailValueKind::Enum => {
            if !(0..choices).contains(&value) {
                if direction > 0 { 0 } else { choices - 1 }
            } else {
                (value + i64::from(direction.signum())).rem_euclid(choices)
            }
        }
    }
}

impl DetailOptionDef {
    pub fn guide_key(self, nine_key: bool) -> &'static str {
        match (matches!(self.kind, DetailValueKind::Number { .. }), nine_key) {
            (true, false) => "detail-options-guide-number",
            (false, false) => "detail-options-guide",
            (true, true) => "detail-options-guide-number-9k",
            (false, true) => "detail-options-guide-9k",
        }
    }

    pub fn by_id(id: i64) -> Option<Self> {
        CATALOG.iter().find(|item| item.id == id).copied()
    }
    pub fn for_setting(setting: SettingsEntryId) -> Option<Self> {
        CATALOG.iter().find(|item| item.setting == setting).copied()
    }
    pub fn value(self, p: &ProfileConfig) -> i64 {
        use SettingsEntryId::*;
        if self.id == LANE_COVER_ID {
            return i64::from(p.play.lane_effect.sudden_enabled())
                | i64::from(p.play.lane_effect.hidden_enabled()) << 1
                | i64::from(p.lane.lift_enabled) << 2;
        }
        match self.setting {
            SuddenEnabled => i64::from(p.play.lane_effect.sudden_enabled()),
            HiddenEnabled => i64::from(p.play.lane_effect.hidden_enabled()),
            LiftEnabled => i64::from(p.lane.lift_enabled),
            GaugeAutoShift => match p.play.gauge_auto_shift {
                GaugeAutoShiftConfig::Off => 0,
                GaugeAutoShiftConfig::Continue => 1,
                GaugeAutoShiftConfig::HardToGroove => 2,
                GaugeAutoShiftConfig::BestClear => 3,
                GaugeAutoShiftConfig::SelectToUnder => 4,
            },
            TargetGreenNumber => i64::from(p.lane.target_green_number),
            BgaMode => match p.play.bga {
                BgaModeConfig::On => 0,
                BgaModeConfig::Auto => 1,
                BgaModeConfig::Off => 2,
            },
            VisualOffsetAutoAdjust => i64::from(p.judge.visual_offset_auto_adjust),
            VisualOffsetMs => p.judge.visual_offset_us / 1000,
            JudgeAlgorithm => JudgeAlgorithmConfig::ORDER
                .iter()
                .position(|value| *value == p.judge.judge_algorithm)
                .unwrap() as i64,
            BottomShiftableGauge => match p.play.bottom_shiftable_gauge {
                BottomShiftableGaugeConfig::AssistEasy => 0,
                BottomShiftableGaugeConfig::Easy => 1,
                BottomShiftableGaugeConfig::Normal => 2,
            },
            HispeedAutoAdjust => i64::from(p.lane.hispeed_auto_adjust),
            HispeedMode => i64::from(p.lane.hispeed_config().index()),
            Constant => i64::from(p.lane.constant_enabled),
            LnModePolicy => {
                crate::skin_extension::ln_policy_setting_index(p.play.ln_mode_policy) as i64
            }
            AssistScrollMode => match p.play.assist.scroll_mode {
                crate::config::profile_config::AssistScrollMode::Off => 0,
                crate::config::profile_config::AssistScrollMode::Remove => 1,
                crate::config::profile_config::AssistScrollMode::Add => 2,
            },
            AssistLongNoteMode => match p.play.assist.long_note_mode {
                crate::config::profile_config::AssistLongNoteMode::Off => 0,
                crate::config::profile_config::AssistLongNoteMode::Remove => 1,
                crate::config::profile_config::AssistLongNoteMode::AddLn => 2,
                crate::config::profile_config::AssistLongNoteMode::AddCn => 3,
                crate::config::profile_config::AssistLongNoteMode::AddHcn => 4,
                crate::config::profile_config::AssistLongNoteMode::AddAll => 5,
            },
            AssistMineMode => match p.play.assist.mine_mode {
                crate::config::profile_config::AssistMineMode::Off => 0,
                crate::config::profile_config::AssistMineMode::Remove => 1,
                crate::config::profile_config::AssistMineMode::AddRandom => 2,
                crate::config::profile_config::AssistMineMode::AddNear => 3,
                crate::config::profile_config::AssistMineMode::AddBlank => 4,
            },
            AssistExpandJudge => i64::from(p.play.assist.expand_judge),
            AssistJudgeArea => i64::from(p.play.assist.judge_area),
            AssistAutoScratch => i64::from(p.play.assist.auto_scratch),
            HideAutoScratchNotes => i64::from(p.play.hide_auto_scratch_notes),
            AssistMarkNote => i64::from(p.play.assist.mark_note),
            ShowHiddenNotes => i64::from(p.play.show_hidden_notes),
            ShowReplayInputs => i64::from(p.play.show_replay_inputs),
            AssistBpmGuide => i64::from(p.play.assist.bpm_guide),
            Freq => i64::from(p.play.freq_semitones),
            RuleMode => {
                RULE_MODES.iter().position(|&rule| rule == p.play.rule_mode).unwrap() as i64
            }
            PrimaryIr => primary_index(&p.ir),
            _ => unreachable!("catalog entry needs a value reader"),
        }
    }

    pub fn adjust(self, p: &mut ProfileConfig, mode: Option<InputKeyMode>, direction: i32) -> bool {
        if direction == 0 || (self.mode_scoped && mode.is_none()) {
            return false;
        }
        if self.mode_scoped {
            p.activate_input_mode(mode.expect("checked mode"));
        }
        if self.setting == SettingsEntryId::PrimaryIr {
            return adjust_settings_value(p, self.setting, direction);
        }
        let current = self.value(p);
        let next = stepped_value(self.kind, current, self.choices, direction);
        self.set_value(p, next, direction)
    }

    /// Sets a numeric row to `value`, clamped to its range, through the same registry
    /// mutation as stepping. Choice rows are not changed.
    pub fn set_number(self, p: &mut ProfileConfig, mode: Option<InputKeyMode>, value: i64) -> bool {
        let DetailValueKind::Number { min, max, .. } = self.kind else {
            return false;
        };
        if self.mode_scoped && mode.is_none() {
            return false;
        }
        if self.mode_scoped {
            p.activate_input_mode(mode.expect("checked mode"));
        }
        self.set_value(p, value.clamp(min, max), 1)
    }

    pub fn select_choice(
        self,
        p: &mut ProfileConfig,
        mode: Option<InputKeyMode>,
        index: usize,
    ) -> bool {
        if self.setting == SettingsEntryId::PrimaryIr {
            return select_primary(&mut p.ir, index);
        }
        if index >= self.choices as usize
            || matches!(self.kind, DetailValueKind::Number { .. })
            || (self.mode_scoped && mode.is_none())
        {
            return false;
        }
        if self.mode_scoped {
            p.activate_input_mode(mode.expect("checked mode"));
        }
        self.set_value(p, index as i64, 1)
    }

    fn set_value(self, p: &mut ProfileConfig, next: i64, direction: i32) -> bool {
        if self.value(p) == next {
            return false;
        }
        if self.id == LANE_COVER_ID {
            // Same fields as the three registry toggles; their amounts stay untouched.
            p.play.lane_effect = LaneEffectConfig::from_enabled(next & 1 != 0, next & 2 != 0);
            p.lane.lift_enabled = next & 4 != 0;
            p.sync_active_play_mode();
            return true;
        }
        if matches!(self.kind, DetailValueKind::Number { .. }) {
            let delta = (next - self.value(p)) as i32;
            let changed = adjust_settings_value(p, self.setting, delta);
            if changed && self.mode_scoped {
                p.sync_active_play_mode();
            }
            return changed;
        }
        // Use the same registry mutation as the settings screen; skip ADD values
        // that remain available through their existing configuration paths.
        for _ in 0..8 {
            if !adjust_settings_value(p, self.setting, direction.signum()) {
                return false;
            }
            if self.value(p) == next {
                if self.mode_scoped || self.effects == DetailEffects::ScoreContext {
                    p.sync_active_play_mode();
                }
                return true;
            }
        }
        unreachable!("registry cycle must contain the catalog choice")
    }

    fn choice_label(self, index: usize, text: &Localizer) -> String {
        use crate::config::settings_registry::{
            format_bottom_shiftable_gauge, format_hispeed_mode,
        };
        if self.kind == DetailValueKind::Bool {
            return text.text(if index == 0 { "detail-options-off" } else { "detail-options-on" });
        }
        if self.id == LANE_COVER_ID {
            return LANE_COVER_CHOICES[index].into();
        }
        match self.setting {
            SettingsEntryId::GaugeAutoShift => {
                ["OFF", "CONTINUE", "HARD TO GROOVE", "BEST CLEAR", "SELECT TO UNDER"][index].into()
            }
            SettingsEntryId::BgaMode => ["ON", "AUTO", "OFF"][index].into(),
            SettingsEntryId::RuleMode => RULE_MODES[index].display_name().into(),
            SettingsEntryId::JudgeAlgorithm => {
                JudgeAlgorithmConfig::ORDER[index].beatoraja_name().to_uppercase()
            }
            SettingsEntryId::BottomShiftableGauge => format_bottom_shiftable_gauge(
                [
                    BottomShiftableGaugeConfig::AssistEasy,
                    BottomShiftableGaugeConfig::Easy,
                    BottomShiftableGaugeConfig::Normal,
                ][index],
            ),
            SettingsEntryId::HispeedMode => format_hispeed_mode(HispeedConfigPreset::ORDER[index]),
            SettingsEntryId::LnModePolicy => {
                crate::ln_policy::LnPolicySetting::ORDER[index].display_label().to_string()
            }
            SettingsEntryId::AssistScrollMode
            | SettingsEntryId::AssistLongNoteMode
            | SettingsEntryId::AssistMineMode => {
                text.text(if index == 0 { "detail-options-off" } else { "detail-options-remove" })
            }
            _ => unreachable!("catalog enum needs choice labels"),
        }
    }

    pub fn row(
        self,
        p: &ProfileConfig,
        context: DetailContext,
        text: &Localizer,
    ) -> DetailOptionRow {
        let DetailContext { mode, gas, practice, course } = context;
        let mode_resolved = !self.mode_scoped || mode.is_some();
        let availability = self.setting.availability(p);
        let editable = mode_resolved && availability.is_available();
        let reason_key = if !mode_resolved {
            Some("detail-options-no-mode")
        } else if let SettingsAvailability::Unavailable { reason_key } = availability {
            Some(reason_key)
        } else if self.setting == SettingsEntryId::PrimaryIr
            && !p.ir.primary_provider.trim().is_empty()
            && primary_provider_config(&p.ir).is_none()
        {
            Some(if primary_index(&p.ir) < 0 {
                "detail-options-ir-missing"
            } else {
                "detail-options-ir-disabled"
            })
        } else if self.setting == SettingsEntryId::BottomShiftableGauge
            // Only an LR2 course other than a dan course has a GAS floor.
            && course.is_some_and(|dan| dan || p.play.rule_mode != bmz_gameplay::rule::RuleMode::Lr2)
        {
            Some("detail-options-gas-course")
        } else if self.setting == SettingsEntryId::BottomShiftableGauge
            && !matches!(gas, GaugeAutoShiftConfig::BestClear | GaugeAutoShiftConfig::SelectToUnder)
        {
            Some("detail-options-gas-inactive")
        } else if matches!(
            self.setting,
            SettingsEntryId::HispeedAutoAdjust | SettingsEntryId::TargetGreenNumber
        ) && !p.lane.hispeed_config().supports_floating()
        {
            Some("detail-options-hs-inactive")
        } else if self.setting == SettingsEntryId::Constant && practice {
            Some("detail-options-practice-inactive")
        } else {
            None
        };
        let value = if !mode_resolved {
            -1
        } else if self.setting == SettingsEntryId::GaugeAutoShift {
            match gas {
                GaugeAutoShiftConfig::Off => 0,
                GaugeAutoShiftConfig::Continue => 1,
                GaugeAutoShiftConfig::HardToGroove => 2,
                GaugeAutoShiftConfig::BestClear => 3,
                GaugeAutoShiftConfig::SelectToUnder => 4,
            }
        } else {
            self.value(p)
        };
        let choices: Vec<_> = if self.setting == SettingsEntryId::PrimaryIr {
            primary_ir_choices(&p.ir, value, text)
        } else {
            (0..self.choices as usize)
                .map(|index| DetailOptionChoice {
                    value: index as i64,
                    label: self.choice_label(index, text),
                })
                .collect()
        };
        let selected = choices.iter().position(|c| c.value == value);
        let value_label = if !mode_resolved {
            text.text("detail-options-unavailable")
        } else if let Some(index) = selected {
            choices[index].label.clone()
        } else if self.setting == SettingsEntryId::VisualOffsetMs && value > 0 {
            // Signed like the FAST / SLOW guidance: SLOW is corrected in the + direction.
            format!("+{}", format_settings_value(p, self.setting))
        } else {
            format_settings_value(p, self.setting)
        };
        let auxiliary = match self.setting {
            SettingsEntryId::RuleMode => p.active_source_mode.as_str().to_owned(),
            SettingsEntryId::PrimaryIr => text.text("detail-options-scope-global"),
            _ if self.id == LANE_COVER_ID && mode_resolved => format!(
                "{}: SUDDEN+ {} / HIDDEN+ {} / LIFT {} (/ 1000)",
                text.text("detail-options-saved-amount"),
                p.lane.sudden,
                p.lane.hidden,
                p.lane.lift
            ),
            SettingsEntryId::SuddenEnabled
            | SettingsEntryId::HiddenEnabled
            | SettingsEntryId::LiftEnabled
                if mode_resolved =>
            {
                let amount = match self.setting {
                    SettingsEntryId::SuddenEnabled => p.lane.sudden,
                    SettingsEntryId::HiddenEnabled => p.lane.hidden,
                    _ => p.lane.lift,
                };
                format!("{}: {amount} / 1000", text.text("detail-options-saved-amount"))
            }
            SettingsEntryId::BottomShiftableGauge => format!(
                "GAS: {}",
                match gas {
                    GaugeAutoShiftConfig::Off => "OFF",
                    GaugeAutoShiftConfig::Continue => "CONTINUE",
                    GaugeAutoShiftConfig::HardToGroove => "HARD TO GROOVE",
                    GaugeAutoShiftConfig::BestClear => "BEST CLEAR",
                    GaugeAutoShiftConfig::SelectToUnder => "SELECT TO UNDER",
                }
            ),
            _ => String::new(),
        };
        let reason = if mode_resolved
            && self.kind == DetailValueKind::Enum
            && selected.is_none()
            && reason_key.is_none()
        {
            text.text("detail-options-external-value")
        } else {
            reason_key.map(|key| text.text(key)).unwrap_or_default()
        };
        DetailOptionRow {
            item_id: self.id,
            category_id: self.category,
            scope: if matches!(
                self.setting,
                SettingsEntryId::JudgeAlgorithm
                    | SettingsEntryId::BottomShiftableGauge
                    | SettingsEntryId::GaugeAutoShift
                    | SettingsEntryId::LnModePolicy
                    | SettingsEntryId::RuleMode
            ) {
                p.active_source_mode.as_str().trim_end_matches('K').parse().unwrap_or(-1)
            } else if self.mode_scoped {
                mode.map(|m| m.as_str().trim_end_matches('K').parse().unwrap_or(-1)).unwrap_or(-1)
            } else {
                0
            },
            value,
            value_index: selected.map_or(-1, |index| index as i64),
            choice_count: choices.len() as i64,
            choices: choices.into(),
            kind: self.kind,
            label: text.text(&format!("detail-options-item-{}", self.key)),
            value_label,
            category: text.text(&format!("detail-options-category-{}", self.category)),
            description: text.text(match self.setting {
                _ if self.id == LANE_COVER_ID => "detail-options-lane-cover-description",
                SettingsEntryId::AssistScrollMode => "detail-options-scroll-description",
                SettingsEntryId::AssistLongNoteMode => "detail-options-ln-description",
                SettingsEntryId::AssistMineMode => "detail-options-mine-description",
                _ => match availability {
                    SettingsAvailability::AvailableWithNote { note_key } => note_key,
                    _ => self.setting.description_key(),
                },
            }),
            reason,
            auxiliary,
            status: if !editable {
                text.text("detail-options-status-locked")
            } else if reason_key.is_some() {
                text.text("detail-options-status-inactive")
            } else {
                String::new()
            },
            editable,
            effective: reason_key.is_none(),
        }
    }
}

// A login can change keys and labels without changing the selected index.
pub(crate) fn ir_choices_signature(ir: &IrConfig) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hash = DefaultHasher::new();
    ir.primary_provider.hash(&mut hash);
    for p in &ir.providers {
        (&p.provider_key, p.enabled, p.base_url.is_empty()).hash(&mut hash);
    }
    hash.finish()
}

// The skin exposes eight cells. Keep the selection in view, with clickable
// neighbours on either side, and retain absolute values for delayed clicks.
fn primary_ir_choices(ir: &IrConfig, value: i64, text: &Localizer) -> Vec<DetailOptionChoice> {
    const LIMIT: usize = bmz_render::skin::SKIN_DETAIL_OPTIONS_CHOICES;
    let count = primary_candidates(ir).count() + 1;
    let start = (value.max(0) as usize).saturating_sub(LIMIT / 2).min(count.saturating_sub(LIMIT));
    std::iter::once(None)
        .chain(primary_candidates(ir).map(Some))
        .enumerate()
        .skip(start)
        .take(LIMIT)
        .map(|(index, provider)| {
            let label = if let Some((key, _)) = provider {
                match key {
                    crate::ir::bmz_official::BMZ_IR_PROVIDER => "BMZ IR",
                    crate::ir::bms_ir::BMS_IR_PROVIDER => "BMS-IR",
                    crate::ir::rian_ir::RIAN_IR_PROVIDER => "rianIR",
                    other => other,
                }
                .to_owned()
            } else {
                text.text("profile-ir-unset")
            };
            DetailOptionChoice { value: index as i64, label }
        })
        .collect()
}

/// 編集可否が同じでも、比較ルールの変更で補足が変われば行を作り直す。
pub fn availability_signature(p: &ProfileConfig) -> [SettingsAvailability; CATALOG.len()] {
    std::array::from_fn(|index| CATALOG[index].setting.availability(p))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::AppLocale;
    use bmz_gameplay::rule::RuleMode;

    fn def(id: i64) -> DetailOptionDef {
        DetailOptionDef::by_id(id).unwrap()
    }

    fn profile() -> ProfileConfig {
        let mut p = ProfileConfig::new_default("detail-test", "Test", 0);
        p.ir.providers = (1..=7)
            .map(|i| {
                let mut provider = IrProviderConfig::custom();
                provider.provider_key = format!("server-{i}");
                provider
            })
            .collect();
        p.normalize_play_mode_configs();
        p
    }

    #[test]
    fn catalog_ids_are_unique_and_independent_of_order() {
        assert!(CATALOG.len() > 7);
        assert_eq!(
            CATALOG[..4].iter().map(|item| item.id).collect::<Vec<_>>(),
            [701, 702, 703, LANE_COVER_ID]
        );
        let ids: std::collections::HashSet<_> = CATALOG.iter().map(|item| item.id).collect();
        assert_eq!(ids.len(), CATALOG.len());
        for item in CATALOG {
            assert_eq!(DetailOptionDef::for_setting(item.setting).unwrap().id, item.id);
            let mut p = profile();
            let before = item.value(&p);
            assert!(item.adjust(&mut p, Some(InputKeyMode::K7), 1), "{}", item.key);
            assert_ne!(item.value(&p), before);
            assert!(item.adjust(&mut p, Some(InputKeyMode::K7), -1));
            assert_eq!(item.value(&p), before);
            for _ in 0..item.choices {
                assert!(item.adjust(&mut p, Some(InputKeyMode::K7), 1));
            }
            assert_eq!(item.value(&p), before);
        }
    }

    #[test]
    fn lr2_alone_locks_judge_algorithm_row_but_shows_stored_value() {
        let text = Localizer::new(AppLocale::En);
        let context = DetailContext {
            mode: Some(InputKeyMode::K7),
            gas: GaugeAutoShiftConfig::Off,
            practice: false,
            course: None,
        };
        let mut p = profile();
        p.judge.judge_algorithm = JudgeAlgorithmConfig::Duration;
        p.play.rule_mode = RuleMode::Lr2;
        let item = def(703);
        let row = item.row(&p, context, &text);
        assert!(!row.editable);
        assert!(!row.effective);
        assert_eq!(row.value, 1);
        assert_eq!(row.value_index, 1);
        assert_eq!(row.value_label, "DURATION");
        assert!(!row.reason.is_empty());
        assert!(!item.adjust(&mut p, Some(InputKeyMode::K7), 1));
        assert!(!item.select_choice(&mut p, Some(InputKeyMode::K7), 2));
        assert_eq!(p.judge.judge_algorithm, JudgeAlgorithmConfig::Duration);

        p.play.additional_rules.push(RuleMode::Lr2Oraja);
        let row = item.row(&p, context, &text);
        assert!(row.editable && row.effective);
        assert!(row.status.is_empty() && row.reason.is_empty());
        assert_eq!(row.description, text.text("settings-entry-note-judge-algorithm-lr2"));
        assert!(item.select_choice(&mut p, Some(InputKeyMode::K7), 0));
        assert_eq!(p.judge.judge_algorithm, JudgeAlgorithmConfig::Combo);

        p.play.additional_rules.clear();
        p.play.rule_mode = RuleMode::Lr2Oraja;
        let row = item.row(&p, context, &text);
        assert!(row.editable && row.effective);
        assert!(item.select_choice(&mut p, Some(InputKeyMode::K7), 2));
        assert_eq!(p.judge.judge_algorithm, JudgeAlgorithmConfig::Lowest);
    }

    #[test]
    fn availability_signature_tracks_primary_and_comparison_rules_for_row_cache() {
        let text = Localizer::new(AppLocale::En);
        let context = DetailContext {
            mode: Some(InputKeyMode::K7),
            gas: GaugeAutoShiftConfig::Off,
            practice: false,
            course: None,
        };
        let index = CATALOG.iter().position(|item| item.id == 703).unwrap();
        let item = def(703);
        let mut p = profile();
        p.judge.judge_algorithm = JudgeAlgorithmConfig::Duration;

        p.play.rule_mode = RuleMode::Lr2Oraja;
        let open = availability_signature(&p);
        let open_row = item.row(&p, context, &text);
        assert!(open[index].is_available());
        assert!(open_row.editable && open_row.reason.is_empty());

        p.play.additional_rules.push(RuleMode::Lr2);
        let mixed = availability_signature(&p);
        let mixed_row = item.row(&p, context, &text);
        assert_ne!(open, mixed);
        assert!(mixed[index].is_available());
        assert!(mixed_row.editable && mixed_row.effective && mixed_row.reason.is_empty());
        assert_eq!(mixed_row.description, text.text("settings-entry-note-judge-algorithm-lr2"));
        assert_ne!(open_row.description, mixed_row.description);

        p.play.additional_rules.clear();
        p.play.rule_mode = RuleMode::Lr2;
        let locked = availability_signature(&p);
        let locked_row = item.row(&p, context, &text);
        // 値・カーソル・ロケールが同じでも、キーが変わって行が再構築される。
        assert_ne!(open, locked);
        assert!(!locked[index].is_available());
        assert!(!locked_row.editable);
        assert!(!locked_row.reason.is_empty());
        assert_eq!(open_row.value, locked_row.value);

        p.play.rule_mode = RuleMode::Lr2Oraja;
        assert_eq!(availability_signature(&p), open);
    }

    #[test]
    fn numeric_values_clamp_and_boundaries_are_noops() {
        let kind = DetailValueKind::Number { min: 0, max: 100, step: 5 };
        assert_eq!(stepped_value(kind, 98, 0, 1), 100);
        assert_eq!(stepped_value(kind, 100, 0, 1), 100);
        assert_eq!(stepped_value(kind, 0, 0, -1), 0);
        assert_eq!(stepped_value(kind, 3, 0, -1), 0);
        assert_eq!(stepped_value(kind, 50, 0, 0), 50);
    }

    #[test]
    fn numeric_settings_clamp_save_and_keep_other_key_modes() {
        for setting in [SettingsEntryId::TargetGreenNumber, SettingsEntryId::VisualOffsetMs] {
            let item = DetailOptionDef::for_setting(setting).unwrap();
            let DetailValueKind::Number { min, max, .. } = item.kind else { panic!("numeric") };
            let mut p = profile();
            let original = p.play_mode_config(InputKeyMode::K7);
            p.activate_play_mode(InputKeyMode::K14);
            for bound in [min, max] {
                if setting == SettingsEntryId::TargetGreenNumber {
                    p.lane.target_green_number = bound as u32;
                } else {
                    p.judge.visual_offset_us = bound * 1000;
                }
                p.sync_active_play_mode();
                let direction = if bound == min { -1 } else { 1 };
                assert!(!item.adjust(&mut p, Some(InputKeyMode::K14), direction));
                assert!(item.adjust(&mut p, Some(InputKeyMode::K14), -direction));
                assert_eq!(item.value(&p), bound - i64::from(direction));
                assert_eq!(p.play_mode_config(InputKeyMode::K7), original);
                let saved = toml::to_string(&p).unwrap();
                let mut restored: ProfileConfig = toml::from_str(&saved).unwrap();
                restored.activate_play_mode(InputKeyMode::K14);
                assert_eq!(item.value(&restored), item.value(&p));
            }
        }
    }

    #[test]
    fn lane_cover_combines_toggles_and_preserves_amounts_and_other_modes() {
        let mut p = profile();
        let k7 = p.play_mode_config(InputKeyMode::K7);
        p.activate_play_mode(InputKeyMode::K14);
        p.play.lane_effect = LaneEffectConfig::Off;
        p.lane.sudden = 300;
        p.lane.hidden = 0;
        p.lane.lift = 120;
        p.lane.lift_enabled = false;
        let item = def(LANE_COVER_ID);
        let context = DetailContext {
            mode: Some(InputKeyMode::K14),
            gas: GaugeAutoShiftConfig::Off,
            practice: false,
            course: None,
        };
        let text = Localizer::new(AppLocale::En);
        let labels: Vec<_> =
            item.row(&p, context, &text).choices.iter().map(|c| c.label.clone()).collect();
        assert_eq!(labels, LANE_COVER_CHOICES);
        // Choice index is the bit set 1 = SUDDEN+, 2 = HIDDEN+, 4 = LIFT.
        for index in [1, 2, 3, 4, 5, 6, 7, 0] {
            assert!(item.select_choice(&mut p, Some(InputKeyMode::K14), index));
            assert_eq!(p.play.lane_effect.sudden_enabled(), index & 1 != 0);
            assert_eq!(p.play.lane_effect.hidden_enabled(), index & 2 != 0);
            assert_eq!(p.lane.lift_enabled, index & 4 != 0);
            let row = item.row(&p, context, &text);
            assert_eq!(
                (row.value, row.value_label.as_str()),
                (index as i64, LANE_COVER_CHOICES[index])
            );
        }
        assert!(!item.select_choice(&mut p, Some(InputKeyMode::K14), 0));
        // Stepping cycles through all eight combinations in order.
        for (direction, expected) in
            [(1, 1), (1, 2), (1, 3), (1, 4), (1, 5), (1, 6), (1, 7), (1, 0), (-1, 7)]
        {
            assert!(item.adjust(&mut p, Some(InputKeyMode::K14), direction));
            assert_eq!(item.value(&p), expected);
        }
        assert!(
            item.row(&p, context, &text).auxiliary.contains("SUDDEN+ 300 / HIDDEN+ 0 / LIFT 120")
        );
        assert_eq!((p.lane.sudden, p.lane.hidden, p.lane.lift), (300, 0, 120));
        assert_eq!(p.play_mode_config(InputKeyMode::K7), k7);
        let saved = toml::to_string(&p).unwrap();
        let loaded: ProfileConfig = toml::from_str(&saved).unwrap();
        assert_eq!(
            loaded.play_mode_config(InputKeyMode::K14),
            p.play_mode_config(InputKeyMode::K14)
        );
    }

    #[test]
    fn converted_chart_shows_source_for_scoring_and_input_for_timing() {
        let mut p = profile();
        p.activate_input_mode(InputKeyMode::K9);
        let context = DetailContext {
            mode: Some(InputKeyMode::K9),
            gas: GaugeAutoShiftConfig::Off,
            practice: false,
            course: None,
        };
        let text = Localizer::new(AppLocale::En);
        for (id, scope) in [
            (701, 9),
            (702, 9),
            (703, 7),
            (201, 7),
            (202, 7),
            (401, 7),
            (601, 0),
            (801, 7),
            (802, 0),
        ] {
            assert_eq!(def(id).row(&p, context, &text).scope, scope);
        }
    }

    #[test]
    fn primary_rule_uses_source_even_with_converted_input_and_preserves_comparison_rules() {
        let mut p = profile();
        let before = p.additional_rules_by_mode();
        let rule = def(801);
        p.activate_input_mode(InputKeyMode::K9);
        assert!(rule.select_choice(&mut p, Some(InputKeyMode::K9), 2));
        assert_eq!(p.play.rule_mode, RuleMode::Dx);
        p.activate_play_mode(InputKeyMode::K9);
        assert_eq!(p.play.rule_mode, RuleMode::Beatoraja);
        assert!(rule.select_choice(&mut p, Some(InputKeyMode::K9), 1));
        p.activate_play_mode(InputKeyMode::K14);
        assert_eq!(p.play.rule_mode, RuleMode::Beatoraja);
        assert!(rule.adjust(&mut p, Some(InputKeyMode::K14), -1));
        assert_eq!(p.play.rule_mode, RuleMode::Lr2);
        assert!(!def(703).setting.availability(&p).is_available());
        p.activate_play_mode(InputKeyMode::K9);
        assert_eq!(p.play.rule_mode, RuleMode::Lr2Oraja);
        p.activate_play_mode(InputKeyMode::K7);
        assert_eq!(p.play.rule_mode, RuleMode::Dx);
        assert_eq!(before, p.additional_rules_by_mode());
    }

    #[test]
    fn primary_ir_scrolls_past_eight_cells_and_keeps_roles_and_submission_separate() {
        let mut p = profile();
        p.ir.providers.extend((8..=10).map(|i| {
            let mut provider = IrProviderConfig::custom();
            provider.provider_key = format!("server-{i}");
            provider
        }));
        let ir = def(802);
        let text = Localizer::new(AppLocale::En);
        let context = DetailContext {
            mode: None,
            gas: GaugeAutoShiftConfig::Off,
            practice: false,
            course: None,
        };
        assert!(ir.adjust(&mut p, None, -1));
        let row = ir.row(&p, context, &text);
        assert_eq!((row.value, row.value_index, row.choice_count), (10, 7, 8));
        assert_eq!(row.value_label, "server-10");
        assert_eq!(row.choices[0].value, 3);
        assert!(ir.select_choice(&mut p, None, row.choices[0].value as usize));
        p.activate_play_mode(InputKeyMode::K14);
        assert_eq!(p.ir.primary_provider, "server-3");
        for provider in &p.ir.providers {
            assert_eq!(
                provider.role == IrProviderRoleConfig::Primary,
                provider.provider_key == "server-3"
            );
            assert!(!provider.enabled);
            assert_eq!(provider.send_policy, IrSendPolicyConfig::default());
        }
        assert!(ir.select_choice(&mut p, None, 0));
        assert!(p.ir.primary_provider.is_empty());
        assert!(p.ir.providers.iter().all(|p| p.role == IrProviderRoleConfig::SubmitOnly));
        assert!(!ir.select_choice(&mut p, None, 11));
    }

    #[test]
    fn primary_ir_cycles_unique_keys_and_reports_unusable_targets() {
        let mut p = profile();
        let mut first = IrProviderConfig::custom();
        first.provider_key = "custom".into();
        let mut enabled = first.clone();
        enabled.base_url = "https://example.org".into();
        enabled.enabled = true;
        let mut last = IrProviderConfig::bms_ir();
        last.provider_key = "bms-ir".into();
        p.ir.providers = vec![first, enabled, last];
        let ir = def(802);
        let context = DetailContext {
            mode: None,
            gas: GaugeAutoShiftConfig::Off,
            practice: false,
            course: None,
        };
        let text = Localizer::new(AppLocale::En);
        assert!(ir.adjust(&mut p, None, 1));
        let row = ir.row(&p, context, &text);
        assert_eq!(row.choice_count, 3);
        assert_eq!(row.value_label, "custom");
        assert!(row.effective);
        assert!(primary_candidates(&p.ir).next().unwrap().1.enabled);
        assert!(ir.adjust(&mut p, None, 1));
        assert_eq!(p.ir.primary_provider, "bms-ir");
        let disabled = ir.row(&p, context, &text);
        assert!(disabled.editable && !disabled.effective && !disabled.reason.is_empty());
        let old = ir_choices_signature(&p.ir);
        p.ir.providers[2].enabled = true;
        assert_ne!(old, ir_choices_signature(&p.ir));
        assert!(ir.row(&p, context, &text).effective);
        assert!(ir.adjust(&mut p, None, -1));
        assert_eq!(p.ir.primary_provider, "custom");
        assert!(ir.select_choice(&mut p, None, 2));
        assert_eq!(p.ir.primary_provider, "bms-ir");
    }

    #[test]
    fn primary_ir_handles_unconfigured_and_missing_providers_without_rewriting_on_read() {
        let mut p = profile();
        p.ir = IrConfig::default();
        let ir = def(802);
        assert!(!ir.adjust(&mut p, None, 1));
        p.ir.primary_provider = "missing".into();
        let context = DetailContext {
            mode: None,
            gas: GaugeAutoShiftConfig::Off,
            practice: false,
            course: None,
        };
        let row = ir.row(&p, context, &Localizer::new(AppLocale::En));
        assert_eq!((row.value_index, row.choice_count), (-1, 1));
        assert_eq!(p.ir.primary_provider, "missing");
        assert!(!row.reason.is_empty());
        let signature = ir_choices_signature(&p.ir);
        p.ir.providers[0].provider_key = "bmz".into();
        assert_ne!(signature, ir_choices_signature(&p.ir));
        assert!(ir.adjust(&mut p, None, -1));
        assert_eq!(p.ir.primary_provider, "bmz");
        assert!(ir.adjust(&mut p, None, 1));
        assert!(p.ir.primary_provider.is_empty());
    }

    #[test]
    fn auto_adjust_uses_the_requested_input_mode() {
        let mut p = profile();
        let item = def(701);
        assert!(!item.adjust(&mut p, None, 1));
        assert!(item.adjust(&mut p, Some(InputKeyMode::K9), 1));
        assert_eq!(item.value(&p), 1);
        p.activate_input_mode(InputKeyMode::K7);
        assert_eq!(item.value(&p), 0);
        p.activate_input_mode(InputKeyMode::K9);
        assert_eq!(item.value(&p), 1);
    }

    #[test]
    fn unresolved_mode_locks_only_mode_settings() {
        let mut p = profile();
        let before = p.play_mode_config(InputKeyMode::K7);
        let text = Localizer::new(AppLocale::Ja);
        for item in CATALOG.iter().filter(|item| item.mode_scoped) {
            assert!(!item.adjust(&mut p, None, 1));
            let row = item.row(
                &p,
                DetailContext {
                    mode: None,
                    gas: GaugeAutoShiftConfig::Off,
                    practice: false,
                    course: None,
                },
                &text,
            );
            assert!(!row.editable);
            assert!(!row.reason.is_empty());
            assert_eq!(row.value, -1);
        }
        assert_eq!(p.play_mode_config(InputKeyMode::K7), before);
        assert!(def(201).adjust(&mut p, None, 1));
        let loaded: ProfileConfig = toml::from_str(&toml::to_string(&p).unwrap()).unwrap();
        assert_eq!(loaded.play_mode_config(InputKeyMode::K7), before);
        assert_eq!(loaded.play.bottom_shiftable_gauge, BottomShiftableGaugeConfig::Easy);
    }

    #[test]
    fn gas_bottom_is_editable_while_off_and_conditionally_applies() {
        let mut p = profile();
        let item = def(201);
        assert!(item.adjust(&mut p, None, 1));
        assert_eq!(p.play.bottom_shiftable_gauge, BottomShiftableGaugeConfig::Easy);
        for (gas, effective) in [
            (GaugeAutoShiftConfig::Off, false),
            (GaugeAutoShiftConfig::Continue, false),
            (GaugeAutoShiftConfig::HardToGroove, false),
            (GaugeAutoShiftConfig::BestClear, true),
            (GaugeAutoShiftConfig::SelectToUnder, true),
        ] {
            let row = item.row(
                &p,
                DetailContext { mode: None, gas, practice: false, course: None },
                &Localizer::new(AppLocale::En),
            );
            assert!(row.editable);
            assert_eq!(row.effective, effective);
        }
    }

    #[test]
    fn similarly_named_options_and_external_add_values_stay_distinct() {
        let mut p = profile();
        let ln_mode = p.play.ln_mode_policy;
        DetailOptionDef::for_setting(SettingsEntryId::AssistLongNoteMode)
            .unwrap()
            .adjust(&mut p, None, 1);
        assert_eq!(p.play.ln_mode_policy, ln_mode);
        assert_eq!(p.play.assist.long_note_mode, AssistLongNoteMode::Remove);
        DetailOptionDef::for_setting(SettingsEntryId::Constant).unwrap().adjust(
            &mut p,
            Some(InputKeyMode::K7),
            1,
        );
        assert!(p.lane.constant_enabled);
        assert_eq!(p.play.assist.scroll_mode, AssistScrollMode::Off);
        p.play.assist.scroll_mode = AssistScrollMode::Add;
        let row = DetailOptionDef::for_setting(SettingsEntryId::AssistScrollMode).unwrap().row(
            &p,
            DetailContext {
                mode: None,
                gas: GaugeAutoShiftConfig::Off,
                practice: false,
                course: None,
            },
            &Localizer::new(AppLocale::En),
        );
        assert_eq!(row.value_label, "ADD");
        assert_eq!(row.value_index, -1);
        DetailOptionDef::for_setting(SettingsEntryId::AssistScrollMode)
            .unwrap()
            .adjust(&mut p, None, 1);
        assert_eq!(p.play.assist.scroll_mode, AssistScrollMode::Off);
        DetailOptionDef::for_setting(SettingsEntryId::AssistScrollMode)
            .unwrap()
            .adjust(&mut p, None, -1);
        assert_eq!(p.play.assist.scroll_mode, AssistScrollMode::Remove);
    }

    #[test]
    fn catalog_and_settings_registry_produce_identical_changes() {
        for item in CATALOG {
            let mut panel = profile();
            let mut settings = panel.clone();
            item.adjust(&mut panel, Some(InputKeyMode::K7), 1);
            adjust_settings_value(&mut settings, item.setting, 1);
            settings.sync_active_play_mode();
            assert_eq!(item.value(&panel), item.value(&settings), "{}", item.key);
            assert_eq!(
                panel.play_mode_config(InputKeyMode::K7),
                settings.play_mode_config(InputKeyMode::K7)
            );
        }
    }

    #[test]
    fn detail_choice_labels_and_direct_selection_match_current_values() {
        let text = Localizer::new(AppLocale::Ja);
        let context = DetailContext {
            mode: Some(InputKeyMode::K7),
            gas: GaugeAutoShiftConfig::Off,
            practice: false,
            course: None,
        };
        for item in CATALOG {
            assert!(item.choices as usize <= bmz_render::skin::SKIN_DETAIL_OPTIONS_CHOICES);
            let mut p = profile();
            for index in 0..item.choices as usize {
                item.select_choice(&mut p, context.mode, index);
                let row =
                    item.row(&p, DetailContext { gas: p.play.gauge_auto_shift, ..context }, &text);
                assert_eq!(row.choices.len(), item.choices as usize);
                assert_eq!(row.value_index, index as i64);
                assert_eq!(row.value, row.choices[index].value);
                assert_eq!(row.value_label, row.choices[index].label);
                assert!(!item.select_choice(&mut p, context.mode, index));
            }
            assert!(!item.select_choice(&mut p, context.mode, item.choices as usize));
            assert!(!item.select_choice(&mut p, context.mode, usize::MAX));
        }
        let mut p = profile();
        assert!(!def(LANE_COVER_ID).select_choice(&mut p, None, 1));
        p.play.assist.scroll_mode = AssistScrollMode::Add;
        assert!(
            DetailOptionDef::for_setting(SettingsEntryId::AssistScrollMode)
                .unwrap()
                .select_choice(&mut p, None, 1)
        );
        assert_eq!(p.play.assist.scroll_mode, AssistScrollMode::Remove);
    }

    #[test]
    fn legacy_assist_events_keep_their_fixed_meaning() {
        for (event, id) in
            [(301, 504), (302, 501), (303, 505), (304, 502), (305, 506), (306, 507), (307, 503)]
        {
            let mut panel = profile();
            let mut legacy = panel.clone();
            let item = def(id);
            for _ in 0..2 {
                assert!(legacy.play.assist.toggle_beatoraja_button(event));
                assert!(item.adjust(&mut panel, None, 1));
                assert_eq!(legacy.play.assist, panel.play.assist);
            }
        }
    }

    #[test]
    fn positive_visual_offset_shows_its_sign() {
        let mut p = profile();
        let context = DetailContext {
            mode: Some(InputKeyMode::K7),
            gas: GaugeAutoShiftConfig::Off,
            practice: false,
            course: None,
        };
        for (offset_ms, label) in [(12, "+12 ms"), (0, "0 ms"), (-7, "-7 ms")] {
            p.judge.visual_offset_us = offset_ms * 1000;
            let row = def(702).row(&p, context, &Localizer::new(AppLocale::En));
            assert_eq!(row.value_label, label);
        }
    }

    #[test]
    fn freq_is_a_profile_common_assist_number_with_semitones_and_rate() {
        let item = DetailOptionDef::for_setting(SettingsEntryId::Freq).unwrap();
        assert_eq!((item.id, item.key, item.category), (508, "freq", 5));
        assert_eq!(
            CATALOG.iter().rev().take(3).map(|d| d.id).collect::<Vec<_>>(),
            [802, 801, item.id]
        );
        assert!(!item.mode_scoped);
        assert_eq!(item.effects, DetailEffects::Assist);
        assert_eq!(item.kind, DetailValueKind::Number { min: -12, max: 12, step: 1 });
        let mut p = profile();
        let k7 = p.play_mode_config(InputKeyMode::K7);
        let text = Localizer::new(AppLocale::En);
        let context = DetailContext {
            mode: None,
            gas: GaugeAutoShiftConfig::Off,
            practice: false,
            course: None,
        };
        for (direction, semitones, label) in
            [(1, 1, "+1 (106%)"), (-1, 0, "0 (100%)"), (-1, -1, "-1 (94%)")]
        {
            assert!(item.adjust(&mut p, None, direction));
            assert_eq!(p.play.freq_semitones, semitones);
            let row = item.row(&p, context, &text);
            assert!(row.editable && row.effective);
            assert_eq!(
                (row.scope, row.value, row.value_index, row.value_label.as_str()),
                (0, i64::from(semitones), -1, label)
            );
        }
        for (bound, direction, label) in [(-12, -1, "-12 (50%)"), (12, 1, "+12 (200%)")] {
            p.play.freq_semitones = bound;
            assert!(!item.adjust(&mut p, None, direction));
            assert_eq!(item.row(&p, context, &text).value_label, label);
        }
        assert_eq!(p.play_mode_config(InputKeyMode::K7), k7);
        let loaded: ProfileConfig = toml::from_str(&toml::to_string(&p).unwrap()).unwrap();
        assert_eq!(item.value(&loaded), 12);
    }

    #[test]
    fn freq_set_from_lr2_pitch_slider_moves_by_semitone_and_clamps() {
        let item = DetailOptionDef::for_setting(SettingsEntryId::Freq).unwrap();
        let mut p = profile();
        // Each slider cell is one semitone; writes use the same registry mutation as stepping.
        for (progress, semitones) in
            [(13.0 / 24.0, 1), (12.0 / 24.0, 0), (11.0 / 24.0, -1), (0.0, -12), (1.0, 12)]
        {
            let target = bmz_render::skin::lr2_pitch_slider_semitones(progress);
            assert!(item.set_number(&mut p, None, i64::from(target)), "{progress}");
            assert_eq!(p.play.freq_semitones, semitones);
        }
        // Values past either end stop at -12 / +12.
        assert!(!item.set_number(&mut p, None, 13));
        assert_eq!(p.play.freq_semitones, 12);
        assert!(item.set_number(&mut p, None, -40));
        assert_eq!(p.play.freq_semitones, -12);
        assert!(!item.set_number(&mut p, None, -12));
        // Choice rows are not set as numbers.
        let gauge = DetailOptionDef::for_setting(SettingsEntryId::BottomShiftableGauge).unwrap();
        assert!(!gauge.set_number(&mut p, None, 1));
    }

    #[test]
    fn course_gas_floor_remains_editable_without_claiming_effect() {
        let p = profile();
        let row = def(201).row(
            &p,
            DetailContext {
                mode: Some(InputKeyMode::K7),
                gas: GaugeAutoShiftConfig::BestClear,
                practice: false,
                course: Some(false),
            },
            &Localizer::new(AppLocale::En),
        );
        assert!(row.editable);
        assert!(!row.effective);
        assert!(row.reason.contains("course"));
    }

    #[test]
    fn lr2_course_other_than_dan_has_a_gas_floor() {
        let mut p = profile();
        let effective = |p: &ProfileConfig, dan| {
            def(201)
                .row(
                    p,
                    DetailContext {
                        mode: Some(InputKeyMode::K7),
                        gas: GaugeAutoShiftConfig::BestClear,
                        practice: false,
                        course: Some(dan),
                    },
                    &Localizer::new(AppLocale::En),
                )
                .effective
        };
        p.play.rule_mode = RuleMode::Lr2;
        assert!(effective(&p, false));
        assert!(!effective(&p, true));
        p.play.rule_mode = RuleMode::Lr2Oraja;
        assert!(!effective(&p, false));
    }
}
