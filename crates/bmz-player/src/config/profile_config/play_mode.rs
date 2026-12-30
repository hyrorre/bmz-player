use super::*;
use bmz_core::key_mode::{InputKeyMode, SourceKeyMode};

pub const PLAY_MODE_CONFIG_MODES: [KeyMode; 10] = [
    KeyMode::K4,
    KeyMode::K5,
    KeyMode::K6,
    KeyMode::K7,
    KeyMode::K8,
    KeyMode::K9,
    KeyMode::K10,
    KeyMode::K14,
    KeyMode::K24,
    KeyMode::K48,
];

/// A list can contain several key modes. Capture scoring independently of
/// the selected row so scrolling never changes other rows' scores or lamps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScoreModes {
    Single(RuleMode),
    ByMode([(LnPolicySetting, RuleMode); PLAY_MODE_CONFIG_MODES.len()]),
}

impl From<RuleMode> for ScoreModes {
    fn from(rule: RuleMode) -> Self {
        Self::Single(rule)
    }
}

impl ScoreModes {
    pub fn resolve(
        self,
        mode: Option<KeyMode>,
        fallback: LnPolicySetting,
    ) -> (LnPolicySetting, RuleMode) {
        match self {
            Self::Single(rule) => (fallback, rule),
            Self::ByMode(options) => {
                let index = PLAY_MODE_CONFIG_MODES
                    .iter()
                    .position(|&key| key == mode.unwrap_or(KeyMode::K7))
                    .expect("supported key mode");
                options[index]
            }
        }
    }

    /// The per-mode rule is chosen from the unmodified library metadata.
    pub(crate) fn select_mode(self, source: Option<KeyMode>, lr2_dsc: bool) -> Option<KeyMode> {
        if lr2_dsc && self.resolve(source, LnPolicySetting::AutoLn).1 == RuleMode::Lr2 {
            Some(KeyMode::K9)
        } else {
            source
        }
    }

    pub(crate) fn rules(self) -> Vec<RuleMode> {
        match self {
            Self::Single(rule) => vec![rule],
            Self::ByMode(modes) => {
                let mut rules = Vec::new();
                for (_, rule) in modes {
                    if !rules.contains(&rule) {
                        rules.push(rule);
                    }
                }
                rules
            }
        }
    }
}

impl ProfileConfig {
    /// Unresolved rows use 7K even when the editable mirror follows another chart.
    pub(crate) fn score_modes_with_fallback(&self) -> (LnPolicySetting, ScoreModes) {
        let modes = self.score_modes();
        (modes.resolve(None, self.play.ln_mode_policy).0, modes)
    }

    pub fn score_modes(&self) -> ScoreModes {
        let modes = PLAY_MODE_CONFIG_MODES.map(|mode| {
            let options = self.source_options_for(SourceKeyMode::new(mode));
            (options.ln_mode_policy, options.rule_mode)
        });
        if modes.iter().all(|&pair| pair == modes[0]) {
            ScoreModes::Single(modes[0].1)
        } else {
            ScoreModes::ByMode(modes)
        }
    }

    /// Returns the effective settings for `key_mode`. The active mode is read
    /// from the legacy-compatible editable mirror so unsaved UI changes are
    /// immediately visible to play/session construction.
    ///
    /// ```compile_fail,E0308
    /// use bmz_core::key_mode::PlayKeyModes;
    /// use bmz_player::config::profile_config::ProfileConfig;
    /// fn read_profile(profile: &ProfileConfig, modes: PlayKeyModes) {
    ///     profile.play_mode_config(modes.rule());
    /// }
    /// ```
    pub fn play_mode_config(&self, key_mode: InputKeyMode) -> PlayModeConfig {
        if key_mode != self.active_play_mode && self.cli_play.is_some() {
            let mut effective = self.clone();
            effective.activate_play_mode(key_mode);
            return effective.editable_play_mode_config();
        }
        if key_mode == self.active_play_mode {
            return self.editable_play_mode_config();
        }
        self.play_mode
            .get(key_mode.play_map_key())
            .cloned()
            .unwrap_or_else(|| self.editable_play_mode_config())
    }

    /// Stores the editable mirror and replaces it with `key_mode` settings.
    pub fn activate_play_mode(&mut self, key_mode: InputKeyMode) {
        self.activate_chart_modes(SourceKeyMode::new(key_mode.raw()), key_mode);
    }

    pub fn source_options_for(&self, source: SourceKeyMode) -> SourceOptions {
        if source != self.active_source_mode
            && let Some(options) = self.source_options.get(source.raw().play_map_key())
        {
            let mut result = *options;
            if let Some(cli) = &self.cli_play {
                if cli.0.values.contains_key("gas") {
                    result.gauge_auto_shift = self.play.gauge_auto_shift;
                }
                if cli.0.values.contains_key("gas-bottom") {
                    result.bottom_shiftable_gauge = self.play.bottom_shiftable_gauge;
                }
            }
            return result;
        }
        self.editable_source_options()
    }

    pub(crate) fn additional_rules_for(&self, source: SourceKeyMode) -> AdditionalRules {
        self.source_options_for(source)
            .additional_rules
            .unwrap_or_else(|| AdditionalRules::from_choices(&self.play.additional_rules))
    }

    pub(crate) fn additional_rules_by_mode(
        &self,
    ) -> [AdditionalRules; PLAY_MODE_CONFIG_MODES.len()] {
        PLAY_MODE_CONFIG_MODES.map(|mode| self.additional_rules_for(SourceKeyMode::new(mode)))
    }

    fn editable_source_options(&self) -> SourceOptions {
        SourceOptions {
            rule_mode: self.play.rule_mode,
            additional_rules: Some(AdditionalRules::from_choices(&self.play.additional_rules)),
            judge_algorithm: self.judge.judge_algorithm,
            ln_mode_policy: self.play.ln_mode_policy,
            target: self.play.target,
            gauge_auto_shift: self.play.gauge_auto_shift,
            bottom_shiftable_gauge: self.play.bottom_shiftable_gauge,
        }
    }

    fn apply_source_options(&mut self, options: SourceOptions) {
        self.play.rule_mode = options.rule_mode;
        if let Some(rules) = options.additional_rules {
            self.play.additional_rules.clear();
            self.play.additional_rules.extend(rules.iter());
        }
        self.judge.judge_algorithm = options.judge_algorithm;
        self.play.ln_mode_policy = options.ln_mode_policy;
        self.play.target = options.target;
        self.play.gauge_auto_shift = options.gauge_auto_shift;
        self.play.bottom_shiftable_gauge = options.bottom_shiftable_gauge;
    }

    pub fn activate_input_mode(&mut self, input: InputKeyMode) {
        self.activate_chart_modes(self.active_source_mode, input);
    }

    pub fn activate_chart_modes(&mut self, source: SourceKeyMode, key_mode: InputKeyMode) {
        if key_mode == self.active_play_mode && source == self.active_source_mode {
            return;
        }
        let cli = self.clear_cli_play();
        self.sync_active_play_mode();
        let next = self
            .play_mode
            .get(key_mode.play_map_key())
            .cloned()
            .unwrap_or_else(|| self.editable_play_mode_config());
        self.apply_editable_play_mode_config(&next);
        self.active_play_mode = key_mode;
        self.apply_source_options(self.source_options_for(source));
        self.active_source_mode = source;
        if let Some(cli) = cli {
            self.set_cli_play(cli);
        }
    }

    /// Edits each target's settings through the editable mirror, then restores
    /// the mirror of the chart modes that were active.
    pub(crate) fn edit_mode_settings(
        &mut self,
        targets: impl IntoIterator<Item = KeyMode>,
        mut edit: impl FnMut(KeyMode, &mut Self),
    ) {
        if self.cli_play.is_some() {
            return;
        }
        let source = self.active_source_mode;
        let input = self.active_play_mode;
        for mode in targets {
            self.activate_play_mode(bmz_core::key_mode::PlayKeyModes::from_import(mode).input());
            edit(mode, self);
        }
        self.sync_active_play_mode();
        self.activate_chart_modes(source, input);
    }

    /// Copy from a stable snapshot even if the live chart uses different source and input slots.
    pub(crate) fn copy_mode_settings(
        &mut self,
        from: KeyMode,
        targets: impl IntoIterator<Item = KeyMode>,
        apply: impl Fn(&Self, &mut Self),
    ) {
        if self.cli_play.is_some() {
            return;
        }
        let mut template = self.clone();
        template.activate_play_mode(bmz_core::key_mode::PlayKeyModes::from_import(from).input());
        self.edit_mode_settings(targets.into_iter().filter(|&mode| mode != from), |_, profile| {
            apply(&template, profile)
        });
    }

    /// Copies the editable legacy-compatible fields into the persistent map.
    pub fn sync_active_play_mode(&mut self) {
        let cli = self.clear_cli_play();
        self.source_options.insert(
            self.active_source_mode.raw().play_map_key().to_string(),
            self.editable_source_options(),
        );
        self.play_mode.insert(
            self.active_play_mode.play_map_key().to_string(),
            self.editable_play_mode_config(),
        );
        if let Some(cli) = cli {
            self.set_cli_play(cli);
        }
    }

    /// Migrates old profiles by copying their single set of values to every
    /// supported key mode, then restores the K7 editable mirror.
    pub fn normalize_play_mode_configs(&mut self) {
        let cli = self.clear_cli_play();
        self.lane.hispeed_transition_ms =
            self.lane.hispeed_transition_ms.min(HISPEED_TRANSITION_MS_MAX);
        self.lane.normal_hispeed_level =
            crate::config::play::normalize_normal_hispeed_level(self.lane.normal_hispeed_level);
        self.lane.constant_fade_ms = self.lane.constant_fade_ms.clamp(
            crate::config::play::CONSTANT_FADE_MIN_MS,
            crate::config::play::CONSTANT_FADE_MAX_MS,
        );
        let legacy_options = self.editable_source_options();
        let legacy = self.editable_play_mode_config();
        for config in self.play_mode.values_mut() {
            if config.adjustments.is_none() {
                config.adjustments = legacy.adjustments;
            }
            if config.judge.is_none() {
                config.judge = legacy.judge;
            }
            normalize_play_mode_config(config);
        }
        for key_mode in PLAY_MODE_CONFIG_MODES {
            let options = self
                .source_options
                .entry(key_mode.play_map_key().to_string())
                .or_insert(legacy_options);
            if options.additional_rules.is_none() {
                options.additional_rules = legacy_options.additional_rules;
            }
            self.play_mode
                .entry(key_mode.play_map_key().to_string())
                .or_insert_with(|| legacy.clone());
        }
        self.active_play_mode = InputKeyMode::K7;
        self.active_source_mode = SourceKeyMode::K7;
        self.apply_source_options(self.source_options[KeyMode::K7.play_map_key()]);
        let mode7 = self.play_mode.get(KeyMode::K7.play_map_key()).cloned().unwrap_or(legacy);
        self.apply_editable_play_mode_config(&mode7);
        if let Some(cli) = cli {
            self.set_cli_play(cli);
        }
    }

    pub(crate) fn editable_mode_adjustments(&self) -> ModeAdjustments {
        ModeAdjustments {
            classic_hispeed_step: self.lane.classic_hispeed_step,
            floating_hispeed_step: self.lane.floating_hispeed_step,
            hispeed_change_type: self.lane.hispeed_change_type,
            hispeed_change_ratio: self.lane.hispeed_change_ratio,
            lane_cover_step: self.input.lane_cover_step,
            lane_cover_hold_delay_ms: self.input.lane_cover_hold_delay_ms,
            lane_cover_hold_step: self.input.lane_cover_hold_step,
            lane_cover_wheel_step: self.input.lane_cover_wheel_step,
        }
    }

    pub(crate) fn mode_adjustments(&self, key_mode: InputKeyMode) -> ModeAdjustments {
        self.play_mode_config(key_mode)
            .adjustments
            .unwrap_or_else(|| self.editable_mode_adjustments())
    }

    fn editable_play_mode_config(&self) -> PlayModeConfig {
        PlayModeConfig {
            judge: Some((&self.judge).into()),
            adjustments: Some(self.editable_mode_adjustments()),
            hispeed: self.lane.hispeed,
            base_hispeed: self.lane.base_hispeed,
            floating_policy: self.lane.floating_policy,
            normal_hispeed_level: self.lane.normal_hispeed_level,
            hs_fix: self.play.hs_fix,
            lane_effect: self.play.lane_effect,
            sudden: self.lane.sudden,
            lift: self.lane.lift,
            lift_enabled: self.lane.lift_enabled,
            hispeed_auto_adjust: self.lane.hispeed_auto_adjust,
            hidden: self.lane.hidden,
            target_green_number: self.lane.target_green_number,
            constant_enabled: self.lane.constant_enabled,
            constant_fade_ms: self.lane.constant_fade_ms,
            visual_offset_us: self.judge.visual_offset_us,
        }
    }

    fn apply_editable_play_mode_config(&mut self, config: &PlayModeConfig) {
        if let Some(judge) = config.judge {
            self.judge.input_offset_us = judge.input_offset_us;
            self.judge.visual_offset_auto_adjust = judge.visual_offset_auto_adjust;
            self.judge.auto_adjust_target = judge.auto_adjust_target;
            self.judge.fast_slow_display_scope = judge.fast_slow_display_scope;
            self.judge.fast_slow_display_threshold_ms = judge.fast_slow_display_threshold_ms;
        }
        if let Some(steps) = config.adjustments {
            self.lane.classic_hispeed_step = steps.classic_hispeed_step;
            self.lane.floating_hispeed_step = steps.floating_hispeed_step;
            self.lane.hispeed_change_type = steps.hispeed_change_type;
            self.lane.hispeed_change_ratio = steps.hispeed_change_ratio;
            self.input.lane_cover_step = steps.lane_cover_step;
            self.input.lane_cover_hold_delay_ms = steps.lane_cover_hold_delay_ms;
            self.input.lane_cover_hold_step = steps.lane_cover_hold_step;
            self.input.lane_cover_wheel_step = steps.lane_cover_wheel_step;
        }
        self.lane.hispeed = config.hispeed;
        self.lane.base_hispeed = config.base_hispeed;
        self.lane.floating_policy = config.floating_policy;
        self.lane.normal_hispeed_level = config.normal_hispeed_level;
        self.play.hs_fix = config.hs_fix;
        self.play.lane_effect = config.lane_effect;
        self.lane.sudden = config.sudden;
        self.lane.lift = config.lift;
        self.lane.lift_enabled = config.lift_enabled;
        self.lane.hispeed_auto_adjust = config.hispeed_auto_adjust;
        self.lane.hidden = config.hidden;
        self.lane.target_green_number = config.target_green_number;
        self.lane.constant_enabled = config.constant_enabled;
        self.lane.constant_fade_ms = config.constant_fade_ms;
        self.judge.visual_offset_us = config.visual_offset_us;
    }
}

fn normalize_play_mode_config(config: &mut PlayModeConfig) {
    config.normal_hispeed_level =
        crate::config::play::normalize_normal_hispeed_level(config.normal_hispeed_level);
    config.constant_fade_ms = config.constant_fade_ms.clamp(
        crate::config::play::CONSTANT_FADE_MIN_MS,
        crate::config::play::CONSTANT_FADE_MAX_MS,
    );
}

impl ProfileConfig {
    /// 旧既定 (LIFT有効・量0) の profile を、読込時にLIFT無効へ移行する。
    /// プレイ開始時の0→既定量の補正で判定ラインが上がらないようにするため。
    /// 量は既定値にする。`version` 2 未満の profile だけが対象で、移行後は
    /// `version` を上げる。移行後にプレイ中の調整でLIFTを0にしても無効化しない。
    /// 読込直後、`normalize_play_mode_configs` の後に呼ぶ。変更した場合は true を返す。
    pub fn migrate_enabled_zero_lift(&mut self) -> bool {
        if self.version >= 2 {
            return false;
        }
        self.version = 2;
        fn migrate(lift_enabled: &mut bool, lift: &mut u32) -> bool {
            if *lift_enabled && *lift == 0 {
                *lift_enabled = false;
                *lift = DEFAULT_LANE_COVER_AMOUNT;
                true
            } else {
                false
            }
        }
        let mut changed = migrate(&mut self.lane.lift_enabled, &mut self.lane.lift);
        for config in self.play_mode.values_mut() {
            changed |= migrate(&mut config.lift_enabled, &mut config.lift);
        }
        changed
    }
}

impl ProfileConfig {
    /// プレイ開始時、有効なSUDDEN+・HIDDEN+・LIFTの量が0なら既定量にする。
    /// 0では有効か無効か分かりづらいため。対象は編集中の現在キーモード。
    /// 変更した場合は true を返す。
    pub fn fill_zero_lane_cover_amounts(&mut self) -> bool {
        let mut changed = false;
        if self.play.lane_effect.sudden_enabled() && self.lane.sudden == 0 {
            self.lane.sudden = DEFAULT_LANE_COVER_AMOUNT;
            changed = true;
        }
        if self.play.lane_effect.hidden_enabled() && self.lane.hidden == 0 {
            self.lane.hidden = DEFAULT_LANE_COVER_AMOUNT;
            changed = true;
        }
        if self.lane.lift_enabled && self.lane.lift == 0 {
            self.lane.lift = DEFAULT_LANE_COVER_AMOUNT;
            changed = true;
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edit_mode_settings_changes_only_targets_and_restores_the_mirror() {
        let mut profile = ProfileConfig::new_default("test", "Test", 1);
        profile.normalize_play_mode_configs();
        profile.activate_chart_modes(SourceKeyMode::K7, InputKeyMode::K14);
        profile.judge.input_offset_us = 1_000;
        profile.edit_mode_settings([KeyMode::K5, KeyMode::K9], |_, profile| {
            profile.judge.input_offset_us = -9_000;
        });
        assert_eq!(profile.active_source_mode, SourceKeyMode::K7);
        assert_eq!(profile.active_play_mode, InputKeyMode::K14);
        assert_eq!(profile.judge.input_offset_us, 1_000);
        let offset = |mode| profile.play_mode_config(mode).judge.unwrap().input_offset_us;
        assert_eq!(offset(InputKeyMode::K5), -9_000);
        assert_eq!(offset(InputKeyMode::K9), -9_000);
        assert_eq!(offset(InputKeyMode::K7), 0);

        profile.cli_play = Some(Default::default());
        profile.edit_mode_settings([KeyMode::K7], |_, _| panic!("CLI overrides are not edited"));
    }

    #[test]
    fn manual_rules_migrate_missing_slots_and_keep_explicit_empty_selections() {
        let mut profile = ProfileConfig::new_default("test", "Test", 1);
        profile.play.additional_rules = vec![RuleMode::Dx];
        profile.normalize_play_mode_configs();
        let mut old = toml::Value::try_from(&profile).unwrap();
        for (_, slot) in old["source_options"].as_table_mut().unwrap().iter_mut() {
            slot.as_table_mut().unwrap().remove("additional_rules");
        }
        old["source_options"]["9k"]["rule_mode"] = toml::Value::String("Lr2".into());
        let mut profile: ProfileConfig = old.try_into().unwrap();
        profile.normalize_play_mode_configs();
        for rules in profile.additional_rules_by_mode() {
            assert!(rules.iter().eq([RuleMode::Dx]));
        }
        let before = profile.additional_rules_by_mode();
        profile.activate_play_mode(InputKeyMode::K14);
        profile.play.additional_rules.clear();
        profile.activate_play_mode(InputKeyMode::K7);
        assert_ne!(profile.additional_rules_by_mode(), before);
        assert_eq!(profile.play.additional_rules, [RuleMode::Dx]);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("profile.toml");
        crate::config::save::save_profile_config(&path, &profile).unwrap();
        let mut saved = crate::config::load::load_profile_config(&path).unwrap();
        saved.activate_play_mode(InputKeyMode::K14);
        assert!(saved.play.additional_rules.is_empty());
        saved.activate_play_mode(InputKeyMode::K9);
        assert_eq!(saved.play.rule_mode, RuleMode::Lr2);
        assert_eq!(saved.play.additional_rules, [RuleMode::Dx]);
    }

    #[test]
    fn copying_manual_choices_preserves_primary_rules_and_masked_checks() {
        let mut p = ProfileConfig::new_default("test", "Test", 1);
        p.normalize_play_mode_configs();
        p.activate_play_mode(InputKeyMode::K14);
        p.play.rule_mode = RuleMode::Lr2;
        p.activate_play_mode(InputKeyMode::K9);
        p.play.rule_mode = RuleMode::Dx;
        p.play.additional_rules = vec![RuleMode::Lr2Oraja];
        p.copy_mode_settings(p.active_source_mode.raw(), PLAY_MODE_CONFIG_MODES, |src, dst| {
            dst.play.additional_rules.clone_from(&src.play.additional_rules)
        });
        assert_eq!(p.play.rule_mode, RuleMode::Dx);
        p.activate_play_mode(InputKeyMode::K7);
        assert_eq!(p.play.rule_mode, RuleMode::Beatoraja);
        assert_eq!(p.play.additional_rules, [RuleMode::Lr2Oraja]);
        p.play.additional_rules.push(RuleMode::Dx);
        p.copy_mode_settings(p.active_source_mode.raw(), PLAY_MODE_CONFIG_MODES, |src, dst| {
            dst.play.additional_rules.clone_from(&src.play.additional_rules)
        });
        p.activate_play_mode(InputKeyMode::K14);
        assert_eq!(p.play.rule_mode, RuleMode::Lr2);
        assert_eq!(p.play.additional_rules, [RuleMode::Lr2Oraja, RuleMode::Dx]);
        p.activate_play_mode(InputKeyMode::K9);
        assert_eq!(p.play.rule_mode, RuleMode::Dx);
        p.play.rule_mode = RuleMode::Beatoraja;
        assert_eq!(p.play.additional_rules, [RuleMode::Lr2Oraja, RuleMode::Dx]);
    }

    #[test]
    fn judge_settings_migrate_existing_modes_and_follow_the_input_layout() {
        let mut profile = ProfileConfig::new_default("test", "Test", 1);
        profile.judge.input_offset_us = -3_000;
        profile.judge.visual_offset_auto_adjust = true;
        profile.judge.fast_slow_display_scope = FastSlowDisplayScope::ThresholdMs;
        profile.judge.fast_slow_display_threshold_ms = 17;
        profile
            .play_mode
            .insert("9k".into(), PlayModeConfig { visual_offset_us: 8_000, ..Default::default() });
        let legacy = ModeJudgeConfig::from(&profile.judge);
        let mut profile: ProfileConfig =
            toml::from_str(&toml::to_string(&profile).unwrap()).unwrap();
        profile.normalize_play_mode_configs();
        for mode in PLAY_MODE_CONFIG_MODES {
            assert_eq!(profile.play_mode[mode.play_map_key()].judge, Some(legacy));
        }
        profile.activate_chart_modes(SourceKeyMode::K7, InputKeyMode::K9);
        assert_eq!(profile.judge.visual_offset_us, 8_000);
        profile.judge.input_offset_us = 4_000;
        profile.judge.visual_offset_auto_adjust = false;
        profile.judge.fast_slow_display_scope = FastSlowDisplayScope::Auto;
        profile.judge.fast_slow_display_threshold_ms = 5;
        profile.copy_mode_settings(
            profile.active_play_mode.raw(),
            PLAY_MODE_CONFIG_MODES,
            |src, dst| {
                dst.judge.fast_slow_display_threshold_ms = src.judge.fast_slow_display_threshold_ms
            },
        );
        assert_eq!(profile.active_source_mode, SourceKeyMode::K7);
        assert_eq!(profile.active_play_mode, InputKeyMode::K9);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("profile.toml");
        crate::config::save::save_profile_config(&path, &profile).unwrap();
        let mut saved = crate::config::load::load_profile_config(&path).unwrap();
        assert_eq!(
            ModeJudgeConfig::from(&saved.judge),
            ModeJudgeConfig { fast_slow_display_threshold_ms: 5, ..legacy }
        );
        let offsets =
            crate::config::play::play_offsets_from_profile_for_mode(&saved, InputKeyMode::K9);
        assert_eq!((offsets.input_offset_us, offsets.visual_offset_us), (4_000, 8_000));
        saved.activate_chart_modes(SourceKeyMode::K7, InputKeyMode::K9);
        assert_eq!(saved.judge, profile.judge);
    }

    #[test]
    fn migrate_existing_slots_copy_one_setting_and_round_trip_converted_modes() {
        let mut profile = ProfileConfig::new_default("test", "Test", 1);
        profile.play.rule_mode = RuleMode::Lr2Oraja;
        profile.play.additional_rules.push(RuleMode::Dx);
        profile.play.target = TargetOptionConfig::RankAaa;
        profile.play.gauge_auto_shift = GaugeAutoShiftConfig::Continue;
        profile.play.bottom_shiftable_gauge = BottomShiftableGaugeConfig::Normal;
        profile.play.ln_mode_policy = LnPolicySetting::AutoHcn;
        profile.judge.judge_algorithm = JudgeAlgorithmConfig::Lowest;
        profile.input.lane_cover_hold_delay_ms = 217;
        profile.lane.classic_hispeed_step = 0.15;
        // Profiles before this change already contained distinct lane settings.
        profile
            .play_mode
            .insert("9k".into(), PlayModeConfig { hispeed: 3.75, ..Default::default() });
        let old = toml::to_string(&profile).unwrap();
        let mut profile: ProfileConfig = toml::from_str(&old).unwrap();
        profile.normalize_play_mode_configs();
        for mode in PLAY_MODE_CONFIG_MODES {
            profile.activate_play_mode(bmz_core::key_mode::PlayKeyModes::from_import(mode).input());
            assert_eq!(profile.play.rule_mode, RuleMode::Lr2Oraja);
            assert_eq!(profile.play.target, TargetOptionConfig::RankAaa);
            assert_eq!(profile.play.gauge_auto_shift, GaugeAutoShiftConfig::Continue);
            assert_eq!(profile.play.bottom_shiftable_gauge, BottomShiftableGaugeConfig::Normal);
            assert_eq!(profile.play.ln_mode_policy, LnPolicySetting::AutoHcn);
            assert_eq!(profile.judge.judge_algorithm, JudgeAlgorithmConfig::Lowest);
            assert_eq!(profile.input.lane_cover_hold_delay_ms, 217);
            assert_eq!(profile.lane.classic_hispeed_step, 0.15);
        }
        profile.activate_play_mode(InputKeyMode::K9);
        assert_eq!(profile.lane.hispeed, 3.75);
        profile.play.rule_mode = RuleMode::Dx;
        profile.play.ln_mode_policy = LnPolicySetting::ForceCn;
        profile.judge.judge_algorithm = JudgeAlgorithmConfig::Duration;
        profile.input.lane_cover_hold_delay_ms = 512;
        profile.lane.classic_hispeed_step = 0.4;
        profile.play.target = TargetOptionConfig::Max;
        profile.copy_mode_settings(
            profile.active_source_mode.raw(),
            PLAY_MODE_CONFIG_MODES,
            |src, dst| dst.play.target = src.play.target,
        );
        profile.play.target = TargetOptionConfig::RankA;
        profile.activate_chart_modes(SourceKeyMode::K7, InputKeyMode::K9);
        assert_eq!(profile.play.rule_mode, RuleMode::Lr2Oraja);
        assert_eq!(profile.play.target, TargetOptionConfig::Max);
        assert_eq!(profile.input.lane_cover_hold_delay_ms, 512);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("profile.toml");
        crate::config::save::save_profile_config(&path, &profile).unwrap();
        let mut saved = crate::config::load::load_profile_config(&path).unwrap();
        assert_eq!(saved.input.lane_cover_hold_delay_ms, 217);
        assert_eq!(saved.lane.classic_hispeed_step, 0.15);
        assert_eq!(saved.play.rule_mode, RuleMode::Lr2Oraja);
        assert_eq!(saved.play.additional_rules, [RuleMode::Dx]);
        saved.activate_play_mode(InputKeyMode::K9);
        assert_eq!(saved.play.rule_mode, RuleMode::Dx);
        assert_eq!(saved.play.ln_mode_policy, LnPolicySetting::ForceCn);
        assert_eq!(saved.play.target, TargetOptionConfig::RankA);
        assert_eq!(saved.judge.judge_algorithm, JudgeAlgorithmConfig::Duration);
        assert_eq!(saved.input.lane_cover_hold_delay_ms, 512);
        assert_eq!(saved.lane.classic_hispeed_step, 0.4);
        saved.activate_play_mode(InputKeyMode::K48);
        assert_eq!(saved.play.target, TargetOptionConfig::Max);
        assert_eq!(saved.play.rule_mode, RuleMode::Lr2Oraja);
    }

    #[test]
    fn legacy_play_settings_are_copied_to_every_key_mode() {
        let mut profile = ProfileConfig::new_default("default", "Default", 1);
        profile.lane.hispeed = 3.25;
        profile.lane.base_hispeed = BaseHispeedConfig::Normal;
        profile.lane.floating_policy = FloatingPolicyConfig::Locked;
        profile.play.hs_fix = HsFixConfig::MainBpm;
        profile.play.lane_effect = LaneEffectConfig::HiddenSudden;
        profile.lane.sudden = 420;
        profile.lane.hidden = 120;
        profile.lane.lift = 180;
        profile.lane.lift_enabled = true;
        profile.lane.hispeed_auto_adjust = true;
        profile.lane.target_green_number = 275;
        profile.judge.visual_offset_us = -7_000;

        profile.normalize_play_mode_configs();

        assert_eq!(profile.play_mode.len(), PLAY_MODE_CONFIG_MODES.len());
        let expected = profile.play_mode_config(InputKeyMode::K7);
        for key_mode in PLAY_MODE_CONFIG_MODES {
            assert_eq!(
                profile.play_mode_config(
                    bmz_core::key_mode::PlayKeyModes::from_import(key_mode).input()
                ),
                expected,
                "{}",
                key_mode.as_str()
            );
        }
    }

    #[test]
    fn switching_key_modes_preserves_independent_play_settings() {
        let mut profile = ProfileConfig::new_default("default", "Default", 1);
        profile.normalize_play_mode_configs();

        profile.lane.hispeed = 2.75;
        profile.lane.target_green_number = 290;
        profile.lane.sudden = 350;
        profile.play.lane_effect = LaneEffectConfig::Sudden;
        profile.play.hs_fix = HsFixConfig::StartBpm;
        profile.judge.visual_offset_us = 4_000;

        profile.activate_play_mode(InputKeyMode::K14);
        profile.lane.hispeed = 4.25;
        profile.lane.target_green_number = 240;
        profile.lane.sudden = 610;
        profile.lane.hidden = 210;
        profile.lane.lift = 90;
        profile.lane.lift_enabled = true;
        profile.play.lane_effect = LaneEffectConfig::HiddenSudden;
        profile.play.hs_fix = HsFixConfig::MaxBpm;
        profile.judge.visual_offset_us = -11_000;

        profile.activate_play_mode(InputKeyMode::K7);
        assert_eq!(profile.lane.hispeed, 2.75);
        assert_eq!(profile.lane.target_green_number, 290);
        assert_eq!(profile.lane.sudden, 350);
        assert_eq!(profile.play.lane_effect, LaneEffectConfig::Sudden);
        assert_eq!(profile.play.hs_fix, HsFixConfig::StartBpm);
        assert_eq!(profile.judge.visual_offset_us, 4_000);

        profile.activate_play_mode(InputKeyMode::K14);
        assert_eq!(profile.lane.hispeed, 4.25);
        assert_eq!(profile.lane.target_green_number, 240);
        assert_eq!(profile.lane.sudden, 610);
        assert_eq!(profile.lane.hidden, 210);
        assert_eq!(profile.lane.lift, 90);
        assert!(profile.lane.lift_enabled);
        assert_eq!(profile.play.lane_effect, LaneEffectConfig::HiddenSudden);
        assert_eq!(profile.play.hs_fix, HsFixConfig::MaxBpm);
        assert_eq!(profile.judge.visual_offset_us, -11_000);
    }

    #[test]
    fn legacy_note_display_duration_is_ignored_and_not_serialized() {
        let profile = ProfileConfig::new_default("default", "Default", 1);
        let serialized = toml::to_string(&profile).expect("serialize profile");
        let legacy = serialized.replace(
            "floating_target_green = 300",
            "floating_target_green = 300\nnote_display_duration_ms = 497",
        );
        assert_ne!(legacy, serialized, "green number must be present in serialized profile");

        let loaded: ProfileConfig = toml::from_str(&legacy).expect("load legacy duration field");

        assert_eq!(loaded.lane.target_green_number, 300);
        for key_mode in PLAY_MODE_CONFIG_MODES {
            assert_eq!(
                loaded
                    .play_mode_config(
                        bmz_core::key_mode::PlayKeyModes::from_import(key_mode).input()
                    )
                    .target_green_number,
                300
            );
        }
        assert!(
            !toml::to_string(&loaded)
                .expect("serialize migrated profile")
                .contains("note_display_duration_ms")
        );
    }
}
