use super::*;

pub(in crate::ui::profile_panel) fn build_profile_display_section(
    ui: &mut egui::Ui,
    section: &mut ProfileSectionContext<'_>,
) {
    let profile = &mut *section.profile;
    let text = section.text;
    SettingsSection::new(SettingsPage::Play, tr!(text, "profile-display-title"))
        .scope(tr!(text, "settings-scope-profile"))
        .id_salt("profile_display")
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                let label = tr!(text, "profile-display-hispeed-transition");
                ui.add(
                    egui::Slider::new(
                        &mut profile.lane.hispeed_transition_ms,
                        0..=crate::config::profile_config::HISPEED_TRANSITION_MS_MAX,
                    )
                    .suffix(" ms")
                    .text(&label),
                );
                setting_help(ui, text, &label, "profile-display-hispeed-transition-help");
            });
            ui.horizontal_wrapped(|ui| {
                let label = tr!(text, "profile-display-invert-e2-key-green-number");
                ui.checkbox(&mut profile.input.invert_e2_key_green_number, &label);
                setting_help(ui, text, &label, "profile-display-invert-e2-key-green-number-help");
            });
            ui.horizontal_wrapped(|ui| {
                let label = tr!(text, "profile-display-show-hidden-notes");
                ui.checkbox(&mut profile.play.show_hidden_notes, &label);
                setting_help(ui, text, &label, "settings-entry-description-show-hidden-notes");
            });
            ui.horizontal_wrapped(|ui| {
                let label = tr!(text, "profile-display-show-replay-inputs");
                ui.add_enabled(
                    section.unrestricted,
                    egui::Checkbox::new(&mut profile.play.show_replay_inputs, &label),
                );
                setting_help(ui, text, &label, "settings-entry-description-show-replay-inputs");
            });
        });
}
