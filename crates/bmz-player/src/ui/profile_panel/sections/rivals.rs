use super::*;
use crate::config::profile_config::{ChartReplicationModeConfig, RivalEntry, RivalSourceConfig};

pub(in crate::ui::profile_panel) fn build_profile_rival_section(
    ui: &mut egui::Ui,
    paths: &AppPaths,
    section: &mut ProfileSectionContext<'_>,
) {
    let text = section.text;
    SettingsSection::new(SettingsPage::Select, tr!(text, "profile-rivals-title"))
        .scope(tr!(text, "settings-scope-profile"))
        .id_salt("profile_local_rivals")
        .show(ui, |ui| {
            if !section.unrestricted {
                ui.disable();
            }
            ui.small(tr!(text, "profile-rivals-help"));
            let profiles = match section.profile_manager.summaries.get_or_load(paths) {
                Ok(profiles) => profiles,
                Err(error) => {
                    ui.colored_label(egui::Color32::RED, error);
                    return;
                }
            };
            for summary in profiles.iter().filter(|summary| summary.id != section.profile.id) {
                let id = format!("local-profile-{}", summary.id);
                let mut registered =
                    section.profile.rival.entries.iter().any(|entry| entry.id == id);
                if ui
                    .checkbox(&mut registered, format!("{} ({})", summary.display_name, summary.id))
                    .changed()
                {
                    if registered {
                        section.profile.rival.entries.push(RivalEntry {
                            id,
                            display_name: summary.display_name.clone(),
                            source: RivalSourceConfig::LocalProfile,
                            profile_id: summary.id.clone(),
                            path: String::new(),
                            ir_service: String::new(),
                            ir_user_id: String::new(),
                        });
                    } else {
                        section.profile.rival.entries.retain(|entry| entry.id != id);
                        if section.profile.rival.active_rival == id {
                            section.profile.rival.active_rival.clear();
                        }
                    }
                    section.save_clicked = true;
                }
            }
            let ids = crate::screens::select_ir::selectable_rival_ids(section.profile);
            let mut selected = section.profile.rival.active_rival.clone();
            let label = section
                .profile
                .rival
                .entries
                .iter()
                .find(|entry| entry.id == selected)
                .map(|entry| entry.display_name.clone())
                .unwrap_or_else(|| tr!(text, "profile-rivals-none"));
            egui::ComboBox::new("active_local_or_ir_rival", tr!(text, "profile-rivals-active"))
                .selected_text(label)
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        &mut selected,
                        String::new(),
                        tr!(text, "profile-rivals-none"),
                    );
                    for entry in
                        section.profile.rival.entries.iter().filter(|entry| ids.contains(&entry.id))
                    {
                        ui.selectable_value(&mut selected, entry.id.clone(), &entry.display_name);
                    }
                });
            if selected != section.profile.rival.active_rival {
                section.profile.rival.active_rival = selected;
                section.save_clicked = true;
            }
            let mut mode = section.profile.rival.chart_replication_mode;
            egui::ComboBox::new(
                "chart_replication_mode",
                tr!(text, "profile-rivals-chart-replication"),
            )
            .selected_text(mode.as_str())
            .show_ui(ui, |ui| {
                for option in ChartReplicationModeConfig::CYCLE_ORDER {
                    ui.selectable_value(&mut mode, option, option.as_str());
                }
            });
            if mode != section.profile.rival.chart_replication_mode {
                section.profile.rival.chart_replication_mode = mode;
                section.save_clicked = true;
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rival_section_caches_profile_summaries_across_frames_and_refreshes_on_invalidation() {
        let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
        let mut boot = data.boot();
        profile_cmd::create_profile(&data.paths, "rival_a", Some("Rival A"), false).unwrap();

        let ctx = egui::Context::default();
        SettingsNavigation::select(&ctx, SettingsPage::Select);
        let text = Localizer::new(AppLocale::En);
        let mut app_config = AppConfig::default();
        let mut show_fps = false;
        let mut ir_login = IrLoginUiState::default();
        let mut ir_device_key = IrDeviceKeyUiState::default();
        let mut ir_manual = IrManualUi::new(Default::default());
        let mut profile_manager = ProfileManagerUiState::default();
        let mut key_config = EguiKeyConfigUiState::default();

        let mut render = |profile_manager: &mut ProfileManagerUiState| {
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800.0, 600.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    let mut section = ProfileSectionContext {
                        profile: &mut boot.profile_config,
                        app_config: &mut app_config,
                        show_fps: &mut show_fps,
                        ir_login: &mut ir_login,
                        ir_device_key: &mut ir_device_key,
                        ir_manual: &mut ir_manual,
                        profile_manager,
                        key_config: &mut key_config,
                        profile_root: &boot.profile_paths.root_dir,
                        unrestricted: true,
                        text,
                        save_clicked: false,
                        save_app_config: false,
                        key_config_action: None,
                    };
                    build_profile_rival_section(ui, &data.paths, &mut section);
                },
            )
        };

        for _ in 0..5 {
            render(&mut profile_manager);
        }
        assert_eq!(profile_manager.summaries.load_count(), 1);

        profile_cmd::create_profile(&data.paths, "rival_b", Some("Rival B"), false).unwrap();
        let cached = render(&mut profile_manager);
        assert_eq!(profile_manager.summaries.load_count(), 1);
        assert!(!cached.shapes.iter().any(|shape| matches!(
            &shape.shape,
            egui::Shape::Text(label) if label.galley.job.text == "Rival B (rival_b)"
        )));

        profile_manager.summaries.invalidate();
        let refreshed = render(&mut profile_manager);
        assert_eq!(profile_manager.summaries.load_count(), 2);
        assert!(refreshed.shapes.iter().any(|shape| matches!(
            &shape.shape,
            egui::Shape::Text(label) if label.galley.job.text == "Rival B (rival_b)"
        )));
    }
}
