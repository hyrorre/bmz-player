use bmz_core::course::{
    CourseClassConstraint, CourseDefinition, CourseEntry, CourseGaugeConstraint,
    CourseJudgeConstraint, CourseLnConstraint, CourseSpeedConstraint, CourseTrophy,
};

use super::{ChartTitles, FluentArgs, Localizer, widgets};

const COMBO_WIDTH: f32 = 140.0;
const ICON_BUTTON_WIDTH: f32 = 24.0;
const ICON_BUTTON_GAP: f32 = 4.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CourseEntryEdit {
    Move { from: usize, to: usize },
    Remove(usize),
}

fn entry_title<'a>(entry: &'a CourseEntry, titles: &'a ChartTitles) -> (&'a str, &'a str) {
    entry
        .chart_id
        .and_then(|id| titles.get(&id))
        .map_or((entry.title_hint.as_str(), ""), |(title, subtitle)| (title, subtitle))
}

/// Each row shows the stage number, chart name and editing buttons.
pub(super) fn course_entry_rows(
    ui: &mut egui::Ui,
    entries: &[CourseEntry],
    titles: &ChartTitles,
    id_salt: &'static str,
    text: Localizer,
) -> Option<CourseEntryEdit> {
    let row_height = ui.spacing().interact_size.y + 4.0;
    let buttons_width = ICON_BUTTON_WIDTH * 3.0 + ICON_BUTTON_GAP * 2.0;
    let number_width = 22.0;
    let missing_label = text.text("course-editor-missing");
    let mut edit = None;
    for (index, entry) in entries.iter().enumerate() {
        let (rect, _) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), row_height),
            egui::Sense::hover(),
        );
        widgets::row_background(ui, rect, index, ui.rect_contains_pointer(rect));
        let title_width = widgets::flexible_width(rect.width(), &[number_width, buttons_width], 3);
        let [number, mut title, buttons] =
            widgets::cells(rect, [number_width, title_width, buttons_width]);
        let weak = ui.visuals().weak_text_color();
        widgets::paint_text(ui, number, &(index + 1).to_string(), weak, egui::Align::Max);
        if entry.chart_id.is_none() {
            let width = widgets::pill_width(ui, &missing_label).min(title.width());
            let pill =
                egui::Rect::from_min_max(egui::pos2(title.right() - width, title.top()), title.max);
            widgets::paint_pill(ui, pill, &missing_label, ui.visuals().warn_fg_color);
            ui.interact(pill, ui.id().with((id_salt, "missing", index)), egui::Sense::hover())
                .on_hover_text(text.text("course-editor-missing-help"));
            title.max.x = (title.right() - width - widgets::CELL_GAP).max(title.left());
        }
        let (name, subtitle) = entry_title(entry, titles);
        widgets::paint_title(ui, title, name, subtitle);
        ui.interact(title, ui.id().with((id_salt, "title", index)), egui::Sense::hover())
            .on_hover_text(widgets::full_title(name, subtitle));

        let mut buttons_ui = ui.new_child(
            egui::UiBuilder::new()
                .id_salt((id_salt, "entry_buttons", index))
                .max_rect(buttons)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        buttons_ui.spacing_mut().item_spacing.x = ICON_BUTTON_GAP;
        let icon = |label: &'static str| {
            egui::Button::new(label).min_size(egui::vec2(ICON_BUTTON_WIDTH, 0.0))
        };
        if buttons_ui
            .add_enabled(index > 0, icon("↑"))
            .on_hover_text(text.text("common-move-up"))
            .clicked()
        {
            edit = Some(CourseEntryEdit::Move { from: index, to: index - 1 });
        }
        if buttons_ui
            .add_enabled(index + 1 < entries.len(), icon("↓"))
            .on_hover_text(text.text("common-move-down"))
            .clicked()
        {
            edit = Some(CourseEntryEdit::Move { from: index, to: index + 1 });
        }
        if buttons_ui
            .add(icon("×"))
            .on_hover_text(text.text("course-editor-remove-chart"))
            .clicked()
        {
            edit = Some(CourseEntryEdit::Remove(index));
        }
    }
    edit
}

pub(super) fn apply_entry_edit(entries: &mut Vec<CourseEntry>, edit: CourseEntryEdit) {
    match edit {
        CourseEntryEdit::Move { from, to } if from < entries.len() && to < entries.len() => {
            entries.swap(from, to);
        }
        CourseEntryEdit::Remove(index) if index < entries.len() => {
            entries.remove(index);
        }
        _ => {}
    }
}

/// CLASS / SPEED / JUDGE / GAUGE / LN, two to a row when the page is wide enough.
pub(super) fn build_course_constraints_editor(
    ui: &mut egui::Ui,
    draft: &mut CourseDefinition,
    id_salt: &'static str,
) {
    let per_row = if ui.available_width() >= 2.0 * (COMBO_WIDTH + 80.0) { 2 } else { 1 };
    let mut placed = 0;
    let mut next = |ui: &mut egui::Ui| {
        placed += 1;
        if placed % per_row == 0 {
            ui.end_row();
        }
    };
    egui::Grid::new((id_salt, "constraints")).num_columns(per_row * 2).spacing([12.0, 6.0]).show(
        ui,
        |ui| {
            ui.label("CLASS");
            combo_class(ui, &mut draft.constraints.class, (id_salt, "class"));
            next(ui);
            ui.label("SPEED");
            combo_speed(ui, &mut draft.constraints.speed, (id_salt, "speed"));
            next(ui);
            ui.label("JUDGE");
            combo_judge(ui, &mut draft.constraints.judge, (id_salt, "judge"));
            next(ui);
            ui.label("GAUGE");
            combo_gauge(ui, &mut draft.constraints.gauge, (id_salt, "gauge"));
            next(ui);
            ui.label("LN");
            combo_ln(ui, &mut draft.constraints.ln, (id_salt, "ln"));
            next(ui);
        },
    );
    draft.kind = CourseDefinition::derive_kind_from_constraints(&draft.constraints);
}

pub(super) fn build_course_trophy_editor(
    ui: &mut egui::Ui,
    draft: &mut CourseDefinition,
    text: Localizer,
    id_salt: &'static str,
) {
    let mut args = FluentArgs::new();
    args.set("count", draft.trophies.len() as i64);
    let title = text.format("course-editor-trophies", &args);
    egui::CollapsingHeader::new(egui::RichText::new(title).strong())
        .id_salt((id_salt, "trophies"))
        .default_open(false)
        .show(ui, |ui| {
            let mut remove = None;
            for (index, trophy) in draft.trophies.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut trophy.name).desired_width(140.0));
                    ui.label("MISS ≤");
                    ui.add(
                        egui::DragValue::new(&mut trophy.max_miss_rate)
                            .range(0.0..=100.0)
                            .suffix("%"),
                    );
                    ui.label("SCORE ≥");
                    ui.add(
                        egui::DragValue::new(&mut trophy.min_score_rate)
                            .range(0.0..=100.0)
                            .suffix("%"),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add(
                                egui::Button::new("×").min_size(egui::vec2(ICON_BUTTON_WIDTH, 0.0)),
                            )
                            .on_hover_text(text.text("course-editor-remove-trophy"))
                            .clicked()
                        {
                            remove = Some(index);
                        }
                    });
                });
            }
            if let Some(index) = remove {
                draft.trophies.remove(index);
            }
            if ui.button(text.text("course-editor-add-trophy")).clicked() {
                draft.trophies.push(CourseTrophy {
                    name: format!("trophy{}", draft.trophies.len() + 1),
                    max_miss_rate: 5.0,
                    min_score_rate: 70.0,
                });
            }
        });
}

fn combo_class(ui: &mut egui::Ui, current: &mut CourseClassConstraint, id: impl std::hash::Hash) {
    let selected = match *current {
        CourseClassConstraint::None => "NONE",
        CourseClassConstraint::Grade => "GRADE",
        CourseClassConstraint::GradeMirrorAllowed => "GRADE MIRROR",
        CourseClassConstraint::GradeRandomAllowed => "GRADE RANDOM",
    };
    egui::ComboBox::from_id_salt(id).width(COMBO_WIDTH).selected_text(selected).show_ui(ui, |ui| {
        ui.selectable_value(current, CourseClassConstraint::None, "NONE");
        ui.selectable_value(current, CourseClassConstraint::Grade, "GRADE");
        ui.selectable_value(current, CourseClassConstraint::GradeMirrorAllowed, "GRADE MIRROR");
        ui.selectable_value(current, CourseClassConstraint::GradeRandomAllowed, "GRADE RANDOM");
    });
}

fn combo_speed(ui: &mut egui::Ui, current: &mut CourseSpeedConstraint, id: impl std::hash::Hash) {
    let selected = match *current {
        CourseSpeedConstraint::Free => "FREE",
        CourseSpeedConstraint::NoSpeed => "NO SPEED",
    };
    egui::ComboBox::from_id_salt(id).width(COMBO_WIDTH).selected_text(selected).show_ui(ui, |ui| {
        ui.selectable_value(current, CourseSpeedConstraint::Free, "FREE");
        ui.selectable_value(current, CourseSpeedConstraint::NoSpeed, "NO SPEED");
    });
}

fn combo_judge(ui: &mut egui::Ui, current: &mut CourseJudgeConstraint, id: impl std::hash::Hash) {
    let selected = match *current {
        CourseJudgeConstraint::Normal => "NORMAL",
        CourseJudgeConstraint::NoGood => "NO GOOD",
        CourseJudgeConstraint::NoGreat => "NO GREAT",
    };
    egui::ComboBox::from_id_salt(id).width(COMBO_WIDTH).selected_text(selected).show_ui(ui, |ui| {
        ui.selectable_value(current, CourseJudgeConstraint::Normal, "NORMAL");
        ui.selectable_value(current, CourseJudgeConstraint::NoGood, "NO GOOD");
        ui.selectable_value(current, CourseJudgeConstraint::NoGreat, "NO GREAT");
    });
}

fn combo_gauge(ui: &mut egui::Ui, current: &mut CourseGaugeConstraint, id: impl std::hash::Hash) {
    let selected = match *current {
        CourseGaugeConstraint::Default => "DEFAULT",
        CourseGaugeConstraint::Lr2 => "LR2",
        CourseGaugeConstraint::Keys5 => "5KEYS",
        CourseGaugeConstraint::Keys7 => "7KEYS",
        CourseGaugeConstraint::Keys9 => "9KEYS",
        CourseGaugeConstraint::Keys24 => "24KEYS",
    };
    egui::ComboBox::from_id_salt(id).width(COMBO_WIDTH).selected_text(selected).show_ui(ui, |ui| {
        ui.selectable_value(current, CourseGaugeConstraint::Default, "DEFAULT");
        ui.selectable_value(current, CourseGaugeConstraint::Lr2, "LR2");
        ui.selectable_value(current, CourseGaugeConstraint::Keys5, "5KEYS");
        ui.selectable_value(current, CourseGaugeConstraint::Keys7, "7KEYS");
        ui.selectable_value(current, CourseGaugeConstraint::Keys9, "9KEYS");
        ui.selectable_value(current, CourseGaugeConstraint::Keys24, "24KEYS");
    });
}

fn combo_ln(ui: &mut egui::Ui, current: &mut CourseLnConstraint, id: impl std::hash::Hash) {
    let selected = match *current {
        CourseLnConstraint::Default => "DEFAULT",
        CourseLnConstraint::Ln => "LN",
        CourseLnConstraint::Cn => "CN",
        CourseLnConstraint::Hcn => "HCN",
    };
    egui::ComboBox::from_id_salt(id).width(COMBO_WIDTH).selected_text(selected).show_ui(ui, |ui| {
        ui.selectable_value(current, CourseLnConstraint::Default, "DEFAULT");
        ui.selectable_value(current, CourseLnConstraint::Ln, "LN");
        ui.selectable_value(current, CourseLnConstraint::Cn, "CN");
        ui.selectable_value(current, CourseLnConstraint::Hcn, "HCN");
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries(titles: &[&str]) -> Vec<CourseEntry> {
        titles
            .iter()
            .map(|title| CourseEntry {
                title_hint: title.to_string(),
                md5: None,
                sha256: None,
                chart_id: Some(1),
            })
            .collect()
    }

    #[test]
    fn resolved_stages_use_library_names_and_missing_stages_keep_the_hint() {
        let titles = ChartTitles::from([(1, ("Nhelv".into(), "[HYPER]".into()))]);
        for mut entry in entries(&["Nhelv [HYPER]", "course 1"]) {
            assert_eq!(entry_title(&entry, &titles), ("Nhelv", "[HYPER]"));
            entry.chart_id = None;
            assert_eq!(entry_title(&entry, &titles), (entry.title_hint.as_str(), ""));
        }
    }

    #[test]
    fn entry_edits_move_and_remove_within_bounds() {
        let mut list = entries(&["A", "B", "C"]);

        apply_entry_edit(&mut list, CourseEntryEdit::Move { from: 2, to: 1 });
        apply_entry_edit(&mut list, CourseEntryEdit::Remove(0));
        apply_entry_edit(&mut list, CourseEntryEdit::Move { from: 1, to: 2 });
        apply_entry_edit(&mut list, CourseEntryEdit::Remove(5));

        let titles = list.iter().map(|entry| entry.title_hint.as_str()).collect::<Vec<_>>();
        assert_eq!(titles, ["C", "B"]);
    }
}
