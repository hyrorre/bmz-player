use std::path::Path;

use bmz_core::course::{CourseDefinition, CourseEntry, CourseKind};

use super::{
    COURSE_EDITOR_CHART_LIMIT, CourseEditorAction, CourseEditorConfirm, CourseEditorData,
    CourseEditorResult, CourseEditorSelection, CourseEditorTarget, CourseEditorUiState, FluentArgs,
    Localizer,
    course_form::{
        apply_entry_edit, build_course_constraints_editor, build_course_trophy_editor,
        course_entry_rows,
    },
    widgets,
};
use crate::course::{
    LOCAL_COURSE_MAX_ENTRIES, LOCAL_COURSE_SOURCE, LocalCourseProblem, new_local_course,
};
use crate::storage::library_db::StoredCourse;

const ID_SALT: &str = "course_editor";

/// BMZ メニューのツール「コース作成」。
///
/// 上段で編集するコースを選び、中段のカードで内容を編集し、下段の操作バーで保存する。
/// 操作バーはスクロール領域の外に置き、未保存の変更と保存できない理由を常に表示する。
pub(super) fn build_course_editor_page(
    ui: &mut egui::Ui,
    state: &mut CourseEditorUiState,
    data: &CourseEditorData,
    profile_root: &Path,
    editable: bool,
    text: Localizer,
) -> Option<CourseEditorAction> {
    if !editable {
        widgets::notice(ui, &text.text("course-editor-select-only"), ui.visuals().warn_fg_color);
        return None;
    }
    let default_title = text.text("select-new-course");
    if state.draft.is_none() {
        // A deleted course leaves no draft. Keep its result visible on the new draft.
        let status = state.status.take();
        state.load(CourseEditorTarget::New, data, &default_title);
        state.status = status;
    }

    let mut action = None;
    build_top_bar(ui, state, data, profile_root, &default_title, &mut action, text);
    ui.add_space(4.0);

    let before = state.draft.clone();
    let action_bar_height = ui.spacing().interact_size.y + 14.0;
    let body_height = (ui.available_height() - action_bar_height).max(80.0);
    egui::ScrollArea::vertical()
        .id_salt("course_editor_body")
        .max_height(body_height)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if state.selected.is_some_and(|selected| !selected.local) {
                widgets::notice(
                    ui,
                    &text.text("course-editor-imported-notice"),
                    ui.visuals().hyperlink_color,
                );
                ui.add_space(6.0);
            }
            let Some(draft) = state.draft.as_mut() else {
                return;
            };
            build_details(ui, draft, text);
            ui.add_space(6.0);
            build_charts(ui, draft, &mut state.search_query, data, text);
            ui.add_space(6.0);
            widgets::card(ui, |ui| {
                widgets::section_title(ui, &text.text("course-editor-constraints"), "");
                build_course_constraints_editor(ui, draft, ID_SALT);
            });
            ui.add_space(6.0);
            widgets::card(ui, |ui| build_course_trophy_editor(ui, draft, text, ID_SALT));
        });
    if state.draft != before {
        state.status = None;
    }

    ui.separator();
    build_action_bar(ui, state, &default_title, &mut action, text);
    build_confirm_dialog(ui.ctx(), state, data, &default_title, &mut action, text);
    action
}

impl CourseEditorUiState {
    pub(super) fn is_dirty(&self) -> bool {
        self.draft != self.baseline
    }

    /// Opens a stored course or a new draft, asking first when unsaved changes would be lost.
    fn request(
        &mut self,
        target: CourseEditorTarget,
        data: &CourseEditorData,
        default_title: &str,
    ) {
        if self.is_dirty() {
            self.confirm = Some(CourseEditorConfirm::Discard(target));
        } else {
            self.load(target, data, default_title);
        }
    }

    fn load(&mut self, target: CourseEditorTarget, data: &CourseEditorData, default_title: &str) {
        let (selected, mut draft) = match target {
            CourseEditorTarget::Course(id) => {
                let Some(course) = data.courses.iter().find(|course| course.id == id) else {
                    return;
                };
                let selected = CourseEditorSelection { id, local: is_local(course) };
                (Some(selected), course.definition.clone())
            }
            CourseEditorTarget::New => (None, new_local_course(default_title.to_string())),
        };
        // The constraints editor derives the kind every frame. Do the same here so that
        // opening a course does not count as a change.
        draft.kind = CourseDefinition::derive_kind_from_constraints(&draft.constraints);
        self.selected = selected;
        self.baseline = Some(draft.clone());
        self.draft = Some(draft);
        self.status = None;
        self.confirm = None;
    }

    pub(super) fn refresh_selected(&mut self, data: &CourseEditorData) {
        let Some(selected) = self.selected else { return };
        let Some(stored) = data.courses.iter().find(|course| course.id == selected.id) else {
            return;
        };
        if self.baseline.as_ref() == Some(&stored.definition) {
            return;
        }
        if self.is_dirty() && self.draft.as_ref() != Some(&stored.definition) {
            self.status = None;
            self.confirm =
                Some(CourseEditorConfirm::Discard(CourseEditorTarget::Course(selected.id)));
        } else {
            self.draft = Some(stored.definition.clone());
        }
        self.baseline = Some(stored.definition.clone());
    }

    pub(super) fn finish(&mut self, result: CourseEditorResult) {
        match &result {
            CourseEditorResult::Saved { id, key } => {
                if let Some(draft) = &mut self.draft {
                    draft.key.clone_from(key);
                }
                self.selected = Some(CourseEditorSelection { id: *id, local: true });
                self.baseline = self.draft.clone();
            }
            CourseEditorResult::Deleted(_) => {
                self.selected = None;
                self.draft = None;
                self.baseline = None;
            }
            CourseEditorResult::Exported(_)
            | CourseEditorResult::Imported(_)
            | CourseEditorResult::Failed(_) => {}
        }
        self.status = Some(result);
    }
}

fn build_top_bar(
    ui: &mut egui::Ui,
    state: &mut CourseEditorUiState,
    data: &CourseEditorData,
    profile_root: &Path,
    default_title: &str,
    action: &mut Option<CourseEditorAction>,
    text: Localizer,
) {
    let mut open = None;
    ui.horizontal_wrapped(|ui| {
        let stored = state
            .selected
            .and_then(|selected| data.courses.iter().find(|course| course.id == selected.id));
        let selected_title = stored
            .map(|course| course.definition.title.clone())
            .or_else(|| state.draft.as_ref().map(|draft| draft.title.clone()))
            .unwrap_or_default();
        let (source, source_color) = match state.selected {
            Some(selected) if selected.local => {
                ("course-editor-source-local", widgets::success_color(ui))
            }
            Some(_) => ("course-editor-source-imported", ui.visuals().hyperlink_color),
            None => ("course-editor-source-new", ui.visuals().warn_fg_color),
        };
        let source = text.text(source);
        let new_label = format!("+ {}", text.text("course-editor-new"));
        let import_label = text.text("course-editor-import");
        let export_label = text.text("course-editor-export");
        // Leave room on the line for the pill and the buttons, so the bar wraps only when
        // the page is too narrow for the shortest course list.
        let padding = ui.spacing().button_padding.x * 2.0;
        let reserved = widgets::pill_width(ui, &source)
            + [&new_label, &import_label, &export_label]
                .into_iter()
                .map(|label| widgets::text_width(ui, label, egui::TextStyle::Button) + padding)
                .sum::<f32>()
            + ui.spacing().item_spacing.x * 6.0
            + 32.0;
        egui::ComboBox::from_id_salt("course_editor_course")
            .width((ui.available_width() - reserved).clamp(160.0, 360.0))
            .selected_text(selected_title)
            .show_ui(ui, |ui| {
                if data.courses.is_empty() {
                    ui.weak(text.text("course-editor-no-courses"));
                }
                let mut group = None;
                for course in local_first_courses(&data.courses) {
                    let local = is_local(course);
                    if group != Some(local) {
                        if group.is_some() {
                            ui.separator();
                        }
                        ui.weak(text.text(if local {
                            "course-editor-source-local"
                        } else {
                            "course-editor-source-imported"
                        }));
                        group = Some(local);
                    }
                    let mut args = FluentArgs::new();
                    args.set("count", course.definition.entries.len() as i64);
                    let label = format!(
                        "{}    {}",
                        course.definition.title,
                        text.format("course-editor-chart-count", &args)
                    );
                    let selected = state.selected.is_some_and(|s| s.id == course.id);
                    if ui.selectable_label(selected, label).clicked() {
                        open = Some(CourseEditorTarget::Course(course.id));
                    }
                }
            });
        widgets::pill(ui, &source, source_color);
        if ui.button(new_label).clicked() {
            open = Some(CourseEditorTarget::New);
        }
        ui.separator();
        if ui.button(import_label).clicked()
            && let Some(path) = rfd::FileDialog::new()
                .add_filter("beatoraja course JSON", &["json"])
                .set_directory(profile_root)
                .pick_file()
        {
            *action = Some(CourseEditorAction::Import { path });
        }
        if ui.button(export_label).clicked()
            && let Some(draft) = state.draft.as_ref()
            && let Some(path) = rfd::FileDialog::new()
                .add_filter("beatoraja course JSON", &["json"])
                .set_directory(profile_root)
                .set_file_name("courses.json")
                .save_file()
        {
            *action = Some(CourseEditorAction::Export {
                path,
                definition: normalize_definition(draft.clone(), default_title.to_string()),
            });
        }
    });
    if let Some(target) = open {
        state.request(target, data, default_title);
    }
}

fn build_details(ui: &mut egui::Ui, draft: &mut CourseDefinition, text: Localizer) {
    widgets::card(ui, |ui| {
        widgets::section_title(ui, &text.text("course-editor-details"), "");
        egui::Grid::new("course_editor_details").num_columns(2).spacing([12.0, 6.0]).show(
            ui,
            |ui| {
                ui.label(text.text("course-editor-name"));
                ui.add(egui::TextEdit::singleline(&mut draft.title).desired_width(f32::INFINITY));
                ui.end_row();
                ui.label(text.text("course-editor-kind"));
                ui.horizontal(|ui| {
                    let kind =
                        match CourseDefinition::derive_kind_from_constraints(&draft.constraints) {
                            CourseKind::Dan => "course-kind-dan",
                            CourseKind::Course => "course-kind-course",
                        };
                    ui.label(text.text(kind));
                    ui.weak(text.text("course-editor-kind-help"));
                });
                ui.end_row();
                ui.label("");
                ui.checkbox(&mut draft.release, text.text("course-editor-ir-submit"));
                ui.end_row();
            },
        );
    });
}

fn build_charts(
    ui: &mut egui::Ui,
    draft: &mut CourseDefinition,
    search_query: &mut String,
    data: &CourseEditorData,
    text: Localizer,
) {
    widgets::card(ui, |ui| {
        let count = format!("{} / {}", draft.entries.len(), LOCAL_COURSE_MAX_ENTRIES);
        widgets::section_title(ui, &text.text("course-editor-charts"), &count);
        if draft.entries.is_empty() {
            ui.weak(text.text("course-editor-charts-empty"));
        }
        if let Some(edit) = course_entry_rows(ui, &draft.entries, &data.chart_titles, ID_SALT, text)
        {
            apply_entry_edit(&mut draft.entries, edit);
        }

        ui.add_space(8.0);
        ui.label(egui::RichText::new(text.text("course-editor-add-charts")).strong());
        ui.horizontal(|ui| {
            let mut args = FluentArgs::new();
            args.set("count", data.charts.len() as i64);
            let count = text.format("common-count", &args);
            ui.add(
                egui::TextEdit::singleline(search_query)
                    .hint_text(text.text("course-editor-chart-search"))
                    .desired_width((ui.available_width() - 110.0).max(120.0)),
            );
            if ui
                .add_enabled(
                    !search_query.is_empty(),
                    egui::Button::new("×").min_size(egui::vec2(24.0, 0.0)),
                )
                .on_hover_text(text.text("course-editor-clear-search"))
                .clicked()
            {
                search_query.clear();
            }
            ui.weak(count);
        });
        if data.charts.len() >= COURSE_EDITOR_CHART_LIMIT {
            let mut args = FluentArgs::new();
            args.set("limit", COURSE_EDITOR_CHART_LIMIT as i64);
            ui.weak(text.format("course-editor-chart-limit", &args));
        }
        build_chart_table(ui, draft, data, text);
    });
}

/// Widths of the add button, title, artist, level and mode columns. Narrow pages drop the artist.
fn chart_column_widths(row_width: f32) -> [f32; 5] {
    const ADD: f32 = 30.0;
    const LEVEL: f32 = 40.0;
    const MODE: f32 = 44.0;
    let flexible = widgets::flexible_width(row_width, &[ADD, LEVEL, MODE], 5);
    if flexible < 300.0 {
        [ADD, flexible, 0.0, LEVEL, MODE]
    } else {
        [ADD, flexible * 0.6, flexible * 0.4, LEVEL, MODE]
    }
}

fn build_chart_table(
    ui: &mut egui::Ui,
    draft: &mut CourseDefinition,
    data: &CourseEditorData,
    text: Localizer,
) {
    let weak = ui.visuals().weak_text_color();
    let (header, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 18.0), egui::Sense::hover());
    let [_, title, artist, level, mode] =
        widgets::cells(header, chart_column_widths(header.width()));
    widgets::paint_text(
        ui,
        title,
        &text.text("course-editor-column-title"),
        weak,
        egui::Align::Min,
    );
    widgets::paint_text(
        ui,
        artist,
        &text.text("course-editor-column-artist"),
        weak,
        egui::Align::Min,
    );
    widgets::paint_text(ui, level, "☆", weak, egui::Align::Max);
    widgets::paint_text(ui, mode, &text.text("course-editor-column-mode"), weak, egui::Align::Min);
    if data.charts.is_empty() {
        ui.weak(text.text("course-editor-no-charts"));
        return;
    }

    let full = draft.entries.len() >= LOCAL_COURSE_MAX_ENTRIES;
    let mut full_args = FluentArgs::new();
    full_args.set("max", LOCAL_COURSE_MAX_ENTRIES as i64);
    let full_text = text.format("course-editor-full", &full_args);
    let row_height = ui.spacing().interact_size.y + 4.0;
    let mut added = None;
    egui::Frame::new().fill(ui.visuals().extreme_bg_color).corner_radius(4.0).show(ui, |ui| {
        egui::ScrollArea::vertical()
            .id_salt("course_editor_charts")
            .max_height(240.0)
            .auto_shrink([false, true])
            .show_rows(ui, row_height, data.charts.len(), |ui, rows| {
                for index in rows {
                    let chart = &data.charts[index];
                    let (rect, _) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), row_height),
                        egui::Sense::hover(),
                    );
                    widgets::row_background(ui, rect, index, ui.rect_contains_pointer(rect));
                    let [add, mut title, artist, level, mode] =
                        widgets::cells(rect, chart_column_widths(rect.width()));

                    let mut add_ui = ui.new_child(
                        egui::UiBuilder::new()
                            .id_salt(("course_editor_add_chart", chart.chart_id))
                            .max_rect(add)
                            .layout(egui::Layout::left_to_right(egui::Align::Center)),
                    );
                    let button = add_ui
                        .add_enabled(!full, egui::Button::new("+").min_size(egui::vec2(26.0, 0.0)))
                        .on_hover_text(text.text("course-editor-add-chart"))
                        .on_disabled_hover_text(&full_text);
                    if button.clicked() {
                        added = Some(chart);
                    }

                    if draft.entries.iter().any(|entry| entry.chart_id == Some(chart.chart_id)) {
                        let mark = egui::Rect::from_min_size(
                            title.min,
                            egui::vec2(18.0_f32.min(title.width()), title.height()),
                        );
                        widgets::paint_text(
                            ui,
                            mark,
                            "✓",
                            widgets::success_color(ui),
                            egui::Align::Min,
                        );
                        ui.interact(
                            mark,
                            ui.id().with(("course_editor_added", chart.chart_id)),
                            egui::Sense::hover(),
                        )
                        .on_hover_text(text.text("course-editor-added"));
                        title.min.x = mark.right();
                    }
                    let text_color = ui.visuals().text_color();
                    widgets::paint_title(ui, title, &chart.title, &chart.subtitle);
                    widgets::paint_text(ui, artist, &chart.artist, weak, egui::Align::Min);
                    widgets::paint_text(ui, level, &chart.play_level, text_color, egui::Align::Max);
                    widgets::paint_text(ui, mode, &chart.mode, text_color, egui::Align::Min);
                    let details = title.union(artist);
                    ui.interact(
                        details,
                        ui.id().with(("course_editor_chart", chart.chart_id)),
                        egui::Sense::hover(),
                    )
                    .on_hover_text(format!(
                        "{}\n{}",
                        widgets::full_title(&chart.title, &chart.subtitle),
                        chart.artist
                    ));
                }
            });
    });
    if let Some(chart) = added {
        draft.entries.push(CourseEntry {
            title_hint: chart.title.clone(),
            md5: Some(chart.md5.clone()),
            sha256: Some(chart.sha256.clone()),
            chart_id: Some(chart.chart_id),
        });
    }
}

fn build_action_bar(
    ui: &mut egui::Ui,
    state: &mut CourseEditorUiState,
    default_title: &str,
    action: &mut Option<CourseEditorAction>,
    text: Localizer,
) {
    let Some(draft) = state.draft.as_ref() else {
        return;
    };
    let dirty = state.is_dirty();
    let imported = state.selected.is_some_and(|selected| !selected.local);
    let problem = LocalCourseProblem::of(draft);
    let (message, color) = status_line(ui, state, problem, dirty, text);
    let mut save = false;
    let mut delete = None;
    let mut revert = false;
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let save_button = widgets::primary_button(ui, &text.text("course-editor-save"));
            let response = ui.add_enabled((dirty || imported) && problem.is_none(), save_button);
            save = match problem {
                Some(problem) => response.on_disabled_hover_text(problem.message(text)),
                None => response,
            }
            .clicked();
            let local = state.selected.filter(|selected| selected.local);
            if ui
                .add_enabled(local.is_some(), egui::Button::new(text.text("course-editor-delete")))
                .clicked()
            {
                delete = local.map(|selected| selected.id);
            }
            revert = ui
                .add_enabled(dirty, egui::Button::new(text.text("course-editor-revert")))
                .clicked();
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(egui::Label::new(egui::RichText::new(&message).color(color)).truncate());
            });
        });
    });
    if save && let Some(draft) = state.draft.as_mut() {
        let definition = normalize_definition(draft.clone(), default_title.to_string());
        *draft = definition.clone();
        let local_id = state.selected.filter(|selected| selected.local).map(|selected| selected.id);
        *action = Some(CourseEditorAction::Save { local_id, definition });
    }
    if let Some(id) = delete {
        state.confirm = Some(CourseEditorConfirm::Delete(id));
    }
    if revert {
        state.draft = state.baseline.clone();
        state.status = None;
    }
}

fn status_line(
    ui: &egui::Ui,
    state: &CourseEditorUiState,
    problem: Option<LocalCourseProblem>,
    dirty: bool,
    text: Localizer,
) -> (String, egui::Color32) {
    let success = widgets::success_color(ui);
    let mut args = FluentArgs::new();
    match &state.status {
        Some(CourseEditorResult::Saved { .. }) => {
            return (text.text("course-editor-saved"), success);
        }
        Some(CourseEditorResult::Deleted(title)) => {
            args.set("title", title.as_str());
            return (text.format("course-editor-deleted", &args), success);
        }
        Some(CourseEditorResult::Exported(path)) => {
            args.set("path", path.display().to_string());
            return (text.format("course-editor-exported", &args), success);
        }
        Some(CourseEditorResult::Imported(count)) => {
            args.set("count", *count as i64);
            return (text.format("course-editor-imported", &args), success);
        }
        Some(CourseEditorResult::Failed(error)) => {
            args.set("error", error.as_str());
            return (text.format("course-editor-failed", &args), ui.visuals().error_fg_color);
        }
        None => {}
    }
    if let Some(problem) = problem {
        (format!("⚠ {}", problem.message(text)), ui.visuals().warn_fg_color)
    } else if dirty {
        (format!("● {}", text.text("course-editor-unsaved")), ui.visuals().warn_fg_color)
    } else {
        (text.text("course-editor-no-changes"), ui.visuals().weak_text_color())
    }
}

fn build_confirm_dialog(
    ctx: &egui::Context,
    state: &mut CourseEditorUiState,
    data: &CourseEditorData,
    default_title: &str,
    action: &mut Option<CourseEditorAction>,
    text: Localizer,
) {
    let Some(confirm) = state.confirm else {
        return;
    };
    let mut args = FluentArgs::new();
    let (heading, body, accept) = match confirm {
        CourseEditorConfirm::Delete(id) => {
            let title = data
                .courses
                .iter()
                .find(|course| course.id == id)
                .map(|course| course.definition.title.clone())
                .or_else(|| state.baseline.as_ref().map(|baseline| baseline.title.clone()))
                .unwrap_or_default();
            args.set("title", title);
            (
                text.text("course-editor-delete-title"),
                text.format("course-editor-delete-body", &args),
                text.text("course-editor-delete-confirm"),
            )
        }
        CourseEditorConfirm::Discard(_) => {
            let title = state.draft.as_ref().map(|draft| draft.title.clone()).unwrap_or_default();
            args.set("title", title);
            (
                text.text("course-editor-discard-title"),
                text.format("course-editor-discard-body", &args),
                text.text("course-editor-discard-confirm"),
            )
        }
    };
    let mut answer = None;
    let modal = egui::Modal::new(egui::Id::new("course_editor_confirm")).show(ctx, |ui| {
        ui.set_width(400.0);
        ui.heading(heading);
        ui.add(egui::Label::new(body).wrap());
        ui.add_space(8.0);
        egui::Sides::new().show(
            ui,
            |_| {},
            |ui| {
                if ui.add(widgets::danger_button(ui, &accept)).clicked() {
                    answer = Some(true);
                }
                if ui.button(text.text("common-cancel")).clicked() {
                    answer = Some(false);
                }
            },
        );
    });
    if answer.is_none() && modal.should_close() {
        answer = Some(false);
    }
    match answer {
        Some(true) => {
            state.confirm = None;
            match confirm {
                CourseEditorConfirm::Delete(id) => *action = Some(CourseEditorAction::Delete(id)),
                CourseEditorConfirm::Discard(target) => state.load(target, data, default_title),
            }
        }
        Some(false) => state.confirm = None,
        None => {}
    }
}

fn is_local(course: &StoredCourse) -> bool {
    course.source == LOCAL_COURSE_SOURCE
}

fn local_first_courses(courses: &[StoredCourse]) -> impl Iterator<Item = &StoredCourse> {
    courses
        .iter()
        .filter(|course| is_local(course))
        .chain(courses.iter().filter(|course| !is_local(course)))
}

fn normalize_definition(
    mut definition: CourseDefinition,
    default_title: String,
) -> CourseDefinition {
    definition.title = definition.title.trim().to_string();
    if definition.title.is_empty() {
        definition.title = default_title;
    }
    crate::course::normalize_course_definition(&mut definition);
    definition
}

#[cfg(test)]
mod tests {
    use super::*;
    use bmz_core::course::CourseConstraints;

    fn stored_course(id: i64, source: &str, title: &str) -> StoredCourse {
        StoredCourse {
            id,
            source: source.to_string(),
            definition: CourseDefinition {
                key: format!("course-{id}"),
                title: title.to_string(),
                kind: CourseKind::Course,
                entries: vec![CourseEntry {
                    title_hint: format!("{title} chart"),
                    md5: None,
                    sha256: None,
                    chart_id: Some(id),
                }],
                constraints: CourseConstraints::default(),
                trophies: Vec::new(),
                release: false,
            },
        }
    }

    fn editor_data() -> CourseEditorData {
        CourseEditorData {
            courses: vec![
                stored_course(1, LOCAL_COURSE_SOURCE, "Local"),
                stored_course(2, "table:a", "Imported"),
            ],
            ..Default::default()
        }
    }

    fn open(state: &mut CourseEditorUiState, target: CourseEditorTarget, data: &CourseEditorData) {
        state.request(target, data, "New Course");
    }

    #[test]
    fn new_course_uses_localized_title_and_gets_its_key_on_save() {
        let definition = new_local_course("新規コース".to_string());

        assert!(definition.key.is_empty());
        assert_eq!(definition.title, "新規コース");
        assert!(definition.trophies.is_empty());
        assert!(!definition.release);
    }

    #[test]
    fn empty_course_title_uses_localized_default_without_changing_key() {
        let definition = normalize_definition(
            CourseDefinition {
                key: "local-course-7".to_string(),
                title: "  ".to_string(),
                kind: CourseKind::Course,
                entries: Vec::new(),
                constraints: CourseConstraints::default(),
                trophies: Vec::new(),
                release: false,
            },
            "新規コース".to_string(),
        );

        assert_eq!(definition.key, "local-course-7");
        assert_eq!(definition.title, "新規コース");
    }

    #[test]
    fn course_picker_orders_local_courses_before_imports_stably() {
        let courses = vec![
            stored_course(1, "table:a", "Alpha"),
            stored_course(2, LOCAL_COURSE_SOURCE, "Beta"),
            stored_course(3, "table:b", "Charlie"),
            stored_course(4, LOCAL_COURSE_SOURCE, "Delta"),
        ];

        let ids = local_first_courses(&courses).map(|course| course.id).collect::<Vec<_>>();

        assert_eq!(ids, [2, 4, 1, 3]);
    }

    #[test]
    fn opening_a_course_has_no_unsaved_changes_until_the_draft_is_edited() {
        let data = editor_data();
        let mut state = CourseEditorUiState::default();

        open(&mut state, CourseEditorTarget::Course(2), &data);

        assert_eq!(state.selected, Some(CourseEditorSelection { id: 2, local: false }));
        assert!(!state.is_dirty());
        state.draft.as_mut().unwrap().title.push('!');
        assert!(state.is_dirty());
    }

    #[test]
    fn switching_with_unsaved_changes_asks_before_discarding_them() {
        let data = editor_data();
        let mut state = CourseEditorUiState::default();
        open(&mut state, CourseEditorTarget::Course(1), &data);
        state.draft.as_mut().unwrap().entries.clear();

        open(&mut state, CourseEditorTarget::Course(2), &data);

        assert_eq!(
            state.confirm,
            Some(CourseEditorConfirm::Discard(CourseEditorTarget::Course(2)))
        );
        assert_eq!(state.selected.map(|selected| selected.id), Some(1));
        assert!(state.draft.as_ref().unwrap().entries.is_empty());

        // Accepting the dialog opens the requested course.
        state.load(CourseEditorTarget::Course(2), &data, "New Course");
        assert_eq!(state.selected.map(|selected| selected.id), Some(2));
        assert!(state.confirm.is_none());
        assert!(!state.is_dirty());
    }

    #[test]
    fn reimport_refreshes_the_open_course_and_confirms_before_replacing_edits() {
        let mut data = editor_data();
        let target = CourseEditorTarget::Course(data.courses[0].id);
        let mut state = CourseEditorUiState::default();
        open(&mut state, target, &data);
        data.courses[0].definition.entries[0].title_hint = "Reimported chart".into();
        state.finish(CourseEditorResult::Imported(1));
        state.refresh_selected(&data);
        assert_eq!(state.draft.as_ref(), Some(&data.courses[0].definition));
        assert!(!state.is_dirty());
        assert!(state.confirm.is_none());

        state.draft.as_mut().unwrap().title = "My edit".into();
        data.courses[0].definition.title = "Updated JSON".into();
        state.finish(CourseEditorResult::Imported(1));
        state.refresh_selected(&data);
        assert_eq!(state.confirm, Some(CourseEditorConfirm::Discard(target)));
        assert_eq!(state.draft.as_ref().unwrap().title, "My edit");
        assert_eq!(state.baseline.as_ref(), Some(&data.courses[0].definition));

        state.confirm = None; // Keep editing, then explicitly reselect the same course.
        state.refresh_selected(&data);
        assert!(state.confirm.is_none());
        open(&mut state, target, &data);
        assert_eq!(state.confirm, Some(CourseEditorConfirm::Discard(target)));
        state.load(target, &data, "New Course");
        assert_eq!(state.draft.as_ref(), Some(&data.courses[0].definition));
        assert!(!state.is_dirty());
    }

    #[test]
    fn saving_selects_the_saved_course_and_clears_unsaved_changes() {
        let data = editor_data();
        let mut state = CourseEditorUiState::default();
        open(&mut state, CourseEditorTarget::New, &data);
        state.draft.as_mut().unwrap().entries.push(data.courses[0].definition.entries[0].clone());
        assert!(state.is_dirty());

        let saved = CourseEditorResult::Saved { id: 9, key: "local-course-4".into() };
        state.finish(saved.clone());

        assert_eq!(state.selected, Some(CourseEditorSelection { id: 9, local: true }));
        assert!(!state.is_dirty());
        assert_eq!(state.status, Some(saved));
        let saved_key = state.draft.as_ref().unwrap().key.clone();
        assert_eq!(saved_key, "local-course-4");
        open(&mut state, CourseEditorTarget::New, &data);
        assert_ne!(state.draft.as_ref().unwrap().key, saved_key);
    }

    #[test]
    fn a_failed_action_keeps_the_draft_and_its_unsaved_changes() {
        let data = editor_data();
        let mut state = CourseEditorUiState::default();
        open(&mut state, CourseEditorTarget::Course(1), &data);
        state.draft.as_mut().unwrap().title = "Renamed".to_string();

        state.finish(CourseEditorResult::Failed("disk full".to_string()));

        assert_eq!(state.selected.map(|selected| selected.id), Some(1));
        assert!(state.is_dirty());
        assert_eq!(state.status, Some(CourseEditorResult::Failed("disk full".to_string())));
    }

    #[test]
    fn deleting_clears_the_draft_so_the_page_opens_a_new_course() {
        let data = editor_data();
        let mut state = CourseEditorUiState::default();
        open(&mut state, CourseEditorTarget::Course(1), &data);

        state.finish(CourseEditorResult::Deleted("Local".to_string()));

        assert!(state.selected.is_none());
        assert!(state.draft.is_none());
        assert_eq!(state.status, Some(CourseEditorResult::Deleted("Local".to_string())));
    }

    #[test]
    fn chart_columns_drop_the_artist_on_narrow_pages() {
        let [_, wide_title, wide_artist, _, _] = chart_column_widths(700.0);
        let [_, narrow_title, narrow_artist, _, _] = chart_column_widths(360.0);

        assert!(wide_artist > 0.0 && wide_title > wide_artist);
        assert_eq!(narrow_artist, 0.0);
        assert!(narrow_title > 0.0);
    }
}
