use super::*;

impl ImportFeedback {
    fn show(&self, ui: &mut egui::Ui) {
        if !self.message.is_empty() {
            let color = if self.error { egui::Color32::RED } else { egui::Color32::LIGHT_GREEN };
            ui.colored_label(color, &self.message);
        }
    }
}

impl ScoreImportForm {
    fn set_kind(&mut self, kind: ScoreImportKind) {
        if self.kind != kind {
            self.kind = kind;
            self.replace_device_kind = false;
        }
    }

    fn take_request(&mut self) -> Option<ScoreImportRequest> {
        let path = self.path.trim();
        (!path.is_empty()).then(|| ScoreImportRequest {
            path: PathBuf::from(path),
            kind: self.kind,
            device_type: self.device_type,
            replace_device_kind: std::mem::take(&mut self.replace_device_kind),
        })
    }
}

fn import_device_picker(ui: &mut egui::Ui, device: &mut InputDeviceKind, text: Localizer) {
    ui.horizontal_wrapped(|ui| {
        ui.label(tr!(text, "settings-score-import-device"));
        ui.radio_value(device, InputDeviceKind::Keyboard, tr!(text, "settings-input-keyboard"));
        ui.radio_value(
            device,
            InputDeviceKind::Controller,
            tr!(text, "settings-score-import-controller"),
        );
        ui.radio_value(device, InputDeviceKind::Midi, "MIDI");
    });
}

pub(super) fn build_score_import_section(
    ui: &mut egui::Ui,
    form: &mut ScoreImportForm,
    request: &mut Option<ScoreImportRequest>,
    text: Localizer,
) {
    SettingsSection::new(SettingsPage::Import, tr!(text, "settings-score-import-title"))
        .scope(tr!(text, "settings-scope-profile"))
        .id_salt("settings_score_import")
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label("DB");
                ui.add(egui::TextEdit::singleline(&mut form.path).desired_width(260.0).hint_text(
                    "score.db / scoredatalog.db / scorelog.db / songreview.db / songdata.db / LR2",
                ));
            });
            ui.horizontal(|ui| {
                if ui.button(tr!(text, "common-choose-file")).clicked()
                    && let Some(file) =
                        rfd::FileDialog::new().add_filter("SQLite DB", &["db"]).pick_file()
                {
                    form.path = file.to_string_lossy().into_owned();
                }
                let mut kind = form.kind;
                let lr2 = if kind.uses_lr2_schema() { kind } else { ScoreImportKind::Lr2 };
                egui::ComboBox::from_id_salt("score_import_kind")
                    .selected_text(kind.label())
                    .show_ui(ui, |ui| {
                        for option in [
                            lr2,
                            ScoreImportKind::Beatoraja,
                            ScoreImportKind::Lr2Oraja,
                            ScoreImportKind::Lr2OrajaDx,
                        ] {
                            ui.selectable_value(&mut kind, option, option.label());
                        }
                    });
                form.set_kind(kind);
            });
            if form.kind.uses_lr2_schema() {
                lr2_rule_picker(ui, &mut form.kind, text);
            }
            import_device_picker(ui, &mut form.device_type, text);
            if !form.kind.uses_lr2_schema() {
                ui.checkbox(
                    &mut form.replace_device_kind,
                    tr!(text, "settings-import-replace-device"),
                );
            }
            if ui.button(tr!(text, "settings-score-import-button")).clicked() {
                *request = form.take_request();
            }
            form.feedback.show(ui);
        });
}

fn lr2_rule_picker(ui: &mut egui::Ui, kind: &mut ScoreImportKind, text: Localizer) {
    ui.horizontal_wrapped(|ui| {
        ui.label(tr!(text, "settings-score-import-rule"));
        for target in [ScoreImportKind::Lr2Native, ScoreImportKind::Lr2] {
            ui.radio_value(kind, target, target.rule_mode_enum().display_name());
        }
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
            import_device_picker(ui, device_type, text);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::AppLocale;

    fn click_label(label: &str, mut draw: impl FnMut(&mut egui::Ui)) {
        let ctx = egui::Context::default();
        let mut frame =
            |events| ctx.run_ui(egui::RawInput { events, ..Default::default() }, &mut draw);
        let pos = frame(vec![])
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(s) if s.galley.job.text == label => {
                    Some(s.pos + egui::vec2(2., 2.))
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing label {label}"));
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

    #[test]
    fn lr2_targets_use_the_same_source_schema() {
        let text = Localizer::new(AppLocale::En);
        let mut form = ScoreImportForm { path: "lr2.db".into(), ..Default::default() };
        assert_eq!(form.kind.rule_mode_enum(), RuleMode::Lr2Oraja);
        for target in [RuleMode::Lr2, RuleMode::Lr2Oraja] {
            click_label(target.display_name(), |ui| lr2_rule_picker(ui, &mut form.kind, text));
            let kind = form.take_request().unwrap().kind;
            assert!(kind.uses_lr2_schema());
            assert_eq!(kind.rule_mode_enum(), target);
        }
    }

    #[test]
    fn radio_selection_is_used_for_the_next_import() {
        let text = Localizer::new(AppLocale::En);
        let mut form = ScoreImportForm { path: "score.db".into(), ..Default::default() };
        for (label, expected) in [
            (text.text("settings-score-import-controller"), InputDeviceKind::Controller),
            ("MIDI".into(), InputDeviceKind::Midi),
            (text.text("settings-input-keyboard"), InputDeviceKind::Keyboard),
        ] {
            click_label(&label, |ui| import_device_picker(ui, &mut form.device_type, text));
            assert_eq!(form.take_request().unwrap().device_type, expected);
        }
    }

    #[test]
    fn device_replacement_is_scoped_to_one_request_and_import_kind() {
        let mut form = ScoreImportForm {
            kind: ScoreImportKind::Beatoraja,
            device_type: InputDeviceKind::Controller,
            replace_device_kind: true,
            ..Default::default()
        };
        form.set_kind(ScoreImportKind::Beatoraja);
        assert!(form.take_request().is_none());
        assert!(form.replace_device_kind);
        form.set_kind(ScoreImportKind::Lr2);
        assert!(!form.replace_device_kind);
        form.set_kind(ScoreImportKind::Beatoraja);
        form.path = " missing.db ".into();
        assert!(!form.take_request().unwrap().replace_device_kind);
        form.replace_device_kind = true;
        let request = form.take_request().unwrap();
        assert!(request.replace_device_kind);
        assert_eq!(request.device_type, InputDeviceKind::Controller);
        assert_eq!(request.path, PathBuf::from("missing.db"));
        assert!(!form.take_request().unwrap().replace_device_kind);
    }
}
