pub(in crate::ui) fn build_profile_manager_section(
    ui: &mut egui::Ui,
    app_paths: &AppPaths,
    profile: &ProfileConfig,
    state: &mut ProfileManagerUiState,
    editable: bool,
    text: Localizer,
) -> Option<ProfileManagerAction> {
    let mut action = None;
    SettingsSection::new(SettingsPage::Profile, tr!(text, "profile-manager-title"))
        .scope(tr!(text, "settings-scope-app"))
        .id_salt("profile_manager")
        .show(ui, |ui| {
            if !editable || !state.available || state.busy {
                ui.label(tr!(text, "profile-manager-unavailable"));
                ui.disable();
            }
            let locked = state.switch_locked;
            if locked {
                ui.label(tr!(text, "profile-manager-arena-locked"));
            }
            let profiles = match state.summaries.get_or_load(app_paths) {
                Ok(profiles) => profiles,
                Err(error) => {
                    ui.colored_label(egui::Color32::RED, error);
                    return;
                }
            };

            if state.copy_source_id.is_empty() {
                state.copy_source_id = profile.id.clone();
            }
            if state.selected_id.is_empty() {
                state.selected_id = profile.id.clone();
            }

            ui.horizontal(|ui| {
                ui.label(tr!(text, "profile-manager-current"));
                ui.monospace(&profile.id);
            });
            ui.horizontal(|ui| {
                ui.label(tr!(text, "profile-manager-target"));
                egui::ComboBox::from_id_salt("profile_switch_target")
                    .selected_text(profile_selection_label(profiles, &state.selected_id))
                    .show_ui(ui, |ui| {
                        for summary in profiles {
                            let label = profile_selection_label(profiles, &summary.id);
                            ui.selectable_value(&mut state.selected_id, summary.id.clone(), label);
                        }
                    });
                if ui
                    .add_enabled(
                        !locked && state.selected_id != profile.id,
                        egui::Button::new(tr!(text, "profile-manager-switch")),
                    )
                    .clicked()
                {
                    action = Some(ProfileManagerAction::Switch(state.selected_id.clone()));
                }
            });

            ui.separator();
            ui.label(tr!(text, "profile-manager-create-title"));
            ui.horizontal(|ui| {
                ui.label("ID");
                profile_id_text_edit(ui, &mut state.create_id);
            });
            ui.horizontal(|ui| {
                ui.label(tr!(text, "profile-display-name"));
                ui.text_edit_singleline(&mut state.create_display_name);
            });
            let mut create_activate = state.create_activate && !locked;
            let checkbox =
                egui::Checkbox::new(&mut create_activate, tr!(text, "profile-manager-activate"));
            if ui.add_enabled(!locked, checkbox).changed() {
                state.create_activate = create_activate;
            }
            if ui.button(tr!(text, "profile-manager-create")).clicked() {
                let id = state.create_id.trim().to_string();
                let display_name =
                    trimmed_non_empty(&state.create_display_name).map(str::to_string);
                action = Some(ProfileManagerAction::Create {
                    id,
                    display_name,
                    activate: create_activate,
                });
            }

            ui.separator();
            ui.label(tr!(text, "profile-manager-copy-title"));
            ui.horizontal(|ui| {
                ui.label(tr!(text, "profile-manager-copy-source"));
                egui::ComboBox::from_id_salt("profile_copy_source")
                    .selected_text(profile_selection_label(profiles, &state.copy_source_id))
                    .show_ui(ui, |ui| {
                        for summary in profiles {
                            let selected = summary.id == state.copy_source_id;
                            let label = profile_selection_label(profiles, &summary.id);
                            if ui.selectable_label(selected, label).clicked() {
                                state.copy_source_id = summary.id.clone();
                            }
                        }
                    });
            });
            ui.horizontal(|ui| {
                ui.label(tr!(text, "profile-manager-new-id"));
                profile_id_text_edit(ui, &mut state.copy_target_id);
            });
            ui.horizontal(|ui| {
                ui.label(tr!(text, "profile-display-name"));
                ui.text_edit_singleline(&mut state.copy_display_name);
            });
            let mut copy_activate = state.copy_activate && !locked;
            let checkbox =
                egui::Checkbox::new(&mut copy_activate, tr!(text, "profile-manager-activate"));
            if ui.add_enabled(!locked, checkbox).changed() {
                state.copy_activate = copy_activate;
            }
            if ui.button(tr!(text, "profile-manager-copy")).clicked() {
                let source_id = state.copy_source_id.trim().to_string();
                let target_id = state.copy_target_id.trim().to_string();
                let display_name = trimmed_non_empty(&state.copy_display_name).map(str::to_string);
                action = Some(ProfileManagerAction::Copy {
                    source_id,
                    id: target_id,
                    display_name,
                    activate: copy_activate,
                });
            }

            if !state.message.is_empty() {
                ui.colored_label(egui::Color32::LIGHT_GREEN, state.message.as_str());
            }
            if !state.error.is_empty() {
                ui.colored_label(egui::Color32::RED, state.error.as_str());
            }
        });
    action
}
use super::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_manager_requests_switch_only_when_available_and_does_not_activate_itself() {
        let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
        let boot = data.boot();
        profile_cmd::create_profile(&data.paths, "other", None, false).unwrap();
        for (available, busy, editable, switch_locked) in [
            (true, false, true, false),
            (false, false, true, false),
            (true, true, true, false),
            (true, false, false, false),
            (true, false, true, true),
        ] {
            let ctx = egui::Context::default();
            SettingsNavigation::select(&ctx, SettingsPage::Profile);
            let text = Localizer::new(AppLocale::En);
            let mut state = ProfileManagerUiState {
                selected_id: "other".into(),
                available,
                busy,
                switch_locked,
                ..Default::default()
            };
            let mut actions = Vec::new();
            let mut frame = |events| {
                ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
                    if let Some(action) = build_profile_manager_section(
                        ui,
                        &data.paths,
                        &boot.profile_config,
                        &mut state,
                        editable,
                        text,
                    ) {
                        actions.push(action);
                    }
                })
            };
            frame(vec![]);
            let output = frame(vec![]);
            let pos = output
                .shapes
                .iter()
                .find_map(|shape| {
                    if let egui::Shape::Text(label) = &shape.shape
                        && label.galley.job.text == text.text("profile-manager-switch")
                    {
                        Some(label.galley.rect.translate(label.pos.to_vec2()).center())
                    } else {
                        None
                    }
                })
                .expect("switch button is visible");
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
            if available && !busy && editable && !switch_locked {
                assert!(
                    matches!(actions.as_slice(), [ProfileManagerAction::Switch(id)] if id == "other")
                );
            } else {
                assert!(actions.is_empty());
            }
            assert_eq!(boot.profile_config.id, "default");
            assert_eq!(
                crate::config::load::load_app_config(&data.paths.config_toml)
                    .unwrap()
                    .active_profile,
                "default"
            );
        }
    }

    #[test]
    fn profile_manager_still_creates_while_switching_is_locked() {
        let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
        let boot = data.boot();
        let ctx = egui::Context::default();
        SettingsNavigation::select(&ctx, SettingsPage::Profile);
        let text = Localizer::new(AppLocale::En);
        let mut state = ProfileManagerUiState {
            available: true,
            switch_locked: true,
            create_id: "new".into(),
            create_activate: true,
            ..Default::default()
        };
        let mut actions = Vec::new();
        let mut frame = |events| {
            ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
                actions.extend(build_profile_manager_section(
                    ui,
                    &data.paths,
                    &boot.profile_config,
                    &mut state,
                    true,
                    text,
                ));
            })
        };
        frame(vec![]);
        let output = frame(vec![]);
        let find = |label: String| {
            output.shapes.iter().find_map(|shape| match &shape.shape {
                egui::Shape::Text(shown) if shown.galley.job.text == label => {
                    Some(shown.galley.rect.translate(shown.pos.to_vec2()).center())
                }
                _ => None,
            })
        };
        assert!(find(text.text("profile-manager-arena-locked")).is_some(), "the reason is shown");
        let pos = find(text.text("profile-manager-create")).expect("create button is visible");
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
        assert!(
            matches!(
                actions.as_slice(),
                [ProfileManagerAction::Create { id, activate: false, .. }] if id == "new"
            ),
            "{actions:?}"
        );
    }

    #[test]
    fn profile_manager_caches_profile_summaries_across_frames() {
        let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
        let boot = data.boot();
        profile_cmd::create_profile(&data.paths, "other", Some("Other"), false).unwrap();
        let ctx = egui::Context::default();
        SettingsNavigation::select(&ctx, SettingsPage::Profile);
        let text = Localizer::new(AppLocale::En);
        let mut state = ProfileManagerUiState { available: true, ..Default::default() };

        for _ in 0..5 {
            let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
                build_profile_manager_section(
                    ui,
                    &data.paths,
                    &boot.profile_config,
                    &mut state,
                    true,
                    text,
                );
            });
        }
        assert_eq!(state.summaries.load_count(), 1);
    }
}
