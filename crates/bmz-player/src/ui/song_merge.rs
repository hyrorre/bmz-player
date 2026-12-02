use super::*;
use crate::song_merge::{
    MergePlan,
    candidates::{self, Candidate},
    operations, plan_existing,
};
use crate::storage::library_db::LibraryDatabase;
use std::{
    path::PathBuf,
    sync::{Arc, mpsc},
};

enum ResultView {
    Candidates(Vec<Candidate>),
    Preview(Arc<MergePlan>),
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
            }
            Ok(ResultView::Preview(p)) => self.preview = Some(p),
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
        self.candidates.clear();
        self.searched = false;
    }
    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        paths: &AppPaths,
        roots: &[PathEntry],
        prefer_root: Option<&std::path::Path>,
        enabled: bool,
        text: Localizer,
    ) {
        if self.pending.is_some() {
            ui.spinner();
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
            return;
        }
        if self.preview.as_ref().is_some_and(|plan| {
            plan.prefer_root != prefer_root.and_then(|root| std::path::absolute(root).ok())
        }) {
            self.preview = None;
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
                                c.first.display(),
                                c.second.display(),
                                c.first_only,
                                c.shared,
                                c.second_only
                            );
                            if ui.selectable_label(self.selected == Some(i), label).clicked() {
                                self.selected = Some(i);
                                self.preview = None;
                            }
                        }
                    },
                );
            }
            if let Some(c) = self.selected.and_then(|i| self.candidates.get(i)).cloned() {
                ui.label(text.text("merge-choose-destination"));
                for (src, dst) in [(c.first.clone(), c.second.clone()), (c.second, c.first)] {
                    if ui.button(dst.display().to_string()).clicked() {
                        let db = paths.library_db.clone();
                        let roots = roots.to_vec();
                        let prefer_root = prefer_root.map(ToOwned::to_owned);
                        self.preview = None;
                        self.run(move || {
                            Ok(ResultView::Preview(Arc::new(plan_existing(
                                &src,
                                &dst,
                                &LibraryDatabase::open_read_only(&db)?,
                                &roots,
                                prefer_root.as_deref(),
                            )?)))
                        });
                    }
                }
            }
            if let Some(p) = self.preview.clone() {
                ui.label(p.source.display().to_string());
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
                                    ui.monospace(route.destination.display().to_string());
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
                            ui.strong(route.destination.display().to_string());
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
                                            option.destination.display(),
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
                ui.label(backup.display().to_string());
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
