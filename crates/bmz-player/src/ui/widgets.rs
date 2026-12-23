//! Small building blocks shared by the tool pages of the BMZ menu: grouped
//! sections, status pills, aligned table cells and the action bar buttons.

pub(super) fn mouse_cursor_mode_editor(
    ui: &mut egui::Ui,
    mode: &mut crate::config::profile_config::MouseCursorMode,
    text: crate::i18n::Localizer,
) -> bool {
    use crate::config::profile_config::MouseCursorMode;
    let before = *mode;
    ui.horizontal_wrapped(|ui| {
        let label = text.text("settings-mouse-cursor");
        egui::ComboBox::new("mouse_cursor_mode", &label)
            .selected_text(text.text(mode.label_key()))
            .show_ui(ui, |ui| {
                for choice in MouseCursorMode::ORDER {
                    ui.selectable_value(mode, choice, text.text(choice.label_key()));
                }
            });
        super::setting_help(ui, text, &label, "settings-entry-description-mouse-cursor-mode");
    });
    before != *mode
}

/// A group box for one section of a page.
pub(super) fn card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::group(ui.style())
        .inner_margin(egui::Margin::same(10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// The title of a card, with an optional weak detail such as a count.
pub(super) fn section_title(ui: &mut egui::Ui, title: &str, detail: &str) {
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(title).strong().size(15.0));
        if !detail.is_empty() {
            ui.weak(detail);
        }
    });
    ui.add_space(2.0);
}

/// A tinted line of text across the page, for notes about the whole page.
pub(super) fn notice(ui: &mut egui::Ui, text: &str, color: egui::Color32) {
    egui::Frame::new()
        .fill(color.gamma_multiply(0.15))
        .corner_radius(4.0)
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(egui::Label::new(text).wrap());
        });
}

pub(super) fn pill(ui: &mut egui::Ui, label: &str, color: egui::Color32) -> egui::Response {
    egui::Frame::new()
        .fill(color.gamma_multiply(0.18))
        .corner_radius(8.0)
        .inner_margin(egui::Margin::symmetric(6, 1))
        .show(ui, |ui| ui.label(egui::RichText::new(label).small().color(color)))
        .inner
}

pub(super) fn success_color(ui: &egui::Ui) -> egui::Color32 {
    if ui.visuals().dark_mode {
        egui::Color32::from_rgb(120, 200, 130)
    } else {
        egui::Color32::from_rgb(30, 120, 60)
    }
}

/// The main action of a page or dialog, such as Save.
pub(super) fn primary_button(ui: &egui::Ui, label: &str) -> egui::Button<'static> {
    let visuals = ui.visuals();
    egui::Button::new(egui::RichText::new(label).strong().color(visuals.selection.stroke.color))
        .fill(visuals.selection.bg_fill)
        .min_size(egui::vec2(88.0, 0.0))
}

/// An action that removes data, such as Delete in a confirmation dialog.
pub(super) fn danger_button(ui: &egui::Ui, label: &str) -> egui::Button<'static> {
    egui::Button::new(egui::RichText::new(label).strong().color(egui::Color32::WHITE))
        .fill(ui.visuals().error_fg_color.gamma_multiply(0.75))
}

pub(super) const CELL_GAP: f32 = 8.0;
pub(super) const CELL_PADDING: f32 = 6.0;

/// Cells of the given widths, left to right, inside a table row.
pub(super) fn cells<const N: usize>(rect: egui::Rect, widths: [f32; N]) -> [egui::Rect; N] {
    let mut x = rect.left() + CELL_PADDING;
    widths.map(|width| {
        let cell = egui::Rect::from_min_max(
            egui::pos2(x, rect.top()),
            egui::pos2(x + width, rect.bottom()),
        );
        x += width + CELL_GAP;
        cell
    })
}

/// The width left for flexible columns after the fixed ones and the gaps.
pub(super) fn flexible_width(row_width: f32, fixed: &[f32], columns: usize) -> f32 {
    let gaps = CELL_GAP * columns.saturating_sub(1) as f32 + CELL_PADDING * 2.0;
    (row_width - fixed.iter().sum::<f32>() - gaps).max(0.0)
}

/// Stripes every other row, and highlights the row under the pointer.
pub(super) fn row_background(ui: &egui::Ui, rect: egui::Rect, index: usize, hovered: bool) {
    let fill = if hovered {
        ui.visuals().widgets.hovered.weak_bg_fill
    } else if index % 2 == 1 {
        ui.visuals().faint_bg_color
    } else {
        return;
    };
    ui.painter().rect_filled(rect, 4.0, fill);
}

/// One line of text cut to the cell with an ellipsis.
pub(super) fn paint_text(
    ui: &egui::Ui,
    rect: egui::Rect,
    text: &str,
    color: egui::Color32,
    align: egui::Align,
) {
    if rect.width() <= 0.0 {
        return;
    }
    let font = egui::TextStyle::Body.resolve(ui.style());
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width());
    let galley = ui.painter().layout_job(job);
    let x = match align {
        egui::Align::Max => rect.right() - galley.size().x,
        _ => rect.left(),
    };
    let pos = egui::pos2(x, rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(pos, galley, color);
}

/// A song title followed by its subtitle in the weak color, on one line truncated to the cell.
pub(super) fn paint_title(ui: &egui::Ui, rect: egui::Rect, title: &str, subtitle: &str) {
    if rect.width() <= 0.0 {
        return;
    }
    let font = egui::TextStyle::Body.resolve(ui.style());
    let color = ui.visuals().text_color();
    let mut job = egui::text::LayoutJob {
        break_on_newline: false,
        wrap: egui::text::TextWrapping::truncate_at_width(rect.width()),
        ..Default::default()
    };
    job.append(title, 0.0, egui::TextFormat::simple(font.clone(), color));
    let subtitle = subtitle.trim();
    if !subtitle.is_empty() {
        let gap = if title.is_empty() { 0.0 } else { font.size * 0.4 };
        let weak = ui.visuals().weak_text_color();
        job.append(subtitle, gap, egui::TextFormat::simple(font, weak));
    }
    let galley = ui.painter().layout_job(job);
    let pos = egui::pos2(rect.left(), rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(pos, galley, color);
}

/// The title and subtitle joined by a space, as in beatoraja's full title.
pub(super) fn full_title(title: &str, subtitle: &str) -> String {
    match subtitle.trim() {
        "" => title.to_string(),
        subtitle => format!("{title} {subtitle}"),
    }
}

/// A small pill drawn inside a table cell.
pub(super) fn paint_pill(ui: &egui::Ui, rect: egui::Rect, label: &str, color: egui::Color32) {
    let font = egui::TextStyle::Small.resolve(ui.style());
    let galley = ui.painter().layout_no_wrap(label.to_owned(), font, color);
    let size = egui::vec2(galley.size().x + 12.0, galley.size().y + 4.0).min(rect.size());
    let pill = egui::Rect::from_min_size(
        egui::pos2(rect.right() - size.x, rect.center().y - size.y / 2.0),
        size,
    );
    ui.painter().rect_filled(pill, size.y / 2.0, color.gamma_multiply(0.18));
    ui.painter().galley(pill.center() - galley.size() / 2.0, galley, color);
}

/// Width of one line of text in the given style.
pub(super) fn text_width(ui: &egui::Ui, text: &str, style: egui::TextStyle) -> f32 {
    let font = style.resolve(ui.style());
    ui.fonts_mut(|fonts| fonts.layout_no_wrap(text.to_owned(), font, egui::Color32::WHITE)).size().x
}

/// Width of a pill from [`pill`] or [`paint_pill`], so the content beside it can stop short.
pub(super) fn pill_width(ui: &egui::Ui, label: &str) -> f32 {
    text_width(ui, label, egui::TextStyle::Small) + 12.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_follow_each_other_with_padding_and_gaps() {
        let row = egui::Rect::from_min_size(egui::pos2(10.0, 0.0), egui::vec2(300.0, 20.0));
        let [first, second] = cells(row, [40.0, 100.0]);

        assert_eq!(first.left(), 10.0 + CELL_PADDING);
        assert_eq!(first.width(), 40.0);
        assert_eq!(second.left(), first.right() + CELL_GAP);
        assert_eq!(second.height(), 20.0);
        assert_eq!(flexible_width(300.0, &[40.0], 2), 300.0 - 40.0 - CELL_GAP - CELL_PADDING * 2.0);
        assert_eq!(flexible_width(10.0, &[40.0], 2), 0.0);
    }
}
