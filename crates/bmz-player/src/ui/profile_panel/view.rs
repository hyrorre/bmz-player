use super::*;

pub(in crate::ui) fn build_profile_settings_panel(
    ui: &mut egui::Ui,
    context: ProfileSettingsPanelContext<'_>,
) -> ProfileSettingsPanelActions {
    let ProfileSettingsPanelContext {
        player2,
        app_paths,
        profile,
        app_config,
        show_fps,
        ir_login,
        ir_device_key,
        ir_manual,
        profile_manager,
        key_config,
        profile_root,
        unrestricted,
        text,
    } = context;

    if !SettingsNavigation::load(ui.ctx()).accepts_key_capture() || !unrestricted {
        key_config.listening = None;
    }

    // 非同期ログインの完了は runtime 側で、表示ページに関係なく反映する。
    let save_clicked = false;
    let readonly_profile = (!unrestricted).then(|| profile.clone());
    let readonly_app_config = (!unrestricted).then(|| app_config.clone());
    let mut section = ProfileSectionContext {
        profile,
        app_config,
        show_fps,
        ir_login,
        ir_device_key,
        ir_manual,
        profile_manager,
        key_config,
        profile_root,
        unrestricted,
        text,
        save_clicked,
        save_app_config: false,
        key_config_action: None,
    };

    if !section.unrestricted && !SettingsNavigation::load(ui.ctx()).page.editable_during_play() {
        ui.label(tr!(section.text, "profile-settings-restricted"));
        ui.separator();
    }
    build_profile_basic_section(ui, &mut section);
    let profile_action = build_profile_manager_section(
        ui,
        app_paths,
        section.profile,
        section.profile_manager,
        section.unrestricted,
        section.text,
    );
    build_profile_volume_section(ui, &mut section);
    build_mode_section(ui, &mut section);
    build_profile_play_section(ui, app_paths, &mut section, player2);
    build_profile_assist_section(ui, &mut section);
    build_profile_play_details_section(ui, &mut section);
    build_profile_display_section(ui, &mut section);
    build_profile_select_section(ui, &mut section);
    build_profile_rival_section(ui, app_paths, &mut section);
    build_profile_input_section(ui, &mut section);
    build_profile_key_config_section(ui, &mut section);
    build_profile_replay_section(ui, &mut section);
    build_profile_system_sound_section(ui, &mut section);
    build_profile_ir_section(ui, &mut section);
    build_profile_ui_section(ui, &mut section);

    if let Some(readonly) = readonly_profile {
        restore_restricted_profile_settings(section.profile, readonly);
    }
    if let Some(readonly) = readonly_app_config {
        *section.app_config = readonly;
        section.save_app_config = false;
    }
    ProfileSettingsPanelActions {
        profile_action,
        save: section.save_clicked,
        save_app_config: section.save_app_config,
        key_config_action: section.key_config_action,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::profile_config::LaneEffectConfig;

    #[test]
    fn general_fps_checkbox_remains_editable_and_persisted_during_play() {
        let ctx = egui::Context::default();
        SettingsNavigation::select(&ctx, SettingsPage::General);
        let text = Localizer::new(AppLocale::En);
        let mut profile = ProfileConfig::new_default("test", "Test", 1);
        profile.ui.show_fps = false;
        let mut app_config = AppConfig::default();
        let mut show_fps = false;
        let mut ir_login = IrLoginUiState::default();
        let mut ir_device_key = IrDeviceKeyUiState::default();
        let mut ir_manual = IrManualUi::new(Default::default());
        let mut profile_manager = ProfileManagerUiState::default();
        let mut key_config = EguiKeyConfigUiState::default();
        let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
        let mut frame = |events| {
            ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
                build_profile_settings_panel(
                    ui,
                    ProfileSettingsPanelContext {
                        player2: None,
                        app_paths: &data.paths,
                        profile: &mut profile,
                        app_config: &mut app_config,
                        show_fps: &mut show_fps,
                        ir_login: &mut ir_login,
                        ir_device_key: &mut ir_device_key,
                        ir_manual: &mut ir_manual,
                        profile_manager: &mut profile_manager,
                        key_config: &mut key_config,
                        profile_root: std::path::Path::new("."),
                        unrestricted: false,
                        text,
                    },
                );
            })
        };
        frame(vec![]);
        let output = frame(vec![]);
        let pos = output
            .shapes
            .iter()
            .find_map(|shape| {
                if let egui::Shape::Text(label) = &shape.shape
                    && label.galley.job.text == text.text("settings-show-fps")
                {
                    Some(label.galley.rect.translate(label.pos.to_vec2()).center())
                } else {
                    None
                }
            })
            .expect("General FPS checkbox is visible");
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
        frame(vec![]);
        assert!(show_fps);
        assert!(profile.ui.show_fps, "restricted restore must preserve the edited UI setting");
    }

    #[test]
    fn play_page_restricts_assist_and_details_but_keeps_live_display_controls_editable() {
        let ctx = egui::Context::default();
        SettingsNavigation::select(&ctx, SettingsPage::Play);
        let text = Localizer::new(AppLocale::En);
        let mut profile = ProfileConfig::new_default("test", "Test", 1);
        profile.play.lane_effect = LaneEffectConfig::Off;
        profile.play.show_hidden_notes = false;
        profile.play.hide_auto_scratch_notes = false;
        profile.play.guide_se = false;
        let mut app_config = AppConfig::default();
        let mut show_fps = false;
        let mut ir_login = IrLoginUiState::default();
        let mut ir_device_key = IrDeviceKeyUiState::default();
        let mut ir_manual = IrManualUi::new(Default::default());
        let mut profile_manager = ProfileManagerUiState::default();
        let mut key_config = EguiKeyConfigUiState::default();
        let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
        let mut frame = |profile: &mut ProfileConfig, events| {
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 4000.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    build_profile_settings_panel(
                        ui,
                        ProfileSettingsPanelContext {
                            player2: None,
                            app_paths: &data.paths,
                            profile,
                            app_config: &mut app_config,
                            show_fps: &mut show_fps,
                            ir_login: &mut ir_login,
                            ir_device_key: &mut ir_device_key,
                            ir_manual: &mut ir_manual,
                            profile_manager: &mut profile_manager,
                            key_config: &mut key_config,
                            profile_root: std::path::Path::new("."),
                            unrestricted: false,
                            text,
                        },
                    );
                },
            )
        };
        let click_checkbox =
            |frame: &mut dyn FnMut(&mut ProfileConfig, Vec<egui::Event>) -> egui::FullOutput,
             profile: &mut ProfileConfig,
             label_key: &str| {
                frame(profile, vec![]);
                let output = frame(profile, vec![]);
                let expected = text.text(label_key);
                let pos = output
                    .shapes
                    .iter()
                    .find_map(|shape| {
                        if let egui::Shape::Text(label) = &shape.shape
                            && label.galley.job.text == expected
                        {
                            Some(label.galley.rect.translate(label.pos.to_vec2()).center())
                        } else {
                            None
                        }
                    })
                    .unwrap_or_else(|| panic!("checkbox {label_key:?} ({expected:?}) is visible"));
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
                frame(profile, vec![]);
            };

        let output = frame(&mut profile, vec![]);
        let mut labels = output.shapes.iter().filter_map(|shape| match &shape.shape {
            egui::Shape::Text(label) => Some(label.galley.job.text.as_str()),
            _ => None,
        });
        for key in [
            "profile-play-title",
            "profile-play-gauge",
            "profile-play-assist",
            "profile-play-hide-auto-scratch-notes",
            "profile-play-key-mode-conversion",
            "profile-play-details",
            "profile-play-bga-display",
            "profile-play-guide-se",
            "profile-display-title",
        ] {
            let expected = text.text(key);
            assert!(labels.any(|label| label == expected), "missing or misplaced {key}");
        }
        click_checkbox(&mut frame, &mut profile, "profile-play-hide-auto-scratch-notes");
        assert!(!profile.play.hide_auto_scratch_notes);
        click_checkbox(&mut frame, &mut profile, "profile-play-guide-se");
        assert!(!profile.play.guide_se);

        click_checkbox(&mut frame, &mut profile, "profile-display-sudden-enabled");
        assert_eq!(profile.play.lane_effect, LaneEffectConfig::Sudden);

        click_checkbox(&mut frame, &mut profile, "profile-display-hidden-enabled");
        assert_eq!(profile.play.lane_effect, LaneEffectConfig::HiddenSudden);

        click_checkbox(&mut frame, &mut profile, "profile-display-show-hidden-notes");
        assert!(profile.play.show_hidden_notes);

        click_checkbox(&mut frame, &mut profile, "profile-display-show-replay-inputs");
        assert!(profile.play.show_replay_inputs);
        click_checkbox(&mut frame, &mut profile, "profile-display-show-replay-inputs");
        assert!(!profile.play.show_replay_inputs);
    }

    #[test]
    fn play_exit_hold_slider_allows_values_down_to_zero_ms() {
        let ctx = egui::Context::default();
        SettingsNavigation::select(&ctx, SettingsPage::Play);
        let text = Localizer::new(AppLocale::En);
        let mut app_config = AppConfig::default();
        let mut show_fps = false;
        let mut ir_login = IrLoginUiState::default();
        let mut ir_device_key = IrDeviceKeyUiState::default();
        let mut ir_manual = IrManualUi::new(Default::default());
        let mut profile_manager = ProfileManagerUiState::default();
        let mut key_config = EguiKeyConfigUiState::default();
        let data = crate::bootstrap::profile_tests::ProfileTestDir::new();

        for expected_ms in [0_u32, 1, 50, 1_000, 5_000] {
            let mut profile = ProfileConfig::new_default("test", "Test", 1);
            profile.play.play_exit_hold_ms = expected_ms;
            let _ = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 4000.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    build_profile_settings_panel(
                        ui,
                        ProfileSettingsPanelContext {
                            player2: None,
                            app_paths: &data.paths,
                            profile: &mut profile,
                            app_config: &mut app_config,
                            show_fps: &mut show_fps,
                            ir_login: &mut ir_login,
                            ir_device_key: &mut ir_device_key,
                            ir_manual: &mut ir_manual,
                            profile_manager: &mut profile_manager,
                            key_config: &mut key_config,
                            profile_root: std::path::Path::new("."),
                            unrestricted: true,
                            text,
                        },
                    );
                },
            );
            assert_eq!(
                profile.play.play_exit_hold_ms, expected_ms,
                "slider must preserve {expected_ms} ms without clamping up"
            );
        }
    }
}
