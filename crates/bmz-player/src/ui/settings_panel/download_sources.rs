use super::*;
use crate::config::download_sources::HttpDownloadPreset;
use crate::paths::display_library_path;
use std::path::{Path, PathBuf};

pub(super) fn build_download_source_settings(
    ui: &mut egui::Ui,
    config: &mut crate::config::app_config::ChartDownloadsConfig,
    song_roots: &[PathEntry],
    text: Localizer,
) {
    let before = config.http_source;
    egui::ComboBox::from_id_salt("http_download_source")
        .selected_text(config.http_source.name())
        .show_ui(ui, |ui| {
            for preset in HttpDownloadPreset::ALL {
                ui.add_enabled_ui(preset.is_available(), |ui| {
                    ui.selectable_value(&mut config.http_source, preset, preset.name());
                });
            }
        });
    if config.http_source != before && config.http_source != HttpDownloadPreset::Custom {
        // Only an explicit source selection replaces the user's custom URL.
        config.http_api_url = config.http_source.api_url().into();
    }
    ui.label(tr!(text, "settings-downloads-source-help"));
    if config.http_source == HttpDownloadPreset::Wriggle {
        ui.colored_label(egui::Color32::YELLOW, tr!(text, "settings-downloads-wriggle-status"));
    }
    let effective = config.effective_http_api_url();
    let requires_md5 = effective.contains("{md5}") || effective.contains("%s");
    let requires_sha256 = effective.contains("{sha256}");
    ui.label(tr!(text, "settings-downloads-required-hashes", "hashes" => match (requires_md5, requires_sha256) { (true,true) => "MD5 + SHA256", (true,false) => "MD5", (false,true) => "SHA256", _ => "—" }));
    ui.add(
        egui::Slider::new(&mut config.http_parallelism, 1..=5)
            .text(tr!(text, "settings-downloads-parallelism")),
    );
    ui.checkbox(&mut config.merge_existing, text.text("merge-download-setting"));
    build_preferred_roots(ui, &mut config.merge_prefer_roots, song_roots, text);
    super::super::downloads::build_archive_setting(ui, &mut config.http_keep_archive, text);
}

fn same_folder(a: &Path, b: &Path) -> bool {
    let (a, b) = (display_library_path(a), display_library_path(b));
    if cfg!(windows) { a.eq_ignore_ascii_case(&b) } else { a == b }
}

/// Enabled song folders in their registration order, as preferred merge roots.
fn library_order(song_roots: &[PathEntry]) -> Vec<PathBuf> {
    let mut order: Vec<PathBuf> = vec![];
    for root in song_roots.iter().filter(|root| root.enabled) {
        let path = PathBuf::from(&root.path);
        if path.is_absolute() && !order.iter().any(|known| same_folder(known, &path)) {
            order.push(path);
        }
    }
    order
}

/// Ordered tie-break folders for merges. Folders are picked from the song folders or a
/// folder dialog, so every entry stays an absolute path without hand-typed text.
fn build_preferred_roots(
    ui: &mut egui::Ui,
    preferred: &mut Vec<PathBuf>,
    song_roots: &[PathEntry],
    text: Localizer,
) {
    ui.label(text.text("merge-preferred-root"));
    ui.weak(text.text("merge-preferred-root-help"));
    ui.indent("merge-preferred-roots", |ui| {
        let mut action = None;
        let len = preferred.len();
        for (index, path) in preferred.iter().enumerate() {
            ui.push_id(("merge-preferred-root", index), |ui| {
                ui.horizontal(|ui| {
                    ui.weak(format!("{}.", index + 1));
                    let label = display_library_path(path);
                    let width = settings_list_label_width(ui);
                    settings_list_label_with_tooltip(ui, &label, width, &label);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button(tr!(text, "common-delete")).clicked() {
                            action = Some(SettingsListAction::Remove(index));
                        }
                        let down = egui::Button::new(tr!(text, "common-move-down"));
                        if ui.add_enabled(index + 1 < len, down).clicked() {
                            action = Some(SettingsListAction::MoveDown(index));
                        }
                        let up = egui::Button::new(tr!(text, "common-move-up"));
                        if ui.add_enabled(index > 0, up).clicked() {
                            action = Some(SettingsListAction::MoveUp(index));
                        }
                    });
                });
            });
        }
        if let Some(action) = action {
            apply_settings_list_action(preferred, action);
        }
        if preferred.is_empty() {
            ui.weak(text.text("merge-preferred-root-empty"));
        }
        let mut add = None;
        ui.horizontal_wrapped(|ui| {
            let library = library_order(song_roots);
            let addable = library
                .iter()
                .filter(|path| !preferred.iter().any(|known| same_folder(known, path)))
                .collect::<Vec<_>>();
            ui.add_enabled_ui(!addable.is_empty(), |ui| {
                egui::ComboBox::from_id_salt("merge-preferred-root-add")
                    .selected_text(text.text("merge-preferred-root-add"))
                    .width(220.0)
                    .show_ui(ui, |ui| {
                        for path in addable {
                            if ui.selectable_label(false, display_library_path(path)).clicked() {
                                add = Some(path.clone());
                            }
                        }
                    });
            });
            if ui.button(text.text("common-choose-folder")).clicked()
                && let Some(dir) = rfd::FileDialog::new().pick_folder()
            {
                add = Some(PathBuf::from(display_library_path(&dir)));
            }
            let same = library.len() == preferred.len()
                && library.iter().zip(preferred.iter()).all(|(a, b)| same_folder(a, b));
            let button = egui::Button::new(text.text("merge-preferred-root-library-order"));
            if ui.add_enabled(!library.is_empty() && !same, button).clicked() {
                *preferred = library;
            }
        });
        if let Some(path) = add
            && path.is_absolute()
            && !preferred.iter().any(|known| same_folder(known, &path))
        {
            preferred.push(path);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::app_config::ChartDownloadsConfig;
    use crate::i18n::AppLocale;

    #[test]
    fn preferred_roots_follow_the_song_folders_and_reorder_without_typing() {
        let ctx = egui::Context::default();
        let text = Localizer::new(AppLocale::En);
        let base = std::env::temp_dir();
        let [a, b, c] = ["bms-a", "bms-b", "bms-c"].map(|name| base.join(name));
        let roots = [
            PathEntry {
                disable_ir: false,
                path: display_library_path(&a),
                enabled: true,
                recursive: true,
            },
            PathEntry {
                disable_ir: false,
                path: display_library_path(&b),
                enabled: true,
                recursive: true,
            },
            PathEntry {
                disable_ir: false,
                path: display_library_path(&c),
                enabled: false,
                recursive: true,
            },
            PathEntry {
                disable_ir: false,
                path: "relative".into(),
                enabled: true,
                recursive: true,
            },
        ];
        let mut config = ChartDownloadsConfig {
            merge_prefer_roots: vec![PathBuf::from(display_library_path(&b))],
            ..Default::default()
        };
        // Click the topmost visible `label`.
        let click = |label: &str, config: &mut ChartDownloadsConfig| {
            let mut frame = |events| {
                ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
                    build_download_source_settings(ui, config, &roots, text);
                })
            };
            let pos = frame(vec![])
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(s) if s.galley.job.text == label => Some(s.pos),
                    _ => None,
                })
                .min_by(|l, r| l.y.total_cmp(&r.y))
                .unwrap_or_else(|| panic!("visible label: {label}"))
                + egui::vec2(2., 2.);
            for pressed in [true, false] {
                frame(vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ]);
            }
        };
        let path = |p: &Path| PathBuf::from(display_library_path(p));
        // Only enabled absolute song folders are used, in their registration order.
        click(&text.text("merge-preferred-root-library-order"), &mut config);
        assert_eq!(config.merge_prefer_roots, [path(&a), path(&b)]);
        click(&text.text("common-move-down"), &mut config);
        assert_eq!(config.merge_prefer_roots, [path(&b), path(&a)]);
        click(&text.text("common-delete"), &mut config);
        assert_eq!(config.merge_prefer_roots, [path(&a)]);
        click(&text.text("common-delete"), &mut config);
        assert!(config.merge_prefer_roots.is_empty());
        assert_eq!(library_order(&roots), [a, b].map(|p| path(&p)));
    }
}
