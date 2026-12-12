pub(super) struct StorageDescription {
    locale: AppLocale,
    data_dir: PathBuf,
    label: String,
    note: Option<String>,
}

impl StorageDescription {
    fn cached<'a>(
        cache: &'a mut Option<Self>,
        distribution: &Distribution,
        data_dir: &Path,
        text: Localizer,
    ) -> &'a Self {
        if cache
            .as_ref()
            .is_some_and(|entry| entry.locale != text.locale() || entry.data_dir != data_dir)
        {
            *cache = None;
        }
        cache.get_or_insert_with(|| Self {
            locale: text.locale(),
            data_dir: data_dir.to_owned(),
            label: distribution_label(distribution, data_dir, text),
            note: storage_update_note(distribution, data_dir, text),
        })
    }
}

/// 一般ページの「保存先」。配布形式・更新方法と、各フォルダーの実パス・開く・コピーを並べる。
pub(super) fn build_storage_section(
    ui: &mut egui::Ui,
    app_paths: &AppPaths,
    profile_root: &Path,
    directory_open_status: &mut Option<DirectoryOpenStatus>,
    storage_description: &mut Option<StorageDescription>,
    cache_cleanup: &mut Option<Box<CacheCleanupUi>>,
    text: Localizer,
) {
    let distribution = crate::distribution::current();
    let description =
        StorageDescription::cached(storage_description, distribution, &app_paths.data_dir, text);
    egui::Grid::new("settings_storage_distribution").num_columns(2).spacing([12.0, 4.0]).show(
        ui,
        |ui| {
            ui.label(tr!(text, "storage-distribution"));
            ui.label(&description.label);
            ui.end_row();
            ui.label(tr!(text, "storage-update-method"));
            ui.label(update_method_label(distribution.update, text));
            ui.end_row();
        },
    );
    ui.add_space(4.0);
    // パスは長くなりやすいので、名前とボタンの行の下に折り返して表示する。
    for target in directory_open_targets(app_paths, profile_root) {
        let path = target.path.display().to_string();
        ui.horizontal_wrapped(|ui| {
            ui.strong(text.text(target.label));
            if ui.small_button(tr!(text, "storage-open")).clicked() {
                *directory_open_status = Some(open_directory_target(&target, text));
            }
            if ui.small_button(tr!(text, "storage-copy-path")).clicked() {
                ui.ctx().copy_text(path.clone());
                *directory_open_status = Some(DirectoryOpenStatus {
                    label: target.label,
                    path: target.path.clone(),
                    action: DirectoryAction::Copied,
                    error: None,
                });
            }
        });
        ui.add(egui::Label::new(egui::RichText::new(path).monospace().small()).wrap());
        ui.add_space(2.0);
    }
    if let Some(status) = directory_open_status.as_ref() {
        let label = text.text(status.label);
        match (status.action, status.error.as_deref()) {
            (_, Some(error)) => {
                ui.colored_label(
                    egui::Color32::LIGHT_RED,
                    tr!(
                        text,
                        "menu-directory-open-failed",
                        "label" => label,
                        "error" => error
                    ),
                )
                .on_hover_text(status.path.display().to_string());
            }
            (DirectoryAction::Opened, None) => {
                ui.small(tr!(text, "menu-directory-opened", "label" => label))
                    .on_hover_text(status.path.display().to_string());
            }
            (DirectoryAction::Copied, None) => {
                ui.small(tr!(text, "storage-path-copied", "label" => label))
                    .on_hover_text(status.path.display().to_string());
            }
        }
    }
    if let Some(note) = &description.note {
        ui.add_space(4.0);
        ui.small(note);
    }
    ui.separator();
    build_storage_tools(ui, &app_paths.cache_dir, cache_cleanup, text);
}

/// 「保存先」の下の補助操作: キャッシュの削除と、マニュアルを開くボタン。
pub(super) fn build_storage_tools(
    ui: &mut egui::Ui,
    cache_dir: &Path,
    cache_cleanup: &mut Option<Box<CacheCleanupUi>>,
    text: Localizer,
) {
    ui.horizontal_wrapped(|ui| {
        let running = matches!(cache_cleanup.as_deref(), Some(CacheCleanupUi::Running(_)));
        if ui
            .add_enabled(!running, egui::Button::new(tr!(text, "storage-clean-cache")))
            .on_hover_text(tr!(text, "storage-clean-cache-help"))
            .clicked()
        {
            *cache_cleanup = Some(Box::new(CacheCleanupUi::Confirming));
        }
        manual_link_button(
            ui,
            text,
            tr!(text, "menu-open-manual"),
            manual_url(text.locale()),
            "settings_storage_manual_open_error",
        );
        manual_link_button(
            ui,
            text,
            tr!(text, "storage-open-troubleshooting"),
            troubleshooting_url(text.locale()),
            "settings_storage_troubleshooting_open_error",
        );
    });
    let next = match cache_cleanup.as_deref() {
        None => None,
        Some(CacheCleanupUi::Confirming) => {
            let mut next = None;
            ui.label(tr!(text, "storage-clean-cache-confirm"));
            ui.horizontal(|ui| {
                let run = text.text("storage-clean-cache-run");
                if ui.add(widgets::danger_button(ui, &run)).clicked() {
                    next = Some(start_cache_cleanup(cache_dir));
                }
                if ui.button(tr!(text, "common-cancel")).clicked() {
                    next = Some(None);
                }
            });
            next
        }
        Some(CacheCleanupUi::Running(receiver)) => match receiver.try_recv() {
            Ok(result) => Some(Some(CacheCleanupUi::Done(result))),
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(tr!(text, "storage-clean-cache-running"));
                });
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(150));
                None
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                Some(Some(CacheCleanupUi::Done(crate::cache_cleanup::CacheCleanup {
                    removed_bytes: 0,
                    failures: vec!["cache cleanup stopped unexpectedly".to_string()],
                })))
            }
        },
        Some(CacheCleanupUi::Done(result)) => {
            let size = super::song_merge::format_bytes(result.removed_bytes);
            match result.failures.first() {
                None => {
                    ui.small(tr!(text, "storage-clean-cache-done", "size" => size));
                }
                Some(first) => {
                    ui.colored_label(
                        egui::Color32::LIGHT_RED,
                        tr!(
                            text,
                            "storage-clean-cache-partial",
                            "size" => size,
                            "count" => result.failures.len(),
                            "error" => first.as_str()
                        ),
                    )
                    .on_hover_text(result.failures.join("\n"));
                }
            }
            None
        }
    };
    if let Some(next) = next {
        *cache_cleanup = next.map(Box::new);
    }
}

/// 削除は別スレッドで行う。書庫のアセットが多いと数秒かかることがある。
pub(super) fn start_cache_cleanup(cache_dir: &Path) -> Option<CacheCleanupUi> {
    let (sender, receiver) = std::sync::mpsc::channel();
    let cache_dir = cache_dir.to_path_buf();
    let spawned =
        std::thread::Builder::new().name("bmz-cache-cleanup".to_string()).spawn(move || {
            let result =
                crate::cache_cleanup::clean_cache(&cache_dir, crate::update::current_version());
            if !result.failures.is_empty() {
                tracing::warn!(failures = ?result.failures, "some caches could not be removed");
            }
            let _ = sender.send(result);
        });
    Some(match spawned {
        Ok(_) => CacheCleanupUi::Running(receiver),
        Err(error) => CacheCleanupUi::Done(crate::cache_cleanup::CacheCleanup {
            removed_bytes: 0,
            failures: vec![format!("cache cleanup thread: {error}")],
        }),
    })
}

/// 保存先の下に出す更新の案内。アプリ内で更新できる tar.gz では、手動の手順ではなく
/// 更新で置き換わる範囲を示す。
pub(super) fn storage_update_note(
    distribution: &Distribution,
    data_dir: &Path,
    text: Localizer,
) -> Option<String> {
    if distribution.kind == DistributionKind::LinuxTar && distribution.update == UpdateMethod::InApp
    {
        return Some(tr!(text, "update-guidance-linux-tar-in-app"));
    }
    update_guidance(distribution, data_dir, text)
}

pub(super) fn distribution_label(
    distribution: &Distribution,
    data_dir: &Path,
    text: Localizer,
) -> String {
    match distribution.kind {
        DistributionKind::WindowsPortable => tr!(text, "storage-distribution-windows-portable"),
        DistributionKind::WindowsInstaller => tr!(text, "storage-distribution-windows-installer"),
        DistributionKind::MacosApp => tr!(text, "storage-distribution-macos-app"),
        DistributionKind::LinuxFlatpak => tr!(text, "storage-distribution-linux-flatpak"),
        DistributionKind::LinuxTar
            if distribution.package_data_location(data_dir)
                == PackageDataLocation::PortableDefault =>
        {
            tr!(text, "storage-distribution-linux-tar-portable")
        }
        DistributionKind::LinuxTar => tr!(text, "storage-distribution-linux-tar"),
        DistributionKind::Other => tr!(text, "storage-distribution-other"),
    }
}

pub(super) fn update_method_label(method: UpdateMethod, text: Localizer) -> String {
    match method {
        UpdateMethod::InApp => tr!(text, "storage-update-in-app"),
        UpdateMethod::Flatpak => tr!(text, "storage-update-flatpak"),
        UpdateMethod::ManualArchive => tr!(text, "storage-update-manual-archive"),
        UpdateMethod::Manual => tr!(text, "storage-update-manual"),
    }
}

/// 手動で更新するときの手順とデータの引き継ぎを案内する。Linux tar.gz はアプリ内で更新できない
/// 場合（更新ダイアログに更新ファイルがない場合を含む）に使う。
pub(super) fn update_guidance(
    distribution: &Distribution,
    data_dir: &Path,
    text: Localizer,
) -> Option<String> {
    let cwd = std::env::current_dir().unwrap_or_default();
    update_guidance_from(distribution, data_dir, &cwd, text)
}

/// 相対の保存先は `cwd` を基準にする（アプリのパス解決と同じ）。
pub(super) fn update_guidance_from(
    distribution: &Distribution,
    data_dir: &Path,
    cwd: &Path,
    text: Localizer,
) -> Option<String> {
    match distribution.kind {
        DistributionKind::LinuxTar => {
            Some(match distribution.package_data_location_from(data_dir, cwd) {
                PackageDataLocation::PortableDefault => {
                    tr!(text, "update-guidance-linux-tar-portable")
                }
                PackageDataLocation::InsidePackage => {
                    let path = cwd.join(data_dir).components().collect::<PathBuf>();
                    tr!(
                        text,
                        "update-guidance-linux-tar-inside-package",
                        "path" => path.display().to_string()
                    )
                }
                PackageDataLocation::OverlapsPackageFiles => {
                    let path = cwd.join(data_dir).components().collect::<PathBuf>();
                    tr!(
                        text,
                        "update-guidance-linux-tar-overlaps-package",
                        "path" => path.display().to_string()
                    )
                }
                PackageDataLocation::Outside => tr!(text, "update-guidance-linux-tar"),
            })
        }
        DistributionKind::LinuxFlatpak => Some(tr!(text, "update-guidance-linux-flatpak")),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct RandomTrainerLaneDrag {
    pub(super) index: usize,
}

pub(super) fn build_random_trainer_page(
    ui: &mut egui::Ui,
    trainer: &mut RandomTrainerState,
    text: Localizer,
) {
    let mut enabled = trainer.is_enabled();
    if ui.checkbox(&mut enabled, tr!(text, "random-trainer-enabled")).changed() {
        trainer.set_enabled(enabled);
    }
    ui.label(tr!(text, "random-trainer-description"));
    ui.label(tr!(text, "random-trainer-next-play"));
    ui.horizontal_wrapped(|ui| {
        let label = tr!(text, "random-trainer-black-white");
        let mut black_white_random = trainer.black_white_random();
        if ui.checkbox(&mut black_white_random, &label).changed() {
            trainer.set_black_white_random(black_white_random);
        }
        setting_help(ui, text, &label, "random-trainer-black-white-help");
    });
    ui.separator();
    ui.label(format!("{} {}", tr!(text, "random-trainer-order"), trainer.lane_order_string()));

    let lane_order = *trainer.lane_order();
    let mut swap = None;
    let mut toggle_partial = None;
    ui.horizontal(|ui| {
        for (index, lane) in lane_order.into_iter().enumerate() {
            ui.push_id(("random_trainer_lane", index), |ui| {
                let is_blue = lane % 2 == 0;
                let is_partial_random = trainer.is_lane_partial_random(lane);
                let fill = if is_blue {
                    egui::Color32::from_rgb(0, 60, 150)
                } else {
                    egui::Color32::from_rgb(235, 238, 244)
                };
                let text_color =
                    if is_blue { egui::Color32::WHITE } else { egui::Color32::from_gray(35) };
                let label = if is_partial_random { format!("{lane}\n?") } else { lane.to_string() };
                let mut button =
                    egui::Button::new(egui::RichText::new(label).size(20.0).color(text_color))
                        .fill(fill)
                        .sense(egui::Sense::click_and_drag());
                if is_partial_random {
                    button = button
                        .stroke(egui::Stroke::new(3.0_f32, egui::Color32::from_rgb(220, 80, 150)));
                }
                let (_, dropped) =
                    ui.dnd_drop_zone::<RandomTrainerLaneDrag, _>(egui::Frame::NONE, |ui| {
                        let response = ui.add_sized([42.0, 64.0], button);
                        response.dnd_set_drag_payload(RandomTrainerLaneDrag { index });
                        let response = response
                            .on_hover_cursor(egui::CursorIcon::Grab)
                            .on_hover_text(tr!(text, "random-trainer-drag"))
                            .on_hover_text(tr!(text, "random-trainer-partial-help"));
                        if response.secondary_clicked() {
                            toggle_partial = Some(lane);
                        }
                    });
                if let Some(payload) = dropped {
                    swap = Some((payload.index, index));
                }
            });
        }
    });
    if let Some((from, to)) = swap {
        trainer.swap_positions(from, to);
    }
    if let Some(lane) = toggle_partial {
        trainer.toggle_lane_partial_random(lane);
    }

    ui.horizontal_wrapped(|ui| {
        if ui.button(tr!(text, "random-trainer-reset")).clicked() {
            trainer.reset();
        }
        if ui.button(tr!(text, "random-trainer-mirror")).clicked() {
            trainer.mirror();
        }
        if ui.button(tr!(text, "random-trainer-shift-left")).clicked() {
            trainer.shift_left();
        }
        if ui.button(tr!(text, "random-trainer-shift-right")).clicked() {
            trainer.shift_right();
        }
    });
}
use super::*;

#[cfg(test)]
mod storage_tests {
    use super::*;

    #[test]
    fn storage_description_reuses_frames_and_refreshes_for_path_and_locale() {
        let root = tempfile::tempdir().unwrap();
        let portable = root.path().join("data");
        let tar = Distribution {
            kind: DistributionKind::LinuxTar,
            update: UpdateMethod::ManualArchive,
            package_root: Some(root.path().to_owned()),
        };
        let en = Localizer::new(AppLocale::En);
        let mut cache = None;
        let first = StorageDescription::cached(&mut cache, &tar, &portable, en);
        assert_eq!(first.label, "Linux tar.gz (portable)");
        // A second frame must keep the cached description.
        cache.as_mut().unwrap().label = "cached".into();
        assert_eq!(StorageDescription::cached(&mut cache, &tar, &portable, en).label, "cached");
        let custom = root.path().join("custom");
        assert_eq!(StorageDescription::cached(&mut cache, &tar, &custom, en).label, "Linux tar.gz");
        let ja = Localizer::new(AppLocale::Ja);
        assert_eq!(
            StorageDescription::cached(&mut cache, &tar, &custom, ja).note,
            storage_update_note(&tar, &custom, ja)
        );
    }
}
