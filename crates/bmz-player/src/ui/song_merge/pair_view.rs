use super::*;

impl MergeUi {
    pub(super) fn show_pairs(
        &mut self,
        ui: &mut egui::Ui,
        paths: &AppPaths,
        roots: &[PathEntry],
        prefer_roots: &[PathBuf],
        text: Localizer,
    ) {
        self.show_pair_search(ui, paths, roots, text);
        if let Some(pair) = self.selected.and_then(|i| self.candidates.get(i)).cloned() {
            self.show_directions(ui, paths, roots, prefer_roots, pair, text);
        }
        if let Some(plan) = self.preview.clone() {
            show_plan(ui, &plan, text);
            let apply = egui::Button::new(text.text("merge-apply"));
            if ui.add_enabled(plan.conflicts.is_empty(), apply).clicked() {
                let (paths, roots) = (paths.clone(), roots.to_vec());
                self.run(Job::Other, move || {
                    let backup = operations::apply(&paths, &roots, &plan)?;
                    Ok(ResultView::Applied(backup, plan.destination.clone()))
                });
            }
        }
        if let Some(backup) = self.backup.clone() {
            ui.horizontal_wrapped(|ui| {
                ui.weak(text.text("merge-batch-backup"));
                ui.label(display_path(&backup));
            });
            if ui.button(text.text("merge-restore")).clicked() {
                let (paths, roots) = (paths.clone(), roots.to_vec());
                self.run(Job::Other, move || {
                    let source = operations::restore(&paths, &roots, &backup, true)?;
                    Ok(ResultView::Restored { source, backup })
                });
            }
        }
    }

    fn show_pair_search(
        &mut self,
        ui: &mut egui::Ui,
        paths: &AppPaths,
        roots: &[PathEntry],
        text: Localizer,
    ) {
        ui.horizontal(|ui| {
            let before = self.root.clone();
            let all = text.text("merge-all-roots");
            egui::ComboBox::from_id_salt("song-merge-root")
                .selected_text(self.root.clone().unwrap_or_else(|| all.clone()))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.root, None, all);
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
                self.run(Job::Other, move || {
                    let db = LibraryDatabase::open_read_only(&db)?;
                    Ok(ResultView::Candidates(candidates::list(&db, &roots, filter.as_deref())?))
                });
            }
        });
        if self.searched && self.candidates.is_empty() {
            ui.label(text.text("merge-no-pairs"));
        }
        if self.candidates.is_empty() {
            return;
        }
        ui.weak(text.text("merge-pair-counts"));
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

    fn show_directions(
        &mut self,
        ui: &mut egui::Ui,
        paths: &AppPaths,
        roots: &[PathEntry],
        prefer_roots: &[PathBuf],
        pair: Candidate,
        text: Localizer,
    ) {
        if ui.button(text.text("merge-compare-directions")).clicked() {
            let db = paths.library_db.clone();
            let roots = roots.to_vec();
            let preferences = prefer_roots.to_vec();
            self.preview = None;
            self.directions.clear();
            self.run(Job::Other, move || {
                let db = LibraryDatabase::open_read_only(&db)?;
                let plans =
                    plan_both_directions(&pair.first, &pair.second, &db, &roots, &preferences)
                        .map(|r| r.map(Arc::new).map_err(|e| format!("{e:#}")));
                Ok(ResultView::Preview(plans.into(), preferences))
            });
            return;
        }
        let warn = ui.visuals().warn_fg_color;
        let sides = [(&pair.first, &pair.second), (&pair.second, &pair.first)];
        for (direction, (src, dst)) in self.directions.iter().zip(sides) {
            ui.strong(format!("{} → {}", display_path(src), display_path(dst)));
            let plan = match direction {
                Err(error) => {
                    ui.colored_label(warn, error);
                    continue;
                }
                Ok(plan) => plan,
            };
            if let Some(reason) = plan.conflicts.first() {
                ui.colored_label(warn, text.text("merge-direction-blocked"));
                ui.label(reason);
            } else {
                let held = plan
                    .left_in_source
                    .keys()
                    .filter(|path| crate::song_merge::is_chart(path))
                    .count();
                let routed: usize = plan.routes.iter().map(|r| r.charts.len()).sum();
                ui.label(tr!(text, "merge-direction-summary",
                    "routed" => group(routed),
                    "held" => group(held),
                    "bytes" => format_bytes(plan.duplicate_bytes)));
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

fn monospace_list<T>(
    ui: &mut egui::Ui,
    title: String,
    items: impl IntoIterator<Item = T>,
    line: impl Fn(T) -> String,
) {
    ui.collapsing(title, |ui| {
        for item in items {
            ui.monospace(line(item));
        }
    });
}

fn show_plan(ui: &mut egui::Ui, p: &MergePlan, text: Localizer) {
    ui.label(display_path(&p.source));
    let duplicates = format!(
        "{}: {}  ({})",
        text.text("merge-duplicates"),
        p.duplicates,
        format_bytes(p.duplicate_bytes)
    );
    ui.collapsing(duplicates, |ui| {
        egui::ScrollArea::vertical().id_salt("merge-retained").max_height(120.0).show(ui, |ui| {
            for route in &p.routes {
                ui.monospace(display_path(&route.destination));
                for (from, to) in &route.retained {
                    ui.monospace(format!("{} → {}", from.display(), to.display()));
                }
            }
        });
    });
    egui::ScrollArea::vertical()
        .id_salt("merge-plan")
        .max_height(200.0)
        .show(ui, |ui| show_plan_routes(ui, p, text));
    for reason in &p.conflicts {
        ui.colored_label(ui.visuals().warn_fg_color, reason);
    }
}

fn show_plan_routes(ui: &mut egui::Ui, p: &MergePlan, text: Localizer) {
    for route in &p.routes {
        ui.strong(display_path(&route.destination));
        for (path, reason) in &route.charts {
            let to = route.additions.get(path).or_else(|| route.retained.get(path));
            ui.monospace(match to.filter(|to| *to != path) {
                Some(to) => format!("{} → {} · {}", path.display(), to.display(), reason),
                None => format!("{} · {}", path.display(), reason),
            });
        }
        for (from, to) in &route.additions {
            if !route.charts.contains_key(from) {
                ui.monospace(format!("+ {} → {}", from.display(), to.display()));
            }
        }
    }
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
    if !p.left_in_source.is_empty() {
        let title = format!("{} ({})", text.text("merge-left-in-source"), p.left_in_source.len());
        monospace_list(ui, title, &p.left_in_source, |(path, reason)| {
            format!("{} · {}", path.display(), reason)
        });
    }
}
