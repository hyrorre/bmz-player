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
    can_delete_imports: bool,
    imports: &mut EguiImportActions,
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
            if ui
                .add_enabled(
                    form.deletion.pending.is_none() && form.deletion.preview.is_none(),
                    egui::Button::new(tr!(text, "settings-score-import-button")),
                )
                .clicked()
            {
                imports.score = form.take_request();
            }
            form.feedback.show(ui);
            ui.separator();
            ui.add_enabled_ui(can_delete_imports, |ui| {
                imports.delete = delete_imports(ui, &mut form.deletion, text);
            });
        });
}

fn deletion_rule_picker(ui: &mut egui::Ui, rule: &mut Option<RuleMode>, text: Localizer) {
    ui.horizontal_wrapped(|ui| {
        ui.label(tr!(text, "import-delete-rule"));
        ui.radio_value(rule, None, tr!(text, "import-delete-all"));
        for target in [RuleMode::Beatoraja, RuleMode::Lr2Oraja, RuleMode::Dx, RuleMode::Lr2] {
            ui.radio_value(rule, Some(target), target.display_name());
        }
    });
}

fn delete_imports(
    ui: &mut egui::Ui,
    form: &mut ImportDeleteForm,
    text: Localizer,
) -> Option<ImportDeleteRequest> {
    ui.strong(tr!(text, "import-delete-title"));
    ui.label(tr!(text, "import-delete-help"));
    // egui::Modal uses its own layer, so it does not inherit a disabled parent.
    if !ui.is_enabled() {
        form.dismiss_preview();
    }
    if form.pending.is_some() {
        ui.spinner();
        return None;
    }
    let previous = form.rule;
    deletion_rule_picker(ui, &mut form.rule, text);
    if previous != form.rule {
        form.feedback = Default::default();
        form.preview = None;
    }
    let label = tr!(text, "import-delete-open");
    if ui.add(widgets::danger_button(ui, &label)).clicked() {
        return Some(ImportDeleteRequest::Preview(form.rule));
    }
    form.feedback.show(ui);
    let preview = form.preview.as_ref()?;
    let mut confirm = false;
    let mut cancel = false;
    let dialog = egui::Modal::new(egui::Id::new("delete_imported_scores"));
    let modal = dialog.show(ui.ctx(), |ui| {
        ui.set_min_width(380.);
        ui.set_max_width(500.);
        ui.heading(tr!(text, "import-delete-title"));
        ui.label(tr!(text, "import-delete-help"));
        ui.horizontal(|ui| {
            ui.strong(tr!(text, "import-delete-rule"));
            let rule = preview
                .rule
                .map_or_else(|| text.text("import-delete-all"), |r| r.display_name().to_owned());
            ui.label(rule);
        });
        egui::Grid::new("import_delete_sources").show(ui, |ui| {
            let sources = ["LR2", "beatoraja", "LR2oraja", "LR2oraja (DX Mode)"];
            for (label, count) in sources.into_iter().zip(preview.sources) {
                if count > 0 {
                    ui.label(label);
                    ui.label(count.to_string());
                    ui.end_row();
                }
            }
        });
        let (songs, courses) = preview.counts();
        ui.label(tr!(
            text, "import-delete-counts",
            "songs" => songs.to_string(),
            "courses" => courses.to_string(),
            "updates" => preview.updates.to_string()
        ));
        if preview.stats {
            ui.label(tr!(text, "import-delete-stats"));
        } else if preview.rule.is_some() {
            ui.label(tr!(text, "import-delete-keep-stats"));
        }
        ui.label(tr!(text, "delete-score-irreversible-note"));
        ui.horizontal(|ui| {
            cancel = ui.button(tr!(text, "common-cancel")).clicked();
            let delete = tr!(text, "delete-score-confirm-delete");
            confirm = ui.add(widgets::danger_button(ui, &delete)).clicked();
        });
    });
    if cancel || modal.should_close() {
        form.preview = None;
    } else if confirm {
        return form.preview.take().map(ImportDeleteRequest::Confirm);
    }
    None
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
    deleting_imports: bool,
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
                    progress.is_none() && !deleting_imports,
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
        frame(vec![]);
        frame(vec![]);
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
    fn import_deletion_drops_the_preview_in_a_disabled_panel() {
        use crate::storage::score_db::{ScoreDatabase, delete_imports::ImportDeletion};

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("score.db");
        crate::storage::migration::migrate_score_db(&path).unwrap();
        let db = ScoreDatabase::open(&path).unwrap();
        db.conn().execute("INSERT INTO imported_key_press_counts VALUES(1,1,1,5)", []).unwrap();
        let plan = ImportDeletion::preview(db, None).unwrap();
        let mut form = ImportDeleteForm { preview: Some(Box::new(plan)), ..Default::default() };
        let ctx = egui::Context::default();
        let text = Localizer::new(AppLocale::En);
        let _ = ctx.run_ui(Default::default(), |ui| {
            ui.add_enabled_ui(false, |ui| {
                assert!(delete_imports(ui, &mut form, text).is_none());
            });
        });
        assert!(form.preview.is_none());
    }

    #[test]
    fn import_deletion_ignores_a_late_preview_without_discarding_confirmed_results() {
        let mut form = ImportDeleteForm::default();
        form.begin(&ImportDeleteRequest::Preview(None));
        assert!(!form.blocks_game_input());
        form.dismiss_preview();
        assert!(!form.blocks_game_input());
        assert!(form.pending.is_some());
        form.finish(None, ImportFeedback { message: "stale".into(), error: true });
        assert!(form.pending.is_none());
        assert!(form.feedback.message.is_empty());

        form.pending = Some(ImportDeleteTask::Delete);
        assert!(form.blocks_game_input());
        form.dismiss_preview();
        assert!(form.blocks_game_input());
        form.finish(None, ImportFeedback { message: "deleted".into(), error: false });
        assert!(!form.blocks_game_input());
        assert_eq!(form.feedback.message, "deleted");
    }

    #[test]
    fn deletion_modal_requires_explicit_confirmation() {
        use crate::storage::score_db::{ScoreDatabase, delete_imports::ImportDeletion};
        let text = Localizer::new(AppLocale::En);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("score.db");
        crate::storage::migration::migrate_score_db(&path).unwrap();
        let db = ScoreDatabase::open(&path).unwrap();
        db.conn().execute("INSERT INTO imported_key_press_counts VALUES(1,1,1,5)", []).unwrap();
        for (key, expected) in [("common-cancel", false), ("delete-score-confirm-delete", true)] {
            let plan = ImportDeletion::preview(ScoreDatabase::open(&path).unwrap(), None).unwrap();
            let mut form = ImportDeleteForm { preview: Some(Box::new(plan)), ..Default::default() };
            assert!(form.blocks_game_input());
            let mut confirmed = false;
            click_label(&text.text(key), |ui| {
                if let Some(request @ ImportDeleteRequest::Confirm(_)) =
                    delete_imports(ui, &mut form, text)
                {
                    confirmed = true;
                    form.begin(&request);
                }
            });
            assert!(form.preview.is_none());
            assert_eq!(confirmed, expected);
            form.dismiss_preview();
            assert_eq!(form.blocks_game_input(), expected);
            form.finish(None, ImportFeedback { message: "failed".into(), error: true });
            assert!(!form.blocks_game_input());
        }
    }

    #[test]
    fn deletion_picker_includes_lr2_and_all_rules() {
        let text = Localizer::new(AppLocale::En);
        let mut rule = None;
        for target in [RuleMode::Beatoraja, RuleMode::Lr2Oraja, RuleMode::Dx, RuleMode::Lr2] {
            click_label(target.display_name(), |ui| deletion_rule_picker(ui, &mut rule, text));
            assert_eq!(rule, Some(target));
        }
        click_label(&text.text("import-delete-all"), |ui| {
            deletion_rule_picker(ui, &mut rule, text)
        });
        assert_eq!(rule, None);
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
