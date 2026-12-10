use super::*;
use batch::Status;

/// "18.3 GiB", "412 MiB" or "512 B".
pub(in crate::ui) fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if value < 100.0 {
        format!("{value:.1} {}", UNITS[unit])
    } else {
        format!("{value:.0} {}", UNITS[unit])
    }
}

/// A count with thousands separators: "17,979".
pub(super) fn group(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// The path below `root`, or the folder's own name when it is `root` itself.
pub(super) fn relative(path: &Path, root: &Path) -> String {
    match path.strip_prefix(root) {
        Ok(rel) if !rel.as_os_str().is_empty() => rel.display().to_string(),
        _ => path
            .file_name()
            .map_or_else(|| display_path(path), |name| name.to_string_lossy().into_owned()),
    }
}

pub(super) fn status_key(status: Status) -> &'static str {
    match status {
        Status::Ready => "merge-batch-ready",
        Status::Blocked => "merge-batch-blocked",
        Status::Applied => "merge-batch-applied",
        Status::Failed => "merge-batch-failed",
        Status::Restored => "merge-batch-restored",
    }
}

pub(super) fn status_color(ui: &egui::Ui, status: Status) -> egui::Color32 {
    let visuals = ui.visuals();
    match status {
        Status::Ready if visuals.dark_mode => egui::Color32::from_rgb(120, 200, 130),
        Status::Ready => egui::Color32::from_rgb(30, 120, 60),
        Status::Blocked => visuals.warn_fg_color,
        Status::Failed => visuals.error_fg_color,
        Status::Applied => visuals.hyperlink_color,
        Status::Restored => visuals.weak_text_color(),
    }
}

/// Group box for one step of the page.
pub(super) fn card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::group(ui.style())
        .inner_margin(egui::Margin::same(10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// A labelled number on a tinted tile.
pub(super) fn stat(ui: &mut egui::Ui, label: &str, value: &str) {
    egui::Frame::new()
        .fill(ui.visuals().faint_bg_color)
        .corner_radius(6.0)
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.weak(label);
            ui.label(egui::RichText::new(value).size(20.0).strong());
        });
}

pub(super) fn pill(ui: &mut egui::Ui, label: &str, color: egui::Color32) {
    egui::Frame::new()
        .fill(color.gamma_multiply(0.18))
        .corner_radius(8.0)
        .inner_margin(egui::Margin::symmetric(6, 1))
        .show(ui, |ui| ui.label(egui::RichText::new(label).small().color(color)));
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

/// Cells of a folder table row: status, source, destination, charts, duplicate bytes.
pub(super) fn columns(rect: egui::Rect) -> [egui::Rect; 5] {
    let fixed = 96.0 + 76.0 + 80.0;
    let flexible = (rect.width() - fixed - CELL_GAP * 4.0 - CELL_PADDING * 2.0).max(120.0);
    cells(rect, [96.0, flexible * 0.55, flexible * 0.45, 76.0, 80.0])
}

pub(super) fn row_background(ui: &egui::Ui, rect: egui::Rect, selected: bool, hovered: bool) {
    let fill = if selected {
        ui.visuals().selection.bg_fill.gamma_multiply(0.6)
    } else if hovered {
        ui.visuals().widgets.hovered.weak_bg_fill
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
    let font = egui::TextStyle::Body.resolve(ui.style());
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width().max(0.0));
    let galley = ui.painter().layout_job(job);
    let x = match align {
        egui::Align::Max => rect.right() - galley.size().x,
        _ => rect.left(),
    };
    let pos = egui::pos2(x, rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(pos, galley, color);
}

pub(super) fn paint_pill(ui: &egui::Ui, rect: egui::Rect, label: &str, color: egui::Color32) {
    let font = egui::TextStyle::Small.resolve(ui.style());
    let galley = ui.painter().layout_no_wrap(label.to_owned(), font, color);
    let size = egui::vec2(galley.size().x + 12.0, galley.size().y + 4.0).min(rect.size());
    let pill =
        egui::Rect::from_min_size(egui::pos2(rect.left(), rect.center().y - size.y / 2.0), size);
    ui.painter().rect_filled(pill, size.y / 2.0, color.gamma_multiply(0.18));
    ui.painter().galley(pill.center() - galley.size() / 2.0, galley, color);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_counts_read_at_a_glance() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(88 * 1024 * 1024), "88.0 MiB");
        assert_eq!(format_bytes(19_661_721_644), "18.3 GiB");
        assert_eq!(format_bytes(412 * 1024 * 1024), "412 MiB");
        assert_eq!(group(0), "0");
        assert_eq!(group(906), "906");
        assert_eq!(group(1_252), "1,252");
        assert_eq!(group(1_234_567), "1,234,567");
        let root = Path::new("songs").join("http");
        assert_eq!(
            relative(&root.join("Ginger").join("ERIS"), &root),
            format!("Ginger{}ERIS", std::path::MAIN_SEPARATOR)
        );
        assert_eq!(relative(&root, &root), "http");
    }
}
