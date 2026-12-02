use super::*;
use crate::config::download_sources::HttpDownloadPreset;

pub(super) fn build_download_source_settings(
    ui: &mut egui::Ui,
    config: &mut crate::config::app_config::ChartDownloadsConfig,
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
    ui.horizontal(|ui| {
        ui.label(text.text("merge-preferred-root"));
        let id = ui.make_persistent_id("merge-preferred-roots-draft");
        let buffered = ui.data(|data| data.get_temp::<String>(id));
        let had_draft = buffered.is_some();
        let mut draft = buffered.unwrap_or_else(|| {
            config
                .merge_prefer_roots
                .iter()
                .map(|path| path.to_string_lossy())
                .collect::<Vec<_>>()
                .join("\n")
        });
        let response = ui.add(egui::TextEdit::multiline(&mut draft).desired_rows(3));
        if response.changed() || had_draft {
            let roots = draft
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(std::path::PathBuf::from)
                .collect::<Vec<_>>();
            let valid = roots.iter().all(|path| path.is_absolute());
            if valid {
                if response.changed() {
                    config.merge_prefer_roots = roots;
                }
            } else {
                ui.colored_label(egui::Color32::YELLOW, text.text("merge-absolute-roots"));
            }
            if !valid || response.has_focus() {
                ui.data_mut(|data| data.insert_temp(id, draft));
            } else {
                ui.data_mut(|data| data.remove::<String>(id));
            }
        }
    });
    super::super::downloads::build_archive_setting(ui, &mut config.http_keep_archive, text);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::app_config::ChartDownloadsConfig;
    use crate::i18n::AppLocale;

    #[test]
    fn invalid_preferred_root_stays_visible_after_blur_until_corrected() {
        let ctx = egui::Context::default();
        let text = Localizer::new(AppLocale::En);
        let warning = text.text("merge-absolute-roots");
        let initial = std::env::temp_dir().join("bms-original");
        let corrected = initial.with_file_name("bms-corrected");
        let mut config = ChartDownloadsConfig {
            merge_prefer_roots: vec![initial.clone()],
            ..Default::default()
        };
        let draw = |events, config: &mut ChartDownloadsConfig| {
            ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
                build_download_source_settings(ui, config, text);
            })
            .shapes
            .into_iter()
            .filter_map(|shape| match shape.shape {
                egui::Shape::Text(label) => Some((label.galley.job.text.clone(), label.pos)),
                _ => None,
            })
            .collect::<std::collections::HashMap<_, _>>()
        };
        let replace = |content: &str| {
            vec![
                egui::Event::Key {
                    key: egui::Key::A,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::COMMAND,
                },
                egui::Event::Paste(content.to_owned()),
            ]
        };
        let pos = draw(vec![], &mut config)[initial.to_str().unwrap()] + egui::vec2(2., 3.);
        for pressed in [true, false] {
            draw(
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                &mut config,
            );
        }
        let editor = ctx.memory(|m| m.focused()).unwrap();
        draw(replace("relative"), &mut config);
        ctx.memory_mut(|m| m.surrender_focus(editor));
        for _ in 0..2 {
            let labels = draw(vec![], &mut config);
            assert!(labels.contains_key("relative") && labels.contains_key(&warning));
            assert_eq!(config.merge_prefer_roots.as_slice(), std::slice::from_ref(&initial));
        }
        ctx.memory_mut(|m| m.request_focus(editor));
        let labels = draw(replace(corrected.to_str().unwrap()), &mut config);
        assert!(!labels.contains_key(&warning));
        assert_eq!(config.merge_prefer_roots, [corrected]);
    }
}
