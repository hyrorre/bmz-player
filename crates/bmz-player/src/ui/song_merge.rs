use super::*;
use crate::paths::display_library_path as display_path;
use crate::song_merge::{
    MergePlan,
    candidates::{self, Candidate},
    operations, plan_both_directions,
};
use crate::storage::library_db::LibraryDatabase;
use std::{
    path::PathBuf,
    sync::{Arc, mpsc},
};

enum ResultView {
    Candidates(Vec<Candidate>),
    Preview(Vec<Result<Arc<MergePlan>, String>>, Vec<PathBuf>),
    Applied(PathBuf, PathBuf),
    Restored(PathBuf),
}

#[derive(Default)]
pub(super) struct MergeUi {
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
                self.backup = Some(backup);
                self.clear_candidates();
                return Some(dest);
            }
            Ok(ResultView::Restored(path)) => {
                self.backup = None;
                self.clear_candidates();
                return Some(path);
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
                        Ok(ResultView::Restored(operations::restore(
                            &paths, &roots, &backup, true,
                        )?))
                    });
                }
            }
        });
    }
}
