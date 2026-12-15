use super::widgets::{
    CELL_GAP, CELL_PADDING, card, cells, paint_text, pill, row_background, status_color,
};
use super::*;
use crate::song_merge::{FolderRoute, is_chart, reason};
use batch::Status;
use std::collections::BTreeMap;

const ROW_HEIGHT: f32 = 22.0;
const VISIBLE_ROWS: f32 = 10.0;
const COUNT_WIDTH: f32 = 56.0;

/// Display text of one duplicate pair, built with the search result.
pub(super) struct PairRow {
    pub(super) first: String,
    pub(super) second: String,
    search: String,
    /// A merge from this page changed one of the folders, so the counts predate it.
    pub(super) changed: bool,
}

impl PairRow {
    pub(super) fn new(pair: &Candidate, roots: &[PathEntry]) -> Self {
        let (first, second) = (short_path(&pair.first, roots), short_path(&pair.second, roots));
        Self { search: format!("{first}\n{second}").to_lowercase(), first, second, changed: false }
    }
}

/// The folder below its song root's parent, so the root's own name stays in view: `http/Ginger`.
/// Roots match without case or a `\\?\` prefix, which canonical plan paths carry on Windows.
fn short_path(path: &Path, roots: &[PathEntry]) -> String {
    let shown = display_path(path);
    let key = candidates::key(path);
    let depth = roots
        .iter()
        .filter(|root| root.enabled)
        .map(|root| candidates::key(Path::new(&root.path)))
        .filter(|root| key.starts_with(root))
        .map(|root| root.components().count())
        .max();
    let Some(depth) = depth else {
        return shown;
    };
    let rel: PathBuf = Path::new(&shown).components().skip(depth.saturating_sub(1)).collect();
    if rel.has_root() || rel.as_os_str().is_empty() { shown } else { display_path(&rel) }
}

fn folder_name(path: &Path) -> String {
    path.file_name().map_or_else(|| display_path(path), |name| name.to_string_lossy().into_owned())
}

/// What merging in one direction does, for comparing the two directions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Outcome {
    pub routed: usize,
    /// Routed charts copied as new files. The others already exist with the same bytes.
    pub added: usize,
    pub held: usize,
    pub files_left: usize,
    pub bytes: u64,
}

impl Outcome {
    fn of(plan: &MergePlan) -> Self {
        let held = plan.left_in_source.keys().filter(|path| is_chart(path)).count();
        Self {
            routed: plan.routes.iter().map(|route| route.charts.len()).sum(),
            added: plan.routes.iter().map(added_charts).sum(),
            held,
            files_left: plan.left_in_source.len() - held,
            bytes: plan.duplicate_bytes,
        }
    }
}

fn added_charts(route: &FolderRoute) -> usize {
    route.charts.keys().filter(|path| !route.retained.contains_key(*path)).count()
}

/// The direction to suggest among those that can merge: the one leaving the fewest charts
/// behind, then copying the fewest new charts, then leaving the fewest other files.
pub(super) fn recommended(outcomes: &[Option<Outcome>]) -> Option<usize> {
    outcomes
        .iter()
        .enumerate()
        .filter_map(|(i, outcome)| outcome.map(|o| (i, o)))
        .min_by_key(|(i, o)| (o.held, o.added, o.files_left, *i))
        .map(|(i, _)| i)
}

fn ready(direction: &Result<Arc<MergePlan>, String>) -> Option<&Arc<MergePlan>> {
    direction.as_ref().ok().filter(|plan| plan.conflicts.is_empty())
}

/// The last merge made from this page.
pub(super) struct Applied {
    source: PathBuf,
    destination: PathBuf,
    charts: usize,
    bytes: u64,
    pub(super) backup: Option<PathBuf>,
}

#[derive(Default)]
pub(super) struct PairState {
    root: Option<String>,
    pub(super) candidates: Vec<Candidate>,
    pub(super) rows: Vec<PairRow>,
    searched: bool,
    filter: String,
    visible: Vec<usize>,
    visible_dirty: bool,
    pub(super) selected: Option<usize>,
    /// The pair whose directions were compared, or are being compared.
    pub(super) compared: Option<usize>,
    /// Wait one frame after a merge, so the library rescan it starts holds the page first.
    settle: bool,
    pub(super) directions: Vec<Result<Arc<MergePlan>, String>>,
    outcomes: Vec<Option<Outcome>>,
    prefer_roots: Vec<PathBuf>,
    pub(super) chosen: Option<usize>,
    pub(super) applied: Option<Applied>,
    pub(super) restored: Option<PathBuf>,
}

impl PairState {
    pub(super) fn set_candidates(&mut self, candidates: Vec<Candidate>, rows: Vec<PairRow>) {
        self.clear();
        self.searched = true;
        self.candidates = candidates;
        self.rows = rows;
        self.restored = None;
    }

    pub(super) fn clear(&mut self) {
        self.candidates.clear();
        self.rows.clear();
        self.visible.clear();
        self.visible_dirty = true;
        self.searched = false;
        self.selected = None;
        self.settle = false;
        self.forget_directions();
    }

    fn forget_directions(&mut self) {
        self.compared = None;
        self.directions.clear();
        self.outcomes.clear();
        self.chosen = None;
    }

    /// A comparison made with other tie-break folders no longer shows what merging would do.
    pub(super) fn check_prefer_roots(&mut self, prefer_roots: &[PathBuf]) {
        if self.compared.is_some() && self.prefer_roots != prefer_roots {
            self.forget_directions();
        }
    }

    /// Show both directions and pick the recommended one.
    pub(super) fn set_directions(&mut self, directions: Vec<Result<Arc<MergePlan>, String>>) {
        self.outcomes = directions.iter().map(|d| ready(d).map(|plan| Outcome::of(plan))).collect();
        self.chosen = recommended(&self.outcomes);
        self.directions = directions;
    }

    /// The chosen direction, while it can be merged.
    pub(super) fn plan(&self) -> Option<Arc<MergePlan>> {
        self.chosen.and_then(|i| self.directions.get(i)).and_then(ready).cloned()
    }

    fn update_visible(&mut self) {
        if !std::mem::take(&mut self.visible_dirty) {
            return;
        }
        let needle = self.filter.trim().to_lowercase();
        self.visible = (0..self.rows.len())
            .filter(|&i| needle.is_empty() || self.rows[i].search.contains(&needle))
            .collect();
    }

    /// Show the result, drop the merged pair and the pairs of a source folder that is gone,
    /// and move on to the next pair in the list.
    pub(super) fn finish_apply(&mut self, plan: &MergePlan, backup: PathBuf) {
        let outcome = Outcome::of(plan);
        self.applied = Some(Applied {
            source: plan.source.clone(),
            destination: plan.destination.clone(),
            charts: outcome.routed,
            bytes: outcome.bytes,
            backup: Some(backup),
        });
        self.restored = None;
        let source = candidates::key(&plan.source);
        let gone = plan.left_in_source.is_empty();
        let changed: Vec<PathBuf> = plan
            .routes
            .iter()
            .map(|route| candidates::key(&route.destination))
            .chain([source.clone()])
            .collect();
        self.update_visible();
        let order = std::mem::take(&mut self.visible);
        let merged = self.selected;
        let mut kept = vec![None; self.candidates.len()];
        let (mut pairs, mut rows) = (vec![], vec![]);
        let old =
            std::mem::take(&mut self.candidates).into_iter().zip(std::mem::take(&mut self.rows));
        for (i, (pair, mut row)) in old.enumerate() {
            let sides = [candidates::key(&pair.first), candidates::key(&pair.second)];
            if Some(i) == merged || (gone && sides.contains(&source)) {
                continue;
            }
            row.changed |= sides.iter().any(|side| changed.contains(side));
            kept[i] = Some(pairs.len());
            pairs.push(pair);
            rows.push(row);
        }
        let at = merged.and_then(|merged| order.iter().position(|&i| i == merged));
        let next = at.and_then(|at| {
            order[at + 1..].iter().chain(order[..at].iter().rev()).find_map(|&i| kept[i])
        });
        self.candidates = pairs;
        self.rows = rows;
        self.visible_dirty = true;
        self.forget_directions();
        self.selected = next;
        self.settle = next.is_some();
    }

    pub(super) fn finish_restore(&mut self, source: PathBuf, backup: &Path) {
        if self.applied.as_ref().and_then(|applied| applied.backup.as_deref()) == Some(backup) {
            self.applied = None;
            self.restored = Some(source);
        }
        self.clear();
    }
}

impl MergeUi {
    pub(super) fn show_pairs(
        &mut self,
        ui: &mut egui::Ui,
        paths: &AppPaths,
        roots: &[PathEntry],
        prefer_roots: &[PathBuf],
        text: Localizer,
    ) {
        self.show_pair_result(ui, paths, roots, text);
        card(ui, |ui| self.show_pair_list(ui, paths, roots, text));
        let Some(index) = self.pairs.selected else {
            return;
        };
        // Compare as soon as a pair is selected, once nothing else holds the page.
        if self.pairs.compared != Some(index) && ui.is_enabled() {
            if std::mem::take(&mut self.pairs.settle) {
                ui.ctx().request_repaint();
            } else {
                self.start_compare(index, paths, roots, prefer_roots);
            }
        }
        let Some(names) = self.pairs.rows.get(index).map(|r| (r.first.clone(), r.second.clone()))
        else {
            return;
        };
        ui.add_space(6.0);
        card(ui, |ui| self.show_directions(ui, &names, text));
        let Some(plan) = self.pairs.plan() else {
            return;
        };
        ui.add_space(6.0);
        card(ui, |ui| show_review(ui, &plan, roots, text));
        ui.add_space(6.0);
        self.show_pair_apply(ui, &plan, text);
    }

    fn show_pair_result(
        &mut self,
        ui: &mut egui::Ui,
        paths: &AppPaths,
        roots: &[PathEntry],
        text: Localizer,
    ) {
        if let Some(source) = &self.pairs.restored {
            card(ui, |ui| {
                ui.label(tr!(text, "merge-pair-restored", "folder" => display_path(source)))
            });
            ui.add_space(6.0);
        }
        let Some(applied) = &self.pairs.applied else {
            return;
        };
        let mut restore = None;
        card(ui, |ui| {
            let title = tr!(text, "merge-pair-result",
                "source" => folder_name(&applied.source),
                "destination" => folder_name(&applied.destination));
            let color = status_color(ui, Status::Ready);
            ui.label(egui::RichText::new(title).strong().color(color)).on_hover_text(format!(
                "{}\n→ {}",
                display_path(&applied.source),
                display_path(&applied.destination)
            ));
            ui.weak(tr!(text, "merge-pair-result-detail",
                "charts" => group(applied.charts), "bytes" => format_bytes(applied.bytes)));
            if let Some(backup) = &applied.backup {
                ui.horizontal_wrapped(|ui| {
                    ui.weak(text.text("merge-batch-backup"));
                    ui.label(display_path(backup));
                });
                if ui.button(text.text("merge-restore")).clicked() {
                    restore = Some(backup.clone());
                }
            }
        });
        ui.add_space(6.0);
        if let Some(backup) = restore {
            let (paths, roots) = (paths.clone(), roots.to_vec());
            self.run(Job::Other, move || {
                let source = operations::restore(&paths, &roots, &backup, true)?;
                Ok(ResultView::Restored { source, backup })
            });
        }
    }

    fn show_pair_list(
        &mut self,
        ui: &mut egui::Ui,
        paths: &AppPaths,
        roots: &[PathEntry],
        text: Localizer,
    ) {
        ui.strong(text.text("merge-pair-step-select"));
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let before = self.pairs.root.clone();
            let all = text.text("merge-all-roots");
            egui::ComboBox::from_id_salt("song-merge-root")
                .width(280.0)
                .selected_text(self.pairs.root.clone().unwrap_or_else(|| all.clone()))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.pairs.root, None, all);
                    for root in roots.iter().filter(|r| r.enabled) {
                        let value = Some(root.path.clone());
                        ui.selectable_value(&mut self.pairs.root, value, &root.path);
                    }
                });
            if self.pairs.root != before {
                self.pairs.clear();
            }
            if ui.button(text.text("merge-search")).clicked() {
                self.start_pair_search(paths, roots);
            }
            ui.weak(text.text("merge-pair-search-hint"));
        });
        if self.pairs.searched && self.pairs.candidates.is_empty() {
            ui.add_space(4.0);
            ui.label(text.text("merge-no-pairs"));
        }
        if self.pairs.candidates.is_empty() {
            return;
        }
        self.pairs.update_visible();
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let (shown, total) = (self.pairs.visible.len(), self.pairs.candidates.len());
            ui.weak(if shown == total {
                tr!(text, "merge-pair-count", "count" => group(total))
            } else {
                tr!(text, "merge-pair-count-filtered",
                    "shown" => group(shown), "count" => group(total))
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let filter = egui::TextEdit::singleline(&mut self.pairs.filter)
                    .hint_text(text.text("merge-batch-search-hint"))
                    .desired_width(180.0);
                if ui.add(filter).changed() {
                    self.pairs.visible_dirty = true;
                }
            });
        });
        self.show_pair_table(ui, text);
    }

    fn start_pair_search(&mut self, paths: &AppPaths, roots: &[PathEntry]) {
        let db = paths.library_db.clone();
        let roots = roots.to_vec();
        let filter = self.pairs.root.as_ref().map(PathBuf::from);
        self.run(Job::Other, move || {
            let db = LibraryDatabase::open_read_only(&db)?;
            let pairs = candidates::list(&db, &roots, filter.as_deref())?;
            let rows = pairs.iter().map(|pair| PairRow::new(pair, &roots)).collect();
            Ok(ResultView::Candidates(pairs, rows))
        });
    }

    fn show_pair_table(&mut self, ui: &mut egui::Ui, text: Localizer) {
        self.pairs.update_visible();
        let visuals = ui.visuals().clone();
        let (fg, weak) = (visuals.text_color(), visuals.weak_text_color());
        let titles = [
            text.text("merge-pair-col-first"),
            text.text("merge-pair-col-second"),
            text.text("merge-pair-col-shared"),
            text.text("merge-pair-col-first-only"),
            text.text("merge-pair-col-second-only"),
        ];
        let size = egui::vec2(ui.available_width(), ROW_HEIGHT);
        let (header, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        for (i, (cell, title)) in pair_columns(header).into_iter().zip(&titles).enumerate() {
            let align = if i >= 2 { egui::Align::Max } else { egui::Align::Min };
            paint_text(ui, cell, title, weak, align);
        }
        if self.pairs.visible.is_empty() {
            ui.weak(text.text("merge-batch-no-rows"));
            return;
        }
        let pairs = &self.pairs;
        let mut clicked = None;
        egui::ScrollArea::vertical()
            .id_salt("merge-pairs")
            .max_height(ROW_HEIGHT * VISIBLE_ROWS)
            .auto_shrink([false, true])
            .show_rows(ui, ROW_HEIGHT, pairs.visible.len(), |ui, range| {
                for &i in &pairs.visible[range] {
                    let (pair, row) = (&pairs.candidates[i], &pairs.rows[i]);
                    let size = egui::vec2(ui.available_width(), ROW_HEIGHT);
                    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
                    row_background(ui, rect, pairs.selected == Some(i), response.hovered());
                    let cells = pair_columns(rect);
                    paint_text(ui, cells[0], &row.first, fg, egui::Align::Min);
                    paint_text(ui, cells[1], &row.second, fg, egui::Align::Min);
                    let counts = [pair.shared, pair.first_only, pair.second_only];
                    for (cell, count) in cells[2..].iter().zip(counts) {
                        let (value, color) =
                            if row.changed { ("—".to_owned(), weak) } else { (group(count), fg) };
                        paint_text(ui, *cell, &value, color, egui::Align::Max);
                    }
                    let response = response.on_hover_ui(|ui| {
                        ui.label(format!("{}: {}", titles[0], display_path(&pair.first)));
                        ui.label(format!("{}: {}", titles[1], display_path(&pair.second)));
                        if row.changed {
                            ui.weak(text.text("merge-pair-changed"));
                        }
                    });
                    if response.clicked() {
                        clicked = Some(i);
                    }
                }
            });
        if let Some(i) = clicked
            && self.pairs.selected != Some(i)
        {
            self.pairs.selected = Some(i);
            self.pairs.forget_directions();
        }
    }

    fn start_compare(
        &mut self,
        index: usize,
        paths: &AppPaths,
        roots: &[PathEntry],
        prefer_roots: &[PathBuf],
    ) {
        let Some(pair) = self.pairs.candidates.get(index).cloned() else {
            return;
        };
        self.pairs.forget_directions();
        self.pairs.compared = Some(index);
        self.pairs.prefer_roots = prefer_roots.to_vec();
        let (db, roots, preferences) =
            (paths.library_db.clone(), roots.to_vec(), prefer_roots.to_vec());
        self.run(Job::Other, move || {
            let db = LibraryDatabase::open_read_only(&db)?;
            let plans = plan_both_directions(&pair.first, &pair.second, &db, &roots, &preferences)
                .map(|r| r.map(Arc::new).map_err(|e| format!("{e:#}")));
            Ok(ResultView::Preview(plans.into()))
        });
    }

    fn show_directions(&mut self, ui: &mut egui::Ui, names: &(String, String), text: Localizer) {
        ui.strong(text.text("merge-pair-step-direction"));
        ui.add_space(4.0);
        if self.pairs.directions.is_empty() {
            if self.pending.is_some() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.weak(text.text("merge-pair-comparing"));
                });
            }
            return;
        }
        let recommended = recommended(&self.pairs.outcomes);
        let (a, b) = (text.text("merge-pair-col-first"), text.text("merge-pair-col-second"));
        let sides = [((&a, &b), (&names.0, &names.1)), ((&b, &a), (&names.1, &names.0))];
        let pairs = &self.pairs;
        let mut chosen = pairs.chosen;
        ui.columns(2, |columns| {
            let directions = columns.iter_mut().zip(&pairs.directions).zip(sides);
            for (i, ((column, direction), ((from, to), folders))) in directions.enumerate() {
                let card = DirectionCard {
                    index: i,
                    title: tr!(text, "merge-pair-direction",
                        "from" => from.clone(), "to" => to.clone()),
                    folders: format!("{} → {}", folders.0, folders.1),
                    outcome: pairs.outcomes.get(i).copied().flatten(),
                    chosen: chosen == Some(i),
                    recommended: recommended == Some(i),
                };
                if show_direction(column, &card, direction, text) {
                    chosen = Some(i);
                }
            }
        });
        self.pairs.chosen = chosen;
        if recommended.is_none() {
            ui.add_space(4.0);
            ui.weak(text.text("merge-pair-no-direction"));
        }
    }

    fn show_pair_apply(&mut self, ui: &mut egui::Ui, plan: &MergePlan, text: Localizer) {
        egui::Frame::group(ui.style())
            .stroke(ui.visuals().widgets.inactive.fg_stroke)
            .inner_margin(egui::Margin::same(10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.strong(text.text("merge-pair-step-apply"));
                        ui.weak(tr!(text, "merge-pair-apply-hint",
                            "bytes" => format_bytes(plan.duplicate_bytes)));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button(text.text("merge-batch-apply")).clicked() {
                            self.confirm = Some(Confirm::PairApply);
                        }
                    });
                });
            });
    }

    pub(super) fn start_pair_apply(&mut self, paths: &AppPaths, roots: &[PathEntry]) {
        let Some(plan) = self.pairs.plan() else {
            return;
        };
        let (paths, roots) = (paths.clone(), roots.to_vec());
        self.run(Job::Other, move || {
            let backup = operations::apply(&paths, &roots, &plan)?;
            Ok(ResultView::Applied(plan, backup))
        });
    }
}

/// Cells of a pair row: folder A, folder B and the three chart counts.
fn pair_columns(rect: egui::Rect) -> [egui::Rect; 5] {
    let fixed = COUNT_WIDTH * 3.0 + CELL_GAP * 4.0 + CELL_PADDING * 2.0;
    let folder = ((rect.width() - fixed) / 2.0).max(100.0);
    cells(rect, [folder, folder, COUNT_WIDTH, COUNT_WIDTH, COUNT_WIDTH])
}

struct DirectionCard {
    index: usize,
    title: String,
    folders: String,
    /// What merging does, when this direction can merge.
    outcome: Option<Outcome>,
    chosen: bool,
    recommended: bool,
}

/// One direction as a card that can be picked when it can merge. Returns whether it was picked.
fn show_direction(
    ui: &mut egui::Ui,
    card: &DirectionCard,
    direction: &Result<Arc<MergePlan>, String>,
    text: Localizer,
) -> bool {
    let visuals = ui.visuals().clone();
    let ready = card.outcome.is_some();
    let sense = if ready { egui::Sense::click() } else { egui::Sense::hover() };
    let scope = ui.scope_builder(egui::UiBuilder::new().sense(sense), |ui| {
        // Labels would take the click that picks the card.
        ui.style_mut().interaction.selectable_labels = false;
        let stroke = if card.chosen {
            egui::Stroke::new(2.0_f32, visuals.selection.bg_fill)
        } else {
            visuals.widgets.noninteractive.bg_stroke
        };
        let fill = if ready && !card.chosen && ui.response().hovered() {
            visuals.widgets.hovered.weak_bg_fill
        } else {
            egui::Color32::TRANSPARENT
        };
        egui::Frame::group(ui.style())
            .stroke(stroke)
            .fill(fill)
            .inner_margin(egui::Margin::same(10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let picked = ui
                    .horizontal(|ui| {
                        let title = egui::RichText::new(&card.title).strong();
                        let radio = egui::RadioButton::new(card.chosen, title);
                        let picked = ui.add_enabled(ready, radio).clicked();
                        if card.recommended {
                            pill(ui, &text.text("merge-pair-recommended"), visuals.hyperlink_color);
                        }
                        picked
                    })
                    .inner;
                ui.add(egui::Label::new(egui::RichText::new(&card.folders).weak()).truncate());
                ui.add_space(4.0);
                let (status, key) = if ready {
                    (Status::Ready, "merge-batch-ready")
                } else {
                    (Status::Blocked, "merge-pair-blocked")
                };
                ui.horizontal(|ui| pill(ui, &text.text(key), status_color(ui, status)));
                ui.add_space(4.0);
                match card.outcome {
                    Some(outcome) => show_outcome(ui, card.index, outcome, text),
                    None => show_blocked(ui, direction, text),
                }
                picked
            })
            .inner
    });
    ready && (scope.inner || scope.response.clicked())
}

fn show_outcome(ui: &mut egui::Ui, index: usize, outcome: Outcome, text: Localizer) {
    egui::Grid::new(("merge-pair-outcome", index)).num_columns(2).spacing([12.0, 4.0]).show(
        ui,
        |ui| {
            ui.weak(text.text("merge-batch-stat-routed"));
            ui.strong(tr!(text, "merge-pair-routed-value",
                "charts" => group(outcome.routed), "added" => group(outcome.added)));
            ui.end_row();
            ui.weak(text.text("merge-pair-left"));
            ui.label(tr!(text, "merge-pair-left-value",
                "charts" => group(outcome.held), "files" => group(outcome.files_left)));
            ui.end_row();
            ui.weak(text.text("merge-batch-stat-bytes"));
            ui.label(format_bytes(outcome.bytes));
            ui.end_row();
        },
    );
}

/// Why a direction cannot merge, grouped like the bulk merge reasons.
fn show_blocked(ui: &mut egui::Ui, direction: &Result<Arc<MergePlan>, String>, text: Localizer) {
    let messages: Vec<&str> = match direction {
        Ok(plan) => plan.conflicts.iter().map(String::as_str).collect(),
        Err(error) => vec![error.as_str()],
    };
    let mut groups = BTreeMap::<HoldKind, Vec<&str>>::new();
    for line in messages.iter().flat_map(|m| m.lines()).filter(|l| !l.trim().is_empty()) {
        groups.entry(reason::classify(line)).or_default().push(line);
    }
    let warn = ui.visuals().warn_fg_color;
    for (kind, lines) in groups {
        ui.colored_label(warn, text.text(kind.key()));
        for line in lines {
            ui.add(egui::Label::new(egui::RichText::new(line).weak().small()).truncate());
        }
    }
}

fn monospace_list<T>(
    ui: &mut egui::Ui,
    title: String,
    items: impl IntoIterator<Item = T>,
    line: impl Fn(T) -> String,
) {
    egui::CollapsingHeader::new(title.clone()).id_salt(("merge-pair-list", &title)).show(
        ui,
        |ui| {
            egui::ScrollArea::vertical()
                .id_salt(("merge-pair-list-scroll", &title))
                .max_height(200.0)
                .show(ui, |ui| {
                    for item in items {
                        ui.monospace(line(item));
                    }
                });
        },
    );
}

fn mapping(mark: &str, from: &Path, to: &Path) -> String {
    if from == to {
        format!("{mark} {}", from.display())
    } else {
        format!("{mark} {} → {}", from.display(), to.display())
    }
}

/// Every file the chosen direction moves, adds or leaves behind.
fn show_review(ui: &mut egui::Ui, plan: &MergePlan, roots: &[PathEntry], text: Localizer) {
    ui.strong(text.text("merge-pair-step-review"));
    ui.add_space(4.0);
    ui.label(text.text("merge-batch-routes"));
    let total: usize = plan.routes.iter().map(|route| route.charts.len()).sum();
    for route in &plan.routes {
        let added = added_charts(route);
        let counts = tr!(text, "merge-batch-route-counts",
            "charts" => group(route.charts.len()),
            "added" => group(added),
            "same" => group(route.charts.len() - added));
        let destination = short_path(&route.destination, roots);
        egui::CollapsingHeader::new(format!("→ {destination}  {counts}"))
            .id_salt(("merge-pair-route", &route.destination))
            .default_open(total <= 20)
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt(("merge-pair-route-scroll", &route.destination))
                    .max_height(240.0)
                    .show(ui, |ui| {
                        egui::Grid::new(("merge-pair-route-charts", &route.destination))
                            .num_columns(2)
                            .spacing([16.0, 2.0])
                            .show(ui, |ui| {
                                for (path, why) in &route.charts {
                                    let line = match route.retained.get(path) {
                                        Some(to) => mapping("=", path, to),
                                        None => mapping(
                                            "+",
                                            path,
                                            route.additions.get(path).unwrap_or(path),
                                        ),
                                    };
                                    ui.monospace(line);
                                    let label = reason::route_key(why)
                                        .map_or_else(|| why.clone(), |key| text.text(key));
                                    ui.weak(label);
                                    ui.end_row();
                                }
                            });
                    });
            });
    }
    let resources: Vec<_> = plan
        .routes
        .iter()
        .flat_map(|route| {
            route.additions.iter().filter(|(from, _)| !route.charts.contains_key(*from))
        })
        .collect();
    if !resources.is_empty() {
        let title = tr!(text, "merge-pair-added-files", "count" => group(resources.len()));
        monospace_list(ui, title, resources, |(from, to)| mapping("+", from, to));
    }
    let duplicates: Vec<_> = plan.routes.iter().flat_map(|route| &route.retained).collect();
    if !duplicates.is_empty() {
        let title = tr!(text, "merge-pair-duplicates",
            "count" => group(duplicates.len()), "bytes" => format_bytes(plan.duplicate_bytes));
        monospace_list(ui, title, duplicates, |(from, to)| mapping("=", from, to));
    }
    show_left_in_source(ui, plan, text);
    show_notes(ui, plan, text);
}

fn show_left_in_source(ui: &mut egui::Ui, plan: &MergePlan, text: Localizer) {
    let (held, other): (Vec<_>, Vec<_>) =
        plan.left_in_source.iter().partition(|(path, _)| is_chart(path));
    if !held.is_empty() {
        ui.add_space(4.0);
        ui.label(tr!(text, "merge-batch-held", "count" => group(held.len())));
        let mut groups = BTreeMap::<HoldKind, Vec<(&PathBuf, &String)>>::new();
        for (path, why) in held {
            groups.entry(reason::classify(why)).or_default().push((path, why));
        }
        for (kind, charts) in groups {
            egui::CollapsingHeader::new(format!("{}  {}", text.text(kind.key()), charts.len()))
                .id_salt(("merge-pair-held", kind))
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
    if !other.is_empty() {
        let title = tr!(text, "merge-batch-files-left", "count" => group(other.len()));
        monospace_list(ui, title, other, |(path, why)| {
            let kind = reason::classify(why);
            let why = if kind == HoldKind::Other { why.clone() } else { text.text(kind.key()) };
            format!("{} · {why}", path.display())
        });
    }
}

/// Problems the source already had, which merging keeps as they are.
fn show_notes(ui: &mut egui::Ui, p: &MergePlan, text: Localizer) {
    if !p.undefined_references.is_empty() {
        monospace_list(
            ui,
            text.text("merge-undefined-refs"),
            &p.undefined_references,
            |(path, count)| format!("{} · {}", path.display(), count),
        );
    }
    for (key, missing) in [
        ("merge-missing-visuals", &p.preexisting_missing_visuals),
        ("merge-clone-missing", &p.preexisting_missing_resources),
    ] {
        if !missing.is_empty() {
            let files =
                missing.iter().flat_map(|(chart, files)| files.iter().map(move |f| (chart, f)));
            monospace_list(ui, text.text(key), files, |(chart, file)| {
                format!("{} · {}", chart.display(), file.display())
            });
        }
    }
    if !p.tied_candidates.is_empty() {
        ui.collapsing(text.text("merge-tied-destinations"), |ui| {
            for (chart, options) in &p.tied_candidates {
                ui.strong(chart.display().to_string());
                for option in options {
                    let preview = option
                        .preview
                        .as_deref()
                        .map_or_else(|| "—".into(), |p| p.display().to_string());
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
}

/// Contents of the merge confirmation for the chosen direction.
pub(super) fn show_confirm_body(ui: &mut egui::Ui, plan: &MergePlan, text: Localizer) {
    ui.heading(text.text("merge-pair-confirm-title"));
    let outcome = Outcome::of(plan);
    let destinations = plan
        .routes
        .iter()
        .map(|route| display_path(&route.destination))
        .collect::<Vec<_>>()
        .join("\n");
    egui::Grid::new("merge-pair-confirm-grid").num_columns(2).show(ui, |ui| {
        for (label, value) in [
            ("merge-batch-source", display_path(&plan.source)),
            ("merge-batch-destination", destinations),
            ("merge-batch-stat-routed", group(outcome.routed)),
            (
                "merge-pair-left",
                tr!(text, "merge-pair-left-value",
                    "charts" => group(outcome.held), "files" => group(outcome.files_left)),
            ),
            ("merge-batch-stat-bytes", format_bytes(outcome.bytes)),
        ] {
            ui.weak(text.text(label));
            ui.label(value);
            ui.end_row();
        }
    });
    ui.add_space(6.0);
    ui.label(text.text("merge-pair-confirm-body"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_recommended_direction_leaves_the_least_behind_then_copies_the_least() {
        let o = |held, added, files_left| {
            Some(Outcome { routed: 3, added, held, files_left, bytes: 0 })
        };
        assert_eq!(recommended(&[None, None]), None);
        assert_eq!(recommended(&[None, o(2, 0, 0)]), Some(1));
        // Leaving a chart behind keeps the duplicate, so copying more is still better.
        assert_eq!(recommended(&[o(1, 0, 0), o(0, 7, 0)]), Some(1));
        assert_eq!(recommended(&[o(0, 7, 0), o(0, 0, 0)]), Some(1));
        assert_eq!(recommended(&[o(0, 0, 3), o(0, 0, 0)]), Some(1));
        assert_eq!(recommended(&[o(0, 0, 0), o(0, 0, 0)]), Some(0));
    }

    #[test]
    fn pair_folders_show_the_path_from_their_song_root() {
        let songs = std::env::temp_dir().join("songs");
        let roots = [
            PathEntry {
                path: display_path(&songs),
                enabled: true,
                recursive: true,
                disable_ir: false,
            },
            PathEntry {
                path: display_path(&songs.join("http")),
                enabled: true,
                recursive: true,
                disable_ir: false,
            },
        ];
        let shown = |parts: &[&str]| display_path(&parts.iter().collect::<PathBuf>());
        let folder = songs.join("http").join("Ginger");
        assert_eq!(short_path(&folder, &roots), shown(&["http", "Ginger"]));
        let other = songs.join("INSANE").join("base");
        assert_eq!(short_path(&other, &roots), shown(&["songs", "INSANE", "base"]));
        // Canonical paths in a merge plan carry a verbatim prefix on Windows.
        #[cfg(windows)]
        {
            let verbatim = PathBuf::from(format!(r"\\?\{}", folder.display()));
            assert_eq!(short_path(&verbatim, &roots), shown(&["http", "Ginger"]));
        }
        let outside = std::env::temp_dir().join("elsewhere");
        assert_eq!(short_path(&outside, &roots), display_path(&outside));
    }
}
