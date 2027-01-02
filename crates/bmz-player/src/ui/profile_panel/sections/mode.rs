use super::*;
use crate::config::profile_config::{
    LANE_COVER_HOLD_DELAY_MS_MAX, LANE_COVER_HOLD_STEP_MAX, LANE_COVER_HOLD_STEP_MIN,
    LANE_COVER_STEP_MAX, LANE_COVER_STEP_MIN, LANE_COVER_WHEEL_STEP_MAX, LANE_COVER_WHEEL_STEP_MIN,
};
use bmz_core::key_mode::PlayKeyModes;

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
    let source = profile.active_source_mode;
    let input = profile.active_play_mode;
    let mut mode = source.raw();
    if unrestricted {
        mode = PlayModeTab::show(ui, profile, text);
        profile.activate_play_mode(PlayKeyModes::from_import(mode).input());
    }
    ui.push_id(mode, |ui| {
        ui.add_enabled_ui(unrestricted, |ui| {
            ui.horizontal_wrapped(|ui| {
                egui::ComboBox::new("profile_rule", tr!(text, "profile-play-rule"))
                    .selected_text(profile.play.rule_mode.display_name())
                    .show_ui(ui, |ui| {
                        for rule in RuleMode::ALL {
                            ui.selectable_value(
                                &mut profile.play.rule_mode,
                                rule,
                                rule.display_name(),
                            );
                        }
                    });
            });

            ui.horizontal_wrapped(|ui| super::play::scoring_rules(ui, &mut profile.play, text));
            ui.horizontal_wrapped(|ui| super::core::judge_algorithm_row(ui, profile, text));
            ui.horizontal_wrapped(|ui| {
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
            });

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
                            ui.selectable_value(&mut profile.play.gauge_auto_shift, value, label);
                        }
                    });
                setting_help(ui, text, &label, "settings-entry-description-gauge-auto-shift");
            });

            ui.horizontal_wrapped(|ui| {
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
            });

            ui.horizontal_wrapped(|ui| {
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
            });
        });
        mode_section_heading(ui, tr!(text, "profile-judge-title"));
        judge_settings(ui, profile, text);
        mode_section_heading(ui, tr!(text, "profile-display-title"));
        ui.add_enabled_ui(unrestricted, |ui| {
            ui.horizontal_wrapped(|ui| {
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
            });
        });
        lane_settings(ui, profile, text, false);
        ui.add_enabled_ui(unrestricted, |ui| {
            cover_steps(ui, profile, text);
        });
    });
    profile.activate_chart_modes(source, input);
}

pub(super) fn player2_editor(
    ui: &mut egui::Ui,
    host: &ProfileConfig,
    player: &mut crate::local_battle::Player2Options,
    text: Localizer,
) {
    use bmz_core::key_mode::InputKeyMode;
    let label = tr!(text, "profile-display-invert-e2-key-green-number");
    ui.horizontal_wrapped(|ui| {
        ui.checkbox(&mut player.invert_e2_key_green_number, &label);
        setting_help(ui, text, &label, "profile-display-invert-e2-key-green-number-help");
    });
    let id = ui.make_persistent_id("battle_input_mode");
    let mut mode = ui.data(|d| d.get_temp(id)).unwrap_or(InputKeyMode::K7);
    ui.horizontal(|ui| {
        ui.selectable_value(&mut mode, InputKeyMode::K5, "5KEYS");
        ui.selectable_value(&mut mode, InputKeyMode::K7, "7KEYS");
    });
    ui.data_mut(|d| d.insert_temp(id, mode));
    ui.push_id(("player2", mode), |ui| {
        // Use the ordinary controls without switching the host's active chart or
        // applying the zero-cover defaults reserved for starting a song.
        let mut draft = host.clone();
        draft.apply_editable_play_mode_config(player.mode(mode));
        mode_section_heading(ui, tr!(text, "profile-judge-title"));
        judge_settings(ui, &mut draft, text);
        mode_section_heading(ui, tr!(text, "profile-display-title"));
        lane_settings(ui, &mut draft, text, true);
        *player.mode_mut(mode) = draft.editable_play_mode_config();
    });
}

fn judge_settings(ui: &mut egui::Ui, profile: &mut ProfileConfig, text: Localizer) {
    ui.horizontal_wrapped(|ui| {
        let label = tr!(text, "profile-judge-input-offset");
        offset_ms_slider(ui, &mut profile.judge.input_offset_us, &label);
        setting_help(ui, text, &label, "settings-entry-description-input-offset");
    });
    ui.horizontal_wrapped(|ui| {
        let label = tr!(text, "profile-judge-visual-offset");
        offset_ms_slider(ui, &mut profile.judge.visual_offset_us, &label);
        setting_help(ui, text, &label, "settings-entry-description-visual-offset");
    });
    ui.horizontal_wrapped(|ui| {
        ui.checkbox(
            &mut profile.judge.visual_offset_auto_adjust,
            tr!(text, "profile-judge-auto-adjust"),
        );
    });
    ui.horizontal_wrapped(|ui| {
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
    });
    if profile.judge.fast_slow_display_scope == FastSlowDisplayScope::ThresholdMs {
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::Slider::new(&mut profile.judge.fast_slow_display_threshold_ms, 0..=50)
                    .text(tr!(text, "profile-fast-slow-threshold")),
            );
        });
        ui.label(tr!(text, "profile-fast-slow-threshold-help"));
    }
}

fn lane_settings(ui: &mut egui::Ui, profile: &mut ProfileConfig, text: Localizer, player2: bool) {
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
    });
    if preset.supports_normal() {
        ui.horizontal_wrapped(|ui| {
            let normal_green =
                crate::config::play::normal_hispeed_green_number(profile.lane.normal_hispeed_level);
            ui.add(
                egui::Slider::new(
                    &mut profile.lane.normal_hispeed_level,
                    crate::config::play::NORMAL_HISPEED_LEVEL_MIN
                        ..=crate::config::play::NORMAL_HISPEED_LEVEL_MAX,
                )
                .text(format!("{} ({normal_green})", tr!(text, "profile-display-normal-hispeed"))),
            );
        });
    }
    if preset.supports_classic() {
        ui.horizontal_wrapped(|ui| {
            let hispeed_step = normalize_classic_hispeed_step(profile.lane.classic_hispeed_step);
            ui.add(
                egui::Slider::new(
                    &mut profile.lane.hispeed,
                    crate::config::play::HISPEED_MIN..=crate::config::play::HISPEED_MAX,
                )
                // Opening the editor must not snap an existing HS to a step from HISPEED_MIN.
                .clamping(egui::SliderClamping::Edits)
                .step_by(hispeed_step as f64)
                .text(tr!(text, "profile-display-hispeed")),
            );
        });
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::Slider::new(
                    &mut profile.lane.classic_hispeed_step,
                    CLASSIC_HISPEED_STEP_MIN..=HISPEED_STEP_MAX,
                )
                .clamping(egui::SliderClamping::Edits)
                .step_by(0.01)
                .text(tr!(text, "profile-display-classic-hispeed-step")),
            );
        });
    }
    if preset.supports_floating() {
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::Slider::new(
                    &mut profile.lane.floating_hispeed_step,
                    FLOATING_HISPEED_STEP_MIN..=HISPEED_STEP_MAX,
                )
                .clamping(egui::SliderClamping::Edits)
                .step_by(0.05)
                .text(tr!(text, "profile-display-floating-hispeed-step")),
            );
        });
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
        ui.horizontal_wrapped(|ui| {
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
        });
        if profile.lane.hispeed_change_type == HispeedChangeTypeConfig::Ratio {
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    egui::Slider::new(
                        &mut profile.lane.hispeed_change_ratio,
                        HISPEED_CHANGE_RATIO_MIN..=HISPEED_CHANGE_RATIO_MAX,
                    )
                    .clamping(egui::SliderClamping::Edits)
                    .step_by(f64::from(HISPEED_CHANGE_RATIO_UNIT))
                    .text(tr!(text, "profile-display-hispeed-change-ratio")),
                );
            });
            ui.label(tr!(text, "profile-display-hispeed-change-ratio-help"));
        }
    }
    if preset.supports_floating() {
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(
                &mut profile.lane.hispeed_auto_adjust,
                tr!(text, "profile-display-auto-adjust-hispeed"),
            );
        });
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::Slider::new(
                    &mut profile.lane.target_green_number,
                    TARGET_GREEN_NUMBER_MIN..=TARGET_GREEN_NUMBER_MAX,
                )
                .text(tr!(text, "profile-display-green-number")),
            );
        });
        ui.horizontal_wrapped(|ui| {
            let mut note_display_duration_ms = crate::config::play::duration_ms_from_green_number(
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
                    crate::config::play::green_number_from_duration_ms(note_display_duration_ms)
                        .clamp(TARGET_GREEN_NUMBER_MIN, TARGET_GREEN_NUMBER_MAX);
            }
        });
    }
    ui.horizontal_wrapped(|ui| {
        let mut sudden_enabled = profile.play.lane_effect.sudden_enabled();
        if ui.checkbox(&mut sudden_enabled, tr!(text, "profile-display-sudden-enabled")).changed() {
            profile.play.lane_effect = profile.play.lane_effect.with_sudden_enabled(sudden_enabled);
        }
    });
    let cover_slider =
        |ui: &mut egui::Ui, value: &mut u32, label: &str, other: u32, enabled: bool| {
            // The host's registry always reserves both amounts. 2P skin actions
            // reserve only enabled covers and retain the inactive value until edited.
            let max = crate::config::play::lane_unit_max_for_other(if player2 && !enabled {
                0
            } else {
                other
            });
            if player2 {
                ui.add(
                    egui::Slider::new(value, 0..=max)
                        .clamping(egui::SliderClamping::Edits)
                        .text(label),
                );
            } else {
                lane_unit_slider_with_max(ui, value, label, max);
            }
        };
    ui.horizontal_wrapped(|ui| {
        cover_slider(
            ui,
            &mut profile.lane.sudden,
            "SUDDEN+",
            profile.lane.lift,
            profile.lane.lift_enabled,
        );
    });
    ui.horizontal_wrapped(|ui| {
        ui.checkbox(&mut profile.lane.lift_enabled, tr!(text, "profile-display-lift-enabled"));
    });
    ui.horizontal_wrapped(|ui| {
        cover_slider(
            ui,
            &mut profile.lane.lift,
            "LIFT",
            profile.lane.sudden,
            profile.play.lane_effect.sudden_enabled(),
        );
    });
    ui.horizontal_wrapped(|ui| {
        let mut hidden_enabled = profile.play.lane_effect.hidden_enabled();
        if ui.checkbox(&mut hidden_enabled, tr!(text, "profile-display-hidden-enabled")).changed() {
            profile.play.lane_effect = profile.play.lane_effect.with_hidden_enabled(hidden_enabled);
        }
    });
    ui.horizontal_wrapped(|ui| {
        lane_unit_slider(ui, &mut profile.lane.hidden, "HIDDEN");
    });
    let arena_fixed = ui
        .ctx()
        .data(|data| data.get_temp::<bool>(crate::ui::arena_panel::options_fixed_id()))
        .unwrap_or(false);
    ui.horizontal_wrapped(|ui| {
        ui.add_enabled(
            !arena_fixed,
            egui::Checkbox::new(
                &mut profile.lane.constant_enabled,
                tr!(text, "profile-display-constant"),
            ),
        );
    });
    ui.horizontal_wrapped(|ui| {
        ui.add_enabled(
            profile.lane.constant_enabled,
            egui::Slider::new(
                &mut profile.lane.constant_fade_ms,
                crate::config::play::CONSTANT_FADE_MIN_MS
                    ..=crate::config::play::CONSTANT_FADE_MAX_MS,
            )
            .text(tr!(text, "profile-display-constant-fade")),
        );
    });
}

fn cover_steps(ui: &mut egui::Ui, profile: &mut ProfileConfig, text: Localizer) {
    ui.horizontal_wrapped(|ui| {
        let label = tr!(text, "profile-mode-cover-0");
        ui.add(
            egui::Slider::new(
                &mut profile.input.lane_cover_step,
                LANE_COVER_STEP_MIN..=LANE_COVER_STEP_MAX,
            )
            .text(&label),
        );
        setting_help(ui, text, &label, "settings-entry-description-lane-cover-step");
    });
    ui.horizontal_wrapped(|ui| {
        let label = tr!(text, "profile-mode-cover-1");
        ui.add(
            egui::Slider::new(
                &mut profile.input.lane_cover_hold_delay_ms,
                0..=LANE_COVER_HOLD_DELAY_MS_MAX,
            )
            .text(&label),
        );
        setting_help(ui, text, &label, "settings-entry-description-lane-cover-hold-delay-ms");
    });
    ui.horizontal_wrapped(|ui| {
        let label = tr!(text, "profile-mode-cover-2");
        ui.add(
            egui::Slider::new(
                &mut profile.input.lane_cover_hold_step,
                LANE_COVER_HOLD_STEP_MIN..=LANE_COVER_HOLD_STEP_MAX,
            )
            .text(&label),
        );
        setting_help(ui, text, &label, "settings-entry-description-lane-cover-hold-step");
    });
    ui.horizontal_wrapped(|ui| {
        let label = tr!(text, "profile-mode-cover-3");
        ui.add(
            egui::Slider::new(
                &mut profile.input.lane_cover_wheel_step,
                LANE_COVER_WHEEL_STEP_MIN..=LANE_COVER_WHEEL_STEP_MAX,
            )
            .text(&label),
        );
        setting_help(ui, text, &label, "settings-entry-description-lane-cover-wheel-step");
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use bmz_core::key_mode::{InputKeyMode, SourceKeyMode};

    fn editor_frame(
        ctx: &egui::Context,
        p: &mut ProfileConfig,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        let text = Localizer::new(AppLocale::En);
        PlayModeTab::observe(ctx, &p.id, Some(p.active_source_mode.raw()), None, false);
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
    }

    fn label_center(output: &egui::FullOutput, label: &str) -> Option<egui::Pos2> {
        output.shapes.iter().rev().find_map(|shape| match &shape.shape {
            egui::Shape::Text(t) if t.galley.job.text == label => {
                Some(t.galley.rect.translate(t.pos.to_vec2()).center())
            }
            _ => None,
        })
    }

    fn click_label(ctx: &egui::Context, p: &mut ProfileConfig, label: &str) {
        editor_frame(ctx, p, vec![]);
        let output = editor_frame(ctx, p, vec![]);
        let pos = label_center(&output, label).unwrap_or_else(|| panic!("missing {label}"));
        for pressed in [true, false] {
            editor_frame(
                ctx,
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
    }

    #[test]
    fn local_battle_editor_keeps_the_host_and_other_layout_unchanged() {
        let ctx = egui::Context::default();
        let text = Localizer::new(AppLocale::En);
        let host = ProfileConfig::new_default("host", "Host", 1);
        let host_before = crate::local_battle::Player2Options::from_profile(&host, true);
        let mut player = host_before.clone();
        player.mode7.lane_effect = player.mode7.lane_effect.with_sudden_enabled(true);
        player.mode7.sudden = 900;
        player.mode7.lift_enabled = false;
        player.mode7.lift = 150;
        player.mode5.lane_effect = player.mode5.lane_effect.with_sudden_enabled(false);
        player.mode5.sudden = 150;
        player.mode5.lift_enabled = true;
        player.mode5.lift = 900;
        let before = player.clone();
        let mut frame = |events| {
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800., 2200.),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| player2_editor(ui, &host, &mut player, text),
            )
        };
        frame(vec![]);
        for label in [
            text.text("profile-display-invert-e2-key-green-number"),
            "5KEYS".to_owned(),
            text.text("profile-display-lift-enabled"),
            text.text("profile-judge-auto-adjust"),
        ] {
            let pos =
                label_center(&frame(vec![]), &label).unwrap_or_else(|| panic!("missing {label}"));
            for pressed in [true, false] {
                frame(vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ]);
            }
        }
        assert_ne!(player.invert_e2_key_green_number, before.invert_e2_key_green_number);
        assert_ne!(player.mode5.lift_enabled, before.mode5.lift_enabled);
        assert_eq!((player.mode5.sudden, player.mode5.lift), (150, 900));
        assert_ne!(player.mode5.judge, before.mode5.judge);
        assert_eq!(player.mode7, before.mode7);
        assert_eq!(crate::local_battle::Player2Options::from_profile(&host, true), host_before);
    }

    #[test]
    fn judge_algorithm_clicks_and_notice_follow_the_selected_rules() {
        let text = Localizer::new(AppLocale::En);
        let reason = text.text("settings-entry-unavailable-judge-algorithm-lr2");
        let note = text.text("settings-entry-note-judge-algorithm-lr2");
        for (primary, comparison) in
            [(RuleMode::Lr2, RuleMode::Lr2Oraja), (RuleMode::Dx, RuleMode::Lr2)]
        {
            let ctx = egui::Context::default();
            let mut profile = ProfileConfig::new_default("test", "Test", 1);
            profile.normalize_play_mode_configs();
            profile.judge.judge_algorithm = JudgeAlgorithmConfig::Duration;
            profile.play.rule_mode = primary;
            let click = |p: &mut ProfileConfig, label: &str| click_label(&ctx, p, label);
            let frame = |p: &mut ProfileConfig| editor_frame(&ctx, p, vec![]);
            frame(&mut profile);
            let output = frame(&mut profile);
            assert_eq!(label_center(&output, &reason).is_some(), primary == RuleMode::Lr2);
            assert!(label_center(&output, &note).is_none());
            if primary == RuleMode::Lr2 {
                click(&mut profile, "DURATION");
                assert!(label_center(&frame(&mut profile), "LOWEST").is_none());
                assert_eq!(profile.judge.judge_algorithm, JudgeAlgorithmConfig::Duration);
            }

            click(&mut profile, comparison.display_name());
            let output = frame(&mut profile);
            assert!(label_center(&output, &reason).is_none());
            assert!(label_center(&output, &note).is_some());
            click(&mut profile, "DURATION");
            click(&mut profile, "LOWEST");
            assert_eq!(profile.judge.judge_algorithm, JudgeAlgorithmConfig::Lowest);

            click(&mut profile, comparison.display_name());
            let output = frame(&mut profile);
            assert_eq!(label_center(&output, &reason).is_some(), primary == RuleMode::Lr2);
            assert!(label_center(&output, &note).is_none());
            assert_eq!(profile.judge.judge_algorithm, JudgeAlgorithmConfig::Lowest);
        }
    }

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
        let frame = |p: &mut ProfileConfig, events| editor_frame(&ctx, p, events);
        let click = |p: &mut ProfileConfig, label: &str| click_label(&ctx, p, label);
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
        assert!(PlayModeTab::copying(&ctx));
        click(&mut profile, &tr!(text, "profile-mode-confirm", "count" => "0"));
        assert!(PlayModeTab::copying(&ctx));
        click(&mut profile, &text.text("profile-play-rule"));
        click(&mut profile, &text.text("common-cancel"));
        assert!(!PlayModeTab::copying(&ctx));
        assert_eq!(profile.play.rule_mode, RuleMode::Beatoraja);
        click(&mut profile, &text.text("profile-mode-copy"));
        profile.activate_play_mode(InputKeyMode::K5);
        frame(&mut profile, vec![]);
        assert_eq!(editing(), KeyMode::K9);
        click(&mut profile, "14K");
        click(&mut profile, &text.text("profile-judge-title"));
        click(&mut profile, &text.text("profile-play-rule"));
        click(&mut profile, &tr!(text, "profile-mode-confirm", "count" => "6"));
        assert!(!PlayModeTab::copying(&ctx));
        frame(&mut profile, vec![]);
        assert_eq!(editing(), KeyMode::K5);
        assert_eq!(profile.play.rule_mode, RuleMode::Dx);
        assert!(profile.judge.visual_offset_auto_adjust);
        assert_eq!(profile.source_options_for(SourceKeyMode::K14).rule_mode, RuleMode::Beatoraja);
        assert!(
            !profile.play_mode_config(InputKeyMode::K14).judge.unwrap().visual_offset_auto_adjust
        );
        assert_ne!(profile.play.target, TargetOptionConfig::Max);
        assert_eq!(profile.source_options_for(SourceKeyMode::K48).rule_mode, RuleMode::Dx);
        assert_eq!(profile.source_options_for(SourceKeyMode::K9).target, TargetOptionConfig::Max);
    }
}
