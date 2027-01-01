use super::*;

pub(super) fn build_update_dialog(
    ctx: &egui::Context,
    dialog: UpdateDialog<'_>,
    data_dir: &Path,
    text: Localizer,
) -> Option<UpdateDialogAction> {
    let mut action = None;
    egui::Window::new(tr!(text, "update-title"))
        .id(egui::Id::new("update_dialog"))
        .collapsible(false)
        .resizable(false)
        .default_width(440.0)
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .show(ctx, |ui| match dialog {
            UpdateDialog::Available(candidate) => {
                ui.heading(tr!(
                    text,
                    "update-available",
                    "version" => candidate.version.as_str()
                ));
                ui.label(tr!(
                    text,
                    "update-current-version",
                    "version" => current_version()
                ));
                if let Some(published_at) = candidate.published_at.as_deref() {
                    ui.label(tr!(text, "update-published-at", "date" => published_at));
                }
                if let Some(asset) = candidate.asset.as_ref() {
                    ui.label(tr!(text, "update-asset", "asset" => asset.name.as_str()));
                    ui.label(update_asset_kind_label(asset.kind, text));
                } else if let Some(guidance) =
                    update_guidance(crate::distribution::current(), data_dir, text)
                {
                    ui.label(guidance);
                } else {
                    ui.label(tr!(text, "update-no-compatible-asset"));
                }
                if let Some(body) = release_body_excerpt(&candidate.body) {
                    ui.separator();
                    ui.label(body);
                }
                ui.separator();
                ui.horizontal(|ui| {
                    let can_update = candidate.asset.is_some();
                    let update =
                        ui.add_enabled(can_update, egui::Button::new(tr!(text, "update-button")));
                    expose_button(ui, "update", &update);
                    if update.clicked() {
                        action = Some(UpdateDialogAction::Update);
                    }
                    if ui.button(tr!(text, "update-not-now")).clicked() {
                        action = Some(UpdateDialogAction::NotNow);
                    }
                    if ui.button(tr!(text, "update-skip-release")).clicked() {
                        action = Some(UpdateDialogAction::SkipRelease);
                    }
                });
                if ui.button(tr!(text, "update-open-release-page")).clicked() {
                    action = Some(UpdateDialogAction::OpenReleasePage);
                }
            }
            UpdateDialog::Downloading(candidate, progress) => {
                ui.heading(tr!(
                    text,
                    "update-downloading",
                    "version" => candidate.version.as_str()
                ));
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(if progress.extracting.load(std::sync::atomic::Ordering::Relaxed) {
                        tr!(text, "update-extracting")
                    } else {
                        tr!(text, "update-fetching-asset")
                    });
                });
                if let Some(fraction) = download_dialog_fraction(progress) {
                    ui.add(egui::ProgressBar::new(fraction).show_percentage());
                }
                if ui.button(tr!(text, "common-cancel")).clicked() {
                    action = Some(UpdateDialogAction::Cancel);
                }
                if let Some(asset) = candidate.asset.as_ref() {
                    ui.label(tr!(text, "update-asset", "asset" => asset.name.as_str()));
                }
            }
            UpdateDialog::Ready(candidate) => {
                ui.heading(tr!(text, "update-available", "version" => candidate.version.as_str()));
                ui.label(tr!(text, "update-ready"));
                restart_note(ui, candidate, text);
                let install = ui.button(tr!(text, "update-install-restart"));
                expose_button(ui, "install", &install);
                if install.clicked() {
                    action = Some(UpdateDialogAction::Install);
                }
                if ui.button(tr!(text, "common-cancel")).clicked() {
                    action = Some(UpdateDialogAction::Cancel);
                }
            }
            UpdateDialog::Preparing(candidate) => {
                ui.label(tr!(text, "update-available", "version" => candidate.version.as_str()));
                ui.spinner();
                ui.label(tr!(text, "update-preparing"));
                restart_note(ui, candidate, text);
            }
            UpdateDialog::Error { message, candidate } => {
                ui.heading(tr!(text, "update-check-failed"));
                notice_message(ui, egui::Color32::LIGHT_RED, message);
                ui.separator();
                ui.horizontal(|ui| {
                    if candidate.is_some() && ui.button(tr!(text, "update-retry")).clicked() {
                        action = Some(UpdateDialogAction::Update);
                    }
                    if ui.button(tr!(text, "common-close")).clicked() {
                        action = Some(UpdateDialogAction::NotNow);
                    }
                    if candidate.is_some()
                        && ui.button(tr!(text, "update-open-release-page")).clicked()
                    {
                        action = Some(UpdateDialogAction::OpenReleasePage);
                    }
                });
            }
            UpdateDialog::Updated { version, warning } => {
                ui.heading(tr!(text, "update-completed", "version" => version));
                if let Some(warning) = warning {
                    notice_message(ui, egui::Color32::YELLOW, warning);
                }
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button(tr!(text, "update-open-release-page")).clicked() {
                        action = Some(UpdateDialogAction::OpenReleasePage);
                    }
                    let close = ui.button(tr!(text, "common-close"));
                    expose_button(ui, "updated-close", &close);
                    if close.clicked() {
                        action = Some(UpdateDialogAction::NotNow);
                    }
                });
            }
            UpdateDialog::UpdateFailed { version, message } => {
                ui.heading(tr!(text, "update-not-applied", "version" => version));
                notice_message(ui, egui::Color32::LIGHT_RED, message);
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button(tr!(text, "update-open-release-page")).clicked() {
                        action = Some(UpdateDialogAction::OpenReleasePage);
                    }
                    let close = ui.button(tr!(text, "common-close"));
                    expose_button(ui, "failed-close", &close);
                    if close.clicked() {
                        action = Some(UpdateDialogAction::NotNow);
                    }
                });
            }
            UpdateDialog::UpToDate => {
                ui.heading(tr!(text, "update-up-to-date"));
                ui.label(tr!(
                    text,
                    "update-current-version",
                    "version" => current_version()
                ));
                if ui.button(tr!(text, "common-close")).clicked() {
                    action = Some(UpdateDialogAction::NotNow);
                }
            }
        });
    action
}

fn notice_message(ui: &mut egui::Ui, color: egui::Color32, message: &str) {
    // Keep the heading and actions visible even when a recovery report
    // lists many old file names or the player uses a large UI scale.
    egui::ScrollArea::vertical().max_height(ui.ctx().content_rect().height() * 0.5).show(
        ui,
        |ui| {
            ui.add(egui::Label::new(egui::RichText::new(message).color(color)).wrap());
        },
    );
}

#[test]
fn long_update_notices_can_be_closed_with_an_enlarged_interface() {
    // 1280 x 720 at 200% UI scale.
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(640.0, 360.0));
    let text = Localizer::new(AppLocale::En);
    let list = (0..56)
        .map(|i| format!("resources/skins/myskin-{i:05}.json"))
        .collect::<Vec<_>>()
        .join(", ");
    let message = format!("56 user entries renamed or removed: {list}");
    for dialog in [
        UpdateDialog::UpdateFailed { version: "1.1.0", message: &message },
        UpdateDialog::Updated { version: "1.1.0", warning: Some(&message) },
        UpdateDialog::Error { message: &message, candidate: None },
    ] {
        let ctx = egui::Context::default();
        let frame = |events| {
            let mut action = None;
            let output = ctx.run_ui(
                egui::RawInput { screen_rect: Some(screen), events, ..Default::default() },
                |ui| action = build_update_dialog(ui.ctx(), dialog, Path::new("."), text),
            );
            (output, action)
        };
        frame(vec![]);
        let (output, _) = frame(vec![]);
        let rect = ctx.memory(|m| m.area_rect(egui::Id::new("update_dialog"))).unwrap();
        assert!(screen.contains_rect(rect), "dialog outside viewport: {rect:?}");
        let pos = output
            .shapes
            .iter()
            .find_map(|shape| {
                if let egui::Shape::Text(label) = &shape.shape
                    && label.galley.text() == text.text("common-close")
                {
                    let bounds = label.galley.rect.translate(label.pos.to_vec2());
                    assert!(shape.clip_rect.contains_rect(bounds));
                    return Some(bounds.center());
                }
                None
            })
            .expect("visible Close button");
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(vec![egui::Event::PointerMoved(pos), button(true)]);
        assert_eq!(frame(vec![button(false)]).1, Some(UpdateDialogAction::NotNow));
    }
}

/// Debug builds started with `BMZ_TEST_UI_BUTTONS=DIR` write where a button of this dialog is
/// shown, as `x y` window pixels in `DIR/NAME`, for the end-to-end update test
/// (`scripts/e2e-linux-tar-update.py`) to click it. Release builds do nothing.
fn expose_button(ui: &egui::Ui, name: &str, response: &egui::Response) {
    #[cfg(debug_assertions)]
    if let Some(dir) = std::env::var_os("BMZ_TEST_UI_BUTTONS") {
        let center = response.rect.center() * ui.ctx().pixels_per_point();
        let position = format!("{} {}\n", center.x.round(), center.y.round());
        let path = Path::new(&dir).join(name);
        if std::fs::read_to_string(&path).ok().as_deref() != Some(position.as_str()) {
            let temporary = path.with_extension("tmp");
            let _ = std::fs::write(&temporary, &position)
                .and_then(|()| std::fs::rename(&temporary, &path));
        }
    }
    let _ = (ui, name, response);
}

/// Explain what happens after BMZ Player closes. Windows portable and Linux tar updates show a
/// separate progress window, while Sparkle replaces the macOS app without showing one.
fn restart_note(ui: &mut egui::Ui, candidate: &UpdateCandidate, text: Localizer) {
    match candidate.asset.as_ref().map(|asset| asset.kind) {
        Some(UpdateAssetKind::WindowsPortable) => {
            ui.label(tr!(text, "update-portable-restart-note"));
        }
        Some(UpdateAssetKind::LinuxTar) => {
            ui.label(tr!(text, "update-linux-tar-restart-note"));
        }
        Some(UpdateAssetKind::MacosAppZip) if crate::update::sparkle::available() => {
            ui.label(tr!(text, "update-macos-restart-note"));
        }
        _ => {}
    }
}

/// The bar of the downloading dialog: the extraction once its source reports it (Sparkle),
/// otherwise the download, when its size is known.
pub(super) fn download_dialog_fraction(progress: &crate::update::DownloadProgress) -> Option<f32> {
    use std::sync::atomic::Ordering::Relaxed;
    if progress.extracting.load(Relaxed)
        && let Some(extracted) = progress.extracted_permille()
    {
        return Some(extracted as f32 / 1000.0);
    }
    let received = progress.received.load(Relaxed);
    let total = progress.total.load(Relaxed);
    (total > 0).then(|| (received as f64 / total as f64).min(1.0) as f32)
}

pub(super) fn release_body_excerpt(body: &str) -> Option<String> {
    let mut lines =
        body.lines().map(str::trim).filter(|line| !line.is_empty()).take(6).collect::<Vec<_>>();
    if lines.is_empty() {
        return None;
    }
    let mut text = lines.join("\n");
    const MAX_LEN: usize = 480;
    if text.len() > MAX_LEN {
        text = text.chars().take(MAX_LEN).collect();
        text.push_str("...");
    } else if body.lines().filter(|line| !line.trim().is_empty()).count() > lines.len() {
        text.push_str("\n...");
    }
    lines.clear();
    Some(text)
}

pub(super) fn update_asset_kind_label(kind: UpdateAssetKind, text: Localizer) -> String {
    match kind {
        UpdateAssetKind::WindowsInstaller => tr!(text, "update-kind-windows-installer"),
        UpdateAssetKind::WindowsPortable => tr!(text, "update-kind-windows-portable"),
        UpdateAssetKind::MacosAppZip if crate::update::sparkle::available() => {
            tr!(text, "update-kind-macos-automatic")
        }
        UpdateAssetKind::MacosAppZip => tr!(text, "update-kind-macos-manual"),
        UpdateAssetKind::LinuxTar => tr!(text, "update-kind-linux-tar"),
        UpdateAssetKind::Other => tr!(text, "update-kind-manual"),
    }
}
