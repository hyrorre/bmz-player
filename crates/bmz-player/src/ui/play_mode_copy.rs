use super::*;
use crate::config::profile_config::PLAY_MODE_CONFIG_MODES;
use std::collections::HashSet;

struct Item {
    label: &'static str,
    copy: fn(&ProfileConfig, &mut ProfileConfig),
}

macro_rules! item {
    ($label:literal, $group:ident.$field:ident) => {
        Item { label: $label, copy: |from, to| to.$group.$field = from.$group.$field }
    };
}

// Store each setting once, including settings currently hidden by another choice.
const GROUPS: &[(&str, &[Item])] = &[
    (
        "profile-mode-scoring",
        &[
            item!("profile-play-rule", play.rule_mode),
            Item {
                label: "profile-play-score-rules",
                copy: |from, to| to.play.additional_rules.clone_from(&from.play.additional_rules),
            },
            item!("profile-judge-algorithm", judge.judge_algorithm),
            item!("profile-play-ln-mode", play.ln_mode_policy),
            item!("profile-play-gauge-auto-shift", play.gauge_auto_shift),
            item!("profile-play-gas-floor", play.bottom_shiftable_gauge),
            item!("profile-play-target", play.target),
        ],
    ),
    (
        "profile-judge-title",
        &[
            item!("profile-judge-input-offset", judge.input_offset_us),
            item!("profile-judge-visual-offset", judge.visual_offset_us),
            item!("profile-judge-auto-adjust", judge.visual_offset_auto_adjust),
            item!("profile-judge-auto-adjust-target", judge.auto_adjust_target),
            item!("profile-fast-slow-mode", judge.fast_slow_display_scope),
            item!("profile-fast-slow-threshold", judge.fast_slow_display_threshold_ms),
        ],
    ),
    (
        "profile-display-title",
        &[
            item!("profile-mode-hs-fix", play.hs_fix),
            Item {
                label: "profile-display-hispeed-mode",
                copy: |from, to| to.lane.set_hispeed_config(from.lane.hispeed_config()),
            },
            item!("profile-display-normal-hispeed", lane.normal_hispeed_level),
            item!("profile-display-hispeed", lane.hispeed),
            item!("profile-display-classic-hispeed-step", lane.classic_hispeed_step),
            item!("profile-display-floating-hispeed-step", lane.floating_hispeed_step),
            item!("profile-display-hispeed-change-type", lane.hispeed_change_type),
            item!("profile-display-hispeed-change-ratio", lane.hispeed_change_ratio),
            item!("profile-display-auto-adjust-hispeed", lane.hispeed_auto_adjust),
            item!("profile-mode-green-duration", lane.target_green_number),
            Item {
                label: "profile-display-sudden-enabled",
                copy: |from, to| {
                    to.play.lane_effect = to
                        .play
                        .lane_effect
                        .with_sudden_enabled(from.play.lane_effect.sudden_enabled())
                },
            },
            item!("profile-mode-sudden", lane.sudden),
            item!("profile-display-lift-enabled", lane.lift_enabled),
            item!("profile-mode-lift", lane.lift),
            Item {
                label: "profile-display-hidden-enabled",
                copy: |from, to| {
                    to.play.lane_effect = to
                        .play
                        .lane_effect
                        .with_hidden_enabled(from.play.lane_effect.hidden_enabled())
                },
            },
            item!("profile-mode-hidden", lane.hidden),
            item!("profile-display-constant", lane.constant_enabled),
            item!("profile-display-constant-fade", lane.constant_fade_ms),
            item!("profile-mode-cover-0", input.lane_cover_step),
            item!("profile-mode-cover-1", input.lane_cover_hold_delay_ms),
            item!("profile-mode-cover-2", input.lane_cover_hold_step),
            item!("profile-mode-cover-3", input.lane_cover_wheel_step),
        ],
    ),
];

fn items() -> impl Iterator<Item = &'static Item> + Clone {
    GROUPS.iter().flat_map(|(_, items)| items.iter())
}

#[derive(Clone)]
pub(super) struct ModeCopy {
    source: KeyMode,
    targets: HashSet<KeyMode>,
    fields: HashSet<&'static str>,
}

impl ModeCopy {
    pub(super) fn new(source: KeyMode) -> Self {
        Self {
            source,
            targets: PLAY_MODE_CONFIG_MODES.into_iter().filter(|&key| key != source).collect(),
            fields: HashSet::new(),
        }
    }

    fn ready(&self) -> bool {
        !self.targets.is_empty() && !self.fields.is_empty()
    }

    fn apply(&self, profile: &mut ProfileConfig) {
        if !self.ready() {
            return;
        }
        let targets = PLAY_MODE_CONFIG_MODES.into_iter().filter(|key| self.targets.contains(key));
        profile.copy_mode_settings(self.source, targets, |from, to| {
            for item in items().filter(|item| self.fields.contains(item.label)) {
                (item.copy)(from, to);
            }
            // A partial copy must leave the other edge of the play area untouched.
            use crate::config::play::lane_unit_max_for_other;
            match (
                self.fields.contains("profile-mode-sudden"),
                self.fields.contains("profile-mode-lift"),
            ) {
                (true, false) => {
                    to.lane.sudden = to.lane.sudden.min(lane_unit_max_for_other(to.lane.lift))
                }
                (false, true) => {
                    to.lane.lift = to.lane.lift.min(lane_unit_max_for_other(to.lane.sudden))
                }
                _ => {}
            }
        });
    }

    /// True while the dialog should stay open.
    pub(super) fn show(
        &mut self,
        ctx: &egui::Context,
        profile: &mut ProfileConfig,
        text: Localizer,
    ) -> bool {
        let mut confirm = false;
        let mut cancel = false;
        let response = egui::Modal::new(egui::Id::new("copy_play_mode")).show(ctx, |ui| {
            let screen = ctx.content_rect().size();
            ui.set_width((screen.x - 48.0).clamp(200.0, 480.0));
            ui.heading(tr!(text, "profile-mode-copy-title", "mode" => self.source.as_str()));
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.strong(tr!(text, "profile-mode-targets"));
                select_group(
                    ui,
                    tr!(text, "profile-mode-all"),
                    &mut self.targets,
                    PLAY_MODE_CONFIG_MODES.into_iter().filter(|&mode| mode != self.source),
                );
            });
            ui.horizontal_wrapped(|ui| {
                for mode in PLAY_MODE_CONFIG_MODES {
                    if mode != self.source {
                        select_group(ui, mode.as_str(), &mut self.targets, [mode].into_iter());
                    }
                }
            });
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                ui.strong(tr!(text, "profile-mode-fields"));
                select_group(
                    ui,
                    tr!(text, "profile-mode-all"),
                    &mut self.fields,
                    items().map(|item| item.label),
                );
            });
            egui::ScrollArea::vertical()
                .id_salt("copy_fields")
                .max_height((screen.y - 270.0).clamp(80.0, 360.0))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    for &(title, group) in GROUPS {
                        let id = ui.make_persistent_id(title);
                        egui::collapsing_header::CollapsingState::load_with_default_open(
                            ui.ctx(),
                            id,
                            title == "profile-mode-scoring",
                        )
                        .show_header(ui, |ui| {
                            select_group(
                                ui,
                                egui::RichText::new(text.text(title)).strong(),
                                &mut self.fields,
                                group.iter().map(|item| item.label),
                            );
                        })
                        .body(|ui| {
                            for item in group {
                                select_group(
                                    ui,
                                    text.text(item.label),
                                    &mut self.fields,
                                    [item.label].into_iter(),
                                );
                            }
                        });
                    }
                });
            ui.separator();
            ui.small(tr!(text, "profile-mode-copy-note"));
            ui.horizontal_wrapped(|ui| {
                cancel = ui.button(tr!(text, "common-cancel")).clicked();
                let label =
                    tr!(text, "profile-mode-confirm", "count" => self.fields.len().to_string());
                confirm = ui.add_enabled(self.ready(), egui::Button::new(label)).clicked();
            });
        });
        if cancel || response.should_close() {
            return false;
        }
        if confirm {
            self.apply(profile);
            return false;
        }
        true
    }
}

pub(super) fn select_group<T: Eq + std::hash::Hash>(
    ui: &mut egui::Ui,
    label: impl Into<egui::WidgetText>,
    selected: &mut HashSet<T>,
    keys: impl Iterator<Item = T> + Clone,
) {
    let mut all = keys.clone().all(|key| selected.contains(&key));
    let partial = !all && keys.clone().any(|key| selected.contains(&key));
    if ui.add(egui::Checkbox::new(&mut all, label.into()).indeterminate(partial)).changed() {
        if all {
            selected.extend(keys);
        } else {
            for key in keys {
                selected.remove(&key);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::profile_config::LaneEffectConfig;
    use bmz_core::key_mode::{InputKeyMode, SourceKeyMode};

    #[test]
    fn empty_selection_never_writes_and_catalog_labels_are_unique_and_translated() {
        let mut profile = ProfileConfig::new_default("test", "Test", 1);
        profile.normalize_play_mode_configs();
        let before = profile.clone();
        let mut copy = ModeCopy::new(KeyMode::K9);
        assert!(!copy.targets.contains(&KeyMode::K9));
        assert_eq!(copy.targets.len(), PLAY_MODE_CONFIG_MODES.len() - 1);
        assert!(!copy.ready());
        copy.apply(&mut profile);
        assert!(before.persisted_eq(&profile));
        copy.targets.clear();
        for item in items() {
            assert!(copy.fields.insert(item.label));
            for locale in AppLocale::SUPPORTED {
                assert_ne!(Localizer::new(locale).text(item.label), item.label);
            }
        }
        assert!(!copy.ready());
        copy.apply(&mut profile);
        assert!(before.persisted_eq(&profile));
    }

    #[test]
    fn selective_copy_preserves_other_settings_and_restores_converted_chart() {
        let mut p = ProfileConfig::new_default("test", "Test", 1);
        p.normalize_play_mode_configs();
        p.activate_play_mode(InputKeyMode::K14);
        p.play.rule_mode = RuleMode::Lr2;
        p.play.lane_effect = LaneEffectConfig::Hidden;
        p.lane.lift = 650;
        p.activate_play_mode(InputKeyMode::K7);
        p.play.rule_mode = RuleMode::Dx;
        p.play.additional_rules = vec![RuleMode::Lr2Oraja];
        p.play.lane_effect = LaneEffectConfig::Sudden;
        p.lane.sudden = 550;
        p.judge.input_offset_us = -12_000;
        p.activate_input_mode(InputKeyMode::K9);
        p.judge.input_offset_us = 6_000;
        let untouched = p.play_mode_config(InputKeyMode::K5);
        let mut copy = ModeCopy::new(KeyMode::K7);
        copy.targets = HashSet::from([KeyMode::K9, KeyMode::K14]);
        copy.fields = HashSet::from([
            "profile-play-score-rules",
            "profile-judge-input-offset",
            "profile-display-sudden-enabled",
            "profile-mode-sudden",
        ]);
        copy.apply(&mut p);
        assert_eq!(p.active_source_mode, SourceKeyMode::K7);
        assert_eq!(p.active_play_mode, InputKeyMode::K9);
        assert_eq!(p.play.rule_mode, RuleMode::Dx);
        assert_eq!(p.judge.input_offset_us, -12_000);
        assert_eq!(p.lane.sudden, 550);
        assert_eq!(p.play_mode_config(InputKeyMode::K5), untouched);
        p.activate_play_mode(InputKeyMode::K14);
        assert_eq!(p.play.rule_mode, RuleMode::Lr2);
        assert_eq!(p.play.additional_rules, [RuleMode::Lr2Oraja]);
        assert_eq!(p.play.lane_effect, LaneEffectConfig::HiddenSudden);
        assert_eq!((p.lane.lift, p.lane.sudden), (650, 350));
        assert_eq!(p.judge.input_offset_us, -12_000);
        p.activate_play_mode(InputKeyMode::K7);
        assert_eq!(p.lane.sudden, 550);
    }

    #[test]
    fn the_adjusted_value_can_be_copied() {
        use crate::config::profile_config::AutoAdjustTarget;

        let mut p = ProfileConfig::new_default("test", "Test", 1);
        p.normalize_play_mode_configs();
        p.judge.auto_adjust_target = AutoAdjustTarget::Input;
        p.sync_active_play_mode();
        let mut copy = ModeCopy::new(KeyMode::K7);
        copy.targets = HashSet::from([KeyMode::K14]);
        copy.fields = HashSet::from(["profile-judge-auto-adjust-target"]);
        copy.apply(&mut p);
        p.activate_play_mode(InputKeyMode::K14);
        assert_eq!(p.judge.auto_adjust_target, AutoAdjustTarget::Input);
    }

    #[test]
    fn copy_all_includes_hidden_fields_and_round_trips() {
        let mut p = ProfileConfig::new_default("test", "Test", 1);
        p.normalize_play_mode_configs();
        p.activate_play_mode(InputKeyMode::K9);
        p.lane.set_hispeed_config(HispeedConfigPreset::Normal);
        p.lane.target_green_number = 314;
        p.lane.hispeed = 3.25;
        p.lane.lift = 200;
        p.lane.sudden = 400;
        p.lane.lift_enabled = true;
        p.play.lane_effect = LaneEffectConfig::HiddenSudden;
        p.judge.fast_slow_display_threshold_ms = 13;
        p.play.rule_mode = RuleMode::Lr2;
        p.play.additional_rules = vec![RuleMode::Dx];
        p.input.lane_cover_hold_delay_ms = 232;
        let mut copy = ModeCopy::new(KeyMode::K9);
        copy.fields.extend(items().map(|item| item.label));
        copy.apply(&mut p);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("profile.toml");
        crate::config::save::save_profile_config(&path, &p).unwrap();
        let saved = crate::config::load::load_profile_config(&path).unwrap();
        for mode in PLAY_MODE_CONFIG_MODES {
            assert_eq!(
                saved.source_options_for(SourceKeyMode::new(mode)),
                p.source_options_for(SourceKeyMode::K9)
            );
            assert_eq!(
                saved.play_mode_config(bmz_core::key_mode::PlayKeyModes::from_import(mode).input()),
                p.play_mode_config(InputKeyMode::K9)
            );
        }
    }
}
