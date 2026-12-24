use super::*;
use crate::config::profile_config::{
    LANE_COVER_HOLD_DELAY_MS_MAX, LANE_COVER_HOLD_STEP_MAX, LANE_COVER_HOLD_STEP_MIN,
    LANE_COVER_STEP_MAX, LANE_COVER_STEP_MIN, LANE_COVER_WHEEL_STEP_MAX, LANE_COVER_WHEEL_STEP_MIN,
};
use bmz_core::key_mode::PlayKeyModes;

fn copy_button(
    ui: &mut egui::Ui,
    profile: &mut ProfileConfig,
    copy: Option<Localizer>,
    apply: impl FnOnce(&mut ProfileConfig),
) {
    if let Some(text) = copy
        && profile.cli_play.is_none()
    {
        ui.menu_button(tr!(text, "profile-mode-copy"), |ui| {
            if ui.button(tr!(text, "profile-mode-confirm")).clicked() {
                apply(profile);
                ui.close();
            }
        });
    }
}

fn mode_row<T: Clone>(
    ui: &mut egui::Ui,
    profile: &mut ProfileConfig,
    copy: Option<Localizer>,
    field: fn(&mut ProfileConfig) -> &mut T,
    edit: impl FnOnce(&mut egui::Ui, &mut ProfileConfig),
) {
    ui.horizontal_wrapped(|ui| {
        edit(ui, profile);
        copy_button(ui, profile, copy, |p| p.copy_mode_field(field));
    });
}

fn mode_section_heading(ui: &mut egui::Ui, label: String) {
    ui.add_space(6.0);
    ui.separator();
    ui.add_space(4.0);
    ui.strong(label);
}

pub(in crate::ui::profile_panel) fn build_mode_section(
    ui: &mut egui::Ui,
    section: &mut ProfileSectionContext<'_>,
) {
    let profile = &mut *section.profile;
    let text = section.text;
    SettingsSection::new(SettingsPage::Play, tr!(text, "profile-mode-title"))
        .scope(tr!(text, "settings-scope-profile"))
        .id_salt("profile_modes")
        .show(ui, |ui| {
            mode_editor(ui, profile, text, section.unrestricted);
        });
}

fn mode_editor(
    ui: &mut egui::Ui,
    profile: &mut ProfileConfig,
    text: Localizer,
    unrestricted: bool,
) {
    let copy = unrestricted.then_some(text);
    let source = profile.active_source_mode;
    let input = profile.active_play_mode;
    let mut mode = source.raw();
    if unrestricted {
        mode = PlayModeTab::show(ui, &profile.id, mode);
        profile.activate_play_mode(PlayKeyModes::from_import(mode).input());
    }
    ui.push_id(mode, |ui| {
        ui.add_enabled_ui(unrestricted, |ui| {
            mode_row(
                ui,
                profile,
                copy,
                |p| &mut p.play.rule_mode,
                |ui, profile| {
                    egui::ComboBox::new("profile_rule", tr!(text, "profile-play-rule"))
                        .selected_text(profile.play.rule_mode.display_name())
                        .show_ui(ui, |ui| {
                            for rule in RuleMode::ALL.into_iter().chain([RuleMode::Lr2]) {
                                ui.selectable_value(
                                    &mut profile.play.rule_mode,
                                    rule,
                                    rule.display_name(),
                                );
                            }
                        });
                },
            );

            if profile.play.rule_mode != RuleMode::Lr2 {
                mode_row(
                    ui,
                    profile,
                    copy,
                    |p| &mut p.play.additional_rules,
                    |ui, profile| super::play::scoring_rules(ui, &mut profile.play, text),
                );
            }
            ui.add_enabled_ui(profile.play.rule_mode != RuleMode::Lr2, |ui| {
                mode_row(
                    ui,
                    profile,
                    copy,
                    |p| &mut p.judge.judge_algorithm,
                    |ui, profile| super::core::judge_algorithm_row(ui, profile, text),
                );
            });
            mode_row(
                ui,
                profile,
                copy,
                |p| &mut p.play.ln_mode_policy,
                |ui, profile| {
                    egui::ComboBox::new("profile_ln_mode", tr!(text, "profile-play-ln-mode"))
                        .selected_text(profile.play.ln_mode_policy.display_label())
                        .show_ui(ui, |ui| {
                            for value in LnPolicySetting::ORDER {
                                ui.selectable_value(
                                    &mut profile.play.ln_mode_policy,
                                    value,
                                    value.display_label(),
                                );
                            }
                        });
                },
            );

            mode_row(
                ui,
                profile,
                copy,
                |p| &mut p.play.gauge_auto_shift,
                |ui, profile| {
                    ui.horizontal_wrapped(|ui| {
                        let label = tr!(text, "profile-play-gauge-auto-shift");
                        egui::ComboBox::new("profile_gauge_auto_shift", &label)
                            .selected_text(gauge_auto_shift_label(profile.play.gauge_auto_shift))
                            .show_ui(ui, |ui| {
                                for (value, label) in [
                                    (GaugeAutoShiftConfig::Off, "OFF"),
                                    (GaugeAutoShiftConfig::Continue, "CONTINUE"),
                                    (GaugeAutoShiftConfig::HardToGroove, "HARD->GROOVE"),
                                    (GaugeAutoShiftConfig::BestClear, "BEST CLEAR"),
                                    (GaugeAutoShiftConfig::SelectToUnder, "SELECT UNDER"),
                                ] {
                                    ui.selectable_value(
                                        &mut profile.play.gauge_auto_shift,
                                        value,
                                        label,
                                    );
                                }
                            });
                        setting_help(
                            ui,
                            text,
                            &label,
                            "settings-entry-description-gauge-auto-shift",
                        );
                    });
                },
            );

            mode_row(
                ui,
                profile,
                copy,
                |p| &mut p.play.bottom_shiftable_gauge,
                |ui, profile| {
                    egui::ComboBox::new("profile_gas_floor", tr!(text, "profile-play-gas-floor"))
                        .selected_text(bottom_shiftable_gauge_label(
                            profile.play.bottom_shiftable_gauge,
                        ))
                        .show_ui(ui, |ui| {
                            for (value, label) in [
                                (BottomShiftableGaugeConfig::AssistEasy, "ASSIST EASY"),
                                (BottomShiftableGaugeConfig::Easy, "EASY"),
                                (BottomShiftableGaugeConfig::Normal, "NORMAL"),
                            ] {
                                ui.selectable_value(
                                    &mut profile.play.bottom_shiftable_gauge,
                                    value,
                                    label,
                                );
                            }
                        });
                },
            );

            mode_row(
                ui,
                profile,
                copy,
                |p| &mut p.play.target,
                |ui, profile| {
                    egui::ComboBox::new("profile_target", tr!(text, "profile-play-target"))
                        .selected_text(target_label(profile.play.target))
                        .show_ui(ui, |ui| {
                            for (value, label) in [
                                (TargetOptionConfig::None, "NONE"),
                                (TargetOptionConfig::RankA, "RANK_A"),
                                (TargetOptionConfig::RankAaMinus, "RANK_AA-"),
                                (TargetOptionConfig::RankAa, "RANK_AA"),
                                (TargetOptionConfig::RankAaaMinus, "RANK_AAA-"),
                                (TargetOptionConfig::RankAaa, "RANK_AAA"),
                                (TargetOptionConfig::RankMaxMinus, "RANK_MAX-"),
                                (TargetOptionConfig::Max, "MAX"),
                                (TargetOptionConfig::RankNext, "RANK_NEXT"),
                                (TargetOptionConfig::IrTop, "IR_TOP"),
                                (TargetOptionConfig::IrNext, "IR_NEXT"),
                                (TargetOptionConfig::RivalTop, "RIVAL TOP"),
                                (TargetOptionConfig::RivalNext, "RIVAL NEXT"),
                            ] {
                                ui.selectable_value(&mut profile.play.target, value, label);
                            }
                        });
                },
            );
        });
        mode_section_heading(ui, tr!(text, "profile-judge-title"));
        judge_settings(ui, profile, text, copy);
        mode_section_heading(ui, tr!(text, "profile-display-title"));
        ui.add_enabled_ui(unrestricted, |ui| {
            mode_row(
                ui,
                profile,
                copy,
                |p| &mut p.play.hs_fix,
                |ui, profile| {
                    egui::ComboBox::from_label("HS-FIX")
                        .selected_text(hs_fix_label(profile.play.hs_fix))
                        .show_ui(ui, |ui| {
                            for (value, label) in [
                                (HsFixConfig::Off, "OFF"),
                                (HsFixConfig::StartBpm, "START BPM"),
                                (HsFixConfig::MaxBpm, "MAX BPM"),
                                (HsFixConfig::MainBpm, "MAIN BPM"),
                                (HsFixConfig::MinBpm, "MIN BPM"),
                            ] {
                                ui.selectable_value(&mut profile.play.hs_fix, value, label);
                            }
                        });
                },
            );
        });
        lane_settings(ui, profile, text, copy);
        ui.add_enabled_ui(unrestricted, |ui| {
            cover_steps(ui, profile, text);
        });
    });
    profile.activate_chart_modes(source, input);
}

fn judge_settings(
    ui: &mut egui::Ui,
    profile: &mut ProfileConfig,
    text: Localizer,
    copy: Option<Localizer>,
) {
    mode_row(
        ui,
        profile,
        copy,
        |p| &mut p.judge.input_offset_us,
        |ui, profile| {
            let label = tr!(text, "profile-judge-input-offset");
            offset_ms_slider(ui, &mut profile.judge.input_offset_us, &label);
            setting_help(ui, text, &label, "settings-entry-description-input-offset");
        },
    );
    mode_row(
        ui,
        profile,
        copy,
        |p| &mut p.judge.visual_offset_us,
        |ui, profile| {
            let label = tr!(text, "profile-judge-visual-offset");
            offset_ms_slider(ui, &mut profile.judge.visual_offset_us, &label);
            setting_help(ui, text, &label, "settings-entry-description-visual-offset");
        },
    );
    mode_row(
        ui,
        profile,
        copy,
        |p| &mut p.judge.visual_offset_auto_adjust,
        |ui, profile| {
            ui.checkbox(
                &mut profile.judge.visual_offset_auto_adjust,
                tr!(text, "profile-judge-auto-adjust"),
            );
        },
    );
    mode_row(
        ui,
        profile,
        copy,
        |p| &mut p.judge.fast_slow_display_scope,
        |ui, profile| {
            let label = tr!(text, "profile-fast-slow-mode");
            let scope = &mut profile.judge.fast_slow_display_scope;
            egui::ComboBox::new("profile_fast_slow_scope", &label)
                .selected_text(fast_slow_scope_label(text, *scope))
                .show_ui(ui, |ui| {
                    for value in [FastSlowDisplayScope::Auto, FastSlowDisplayScope::ThresholdMs] {
                        ui.selectable_value(scope, value, fast_slow_scope_label(text, value));
                    }
                });
            setting_help(ui, text, &label, "profile-fast-slow-mode-help");
        },
    );
    if profile.judge.fast_slow_display_scope == FastSlowDisplayScope::ThresholdMs {
        mode_row(
            ui,
            profile,
            copy,
            |p| &mut p.judge.fast_slow_display_threshold_ms,
            |ui, profile| {
                ui.add(
                    egui::Slider::new(&mut profile.judge.fast_slow_display_threshold_ms, 0..=50)
                        .text(tr!(text, "profile-fast-slow-threshold")),
                );
            },
        );
        ui.label(tr!(text, "profile-fast-slow-threshold-help"));
    }
}

fn lane_settings(
    ui: &mut egui::Ui,
    profile: &mut ProfileConfig,
    text: Localizer,
    copy: Option<Localizer>,
) {
    let mut preset = profile.lane.hispeed_config();
    ui.horizontal_wrapped(|ui| {
        egui::ComboBox::new("profile_hispeed_mode", tr!(text, "profile-display-hispeed-mode"))
            .selected_text(hispeed_mode_label(preset))
            .show_ui(ui, |ui| {
                for value in HispeedConfigPreset::ORDER {
                    ui.selectable_value(&mut preset, value, hispeed_mode_label(value));
                }
            });
        profile.lane.set_hispeed_config(preset);
        copy_button(ui, profile, copy, |p| {
            p.apply_to_all_modes(|p| p.lane.set_hispeed_config(preset))
        });
    });
    if preset.supports_normal() {
        mode_row(
            ui,
            profile,
            copy,
            |p| &mut p.lane.normal_hispeed_level,
            |ui, profile| {
                let normal_green = crate::config::play::normal_hispeed_green_number(
                    profile.lane.normal_hispeed_level,
                );
                ui.add(
                    egui::Slider::new(
                        &mut profile.lane.normal_hispeed_level,
                        crate::config::play::NORMAL_HISPEED_LEVEL_MIN
                            ..=crate::config::play::NORMAL_HISPEED_LEVEL_MAX,
                    )
                    .text(format!(
                        "{} ({normal_green})",
                        tr!(text, "profile-display-normal-hispeed")
                    )),
                );
            },
        );
    }
    if preset.supports_classic() {
        mode_row(
            ui,
            profile,
            copy,
            |p| &mut p.lane.hispeed,
            |ui, profile| {
                let hispeed_step =
                    normalize_classic_hispeed_step(profile.lane.classic_hispeed_step);
                ui.add(
                    egui::Slider::new(
                        &mut profile.lane.hispeed,
                        crate::config::play::HISPEED_MIN..=crate::config::play::HISPEED_MAX,
                    )
                    .step_by(hispeed_step as f64)
                    .text(tr!(text, "profile-display-hispeed")),
                );
            },
        );
        mode_row(
            ui,
            profile,
            copy,
            |p| &mut p.lane.classic_hispeed_step,
            |ui, profile| {
                ui.add(
                    egui::Slider::new(
                        &mut profile.lane.classic_hispeed_step,
                        CLASSIC_HISPEED_STEP_MIN..=HISPEED_STEP_MAX,
                    )
                    .step_by(0.01)
                    .text(tr!(text, "profile-display-classic-hispeed-step")),
                );
            },
        );
    }
    if preset.supports_floating() {
        mode_row(
            ui,
            profile,
            copy,
            |p| &mut p.lane.floating_hispeed_step,
            |ui, profile| {
                ui.add(
                    egui::Slider::new(
                        &mut profile.lane.floating_hispeed_step,
                        FLOATING_HISPEED_STEP_MIN..=HISPEED_STEP_MAX,
                    )
                    .step_by(0.05)
                    .text(tr!(text, "profile-display-floating-hispeed-step")),
                );
            },
        );
    }
    if preset.supports_classic() || preset.supports_floating() {
        ui.label(tr!(text, "profile-display-step-range"));
    }
    if preset.supports_classic() || preset.supports_floating() {
        let change_type_label = |value| match value {
            HispeedChangeTypeConfig::Fixed => {
                tr!(text, "profile-display-hispeed-change-type-fixed")
            }
            HispeedChangeTypeConfig::Ratio => {
                tr!(text, "profile-display-hispeed-change-type-ratio")
            }
        };
        mode_row(
            ui,
            profile,
            copy,
            |p| &mut p.lane.hispeed_change_type,
            |ui, profile| {
                egui::ComboBox::new(
                    "profile_hispeed_change_type",
                    tr!(text, "profile-display-hispeed-change-type"),
                )
                .selected_text(change_type_label(profile.lane.hispeed_change_type))
                .show_ui(ui, |ui| {
                    for value in HispeedChangeTypeConfig::ORDER {
                        ui.selectable_value(
                            &mut profile.lane.hispeed_change_type,
                            value,
                            change_type_label(value),
                        );
                    }
                });
            },
        );
        if profile.lane.hispeed_change_type == HispeedChangeTypeConfig::Ratio {
            mode_row(
                ui,
                profile,
                copy,
                |p| &mut p.lane.hispeed_change_ratio,
                |ui, profile| {
                    ui.add(
                        egui::Slider::new(
                            &mut profile.lane.hispeed_change_ratio,
                            HISPEED_CHANGE_RATIO_MIN..=HISPEED_CHANGE_RATIO_MAX,
                        )
                        .step_by(f64::from(HISPEED_CHANGE_RATIO_UNIT))
                        .text(tr!(text, "profile-display-hispeed-change-ratio")),
                    );
                },
            );
            ui.label(tr!(text, "profile-display-hispeed-change-ratio-help"));
        }
    }
    if preset.supports_floating() {
        mode_row(
            ui,
            profile,
            copy,
            |p| &mut p.lane.hispeed_auto_adjust,
            |ui, profile| {
                ui.checkbox(
                    &mut profile.lane.hispeed_auto_adjust,
                    tr!(text, "profile-display-auto-adjust-hispeed"),
                );
            },
        );
        mode_row(
            ui,
            profile,
            copy,
            |p| &mut p.lane.target_green_number,
            |ui, profile| {
                ui.add(
                    egui::Slider::new(
                        &mut profile.lane.target_green_number,
                        TARGET_GREEN_NUMBER_MIN..=TARGET_GREEN_NUMBER_MAX,
                    )
                    .text(tr!(text, "profile-display-green-number")),
                );
            },
        );
        mode_row(
            ui,
            profile,
            copy,
            |p| &mut p.lane.target_green_number,
            |ui, profile| {
                let mut note_display_duration_ms =
                    crate::config::play::duration_ms_from_green_number(
                        profile.lane.target_green_number,
                    );
                let duration_changed = ui
                    .add(
                        egui::Slider::new(
                            &mut note_display_duration_ms,
                            crate::config::play::NOTE_DISPLAY_DURATION_MIN_MS
                                ..=crate::config::play::NOTE_DISPLAY_DURATION_MAX_MS,
                        )
                        .text(tr!(text, "profile-display-note-duration")),
                    )
                    .changed();
                if duration_changed {
                    profile.lane.target_green_number =
                        crate::config::play::green_number_from_duration_ms(
                            note_display_duration_ms,
                        )
                        .clamp(TARGET_GREEN_NUMBER_MIN, TARGET_GREEN_NUMBER_MAX);
                }
            },
        );
    }
    ui.horizontal_wrapped(|ui| {
        let mut sudden_enabled = profile.play.lane_effect.sudden_enabled();
        if ui.checkbox(&mut sudden_enabled, tr!(text, "profile-display-sudden-enabled")).changed() {
            profile.play.lane_effect = profile.play.lane_effect.with_sudden_enabled(sudden_enabled);
        }
        copy_button(ui, profile, copy, |p| {
            p.apply_to_all_modes(|p| {
                p.play.lane_effect = p.play.lane_effect.with_sudden_enabled(sudden_enabled)
            })
        });
    });
    mode_row(
        ui,
        profile,
        copy,
        |p| &mut p.lane.sudden,
        |ui, profile| {
            let sudden_max = crate::config::play::lane_unit_max_for_other(profile.lane.lift);
            lane_unit_slider_with_max(ui, &mut profile.lane.sudden, "SUDDEN+", sudden_max);
        },
    );
    let lift_max = crate::config::play::lane_unit_max_for_other(profile.lane.sudden);
    mode_row(
        ui,
        profile,
        copy,
        |p| &mut p.lane.lift_enabled,
        |ui, profile| {
            ui.checkbox(&mut profile.lane.lift_enabled, tr!(text, "profile-display-lift-enabled"));
        },
    );
    mode_row(
        ui,
        profile,
        copy,
        |p| &mut p.lane.lift,
        |ui, profile| {
            lane_unit_slider_with_max(ui, &mut profile.lane.lift, "LIFT", lift_max);
        },
    );
    ui.horizontal_wrapped(|ui| {
        let mut hidden_enabled = profile.play.lane_effect.hidden_enabled();
        if ui.checkbox(&mut hidden_enabled, tr!(text, "profile-display-hidden-enabled")).changed() {
            profile.play.lane_effect = profile.play.lane_effect.with_hidden_enabled(hidden_enabled);
        }
        copy_button(ui, profile, copy, |p| {
            p.apply_to_all_modes(|p| {
                p.play.lane_effect = p.play.lane_effect.with_hidden_enabled(hidden_enabled)
            })
        });
    });
    mode_row(
        ui,
        profile,
        copy,
        |p| &mut p.lane.hidden,
        |ui, profile| {
            lane_unit_slider(ui, &mut profile.lane.hidden, "HIDDEN");
        },
    );
    mode_row(
        ui,
        profile,
        copy,
        |p| &mut p.lane.constant_enabled,
        |ui, profile| {
            ui.checkbox(&mut profile.lane.constant_enabled, tr!(text, "profile-display-constant"));
        },
    );
    mode_row(
        ui,
        profile,
        copy,
        |p| &mut p.lane.constant_fade_ms,
        |ui, profile| {
            ui.add_enabled(
                profile.lane.constant_enabled,
                egui::Slider::new(
                    &mut profile.lane.constant_fade_ms,
                    crate::config::play::CONSTANT_FADE_MIN_MS
                        ..=crate::config::play::CONSTANT_FADE_MAX_MS,
                )
                .text(tr!(text, "profile-display-constant-fade")),
            );
        },
    );
}

fn cover_steps(ui: &mut egui::Ui, profile: &mut ProfileConfig, text: Localizer) {
    let copy = Some(text);
    mode_row(
        ui,
        profile,
        copy,
        |p| &mut p.input.lane_cover_step,
        |ui, profile| {
            let label = tr!(text, "profile-mode-cover-0");
            ui.add(
                egui::Slider::new(
                    &mut profile.input.lane_cover_step,
                    LANE_COVER_STEP_MIN..=LANE_COVER_STEP_MAX,
                )
                .text(&label),
            );
            setting_help(ui, text, &label, "settings-entry-description-lane-cover-step");
        },
    );
    mode_row(
        ui,
        profile,
        copy,
        |p| &mut p.input.lane_cover_hold_delay_ms,
        |ui, profile| {
            let label = tr!(text, "profile-mode-cover-1");
            ui.add(
                egui::Slider::new(
                    &mut profile.input.lane_cover_hold_delay_ms,
                    0..=LANE_COVER_HOLD_DELAY_MS_MAX,
                )
                .text(&label),
            );
            setting_help(ui, text, &label, "settings-entry-description-lane-cover-hold-delay-ms");
        },
    );
    mode_row(
        ui,
        profile,
        copy,
        |p| &mut p.input.lane_cover_hold_step,
        |ui, profile| {
            let label = tr!(text, "profile-mode-cover-2");
            ui.add(
                egui::Slider::new(
                    &mut profile.input.lane_cover_hold_step,
                    LANE_COVER_HOLD_STEP_MIN..=LANE_COVER_HOLD_STEP_MAX,
                )
                .text(&label),
            );
            setting_help(ui, text, &label, "settings-entry-description-lane-cover-hold-step");
        },
    );
    mode_row(
        ui,
        profile,
        copy,
        |p| &mut p.input.lane_cover_wheel_step,
        |ui, profile| {
            let label = tr!(text, "profile-mode-cover-3");
            ui.add(
                egui::Slider::new(
                    &mut profile.input.lane_cover_wheel_step,
                    LANE_COVER_WHEEL_STEP_MIN..=LANE_COVER_WHEEL_STEP_MAX,
                )
                .text(&label),
            );
            setting_help(ui, text, &label, "settings-entry-description-lane-cover-wheel-step");
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use bmz_core::key_mode::{InputKeyMode, SourceKeyMode};

    #[test]
    fn tabs_edit_an_independent_mode_and_copy_requires_confirmation() {
        let ctx = egui::Context::default();
        let text = Localizer::new(AppLocale::En);
        let mut profile = ProfileConfig::new_default("test", "Test", 1);
        profile.normalize_play_mode_configs();
        profile.activate_play_mode(InputKeyMode::K9);
        profile.play.rule_mode = RuleMode::Dx;
        profile.play.target = TargetOptionConfig::Max;
        profile.activate_play_mode(InputKeyMode::K7);
        let frame = |p: &mut ProfileConfig, events| {
            PlayModeTab::observe(&ctx, &p.id, Some(p.active_source_mode.raw()), None);
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(740., 2200.),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| mode_editor(ui, p, text, true),
            )
        };
        let click = |p: &mut ProfileConfig, label: &str| {
            frame(p, vec![]);
            let output = frame(p, vec![]);
            let pos = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(t) if t.galley.job.text == label => {
                        Some(t.galley.rect.translate(t.pos.to_vec2()).center())
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing {label}"));
            for pressed in [true, false] {
                frame(
                    p,
                    vec![
                        egui::Event::PointerMoved(pos),
                        egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                );
            }
        };
        let editing = || PlayModeTab::selected(&ctx);
        frame(&mut profile, vec![]);
        assert_eq!(editing(), KeyMode::K7);
        click(&mut profile, "9K");
        assert_eq!(profile.active_source_mode, SourceKeyMode::K7);
        frame(&mut profile, vec![]);
        assert_eq!(editing(), KeyMode::K9);
        profile.activate_play_mode(InputKeyMode::K14);
        frame(&mut profile, vec![]);
        assert_eq!(editing(), KeyMode::K14);
        click(&mut profile, "9K");
        crate::ui::settings_navigation::open_menu_window(&ctx, &mut false);
        frame(&mut profile, vec![]);
        assert_eq!(editing(), KeyMode::K14);
        click(&mut profile, "9K");
        click(&mut profile, "LR2oraja");
        assert!(profile.play.additional_rules.is_empty());
        assert!(profile.additional_rules_for(SourceKeyMode::K9).iter().eq([RuleMode::Lr2Oraja]));
        click(&mut profile, &text.text("profile-judge-auto-adjust"));
        assert!(!profile.judge.visual_offset_auto_adjust);
        assert!(
            profile.play_mode_config(InputKeyMode::K9).judge.unwrap().visual_offset_auto_adjust
        );
        assert_eq!(profile.play.rule_mode, RuleMode::Beatoraja);
        click(&mut profile, &text.text("profile-mode-copy"));
        assert_eq!(profile.play.rule_mode, RuleMode::Beatoraja);
        click(&mut profile, &text.text("profile-mode-confirm"));
        assert_eq!(profile.play.rule_mode, RuleMode::Dx);
        assert_ne!(profile.play.target, TargetOptionConfig::Max);
        assert_eq!(profile.source_options_for(SourceKeyMode::K48).rule_mode, RuleMode::Dx);
        assert_eq!(profile.source_options_for(SourceKeyMode::K9).target, TargetOptionConfig::Max);
    }
}
