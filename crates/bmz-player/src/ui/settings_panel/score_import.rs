use super::*;

impl ImportFeedback {
    fn show(&self, ui: &mut egui::Ui) {
        if !self.message.is_empty() {
            let color = if self.error { egui::Color32::RED } else { egui::Color32::LIGHT_GREEN };
            ui.colored_label(color, &self.message);
        }
    }
}

pub(super) fn build_score_import_section(
    ui: &mut egui::Ui,
    form: &mut ScoreImportForm,
    request: &mut Option<ScoreImportRequest>,
    text: Localizer,
) {
    let ScoreImportForm { path, kind, device_type, replace_device_kind, feedback } = form;
    SettingsSection::new(SettingsPage::Import, tr!(text, "settings-score-import-title"))
        .scope(tr!(text, "settings-scope-profile"))
        .id_salt("settings_score_import")
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label("DB");
                ui.add(egui::TextEdit::singleline(path).desired_width(260.0).hint_text(
                    "score.db / scoredatalog.db / scorelog.db / songreview.db / songdata.db / LR2",
                ));
            });
            ui.horizontal(|ui| {
                if ui.button(tr!(text, "common-choose-file")).clicked()
                    && let Some(file) =
                        rfd::FileDialog::new().add_filter("SQLite DB", &["db"]).pick_file()
                {
                    *path = file.to_string_lossy().into_owned();
                }
                egui::ComboBox::from_id_salt("score_import_kind")
                    .selected_text(kind.label())
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            kind,
                            ScoreImportKind::Lr2,
                            ScoreImportKind::Lr2.label(),
                        );
                        ui.selectable_value(
                            kind,
                            ScoreImportKind::Beatoraja,
                            ScoreImportKind::Beatoraja.label(),
                        );
                        ui.selectable_value(
                            kind,
                            ScoreImportKind::Lr2Oraja,
                            ScoreImportKind::Lr2Oraja.label(),
                        );
                        ui.selectable_value(
                            kind,
                            ScoreImportKind::Lr2OrajaDx,
                            ScoreImportKind::Lr2OrajaDx.label(),
                        );
                    });
            });
            ui.horizontal(|ui| {
                ui.label(tr!(text, "settings-score-import-device"));
                ui.selectable_value(
                    device_type,
                    InputDeviceKind::Keyboard,
                    tr!(text, "settings-input-keyboard"),
                );
                ui.selectable_value(
                    device_type,
                    InputDeviceKind::Controller,
                    tr!(text, "settings-score-import-controller"),
                );
                ui.selectable_value(device_type, InputDeviceKind::Midi, "MIDI");
            });
            if *kind != ScoreImportKind::Lr2 {
                ui.checkbox(replace_device_kind, tr!(text, "settings-import-replace-device"));
            }
            if ui.button(tr!(text, "settings-score-import-button")).clicked() {
                let trimmed = path.trim();
                if trimmed.is_empty() {
                    *request = None;
                } else {
                    *request = Some(ScoreImportRequest {
                        path: PathBuf::from(trimmed),
                        kind: *kind,
                        device_type: *device_type,
                        replace_device_kind: std::mem::take(replace_device_kind),
                    });
                }
            }
            feedback.show(ui);
        });
}

pub(super) fn build_replay_import_section(
    ui: &mut egui::Ui,
    form: &mut ReplayImportForm,
    request: &mut Option<ImportBeatorajaReplaysRequest>,
    cancel: &mut bool,
    profile_root: &Path,
    text: Localizer,
) {
    let ReplayImportForm { path, device_type, replace_device_kind, overwrite, progress, feedback } =
        form;
    SettingsSection::new(SettingsPage::Import, "beatoraja Replay Import (.brd)")
        .scope(tr!(text, "settings-scope-profile"))
        .subpage(1)
        .id_salt("settings_replay_import")
        .show(ui, |ui| {
            ui.label(tr!(text, "settings-replay-import-source"));
            ui.horizontal(|ui| {
                ui.label("PATH");
                ui.add(
                    egui::TextEdit::singleline(path)
                        .desired_width(260.0)
                        .hint_text("player / replay / replaylog / .brd"),
                );
            });
            ui.horizontal(|ui| {
                if ui.button(tr!(text, "common-choose-folder")).clicked()
                    && let Some(folder) = rfd::FileDialog::new().pick_folder()
                {
                    *path = folder.to_string_lossy().into_owned();
                }
                if ui.button(tr!(text, "common-choose-file")).clicked()
                    && let Some(file) =
                        rfd::FileDialog::new().add_filter("beatoraja Replay", &["brd"]).pick_file()
                {
                    *path = file.to_string_lossy().into_owned();
                }
            });
            ui.horizontal(|ui| {
                ui.label(tr!(text, "settings-score-import-device"));
                ui.selectable_value(device_type, InputDeviceKind::Keyboard, "Keyboard");
                ui.selectable_value(device_type, InputDeviceKind::Controller, "Controller");
                ui.selectable_value(device_type, InputDeviceKind::Midi, "MIDI");
            });
            ui.checkbox(replace_device_kind, tr!(text, "settings-import-replace-device"));
            ui.checkbox(overwrite, tr!(text, "settings-replay-import-overwrite"));
            if ui
                .add_enabled(
                    progress.is_none(),
                    egui::Button::new(tr!(text, "settings-score-import-button")),
                )
                .clicked()
            {
                let trimmed = path.trim();
                if trimmed.is_empty() {
                    *request = None;
                } else {
                    let mut next = ImportBeatorajaReplaysRequest::new(trimmed);
                    next.overwrite_protected_slots = *overwrite;
                    next.device_kind = *device_type;
                    next.replace_device_kind = std::mem::take(replace_device_kind);
                    *request = Some(next);
                }
            }
            if let Some(progress) = progress {
                let fraction = if progress.total == 0 {
                    0.0
                } else {
                    progress.done as f32 / progress.total as f32
                };
                ui.add(
                    egui::ProgressBar::new(fraction)
                        .show_percentage()
                        .text(format!("{} / {}", progress.done, progress.total)),
                );
                if ui.button(tr!(text, "common-cancel")).clicked() {
                    *cancel = true;
                }
            }
            ui.small(tr!(text, "settings-replay-import-history"));
            if ui.button(tr!(text, "settings-replay-import-open")).clicked() {
                let path =
                    crate::storage::replay_import::history_directory(&profile_root.join("replay"));
                let path = std::path::absolute(&path).unwrap_or(path);
                if let Err(message) = open_directory(&path, text) {
                    *feedback = ImportFeedback { message, error: true };
                }
            }
            feedback.show(ui);
        });
}
