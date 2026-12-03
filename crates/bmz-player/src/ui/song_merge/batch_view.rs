use super::widgets::{
    card, columns, paint_pill, paint_text, pill, relative, row_background, stat, status_color,
    status_key,
};
use super::*;
use crate::song_merge::reason;
use batch::Status;
use std::collections::BTreeMap;

const ROW_HEIGHT: f32 = 22.0;
const VISIBLE_ROWS: f32 = 12.0;

fn row(entry: &batch::Entry, batch: &batch::Batch) -> Row {
    let name = relative(&entry.source, &batch.source_root);
    let destination = entry
        .routes
        .first()
        .map(|route| relative(&route.destination, &batch.destination_root))
        .unwrap_or_default();
    let kinds = match (&entry.status, &entry.error) {
        (Status::Blocked, Some(error)) => reason::kinds(error),
        _ => BTreeSet::new(),
    };
    Row {
        search: format!("{name}\n{destination}").to_lowercase(),
        name,
        destination,
        more_songs: entry.routes.len().saturating_sub(1),
        routed: entry.routes.iter().map(|route| route.charts.len()).sum(),
        held: entry.held_charts.len(),
        kinds,
    }
}

/// Folders, charts and duplicate bytes still waiting to be applied.
pub(super) fn ready_totals(batch: &batch::Batch) -> (usize, usize, u64) {
    batch.entries.iter().filter(|e| e.status == Status::Ready).fold((0, 0, 0), |acc, e| {
        let charts: usize = e.routes.iter().map(|route| route.charts.len()).sum();
        (acc.0 + 1, acc.1 + charts, acc.2 + e.duplicate_bytes)
    })
}

fn folder_name(path: &str) -> String {
    Path::new(path).file_name().map_or_else(|| path.to_owned(), |n| n.to_string_lossy().into())
}

fn format_timestamp(seconds: i64) -> String {
    let date = crate::datetime::local_datetime(seconds);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        date.year, date.month, date.day, date.hour, date.minute
    )
}

impl MergeUi {
    pub(super) fn set_batch(&mut self, batch: batch::Batch, keep_view: bool) {
        self.rows = batch.entries.iter().map(|entry| row(entry, &batch)).collect();
        let mut counts = BTreeMap::<HoldKind, usize>::new();
        for row in &self.rows {
            for kind in &row.kinds {
                *counts.entry(*kind).or_default() += 1;
            }
        }
        self.reasons = counts.into_iter().collect();
        self.reasons.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        if !keep_view {
            self.batch_selected = None;
            self.filter = Filter::All;
            self.reason_filter = None;
            self.search.clear();
        }
        self.batch = Some(batch);
        self.visible_dirty = true;
    }

    fn clear_batch(&mut self) {
        self.batch = None;
        self.rows.clear();
        self.reasons.clear();
        self.visible.clear();
        self.batch_selected = None;
        self.filter = Filter::All;
        self.reason_filter = None;
        self.restore_report = None;
    }

    pub(super) fn mark_restored(&mut self, backups: &[String]) {
        let Some(batch) = &mut self.batch else {
            return;
        };
        for entry in &mut batch.entries {
            if entry.backup.as_ref().is_some_and(|backup| backups.contains(backup)) {
                entry.backup = None;
                entry.status = Status::Restored;
            }
        }
        self.visible_dirty = true;
    }

    fn update_visible(&mut self) {
        if !self.visible_dirty {
            return;
        }
        self.visible_dirty = false;
        self.visible.clear();
        let Some(batch) = &self.batch else {
            return;
        };
        let needle = self.search.trim().to_lowercase();
        for (i, (entry, row)) in batch.entries.iter().zip(&self.rows).enumerate() {
            let status = match self.filter {
                Filter::All => true,
                Filter::Status(status) => entry.status == status,
            };
            if status
                && self.reason_filter.is_none_or(|kind| row.kinds.contains(&kind))
                && (needle.is_empty() || row.search.contains(&needle))
            {
                self.visible.push(i);
            }
        }
    }

    pub(super) fn show_batch(
        &mut self,
        ui: &mut egui::Ui,
        paths: &AppPaths,
        roots: &[PathEntry],
        prefer_roots: &[PathBuf],
        text: Localizer,
    ) {
        // A preview made with other tie-break folders no longer shows what applying would do.
        if self.batch.as_ref().is_some_and(|batch| {
            let s = batch.summary();
            batch.prefer_roots != prefer_roots && s.applied + s.failed + s.restored == 0
        }) {
            self.clear_batch();
        }
        card(ui, |ui| self.show_batch_target(ui, paths, roots, prefer_roots, text));
        if let Some(report) = &self.restore_report {
            ui.add_space(6.0);
            card(ui, |ui| show_restore_report(ui, report, text));
        }
        if self.batch.is_some() {
            ui.add_space(6.0);
            card(ui, |ui| self.show_batch_results(ui, text));
            if let Some(index) = self.batch_selected {
                ui.add_space(6.0);
                card(ui, |ui| self.show_batch_details(ui, index, paths, roots, text));
            }
            ui.add_space(6.0);
            self.show_batch_actions(ui, roots, text);
        }
        ui.add_space(6.0);
        self.show_batch_history(ui, paths, roots, text);
    }

    fn show_batch_target(
        &mut self,
        ui: &mut egui::Ui,
        paths: &AppPaths,
        roots: &[PathEntry],
        prefer_roots: &[PathBuf],
        text: Localizer,
    ) {
        ui.strong(text.text("merge-batch-step-target"));
        ui.add_space(4.0);
        let mut changed = false;
        egui::Grid::new("merge-batch-target").num_columns(3).spacing([10.0, 6.0]).show(ui, |ui| {
            for (label, field) in [
                ("merge-batch-source", &mut self.batch_source),
                ("merge-batch-destination", &mut self.batch_destination),
            ] {
                ui.label(text.text(label));
                let selected = if field.is_empty() {
                    text.text("common-choose-folder")
                } else {
                    field.clone()
                };
                egui::ComboBox::from_id_salt(label).width(360.0).selected_text(selected).show_ui(
                    ui,
                    |ui| {
                        for root in roots.iter().filter(|r| r.enabled) {
                            changed |=
                                ui.selectable_value(field, root.path.clone(), &root.path).changed();
                        }
                    },
                );
                if ui.button(text.text("common-choose-folder")).clicked()
                    && let Some(dir) = rfd::FileDialog::new().pick_folder()
                {
                    *field = display_path(&dir);
                    changed = true;
                }
                ui.end_row();
            }
            ui.label(text.text("merge-batch-scope"));
            ui.horizontal(|ui| {
                for (only, key) in
                    [(false, "merge-batch-scope-all"), (true, "merge-batch-scope-duplicates")]
                {
                    changed |=
                        ui.radio_value(&mut self.duplicates_only, only, text.text(key)).changed();
                }
            });
            ui.end_row();
            ui.label(text.text("merge-batch-prefer"));
            if prefer_roots.is_empty() {
                ui.weak(text.text("merge-batch-prefer-none"));
            } else {
                let order = prefer_roots
                    .iter()
                    .enumerate()
                    .map(|(i, path)| format!("{}. {}", i + 1, display_path(path)))
                    .collect::<Vec<_>>()
                    .join(
                        "
",
                    );
                ui.weak(tr!(text, "merge-batch-prefer-set", "count" => group(prefer_roots.len())))
                    .on_hover_text(order);
            }
            ui.end_row();
        });
        if changed {
            self.clear_batch();
        }
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let ready = !self.batch_source.is_empty() && !self.batch_destination.is_empty();
            if ui.add_enabled(ready, egui::Button::new(text.text("merge-batch-preview"))).clicked()
            {
                self.start_batch_preview(paths, roots, prefer_roots);
            }
            ui.weak(text.text("merge-batch-preview-hint"));
        });
    }

    fn start_batch_preview(
        &mut self,
        paths: &AppPaths,
        roots: &[PathEntry],
        prefer_roots: &[PathBuf],
    ) {
        let source = PathBuf::from(&self.batch_source);
        let destination = PathBuf::from(&self.batch_destination);
        let (paths, roots, only) = (paths.clone(), roots.to_vec(), self.duplicates_only);
        let prefer_roots = prefer_roots.to_vec();
        let (progress, stop) = (self.progress.clone(), self.stop.clone());
        self.clear_batch();
        self.run(Job::BatchPreview, move || {
            let batch = batch::preview(
                &paths,
                &roots,
                &source,
                &destination,
                only,
                &prefer_roots,
                |done, total| {
                    let mut value = progress.lock().unwrap();
                    *value = (done.max(value.0), total);
                },
                &stop,
            )?;
            Ok(ResultView::Batch(batch, None))
        });
    }

    pub(super) fn start_batch_apply(&mut self, paths: &AppPaths, roots: &[PathEntry]) {
        let Some(mut batch) = self.batch.take() else {
            return;
        };
        let (paths, roots) = (paths.clone(), roots.to_vec());
        let (progress, stop) = (self.progress.clone(), self.stop.clone());
        self.restore_report = None;
        self.run(Job::BatchApply, move || {
            let error = batch::apply(
                &paths,
                &roots,
                &mut batch,
                |done, total| *progress.lock().unwrap() = (done, total),
                &stop,
            )
            .err();
            Ok(ResultView::Batch(batch, error))
        });
    }

    pub(super) fn start_restore(
        &mut self,
        paths: &AppPaths,
        roots: &[PathEntry],
        record: PathBuf,
        only: Option<String>,
    ) {
        let (paths, roots) = (paths.clone(), roots.to_vec());
        let (progress, stop) = (self.progress.clone(), self.stop.clone());
        self.restore_report = None;
        self.run(Job::BatchRestore, move || {
            Ok(ResultView::BatchRestored(batch::restore(
                &paths,
                &roots,
                &record,
                only.as_deref(),
                true,
                |done, total| *progress.lock().unwrap() = (done, total),
                &stop,
            )?))
        });
    }

    fn show_batch_results(&mut self, ui: &mut egui::Ui, text: Localizer) {
        let Some(s) = self.batch.as_ref().map(batch::Batch::summary) else {
            return;
        };
        ui.strong(text.text("merge-batch-step-review"));
        ui.add_space(4.0);
        if s.sources == 0 {
            ui.label(text.text("merge-batch-empty"));
            return;
        }
        let (first, count) = if s.ready == 0 && s.applied > 0 {
            ("merge-batch-stat-applied", s.applied)
        } else {
            ("merge-batch-stat-ready", s.ready)
        };
        ui.columns(4, |cols| {
            let total = format!("{} / {}", group(count), group(s.sources));
            stat(&mut cols[0], &text.text(first), &total);
            stat(&mut cols[1], &text.text("merge-batch-stat-blocked"), &group(s.blocked));
            stat(&mut cols[2], &text.text("merge-batch-stat-routed"), &group(s.routed_charts));
            let bytes = format_bytes(s.duplicate_bytes);
            stat(&mut cols[3], &text.text("merge-batch-stat-bytes"), &bytes);
        });
        self.show_reasons(ui, text);
        self.show_filters(ui, &s, text);
        self.show_table(ui, text);
    }

    fn show_reasons(&mut self, ui: &mut egui::Ui, text: Localizer) {
        let Some(max) = self.reasons.first().map(|(_, n)| *n) else {
            return;
        };
        ui.add_space(8.0);
        ui.weak(text.text("merge-batch-reasons"));
        let width = ui.available_width().min(560.0);
        let (fg, bar) = (ui.visuals().text_color(), ui.visuals().warn_fg_color.gamma_multiply(0.7));
        let mut clicked = None;
        for &(kind, count) in &self.reasons {
            let size = egui::vec2(width, ROW_HEIGHT - 2.0);
            let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
            row_background(ui, rect, self.reason_filter == Some(kind), response.hovered());
            let label = egui::Rect::from_min_max(
                rect.min + egui::vec2(6.0, 0.0),
                egui::pos2(rect.left() + 236.0, rect.bottom()),
            );
            paint_text(ui, label, &text.text(kind.key()), fg, egui::Align::Min);
            let track = egui::Rect::from_min_max(
                egui::pos2(rect.left() + 244.0, rect.center().y - 3.0),
                egui::pos2(rect.right() - 60.0, rect.center().y + 3.0),
            );
            let filled = track.width() * count as f32 / max.max(1) as f32;
            let bar_rect = egui::Rect::from_min_size(track.min, egui::vec2(filled, track.height()));
            ui.painter().rect_filled(bar_rect, 3.0, bar);
            let number = egui::Rect::from_min_max(
                egui::pos2(rect.right() - 54.0, rect.top()),
                rect.max - egui::vec2(6.0, 0.0),
            );
            paint_text(ui, number, &group(count), fg, egui::Align::Max);
            if response.clicked() {
                clicked = Some(kind);
            }
        }
        if let Some(kind) = clicked {
            self.reason_filter = (self.reason_filter != Some(kind)).then_some(kind);
            if self.reason_filter.is_some() {
                self.filter = Filter::Status(Status::Blocked);
            }
            self.visible_dirty = true;
        }
    }

    fn show_filters(&mut self, ui: &mut egui::Ui, s: &batch::Summary, text: Localizer) {
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            let mut filter = self.filter;
            let all = format!("{} {}", text.text("merge-batch-filter-all"), group(s.sources));
            ui.selectable_value(&mut filter, Filter::All, all);
            for (status, count) in [
                (Status::Ready, s.ready),
                (Status::Applied, s.applied),
                (Status::Failed, s.failed),
                (Status::Restored, s.restored),
                (Status::Blocked, s.blocked),
            ] {
                if count > 0 || filter == Filter::Status(status) {
                    let label = format!("{} {}", text.text(status_key(status)), group(count));
                    ui.selectable_value(&mut filter, Filter::Status(status), label);
                }
            }
            if filter != self.filter {
                self.filter = filter;
                if filter != Filter::Status(Status::Blocked) {
                    self.reason_filter = None;
                }
                self.visible_dirty = true;
            }
            if let Some(kind) = self.reason_filter
                && ui.button(format!("{} ×", text.text(kind.key()))).clicked()
            {
                self.reason_filter = None;
                self.visible_dirty = true;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let search = egui::TextEdit::singleline(&mut self.search)
                    .hint_text(text.text("merge-batch-search-hint"))
                    .desired_width(180.0);
                if ui.add(search).changed() {
                    self.visible_dirty = true;
                }
            });
        });
    }

    fn show_table(&mut self, ui: &mut egui::Ui, text: Localizer) {
        self.update_visible();
        let Some(batch) = &self.batch else {
            return;
        };
        ui.add_space(4.0);
        let visuals = ui.visuals().clone();
        let (fg, weak) = (visuals.text_color(), visuals.weak_text_color());
        let size = egui::vec2(ui.available_width(), ROW_HEIGHT);
        let (header, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        let source_root = folder_name(&display_path(&batch.source_root));
        let destination_root = folder_name(&display_path(&batch.destination_root));
        let titles = [
            text.text("merge-batch-col-status"),
            tr!(text, "merge-batch-col-source", "root" => source_root),
            tr!(text, "merge-batch-col-destination", "root" => destination_root),
            text.text("merge-batch-col-charts"),
            text.text("merge-batch-col-bytes"),
        ];
        for (i, (cell, title)) in columns(header).into_iter().zip(&titles).enumerate() {
            let align = if i >= 3 { egui::Align::Max } else { egui::Align::Min };
            paint_text(ui, cell, title, weak, align);
        }
        if self.visible.is_empty() {
            ui.weak(text.text("merge-batch-no-rows"));
            return;
        }
        let mut clicked = None;
        egui::ScrollArea::vertical()
            .id_salt("batch-folders")
            .max_height(ROW_HEIGHT * VISIBLE_ROWS)
            .auto_shrink([false, true])
            .show_rows(ui, ROW_HEIGHT, self.visible.len(), |ui, range| {
                for &i in &self.visible[range] {
                    let (entry, row) = (&batch.entries[i], &self.rows[i]);
                    let size = egui::vec2(ui.available_width(), ROW_HEIGHT);
                    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
                    row_background(ui, rect, self.batch_selected == Some(i), response.hovered());
                    let cells = columns(rect);
                    let color = status_color(ui, entry.status);
                    paint_pill(ui, cells[0], &text.text(status_key(entry.status)), color);
                    paint_text(ui, cells[1], &row.name, fg, egui::Align::Min);
                    let (destination, tint) = match row.kinds.first() {
                        Some(kind) => (text.text(kind.key()), visuals.warn_fg_color),
                        None if row.more_songs > 0 => (
                            tr!(text, "merge-batch-more-songs",
                                "name" => row.destination.clone(),
                                "count" => group(row.more_songs)),
                            fg,
                        ),
                        None => (row.destination.clone(), fg),
                    };
                    paint_text(ui, cells[2], &destination, tint, egui::Align::Min);
                    let charts = format!("{} / {}", group(row.routed), group(row.held));
                    paint_text(ui, cells[3], &charts, fg, egui::Align::Max);
                    let bytes = match entry.duplicate_bytes {
                        0 => "—".to_owned(),
                        bytes => format_bytes(bytes),
                    };
                    paint_text(ui, cells[4], &bytes, fg, egui::Align::Max);
                    if response.clicked() {
                        clicked = Some(i);
                    }
                }
            });
        if let Some(i) = clicked {
            self.batch_selected = (self.batch_selected != Some(i)).then_some(i);
        }
    }

    fn show_batch_details(
        &mut self,
        ui: &mut egui::Ui,
        index: usize,
        paths: &AppPaths,
        roots: &[PathEntry],
        text: Localizer,
    ) {
        let (Some(batch), Some(row)) = (&self.batch, self.rows.get(index)) else {
            return;
        };
        let Some(entry) = batch.entries.get(index) else {
            return;
        };
        let warn = ui.visuals().warn_fg_color;
        ui.horizontal(|ui| {
            ui.strong(&row.name);
            pill(ui, &text.text(status_key(entry.status)), status_color(ui, entry.status));
        });
        ui.weak(display_path(&entry.source));
        if let Some(error) = &entry.error {
            ui.add_space(4.0);
            for line in error.lines().filter(|line| !line.trim().is_empty()) {
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(warn, text.text(reason::classify(line).key()));
                    ui.weak(line);
                });
            }
        }
        if !entry.routes.is_empty() {
            ui.add_space(4.0);
            ui.label(text.text("merge-batch-routes"));
            for route in &entry.routes {
                let added = route.added.len();
                let counts = tr!(text, "merge-batch-route-counts",
                    "charts" => group(route.charts.len()),
                    "added" => group(added),
                    "same" => group(route.charts.len() - added));
                let destination = relative(&route.destination, &batch.destination_root);
                egui::CollapsingHeader::new(format!("→ {destination}  {counts}"))
                    .id_salt(("batch-route", index, &route.destination))
                    .show(ui, |ui| {
                        for (from, to) in &route.charts {
                            let mark = if route.added.contains(from) { "+" } else { "=" };
                            ui.monospace(if from == to {
                                format!("{mark} {}", from.display())
                            } else {
                                format!("{mark} {} → {}", from.display(), to.display())
                            });
                        }
                    });
            }
        }
        if !entry.held_charts.is_empty() {
            ui.add_space(4.0);
            ui.label(tr!(text, "merge-batch-held", "count" => group(entry.held_charts.len())));
            let mut groups = BTreeMap::<HoldKind, Vec<(&PathBuf, &String)>>::new();
            for (path, why) in &entry.held_charts {
                groups.entry(reason::classify(why)).or_default().push((path, why));
            }
            for (kind, charts) in groups {
                egui::CollapsingHeader::new(format!("{}  {}", text.text(kind.key()), charts.len()))
                    .id_salt(("batch-held", index, kind))
                    .show(ui, |ui| {
                        for (path, why) in charts {
                            ui.horizontal_wrapped(|ui| {
                                ui.monospace(path.display().to_string());
                                ui.weak(why);
                            });
                        }
                    });
            }
        }
        if let Some(other) = entry.files_left.checked_sub(entry.held_charts.len())
            && other > 0
        {
            ui.weak(tr!(text, "merge-batch-files-left", "count" => group(other)));
        }
        let mut restore = None;
        if let Some(backup) = &entry.backup {
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.weak(text.text("merge-batch-backup"));
                ui.label(backup);
            });
            if ui.button(text.text("merge-restore")).clicked() {
                restore = Some((backup.clone(), batch.manifest.clone()));
            }
        }
        match restore {
            Some((backup, Some(record))) => self.start_restore(paths, roots, record, Some(backup)),
            Some((backup, None)) => {
                let (paths, roots, backup) = (paths.clone(), roots.to_vec(), PathBuf::from(backup));
                self.run(Job::Other, move || {
                    let source = operations::restore(&paths, &roots, &backup, true)?;
                    Ok(ResultView::Restored { source, backup })
                });
            }
            None => {}
        }
    }

    fn show_batch_actions(&mut self, ui: &mut egui::Ui, roots: &[PathEntry], text: Localizer) {
        let Some(batch) = &self.batch else {
            return;
        };
        let s = batch.summary();
        let (ready, _, ready_bytes) = ready_totals(batch);
        let record = batch.manifest.clone();
        let restorable = batch.entries.iter().filter(|entry| entry.backup.is_some()).count();
        let record_error = batch.manifest_error.clone();
        if s.applied + s.failed > 0 || record_error.is_some() {
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.strong(tr!(text, "merge-batch-result", "applied" => group(s.applied)));
                    if s.failed > 0 {
                        let failed = tr!(text, "merge-batch-result-failed",
                            "failed" => group(s.failed));
                        ui.colored_label(ui.visuals().error_fg_color, failed);
                    }
                });
                if ready > 0 {
                    ui.label(tr!(text, "merge-batch-stopped", "count" => group(ready)));
                }
                if let Some(error) = record_error {
                    let message = tr!(text, "merge-batch-record-error", "error" => error);
                    ui.colored_label(ui.visuals().error_fg_color, message);
                }
                ui.horizontal(|ui| {
                    if s.failed > 0 && ui.button(text.text("merge-batch-show-failed")).clicked() {
                        self.filter = Filter::Status(Status::Failed);
                        self.reason_filter = None;
                        self.visible_dirty = true;
                    }
                    if let Some(record) = record {
                        if restorable > 0
                            && ui.button(text.text("merge-batch-restore-all")).clicked()
                        {
                            self.confirm = Some(Confirm::Restore {
                                record: record.clone(),
                                count: restorable,
                            });
                        }
                        if ui.button(text.text("merge-backups-batch-delete")).clicked() {
                            self.start_find_backups(roots, backups::Scope::Batch(record), false);
                        }
                    }
                });
            });
            ui.add_space(6.0);
        }
        if ready == 0 {
            return;
        }
        egui::Frame::group(ui.style())
            .stroke(ui.visuals().widgets.inactive.fg_stroke)
            .inner_margin(egui::Margin::same(10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.strong(tr!(text, "merge-batch-step-apply", "count" => group(ready)));
                        let hint = tr!(text, "merge-batch-apply-hint",
                            "bytes" => format_bytes(ready_bytes));
                        ui.weak(hint);
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button(text.text("merge-batch-apply")).clicked() {
                            self.confirm = Some(Confirm::Apply);
                        }
                    });
                });
            });
    }

    fn show_batch_history(
        &mut self,
        ui: &mut egui::Ui,
        paths: &AppPaths,
        roots: &[PathEntry],
        text: Localizer,
    ) {
        let header = egui::CollapsingHeader::new(text.text("merge-batch-history"))
            .id_salt("merge-batch-history");
        header.show(ui, |ui| {
            let history = self.history.get_or_insert_with(|| {
                batch::history(paths)
                    .map(|records| {
                        records
                            .into_iter()
                            .map(|(record, manifest)| HistoryRow {
                                record,
                                created: manifest.created,
                                pending: manifest.pending(),
                                total: manifest.entries.len(),
                                source: manifest.source_root,
                                destination: manifest.destination_root,
                            })
                            .collect()
                    })
                    .map_err(|e| format!("{e:#}"))
            });
            let mut restore = None;
            let mut delete = None;
            match history {
                Err(error) => {
                    ui.colored_label(ui.visuals().error_fg_color, error.as_str());
                }
                Ok(rows) if rows.is_empty() => {
                    ui.weak(text.text("merge-batch-history-empty"));
                }
                Ok(rows) => {
                    for row in rows.iter() {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(format_timestamp(row.created));
                            let folders = format!(
                                "{} → {}",
                                folder_name(&row.source),
                                folder_name(&row.destination)
                            );
                            ui.label(folders)
                                .on_hover_text(format!("{}\n{}", row.source, row.destination));
                            ui.weak(tr!(text, "merge-batch-history-pending",
                                "pending" => group(row.pending), "total" => group(row.total)));
                            if ui.button(text.text("merge-batch-restore-all")).clicked() {
                                restore = Some(Confirm::Restore {
                                    record: row.record.clone(),
                                    count: row.pending,
                                });
                            }
                            if ui.button(text.text("merge-backups-batch-delete")).clicked() {
                                delete = Some(row.record.clone());
                            }
                        });
                    }
                }
            }
            if let Some(record) = delete {
                self.start_find_backups(roots, backups::Scope::Batch(record), false);
            }
            if restore.is_some() {
                self.confirm = restore;
            }
        });
    }
}

fn show_restore_report(ui: &mut egui::Ui, report: &batch::RestoreReport, text: Localizer) {
    ui.strong(tr!(text, "merge-batch-restore-result",
        "restored" => group(report.restored.len()), "failed" => group(report.failed.len())));
    if !report.failed.is_empty() {
        ui.collapsing(text.text("merge-batch-restore-failures"), |ui| {
            for failure in &report.failed {
                ui.label(&failure.source);
                ui.weak(&failure.error);
            }
        });
    }
}
