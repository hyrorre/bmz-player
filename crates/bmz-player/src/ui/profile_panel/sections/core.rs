use super::*;

use crate::config::profile_config::{SelectInputModeConfig, SongPreviewMode};
use crate::config::settings_registry::SettingsEntryId;

pub(in crate::ui::profile_panel) fn build_profile_basic_section(
    ui: &mut egui::Ui,
    section: &mut ProfileSectionContext<'_>,
) {
    let profile = &mut *section.profile;
    let unrestricted = section.unrestricted;
    let text = section.text;
    SettingsSection::new(SettingsPage::Profile, tr!(text, "profile-basic-title"))
        .scope(tr!(text, "settings-scope-profile"))
        .id_salt("profile_basic")
        .show(ui, |ui| {
            if !unrestricted {
                ui.disable();
            }
            ui.horizontal(|ui| {
                ui.label(tr!(text, "profile-display-name"));
                ui.text_edit_singleline(&mut profile.display_name);
            });
            ui.horizontal(|ui| {
                ui.label("ID");
                ui.monospace(&profile.id);
            });
        });
}

pub(in crate::ui::profile_panel) fn build_profile_volume_section(
    ui: &mut egui::Ui,
    section: &mut ProfileSectionContext<'_>,
) {
    let profile = &mut *section.profile;
    let text = section.text;
    SettingsSection::new(SettingsPage::Audio, tr!(text, "profile-volume-title"))
        .scope(tr!(text, "settings-scope-profile"))
        .id_salt("profile_volume")
        .show(ui, |ui| {
            ui.checkbox(
                &mut profile.audio_mix.normalize_chart_volume,
                tr!(text, "profile-volume-normalize"),
            );
            ui.checkbox(
                &mut profile.audio_mix.normalize_system_bgm_volume,
                tr!(text, "profile-volume-normalize-system-bgm"),
            );
            volume_slider(
                ui,
                &mut profile.audio_mix.master_volume,
                &tr!(text, "profile-volume-master"),
            );
            volume_slider(
                ui,
                &mut profile.audio_mix.key_volume,
                &tr!(text, "profile-volume-keysound"),
            );
            ui.checkbox(
                &mut profile.audio_mix.auto_keysound,
                tr!(text, "profile-volume-keysound-auto"),
            );
            ui.add_enabled(
                profile.audio_mix.auto_keysound,
                egui::Checkbox::new(
                    &mut profile.audio_mix.auto_keysound_fallback,
                    tr!(text, "profile-volume-keysound-auto-fallback"),
                ),
            );
            ui.add_enabled(
                profile.audio_mix.auto_keysound,
                egui::Checkbox::new(
                    &mut profile.audio_mix.auto_keysound_mine,
                    tr!(text, "profile-volume-keysound-auto-mine"),
                ),
            );
            volume_slider(ui, &mut profile.audio_mix.bgm_volume, "BGM");
            volume_slider(
                ui,
                &mut profile.audio_mix.preview_volume,
                &tr!(text, "profile-volume-preview"),
            );
            volume_slider(
                ui,
                &mut profile.audio_mix.system_bgm_volume,
                &tr!(text, "profile-volume-system-bgm"),
            );
            volume_slider(
                ui,
                &mut profile.audio_mix.system_se_volume,
                &tr!(text, "profile-volume-system-se"),
            );
            let preview_mode = &mut profile.audio_mix.song_preview_mode;
            egui::ComboBox::new("song_preview_mode", tr!(text, "profile-preview-mode"))
                .selected_text(text.text(preview_mode.label_key()))
                .show_ui(ui, |ui| {
                    for mode in SongPreviewMode::ORDER {
                        ui.selectable_value(preview_mode, mode, text.text(mode.label_key()));
                    }
                });
        });
}

pub(in crate::ui::profile_panel) fn build_profile_judge_section(
    ui: &mut egui::Ui,
    section: &mut ProfileSectionContext<'_>,
) {
    let profile = &mut *section.profile;
    let text = section.text;
    SettingsSection::new(SettingsPage::Play, tr!(text, "profile-judge-title"))
        .scope(tr!(text, "settings-scope-profile"))
        .id_salt("profile_judge")
        .show(ui, |ui| {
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
            ui.checkbox(
                &mut profile.judge.visual_offset_auto_adjust,
                tr!(text, "profile-judge-auto-adjust"),
            );
            judge_algorithm_row(ui, profile, text);
            ui.horizontal_wrapped(|ui| {
                let label = tr!(text, "profile-fast-slow-mode");
                egui::ComboBox::new("profile_fast_slow_scope", &label)
                    .selected_text(fast_slow_scope_label(
                        text,
                        profile.judge.fast_slow_display_scope,
                    ))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut profile.judge.fast_slow_display_scope,
                            FastSlowDisplayScope::Auto,
                            fast_slow_scope_label(text, FastSlowDisplayScope::Auto),
                        );
                        ui.selectable_value(
                            &mut profile.judge.fast_slow_display_scope,
                            FastSlowDisplayScope::ThresholdMs,
                            fast_slow_scope_label(text, FastSlowDisplayScope::ThresholdMs),
                        );
                    });
                setting_help(ui, text, &label, "profile-fast-slow-mode-help");
            });
            if profile.judge.fast_slow_display_scope == FastSlowDisplayScope::ThresholdMs {
                ui.add(
                    egui::Slider::new(&mut profile.judge.fast_slow_display_threshold_ms, 0..=50)
                        .text(tr!(text, "profile-fast-slow-threshold")),
                );
                ui.label(tr!(text, "profile-fast-slow-threshold-help"));
            }
        });
}

pub(in crate::ui::profile_panel) fn build_profile_input_section(
    ui: &mut egui::Ui,
    section: &mut ProfileSectionContext<'_>,
) {
    let profile = &mut *section.profile;
    let text = section.text;
    SettingsSection::new(SettingsPage::InputDevices, tr!(text, "profile-input-title"))
        .scope(tr!(text, "settings-scope-profile"))
        .id_salt("profile_input")
        .show(ui, |ui| {
            egui::ComboBox::new(
                "profile_select_input_device",
                tr!(text, "profile-input-select-device"),
            )
            .selected_text(profile.input.select_input_mode.display_label())
            .show_ui(ui, |ui| {
                ui.selectable_value(
                    &mut profile.input.select_input_mode,
                    SelectInputModeConfig::Key7Key14,
                    SelectInputModeConfig::Key7Key14.display_label(),
                );
                ui.selectable_value(
                    &mut profile.input.select_input_mode,
                    SelectInputModeConfig::Key9,
                    SelectInputModeConfig::Key9.display_label(),
                );
            });
            ui.small(tr!(text, "settings-entry-description-select-input-mode"));
            ui.separator();
            for (label, config) in [
                (tr!(text, "settings-input-controller-1p"), &mut profile.input.gamepad1),
                (tr!(text, "settings-input-controller-2p"), &mut profile.input.gamepad2),
            ] {
                ui.label(label);
                ui.checkbox(&mut config.analog_scratch, tr!(text, "profile-input-analog-scratch"));
                ui.add_enabled(
                    config.analog_scratch,
                    egui::Slider::new(&mut config.analog_scratch_sensitivity, 0.1..=5.0)
                        .text(tr!(text, "profile-input-analog-sensitivity")),
                );
                ui.add_enabled(
                    config.analog_scratch,
                    egui::Slider::new(&mut config.analog_scratch_threshold, 1..=1000)
                        .text(tr!(text, "profile-input-analog-stop-threshold")),
                );
                ui.add_enabled(
                    config.analog_scratch,
                    egui::Slider::new(&mut config.analog_scratch_rotation_scale, 0.01..=10.0)
                        .step_by(0.01)
                        .fixed_decimals(2)
                        .text(tr!(text, "profile-input-analog-rotation-scale")),
                )
                .on_hover_text(tr!(text, "settings-entry-description-analog-rotation-scale"));
                ui.separator();
            }
            ui.add(
                egui::Slider::new(
                    &mut profile.input.keyboard_release_bounce_ms,
                    0..=RELEASE_BOUNCE_MS_MAX,
                )
                .text(tr!(text, "profile-input-keyboard-release-bounce-ms")),
            );
            ui.add(
                egui::Slider::new(
                    &mut profile.input.controller_release_bounce_ms,
                    0..=RELEASE_BOUNCE_MS_MAX,
                )
                .text(tr!(text, "profile-input-controller-release-bounce-ms")),
            );
            ui.label(tr!(text, "profile-input-release-bounce-help"));
        });
}

pub(in crate::ui::profile_panel) fn build_profile_replay_section(
    ui: &mut egui::Ui,
    section: &mut ProfileSectionContext<'_>,
) {
    let profile = &mut *section.profile;
    let unrestricted = section.unrestricted;
    let text = section.text;
    SettingsSection::new(SettingsPage::Play, tr!(text, "profile-replay-title"))
        .scope(tr!(text, "settings-scope-profile"))
        .id_salt("profile_replay")
        .show(ui, |ui| {
            if !unrestricted {
                ui.disable();
            }
            ui.checkbox(&mut profile.replay.auto_save, tr!(text, "profile-replay-auto-save"));
            for (index, rule) in profile.replay.slot_rules.iter_mut().enumerate() {
                egui::ComboBox::new(
                    ("profile_replay_slot", index),
                    tr!(text, "profile-replay-slot", "number" => index + 1),
                )
                .selected_text(replay_slot_rule_label(*rule))
                .show_ui(ui, |ui| {
                    for value in [
                        ReplaySlotRule::Disabled,
                        ReplaySlotRule::Always,
                        ReplaySlotRule::ScoreUpdate,
                        ReplaySlotRule::BpUpdate,
                        ReplaySlotRule::MaxComboUpdate,
                        ReplaySlotRule::ClearUpdate,
                    ] {
                        ui.selectable_value(rule, value, replay_slot_rule_label(value));
                    }
                });
            }
        });
}

pub(in crate::ui::profile_panel) fn build_profile_system_sound_section(
    ui: &mut egui::Ui,
    section: &mut ProfileSectionContext<'_>,
) {
    let profile = &mut *section.profile;
    let text = section.text;
    SettingsSection::new(SettingsPage::Audio, tr!(text, "profile-system-sound-title"))
        .scope(tr!(text, "settings-scope-profile"))
        .id_salt("profile_system_sound")
        .show(ui, |ui| {
            system_sound_path_row(
                ui,
                text,
                &tr!(text, "profile-system-sound-bgm-root"),
                &mut profile.system_sound.bgm_dir,
            );
            system_sound_path_row(
                ui,
                text,
                &tr!(text, "profile-system-sound-se-root"),
                &mut profile.system_sound.se_dir,
            );
            system_sound_path_row(
                ui,
                text,
                &tr!(text, "profile-system-sound-fallback"),
                &mut profile.system_sound.default_sound_dir,
            );
            if profile.system_sound.uses_default_bgm_dir()
                || profile.system_sound.uses_default_se_dir()
            {
                ui.label(tr!(text, "profile-system-sound-bundled-help"));
            }
            ui.label(tr!(text, "profile-system-sound-rescan-help"));
        });
}

/// 主ルールがLR2のときは使われない設定なので、値を保持したまま操作だけを止める。
fn judge_algorithm_row(ui: &mut egui::Ui, profile: &mut ProfileConfig, text: Localizer) {
    let availability = SettingsEntryId::JudgeAlgorithm.availability(profile);
    ui.add_enabled_ui(availability.is_available(), |ui| {
        egui::ComboBox::new("profile_judge_algorithm", tr!(text, "profile-judge-algorithm"))
            .selected_text(judge_algorithm_label(profile.judge.judge_algorithm))
            .show_ui(ui, |ui| {
                for value in [
                    JudgeAlgorithmConfig::Combo,
                    JudgeAlgorithmConfig::Duration,
                    JudgeAlgorithmConfig::Lowest,
                ] {
                    ui.selectable_value(
                        &mut profile.judge.judge_algorithm,
                        value,
                        judge_algorithm_label(value),
                    );
                }
            });
    });
    if let Some(reason_key) = availability.reason_key() {
        ui.label(egui::RichText::new(text.text(reason_key)).weak());
    }
}

#[test]
fn judge_algorithm_row_shows_lr2_reason_only_for_lr2() {
    let ctx = egui::Context::default();
    let text = Localizer::new(AppLocale::En);
    let reason = text.text("settings-entry-unavailable-judge-algorithm-lr2");
    let mut profile = ProfileConfig::new_default("test", "Test", 1);
    profile.judge.judge_algorithm = JudgeAlgorithmConfig::Duration;
    for rule in [RuleMode::Beatoraja, RuleMode::Lr2, RuleMode::Dx, RuleMode::Lr2Oraja] {
        profile.play.rule_mode = rule;
        let output =
            ctx.run_ui(Default::default(), |ui| judge_algorithm_row(ui, &mut profile, text));
        let shown = output.shapes.iter().any(
            |shape| matches!(&shape.shape, egui::Shape::Text(t) if t.galley.job.text == reason),
        );
        assert_eq!(shown, rule == RuleMode::Lr2, "{rule:?}");
        assert_eq!(profile.judge.judge_algorithm, JudgeAlgorithmConfig::Duration);
    }
}

#[test]
fn judge_algorithm_combo_ignores_clicks_only_under_lr2() {
    let text = Localizer::new(AppLocale::En);
    for rule in [RuleMode::Beatoraja, RuleMode::Lr2] {
        let ctx = egui::Context::default();
        let mut profile = ProfileConfig::new_default("test", "Test", 1);
        profile.judge.judge_algorithm = JudgeAlgorithmConfig::Duration;
        profile.play.rule_mode = rule;
        let mut frame = |profile: &mut ProfileConfig, events| {
            ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
                judge_algorithm_row(ui, profile, text);
            })
        };
        let find = |output: &egui::FullOutput, label: &str| {
            output.shapes.iter().rev().find_map(|shape| match &shape.shape {
                egui::Shape::Text(t) if t.galley.job.text == label => {
                    Some(t.galley.rect.translate(t.pos.to_vec2()).center())
                }
                _ => None,
            })
        };
        let click =
            |profile: &mut ProfileConfig,
             frame: &mut dyn FnMut(&mut ProfileConfig, Vec<egui::Event>) -> egui::FullOutput,
             pos: egui::Pos2| {
                for pressed in [true, false] {
                    frame(
                        profile,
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
        frame(&mut profile, vec![]);
        let output = frame(&mut profile, vec![]);
        let combo = find(&output, "DURATION").expect("selected judge algorithm text");
        click(&mut profile, &mut frame, combo);
        let mut output = frame(&mut profile, vec![]);
        for _ in 0..2 {
            output = frame(&mut profile, vec![]);
        }
        let option = find(&output, "LOWEST");
        if rule == RuleMode::Lr2 {
            assert!(option.is_none(), "popup must not open under LR2");
        } else {
            click(&mut profile, &mut frame, option.expect("popup lists LOWEST"));
        }
        let expected = if rule == RuleMode::Lr2 {
            JudgeAlgorithmConfig::Duration
        } else {
            JudgeAlgorithmConfig::Lowest
        };
        assert_eq!(profile.judge.judge_algorithm, expected, "{rule:?}");
    }
}
