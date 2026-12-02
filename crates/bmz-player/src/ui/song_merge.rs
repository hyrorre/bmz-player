use super::*;

#[cfg(test)]
mod tests;

use crate::paths::display_library_path as display_path;
use crate::song_merge::{
    MergePlan, batch,
    candidates::{self, Candidate},
    operations, plan_both_directions,
};
use crate::storage::library_db::LibraryDatabase;
use std::{
    path::PathBuf,
    sync::{Arc, mpsc},
};

enum ResultView {
    Batch(batch::Batch),
    Candidates(Vec<Candidate>),
    Preview(Vec<Result<Arc<MergePlan>, String>>, Vec<PathBuf>),
    Applied(PathBuf, PathBuf),
    Restored { source: PathBuf, backup: PathBuf },
}

#[derive(Default)]
pub(super) struct MergeUi {
    batch_source: String,
    batch_destination: String,
    duplicates_only: bool,
    batch: Option<batch::Batch>,
    batch_selected: Option<usize>,
    progress: Arc<std::sync::Mutex<(usize, usize)>>,
    pub(super) batch_changed: bool,
    root: Option<String>,
    candidates: Vec<Candidate>,
    searched: bool,
    selected: Option<usize>,
    preview: Option<Arc<MergePlan>>,
    directions: Vec<Result<Arc<MergePlan>, String>>,
    prefer_roots: Vec<PathBuf>,
    backup: Option<PathBuf>,
    error: Option<String>,
    pending: Option<mpsc::Receiver<anyhow::Result<ResultView>>>,
}

impl MergeUi {
    fn run(&mut self, job: impl FnOnce() -> anyhow::Result<ResultView> + Send + 'static) {
        let (tx, rx) = mpsc::channel();
        self.error = None;
        *self.progress.lock().unwrap() = (0, 0);
        match std::thread::Builder::new().name("song-folder-merge".into()).spawn(move || {
            let _ = tx.send(job());
        }) {
            Ok(_) => self.pending = Some(rx),
            Err(e) => self.error = Some(e.to_string()),
        }
    }
    pub(super) fn poll(&mut self) -> Option<PathBuf> {
        let result = match self.pending.as_ref()?.try_recv() {
            Ok(r) => r,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(_) => Err(anyhow::anyhow!("song merge worker disconnected")),
        };
        self.pending = None;
        match result {
            Ok(ResultView::Batch(batch)) => {
                self.batch_selected = None;
                let summary = batch.summary();
                if summary.applied + summary.failed > 0 {
                    self.clear_candidates();
                    self.batch_changed = true;
                }
                self.batch = Some(batch);
            }
            Ok(ResultView::Candidates(v)) => {
                self.searched = true;
                self.candidates = v;
                self.selected = None;
                self.preview = None;
                self.directions.clear();
            }
            Ok(ResultView::Preview(plans, roots)) => {
                self.directions = plans;
                self.prefer_roots = roots;
            }
            Ok(ResultView::Applied(backup, dest)) => {
                self.batch = None;
                self.backup = Some(backup);
                self.clear_candidates();
                return Some(dest);
            }
            Ok(ResultView::Restored { source, backup }) => {
                if let Some(batch) = &mut self.batch {
                    let backup = display_path(&backup);
                    for entry in &mut batch.entries {
                        if entry.backup.as_ref() == Some(&backup) {
                            entry.backup = None;
                            entry.status = batch::Status::Restored;
                        }
                    }
                }
                self.backup = None;
                self.clear_candidates();
                return Some(source);
            }
            Err(e) => self.error = Some(format!("{e:#}")),
        }
        None
    }
    fn clear_candidates(&mut self) {
        self.selected = None;
        self.preview = None;
        self.directions.clear();
        self.candidates.clear();
        self.searched = false;
    }
    fn show_batch(
        &mut self,
        ui: &mut egui::Ui,
        paths: &AppPaths,
        roots: &[PathEntry],
        text: Localizer,
    ) {
        let mut changed = false;
        for (label, field) in [
            ("merge-batch-source", &mut self.batch_source),
            ("merge-batch-destination", &mut self.batch_destination),
        ] {
            ui.horizontal(|ui| {
                ui.label(text.text(label));
                egui::ComboBox::from_id_salt(label)
                    .selected_text(if field.is_empty() {
                        text.text("common-choose-folder")
                    } else {
                        field.clone()
                    })
                    .show_ui(ui, |ui| {
                        for root in roots.iter().filter(|r| r.enabled) {
                            changed |=
                                ui.selectable_value(field, root.path.clone(), &root.path).changed();
                        }
                    });
                if ui.button(text.text("common-choose-folder")).clicked()
                    && let Some(dir) = rfd::FileDialog::new().pick_folder()
                {
                    *field = display_path(&dir);
                    changed = true;
                }
            });
        }
        changed |= ui
            .checkbox(&mut self.duplicates_only, text.text("merge-batch-duplicates-only"))
            .changed();
        if changed {
            self.batch = None;
        }
        if ui
            .add_enabled(
                !self.batch_source.is_empty() && !self.batch_destination.is_empty(),
                egui::Button::new(text.text("merge-batch-preview")),
            )
            .clicked()
        {
            let (src, dst) =
                (PathBuf::from(&self.batch_source), PathBuf::from(&self.batch_destination));
            let paths = paths.clone();
            let roots = roots.to_vec();
            let only = self.duplicates_only;
            let progress = self.progress.clone();
            self.batch = None;
            self.run(move || {
                Ok(ResultView::Batch(batch::preview(&paths, &roots, &src, &dst, only, |i, n| {
                    let mut v = progress.lock().unwrap();
                    *v = (i.max(v.0), n);
                })?))
            });
            return;
        }
        let Some(batch) = &self.batch else {
            return;
        };
        let s = batch.summary();
        ui.label(tr!(text, "merge-batch-summary",
            "total" => s.sources, "ready" => s.ready, "blocked" => s.blocked,
            "applied" => s.applied, "failed" => s.failed));
        ui.label(tr!(text, "merge-direction-summary",
            "routed" => s.routed_charts, "held" => s.held_charts, "bytes" => s.duplicate_bytes));
        if s.ready > 0 && ui.button(text.text("merge-batch-apply")).clicked() {
            let batch = self.batch.take().unwrap();
            let (paths, roots, progress) = (paths.clone(), roots.to_vec(), self.progress.clone());
            self.run(move || {
                Ok(ResultView::Batch(batch::apply(&paths, &roots, batch, |i, n| {
                    *progress.lock().unwrap() = (i, n)
                })?))
            });
            return;
        }
        let mut restore = None;
        egui::ScrollArea::vertical().id_salt("batch-folders").max_height(160.).show_rows(
            ui,
            ui.spacing().interact_size.y,
            batch.entries.len(),
            |ui, range| {
                for i in range {
                    let row = &batch.entries[i];
                    let label = match row.status {
                        batch::Status::Ready => "merge-batch-ready",
                        batch::Status::Blocked => "merge-batch-blocked",
                        batch::Status::Applied => "merge-batch-applied",
                        batch::Status::Failed => "merge-batch-failed",
                        batch::Status::Restored => "merge-batch-restored",
                    };
                    if ui
                        .selectable_label(
                            self.batch_selected == Some(i),
                            format!("{} · {}", text.text(label), display_path(&row.source)),
                        )
                        .clicked()
                    {
                        self.batch_selected = Some(i);
                    }
                }
            },
        );
        if let Some(row) = self.batch_selected.and_then(|i| batch.entries.get(i)) {
            egui::ScrollArea::vertical().id_salt("batch-details").max_height(180.).show(ui, |ui| {
                if let Some(error) = &row.error {
                    ui.colored_label(egui::Color32::YELLOW, error);
                }
                for route in &row.routes {
                    ui.label(display_path(&route.destination));
                    for (from, to) in &route.charts {
                        ui.monospace(format!("{} → {}", from.display(), to.display()));
                    }
                }
                for (path, why) in &row.held_charts {
                    ui.monospace(format!("{} · {why}", path.display()));
                }
                if let Some(backup) = &row.backup {
                    ui.label(backup);
                    if ui.button(text.text("merge-restore")).clicked() {
                        restore = Some(PathBuf::from(backup));
                    }
                }
            });
        }
        if let Some(backup) = restore {
            let (paths, roots) = (paths.clone(), roots.to_vec());
            self.run(move || {
                Ok(ResultView::Restored {
                    source: operations::restore(&paths, &roots, &backup, true)?,
                    backup,
                })
            });
        }
    }

    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        paths: &AppPaths,
        roots: &[PathEntry],
        prefer_roots: &[PathBuf],
        enabled: bool,
        text: Localizer,
    ) {
        if self.pending.is_some() {
            ui.spinner();
            let (done, total) = *self.progress.lock().unwrap();
            if total > 0 {
                ui.label(format!("{done} / {total}"));
            }
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
            return;
        }
        if self.prefer_roots != prefer_roots {
            self.preview = None;
            self.directions.clear();
        }
        if let Some(err) = &self.error {
            ui.colored_label(egui::Color32::LIGHT_RED, err);
        }
        ui.add_enabled_ui(enabled, |ui| {
            ui.collapsing(text.text("merge-batch-title"), |ui| self.show_batch(ui, paths, roots, text));
            let before = self.root.clone();
            egui::ComboBox::from_id_salt("song-merge-root")
                .selected_text(self.root.clone().unwrap_or_else(|| text.text("merge-all-roots")))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.root, None, text.text("merge-all-roots"));
                    for r in roots.iter().filter(|r| r.enabled) {
                        ui.selectable_value(&mut self.root, Some(r.path.clone()), &r.path);
                    }
                });
            if self.root != before {
                self.clear_candidates();
            }
            if ui.button(text.text("merge-search")).clicked() {
                let db = paths.library_db.clone();
                let roots = roots.to_vec();
                let filter = self.root.as_ref().map(PathBuf::from);
                self.run(move || {
                    Ok(ResultView::Candidates(candidates::list(
                        &LibraryDatabase::open_read_only(&db)?,
                        &roots,
                        filter.as_deref(),
                    )?))
                });
            }
            if self.searched && self.candidates.is_empty() {
                ui.label(text.text("merge-no-pairs"));
            }
            if !self.candidates.is_empty() {
                ui.label(text.text("merge-pair-counts"));
                egui::ScrollArea::vertical().id_salt("merge-pairs").max_height(150.).show_rows(
                    ui,
                    20.,
                    self.candidates.len(),
                    |ui, range| {
                        for i in range {
                            let c = &self.candidates[i];
                            let label = format!(
                                "{} ↔ {}  ({} / {} / {})",
                                display_path(&c.first),
                                display_path(&c.second),
                                c.first_only,
                                c.shared,
                                c.second_only
                            );
                            if ui.selectable_label(self.selected == Some(i), label).clicked() {
                                self.selected = Some(i);
                                self.preview = None;
                                self.directions.clear();
                            }
                        }
                    },
                );
            }
            if let Some(c) = self.selected.and_then(|i| self.candidates.get(i)).cloned() {
                if ui.button(text.text("merge-compare-directions")).clicked() {
                    let db = paths.library_db.clone();
                    let roots = roots.to_vec();
                    let preferences = prefer_roots.to_vec();
                    self.preview = None;
                    self.directions.clear();
                    self.run(move || {
                        let db = LibraryDatabase::open_read_only(&db)?;
                        let plans = plan_both_directions(&c.first, &c.second, &db, &roots, &preferences)
                            .map(|r| r.map(Arc::new).map_err(|e| format!("{e:#}")));
                        Ok(ResultView::Preview(plans.into(), preferences))
                    });
                } else {
                    let paths = [(&c.first, &c.second), (&c.second, &c.first)];
                    for (direction, (src, dst)) in self.directions.iter().zip(paths) {
                        ui.strong(format!("{} → {}", display_path(src), display_path(dst)));
                        match direction {
                            Err(error) => {
                                ui.colored_label(egui::Color32::YELLOW, error);
                            }
                            Ok(plan) => {
                                if let Some(reason) = plan.conflicts.first() {
                                    ui.colored_label(egui::Color32::YELLOW, text.text("merge-direction-blocked"));
                                    ui.label(reason);
                                } else {
                                    let held = plan.left_in_source.keys()
                                        .filter(|path| crate::song_merge::is_chart(path)).count();
                                    let routed: usize = plan.routes.iter().map(|r| r.charts.len()).sum();
                                    ui.label(tr!(text, "merge-direction-summary",
                                        "routed" => routed, "held" => held, "bytes" => plan.duplicate_bytes));
                                    for route in &plan.routes {
                                        ui.label(display_path(&route.destination));
                                    }
                                }
                                let active = self.preview.as_ref().is_some_and(|p| Arc::ptr_eq(p, plan));
                                if ui.selectable_label(active, text.text("merge-choose-destination")).clicked() {
                                    self.preview = Some(plan.clone());
                                }
                            }
                        }
                    }
                }
            }
            if let Some(p) = self.preview.clone() {
                ui.label(display_path(&p.source));
                ui.collapsing(
                    format!(
                        "{}: {}  ({} bytes)",
                        text.text("merge-duplicates"),
                        p.duplicates,
                        p.duplicate_bytes
                    ),
                    |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("merge-retained")
                            .max_height(120.)
                            .show(ui, |ui| {
                                for route in &p.routes {
                                    ui.monospace(display_path(&route.destination));
                                    for (from, to) in &route.retained {
                                        ui.monospace(format!(
                                            "{} → {}",
                                            from.display(),
                                            to.display()
                                        ));
                                    }
                                }
                            });
                    },
                );
                egui::ScrollArea::vertical().id_salt("merge-plan").max_height(200.).show(
                    ui,
                    |ui| {
                        for route in &p.routes {
                            ui.strong(display_path(&route.destination));
                            for (path, reason) in &route.charts {
                                let to =
                                    route.additions.get(path).or_else(|| route.retained.get(path));
                                if let Some(to) = to.filter(|to| *to != path) {
                                    ui.monospace(format!(
                                        "{} → {} · {}",
                                        path.display(),
                                        to.display(),
                                        reason
                                    ));
                                } else {
                                    ui.monospace(format!("{} · {}", path.display(), reason));
                                }
                            }
                            for (from, to) in &route.additions {
                                if route.charts.contains_key(from) {
                                    continue;
                                }
                                ui.monospace(format!("+ {} → {}", from.display(), to.display()));
                            }
                        }
                        if !p.undefined_references.is_empty() {
                            ui.collapsing(text.text("merge-undefined-refs"), |ui| {
                                for (path, count) in &p.undefined_references {
                                    ui.monospace(format!("{} · {}", path.display(), count));
                                }
                            });
                        }
                        if !p.preexisting_missing_visuals.is_empty() {
                            ui.collapsing(text.text("merge-missing-visuals"), |ui| {
                                for (chart, files) in &p.preexisting_missing_visuals {
                                    for file in files {
                                        ui.monospace(format!(
                                            "{} · {}",
                                            chart.display(),
                                            file.display()
                                        ));
                                    }
                                }
                            });
                        }
                        if !p.preexisting_missing_resources.is_empty() {
                            ui.collapsing(text.text("merge-clone-missing"), |ui| {
                                for (chart, files) in &p.preexisting_missing_resources {
                                    for file in files {
                                        ui.monospace(format!("{} · {}", chart.display(), file.display()));
                                    }
                                }
                            });
                        }
                        if !p.tied_candidates.is_empty() {
                            ui.collapsing(text.text("merge-tied-destinations"), |ui| {
                                for (chart, options) in &p.tied_candidates {
                                    ui.strong(chart.display().to_string());
                                    for option in options {
                                        let preview = option
                                            .preview
                                            .as_deref()
                                            .map(|p| p.display().to_string())
                                            .unwrap_or_else(|| "—".into());
                                        ui.monospace(format!(
                                            "{} · {} · {}",
                                            display_path(&option.destination),
                                            option.reason,
                                            preview
                                        ));
                                    }
                                }
                            });
                        }
                        if !p.left_in_source.is_empty() {
                            ui.collapsing(
                                format!(
                                    "{} ({})",
                                    text.text("merge-left-in-source"),
                                    p.left_in_source.len()
                                ),
                                |ui| {
                                    for (path, reason) in &p.left_in_source {
                                        ui.monospace(format!("{} · {}", path.display(), reason));
                                    }
                                },
                            );
                        }
                        for reason in &p.conflicts {
                            ui.colored_label(egui::Color32::YELLOW, reason);
                        }
                    },
                );
                if ui
                    .add_enabled(
                        p.conflicts.is_empty(),
                        egui::Button::new(text.text("merge-apply")),
                    )
                    .clicked()
                {
                    let paths = paths.clone();
                    let roots = roots.to_vec();
                    self.run(move || {
                        Ok(ResultView::Applied(
                            operations::apply(&paths, &roots, &p)?,
                            p.destination.clone(),
                        ))
                    });
                }
            }
            if let Some(backup) = self.backup.clone() {
                ui.label(display_path(&backup));
                if ui.button(text.text("merge-restore")).clicked() {
                    let paths = paths.clone();
                    let roots = roots.to_vec();
                    self.run(move || {
                        Ok(ResultView::Restored { source: operations::restore(
                            &paths, &roots, &backup, true,
                        )?, backup })
                    });
                }
            }
        });
    }
}
