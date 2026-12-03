use super::widgets::card;
use super::*;
use crate::song_merge::backups;

impl MergeUi {
    pub(super) fn start_find_backups(
        &mut self,
        roots: &[PathEntry],
        scope: backups::Scope,
        use_everything: bool,
    ) {
        let roots = roots.to_vec();
        self.backup_search = Arc::default();
        let (progress, stop) = (self.backup_search.clone(), self.stop.clone());
        self.found_backups = None;
        self.backup_report = None;
        self.run(Job::FindBackups, move || {
            let found = backups::find(&roots, &scope, use_everything, &progress, &stop)?;
            Ok(ResultView::BackupsFound(found))
        });
    }

    pub(super) fn show_backup_progress(&self, ui: &mut egui::Ui, text: Localizer) {
        let progress = &self.backup_search;
        let files = group(progress.files.load(Ordering::Relaxed));
        ui.vertical(|ui| {
            ui.set_width(320.0_f32.min(ui.available_width()));
            if let Some(&total) = progress.total.get() {
                let done = progress.measured.load(Ordering::Relaxed);
                let caption = tr!(text, "merge-backups-measuring", "done" => group(done),
                    "total" => group(total), "files" => files);
                let label = ui.label(caption);
                let fraction = if total == 0 { 1.0 } else { done as f32 / total as f32 };
                ui.add(egui::ProgressBar::new(fraction).desired_height(6.0)).labelled_by(label.id);
            } else {
                let caption = tr!(text, "merge-backups-finding",
                    "folders" => group(progress.folders.load(Ordering::Relaxed)), "files" => files);
                let label = ui.label(caption);
                let (track, response) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), 6.0),
                    egui::Sense::hover(),
                );
                response.widget_info(|| egui::WidgetInfo::new(egui::WidgetType::ProgressIndicator));
                response.labelled_by(label.id);
                let segment_width = track.width() * 0.25;
                let phase =
                    ui.input(|i| (1.0 - (i.time * std::f64::consts::PI).cos()) as f32 * 0.5);
                let segment = egui::Rect::from_min_size(
                    track.min + egui::vec2((track.width() - segment_width) * phase, 0.0),
                    egui::vec2(segment_width, track.height()),
                );
                ui.painter().rect_filled(track, 3.0, ui.visuals().extreme_bg_color);
                ui.painter().rect_filled(segment, 3.0, ui.visuals().selection.bg_fill);
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
            }
        });
    }

    pub(super) fn start_delete_backups(&mut self, paths: &AppPaths, roots: &[PathEntry]) {
        let Some(found) = self.found_backups.take() else {
            return;
        };
        let (paths, roots) = (paths.clone(), roots.to_vec());
        let (progress, stop) = (self.progress.clone(), self.stop.clone());
        self.run(Job::DeleteBackups, move || {
            let report = backups::delete(
                &paths,
                &roots,
                &found,
                |done, total| *progress.lock().unwrap() = (done, total),
                &stop,
            )?;
            Ok(ResultView::BackupsDeleted(report))
        });
    }

    pub(super) fn show_dismiss_missing(
        &mut self,
        ui: &mut egui::Ui,
        paths: &AppPaths,
        roots: &[PathEntry],
        text: Localizer,
    ) {
        let Some(found) = self.found_backups.as_ref().filter(|f| !f.missing.is_empty()) else {
            return;
        };
        let backups::Scope::Batch(record) = &found.scope else { return };
        let label =
            tr!(text, "merge-backups-dismiss-missing", "count" => group(found.missing.len()));
        if ui
            .button(label)
            .on_hover_ui(|ui| {
                for path in &found.missing {
                    ui.label(path);
                }
            })
            .clicked()
        {
            let (paths, roots, record, selected) =
                (paths.clone(), roots.to_vec(), record.clone(), found.missing.clone());
            self.confirm = None;
            self.run(Job::Other, move || {
                backups::dismiss_missing(&paths, &roots, &record, &selected)
                    .map(ResultView::MissingDismissed)
            });
        }
    }

    pub(super) fn forget_backup_slots(&mut self, slots: &[String]) {
        let gone =
            |backup: &Path| backup.parent().is_some_and(|slot| slots.contains(&display_path(slot)));
        if let Some(applied) = &mut self.pairs.applied
            && applied.backup.as_deref().is_some_and(gone)
        {
            applied.backup = None;
        }
        if let Some(batch) = &mut self.batch {
            for entry in &mut batch.entries {
                if entry.backup.as_deref().is_some_and(|backup| gone(Path::new(backup))) {
                    entry.backup = None;
                }
            }
        }
        self.history = None;
    }

    pub(super) fn show_backup_report(&self, ui: &mut egui::Ui, text: Localizer) {
        let Some(report) = &self.backup_report else {
            return;
        };
        card(ui, |ui| {
            ui.strong(tr!(text, "merge-backups-result",
                "count" => group(report.deleted.len()), "bytes" => format_bytes(report.bytes)));
            let error = ui.visuals().error_fg_color;
            if !report.failed.is_empty() {
                let title =
                    tr!(text, "merge-backups-failed", "count" => group(report.failed.len()));
                egui::CollapsingHeader::new(egui::RichText::new(title).color(error))
                    .id_salt("merge-backups-failed")
                    .show(ui, |ui| {
                        for failure in &report.failed {
                            ui.label(&failure.slot);
                            ui.weak(&failure.error);
                        }
                    });
            }
            if let Some(message) = &report.record_error {
                ui.colored_label(
                    error,
                    tr!(text, "merge-backups-record-error", "error" => message.clone()),
                );
            }
            if !report.marker_errors.is_empty() {
                ui.collapsing(text.text("merge-backups-marker-error"), |ui| {
                    for failure in &report.marker_errors {
                        ui.label(&failure.slot);
                        ui.weak(&failure.error);
                    }
                });
            }
        });
        ui.add_space(6.0);
    }
}

/// Contents of the delete confirmation. Returns whether there is anything to delete.
pub(super) fn show_confirm_body(
    ui: &mut egui::Ui,
    found: Option<&backups::Found>,
    text: Localizer,
) -> bool {
    let Some(found) = found else { return false };
    match &found.scope {
        backups::Scope::Batch(path) => {
            ui.label(text.text("merge-backups-batch-scope"));
            ui.weak(display_path(path));
        }
        backups::Scope::Library => {
            ui.label(text.text("merge-backups-library-scope"));
        }
    }
    if found.slots.is_empty() {
        ui.heading(text.text("merge-backups-none"));
        show_unreadable(ui, found, text);
        return false;
    }
    let locations = found.locations();
    ui.heading(tr!(text, "merge-backups-confirm-title", "count" => group(found.slots.len())));
    egui::Grid::new("merge-backups-confirm-grid").num_columns(2).show(ui, |ui| {
        for (label, value) in [
            ("merge-backups-count", group(found.slots.len())),
            ("merge-backups-bytes", format_bytes(found.bytes())),
        ] {
            ui.weak(text.text(label));
            ui.strong(value);
            ui.end_row();
        }
    });
    let header = format!(
        "{} {}",
        text.text("merge-backups-locations"),
        tr!(text, "merge-backups-locations-value", "count" => group(locations.len()))
    );
    egui::CollapsingHeader::new(header).id_salt("merge-backups-locations").show(ui, |ui| {
        let width = ui.available_width();
        egui::ScrollArea::both().max_height(180.0).max_width(width).show(ui, |ui| {
            egui::Grid::new("merge-backups-location-grid").num_columns(3).striped(true).show(
                ui,
                |ui| {
                    for (dir, count, bytes) in &locations {
                        let parent = dir.parent().unwrap_or(dir);
                        ui.label(display_path(parent)).on_hover_text(display_path(dir));
                        ui.label(group(*count));
                        ui.label(format_bytes(*bytes));
                        ui.end_row();
                    }
                },
            );
        });
    });
    show_unreadable(ui, found, text);
    ui.add_space(6.0);
    ui.label(text.text("merge-backups-confirm-body"));
    true
}

fn show_unreadable(ui: &mut egui::Ui, found: &backups::Found, text: Localizer) {
    if found.unreadable.is_empty() {
        return;
    }
    let message = tr!(text, "merge-backups-unreadable", "count" => group(found.unreadable.len()));
    ui.colored_label(ui.visuals().warn_fg_color, message)
        .on_hover_text(found.unreadable.join("\n"));
}
