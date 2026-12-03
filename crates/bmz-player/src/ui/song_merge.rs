use super::*;

#[cfg(test)]
mod tests;

mod batch_view;
mod pair_view;
mod widgets;

use crate::paths::display_library_path as display_path;
use crate::song_merge::{
    MergePlan, batch,
    candidates::{self, Candidate},
    operations, plan_both_directions,
    reason::HoldKind,
};
use crate::storage::library_db::LibraryDatabase;
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};
use widgets::{format_bytes, group};

enum ResultView {
    /// A previewed or applied batch, with the error that stopped applying it.
    Batch(batch::Batch, Option<anyhow::Error>),
    BatchRestored(batch::RestoreReport),
    Candidates(Vec<Candidate>),
    Preview(Vec<Result<Arc<MergePlan>, String>>, Vec<PathBuf>),
    Applied(PathBuf, PathBuf),
    Restored {
        source: PathBuf,
        backup: PathBuf,
    },
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Mode {
    #[default]
    Batch,
    Pairs,
}

/// The running background job, for its progress label and stop button.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Job {
    Other,
    BatchPreview,
    BatchApply,
    BatchRestore,
}

#[derive(Clone)]
enum Confirm {
    Apply,
    Restore { record: PathBuf, count: usize },
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Filter {
    #[default]
    All,
    Status(batch::Status),
}

/// Display text of one batch entry, built once per result.
struct Row {
    name: String,
    search: String,
    destination: String,
    more_songs: usize,
    routed: usize,
    held: usize,
    kinds: BTreeSet<HoldKind>,
}

struct HistoryRow {
    record: PathBuf,
    created: i64,
    source: String,
    destination: String,
    pending: usize,
    total: usize,
}

#[derive(Default)]
pub(super) struct MergeUi {
    mode: Mode,
    // Bulk merge
    batch_source: String,
    batch_destination: String,
    duplicates_only: bool,
    batch: Option<batch::Batch>,
    rows: Vec<Row>,
    reasons: Vec<(HoldKind, usize)>,
    visible: Vec<usize>,
    visible_dirty: bool,
    filter: Filter,
    reason_filter: Option<HoldKind>,
    search: String,
    batch_selected: Option<usize>,
    restore_report: Option<batch::RestoreReport>,
    history: Option<Result<Vec<HistoryRow>, String>>,
    confirm: Option<Confirm>,
    pub(super) batch_changed: bool,
    // Two-folder comparison
    root: Option<String>,
    candidates: Vec<Candidate>,
    searched: bool,
    selected: Option<usize>,
    preview: Option<Arc<MergePlan>>,
    directions: Vec<Result<Arc<MergePlan>, String>>,
    prefer_roots: Vec<PathBuf>,
    backup: Option<PathBuf>,
    // Background work
    progress: Arc<Mutex<(usize, usize)>>,
    stop: Arc<AtomicBool>,
    job: Option<Job>,
    error: Option<String>,
    pending: Option<mpsc::Receiver<anyhow::Result<ResultView>>>,
}

impl MergeUi {
    fn run(
        &mut self,
        job: Job,
        work: impl FnOnce() -> anyhow::Result<ResultView> + Send + 'static,
    ) {
        let (tx, rx) = mpsc::channel();
        self.error = None;
        *self.progress.lock().unwrap() = (0, 0);
        self.stop.store(false, Ordering::Relaxed);
        match std::thread::Builder::new().name("song-folder-merge".into()).spawn(move || {
            let _ = tx.send(work());
        }) {
            Ok(_) => {
                self.pending = Some(rx);
                self.job = Some(job);
            }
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
        let job = self.job.take();
        match result {
            Ok(ResultView::Batch(batch, error)) => {
                let summary = batch.summary();
                if summary.applied + summary.failed > 0 {
                    self.clear_candidates();
                    self.batch_changed = true;
                    self.history = None;
                }
                self.error = error.map(|e| format!("{e:#}"));
                self.set_batch(batch, job == Some(Job::BatchApply));
            }
            Ok(ResultView::BatchRestored(report)) => {
                if !report.restored.is_empty() {
                    self.clear_candidates();
                    self.batch_changed = true;
                }
                self.mark_restored(&report.restored);
                self.history = None;
                self.restore_report = Some(report);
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
                self.backup = Some(backup);
                self.clear_candidates();
                return Some(dest);
            }
            Ok(ResultView::Restored { source, backup }) => {
                self.mark_restored(&[display_path(&backup)]);
                self.backup = None;
                self.clear_candidates();
                return Some(source);
            }
            Err(e) if e.is::<batch::Cancelled>() => {}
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
        let busy = self.pending.is_some();
        if busy {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
        }
        if self.prefer_roots != prefer_roots {
            self.preview = None;
            self.directions.clear();
        }
        ui.add_enabled_ui(!busy, |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.mode, Mode::Batch, text.text("merge-mode-batch"));
                ui.selectable_value(&mut self.mode, Mode::Pairs, text.text("merge-mode-pairs"));
            });
        });
        ui.separator();
        if busy {
            self.show_progress(ui, text);
        }
        if let Some(err) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, err);
        }
        ui.add_enabled_ui(enabled && !busy, |ui| match self.mode {
            Mode::Batch => self.show_batch(ui, paths, roots, prefer_roots, text),
            Mode::Pairs => self.show_pairs(ui, paths, roots, prefer_roots, text),
        });
        self.show_confirm(ui.ctx(), paths, roots, text);
    }

    fn show_progress(&mut self, ui: &mut egui::Ui, text: Localizer) {
        let (done, total) = *self.progress.lock().unwrap();
        let label = match self.job {
            Some(Job::BatchPreview) => Some("merge-batch-previewing"),
            Some(Job::BatchApply) => Some("merge-batch-applying"),
            Some(Job::BatchRestore) => Some("merge-batch-restoring"),
            _ => None,
        };
        ui.horizontal(|ui| {
            ui.spinner();
            let Some(key) = label else {
                return;
            };
            let fraction = if total == 0 { 0.0 } else { done as f32 / total as f32 };
            let caption = text.format(key, &{
                let mut args = FluentArgs::new();
                args.set("done", group(done));
                args.set("total", group(total));
                args
            });
            ui.add(egui::ProgressBar::new(fraction).desired_width(320.0).text(caption));
            let stopping = self.stop.load(Ordering::Relaxed);
            let caption = text.text(if stopping { "merge-stopping" } else { "merge-stop" });
            if ui.add_enabled(!stopping, egui::Button::new(caption)).clicked() {
                self.stop.store(true, Ordering::Relaxed);
            }
        });
        ui.add_space(4.0);
    }

    fn show_confirm(
        &mut self,
        ctx: &egui::Context,
        paths: &AppPaths,
        roots: &[PathEntry],
        text: Localizer,
    ) {
        let Some(confirm) = self.confirm.clone() else {
            return;
        };
        let mut start = false;
        let mut close = false;
        let response = egui::Modal::new(egui::Id::new("song-merge-confirm")).show(ctx, |ui| {
            ui.set_width(460.0);
            match &confirm {
                Confirm::Apply => {
                    let Some(batch) = &self.batch else {
                        close = true;
                        return;
                    };
                    let (folders, charts, bytes) = batch_view::ready_totals(batch);
                    ui.heading(tr!(text, "merge-batch-confirm-title", "count" => group(folders)));
                    egui::Grid::new("song-merge-confirm-grid").num_columns(2).show(ui, |ui| {
                        for (label, value) in [
                            ("merge-batch-source", display_path(&batch.source_root)),
                            ("merge-batch-destination", display_path(&batch.destination_root)),
                            ("merge-batch-stat-routed", group(charts)),
                            ("merge-batch-stat-bytes", format_bytes(bytes)),
                        ] {
                            ui.weak(text.text(label));
                            ui.label(value);
                            ui.end_row();
                        }
                    });
                    ui.add_space(6.0);
                    ui.label(text.text("merge-batch-confirm-body"));
                }
                Confirm::Restore { count, .. } => {
                    ui.heading(
                        tr!(text, "merge-batch-confirm-restore-title", "count" => group(*count)),
                    );
                    ui.label(text.text("merge-batch-confirm-restore-body"));
                }
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let key = match confirm {
                    Confirm::Apply => "merge-batch-confirm-apply",
                    Confirm::Restore { .. } => "merge-batch-confirm-restore",
                };
                start = ui.button(text.text(key)).clicked();
                close |= ui.button(text.text("common-cancel")).clicked();
            });
        });
        if start {
            self.confirm = None;
            match confirm {
                Confirm::Apply => self.start_batch_apply(paths, roots),
                Confirm::Restore { record, .. } => self.start_restore(paths, roots, record, None),
            }
        } else if close || response.should_close() {
            self.confirm = None;
        }
    }
}
