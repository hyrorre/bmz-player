use super::*;

pub(in crate::ui) fn build_settings_panel(
    ui: &mut egui::Ui,
    config: &mut AppConfig,
    profile: &mut ProfileConfig,
    show_fps: &mut bool,
    editable: bool,
    text: Localizer,
    mut state: SettingsPanelState<'_>,
    settings: &mut EguiSettingsActions,
    library: &mut EguiLibraryActions,
) {
    let unrestricted = editable;
    let editable = editable || SettingsNavigation::load(ui.ctx()).page.editable_during_play();
    // Disabled widgets can still normalize values while building their contents.
    let mut readonly_config = (!editable).then(|| config.clone());
    let config = readonly_config.as_mut().unwrap_or(config);
    if !editable {
        ui.label(tr!(text, "settings-disabled-during-play"));
        ui.separator();
    }
    ui.add_enabled_ui(editable, |ui| {
        settings.save_app |= build_library_settings_sections(
            ui,
            config,
            state.library_input,
            text,
            state.library,
            state.data_dir,
            state.profile_root,
            library,
        );
        build_audio_video_settings_sections(
            ui,
            AudioVideoSectionContext {
                window: state.window,
                unrestricted,
                config,
                profile,
                show_fps,
                text,
                state: &mut state,
                apply_audio: &mut settings.devices.reopen_audio,
                save_profile: &mut settings.save_profile,
            },
        );
        SettingsSection::new(SettingsPage::Audio, tr!(text, "mixer-title"))
            .scope(tr!(text, "settings-scope-profile"))
            .id_salt("profile_audio_mixer")
            .show(ui, |ui| mixer::show(ui, &mut profile.audio_mix.mixer, text));
        build_integration_settings_sections(
            ui,
            config,
            text,
            &mut state,
            &mut settings.save_app,
            &mut settings.check_for_update,
            &mut settings.devices.sync_obs,
        );
    });
    settings.save_app |= settings.devices.reopen_audio;
}
