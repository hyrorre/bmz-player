use super::*;
use crate::config::app_config::{ScreenshotConfig, ScreenshotScene};

fn build_screenshot_filename_settings(
    ui: &mut egui::Ui,
    config: &mut ScreenshotConfig,
    text: Localizer,
) {
    egui::CollapsingHeader::new(tr!(text, "settings-screenshot-filename")).show(ui, |ui| {
        ui.label(tr!(text, "settings-screenshot-filename-help"));
        ui.horizontal_wrapped(|ui| {
            for token in [
                "{date}",
                "{time}",
                "{timestamp}",
                "{scene}",
                "{folder}",
                "{title}",
                "{subtitle}",
                "{full_title}",
                "{artist}",
                "{subartist}",
                "{full_artist}",
                "{genre}",
                "{level}",
                "{table}",
                "{play_level}",
                "{clear}",
                "{rank}",
                "{ex_score}",
                "{rate}",
            ] {
                ui.monospace(token);
            }
        });
        for scene in ScreenshotScene::ALL {
            let label = match scene {
                ScreenshotScene::Select => tr!(text, "skin-scene-select"),
                ScreenshotScene::Decide => tr!(text, "skin-scene-decide"),
                ScreenshotScene::Play => tr!(text, "settings-screenshot-play"),
                ScreenshotScene::Result => tr!(text, "skin-scene-result"),
                ScreenshotScene::CourseResult => tr!(text, "skin-scene-course-result"),
            };
            ui.push_id(scene as u8, |ui| {
                ui.label(label);
                let mut template = config
                    .filename_templates
                    .get(&scene)
                    .filter(|value| !crate::screenshot_filename::template_body(value).is_empty())
                    .cloned()
                    .unwrap_or_default();
                let edit = ui.add(
                    egui::TextEdit::singleline(&mut template)
                        .hint_text(scene.default_template())
                        .desired_width(f32::INFINITY),
                );
                match crate::screenshot_filename::preview(&template, scene) {
                    Ok(example) => {
                        ui.small(
                            tr!(text, "settings-screenshot-preview", "name" => example.as_str()),
                        );
                    }
                    Err(error) => {
                        ui.colored_label(
                            ui.visuals().error_fg_color,
                            tr!(text, "settings-screenshot-invalid"),
                        )
                        .on_hover_text(error.to_string());
                    }
                }
                if edit.changed() {
                    config.set_filename_template(scene, template);
                }
            });
        }
    });
}

fn disconnected_gamepad_id(stable_id: &str) -> String {
    format!("{stable_id:.20}...")
}

#[test]
fn disconnected_gamepad_id_truncates_at_a_character_boundary() {
    assert_eq!(disconnected_gamepad_id("1234567890123456789鍵盤"), "1234567890123456789鍵...");
    assert_eq!(disconnected_gamepad_id("🎹音源"), "🎹音源...");
    assert_eq!(disconnected_gamepad_id("123456789012345678901"), "12345678901234567890...");
}

pub(super) fn build_integration_settings_sections(
    ui: &mut egui::Ui,
    config: &mut AppConfig,
    text: Localizer,
    state: &mut SettingsPanelState<'_>,
    save_clicked: &mut bool,
    check_update_clicked: &mut bool,
    obs_enabled_changed: &mut bool,
) {
    SettingsSection::new(SettingsPage::General, tr!(text, "settings-updates-title"))
        .scope(tr!(text, "settings-scope-app"))
        .id_salt("settings_updates")
        .show(ui, |ui| {
            ui.checkbox(&mut config.updates.enabled, tr!(text, "settings-updates-notifications"));
            ui.checkbox(
                &mut config.updates.check_on_startup,
                tr!(text, "settings-updates-on-startup"),
            );
            egui::ComboBox::new("updates_channel", tr!(text, "settings-updates-channel"))
                .selected_text(update_channel_label(config.updates.channel))
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        &mut config.updates.channel,
                        UpdateChannelConfig::Stable,
                        update_channel_label(UpdateChannelConfig::Stable),
                    );
                    ui.selectable_value(
                        &mut config.updates.channel,
                        UpdateChannelConfig::Prerelease,
                        update_channel_label(UpdateChannelConfig::Prerelease),
                    );
                });
            if config.updates.skipped_version.is_empty() {
                ui.label(tr!(text, "settings-updates-no-skipped-release"));
            } else {
                ui.horizontal(|ui| {
                    ui.label(tr!(
                        text,
                        "settings-updates-skipping",
                        "version" => config.updates.skipped_version.as_str()
                    ));
                    if ui.button(tr!(text, "common-clear")).clicked() {
                        config.updates.skipped_version.clear();
                        *save_clicked = true;
                    }
                });
            }
            if ui.button(tr!(text, "settings-updates-check")).clicked() {
                *check_update_clicked = true;
            }
        });

    SettingsSection::new(SettingsPage::Integration, "Discord")
        .scope(tr!(text, "settings-scope-app"))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut config.discord.enabled, "Rich Presence");
                setting_help(ui, text, "Rich Presence", "settings-discord-rich-presence-help");
            });
            ui.checkbox(
                &mut config.discord.show_song_details,
                tr!(text, "settings-discord-song-details"),
            );
        });

    #[cfg(windows)]
    SettingsSection::new(SettingsPage::Integration, "oraja_helper")
        .scope(tr!(text, "settings-scope-app"))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                let label = tr!(text, "settings-oraja-helper-enabled");
                ui.checkbox(&mut config.oraja_helper_enabled, &label);
                setting_help(ui, text, &label, "settings-oraja-helper-enabled-help");
            });
        });

    *obs_enabled_changed |= build_obs_settings_section(
        ui,
        config,
        state.obs_scene_picker,
        state.devices.obs_connection_status,
        text,
    );

    SettingsSection::new(SettingsPage::Integration, tr!(text, "settings-screenshot-title"))
        .scope(tr!(text, "settings-scope-app"))
        .id_salt("settings_screenshot")
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(tr!(text, "settings-screenshot-directory"));
                ui.add(
                    egui::TextEdit::singleline(&mut config.screenshot.dir)
                        .desired_width(300.0)
                        .hint_text("screenshots"),
                );
            });
            ui.horizontal(|ui| {
                if ui.button(tr!(text, "common-choose-folder")).clicked()
                    && let Some(dir) = rfd::FileDialog::new().pick_folder()
                {
                    config.screenshot.dir = dir.to_string_lossy().into_owned();
                }
                ui.checkbox(
                    &mut config.screenshot.copy_to_clipboard,
                    tr!(text, "settings-screenshot-copy-clipboard"),
                );
            });
            build_screenshot_filename_settings(ui, &mut config.screenshot, text);
        });

    SettingsSection::new(SettingsPage::InputDevices, tr!(text, "settings-input-backends-title"))
        .scope(tr!(text, "settings-scope-app"))
        .id_salt("settings_input")
        .show(ui, |ui| {
            let available = crate::input::availability::BackendAvailability::current();
            egui::ComboBox::new("input_backend", tr!(text, "settings-input-keyboard-backend"))
                .selected_text(input_backend_label(&config.input.backend, text))
                .show_ui(ui, |ui| {
                    for backend in available.keyboards() {
                        let label = input_backend_label(&backend, text);
                        ui.selectable_value(&mut config.input.backend, backend, label);
                    }
                });
            if cfg!(windows) {
                ui.label(state.devices.active_keyboard_backend);
            }
            #[cfg(target_os = "macos")]
            if config.input.backend == InputBackendKind::MacOsGameController {
                let key = match crate::input::gamecontroller::keyboard_status() {
                    1 => "settings-input-gc-keyboard-active",
                    2 => "settings-input-gc-keyboard-waiting",
                    4 => "settings-input-gc-keyboard-unsupported",
                    3 => "settings-input-gc-failed",
                    _ => "settings-input-gc-unavailable",
                };
                ui.label(text.text(key));
            }
            #[cfg(not(all(target_os = "linux", feature = "linux-evdev")))]
            if config.input.backend == InputBackendKind::LinuxEvdev {
                ui.label(tr!(text, "settings-input-evdev-unbuilt"));
                if ui.button(tr!(text, "settings-input-evdev-restore")).clicked() {
                    config.input.backend = InputBackendKind::Winit;
                }
            }
            #[cfg(all(target_os = "linux", feature = "linux-evdev"))]
            if config.input.backend == InputBackendKind::LinuxEvdev {
                use crate::input::linux_evdev;
                ui.label(tr!(text, "settings-input-evdev-help"));
                if crate::input::linux_evdev::unsupported_key_seen() {
                    ui.label(tr!(text, "settings-input-evdev-unmapped"));
                }
                ui.label(text.text(match linux_evdev::status() {
                    1 => "settings-input-evdev-active",
                    2 => "settings-input-evdev-session",
                    3 => "settings-input-evdev-selection",
                    4 => "settings-input-evdev-permission",
                    5 => "settings-input-evdev-missing",
                    6 => "settings-input-evdev-failed",
                    7 => "settings-input-evdev-suppressed",
                    _ => "settings-input-evdev-inactive",
                }));
                // Explicit refresh only; never enumerate devices per input event.
                let id = ui.make_persistent_id("evdev_candidates");
                if ui.button(tr!(text, "settings-input-evdev-refresh")).clicked() {
                    ui.ctx().data_mut(|data| data.insert_temp(id, linux_evdev::device_paths()));
                }
                let paths =
                    ui.ctx().data(|data| data.get_temp::<Vec<String>>(id)).unwrap_or_default();
                for path in paths {
                    let mut selected = config.input.linux_evdev_devices.contains(&path);
                    if ui.checkbox(&mut selected, &path).changed() {
                        if selected {
                            config.input.linux_evdev_devices.push(path);
                        } else {
                            config.input.linux_evdev_devices.retain(|p| p != &path);
                        }
                    }
                }
                let mut paths = config.input.linux_evdev_devices.join("\n");
                ui.label(tr!(text, "settings-input-evdev-paths"));
                if ui.text_edit_multiline(&mut paths).changed() {
                    config.input.linux_evdev_devices = paths
                        .lines()
                        .map(str::trim)
                        .filter(|p| !p.is_empty())
                        .map(str::to_owned)
                        .collect();
                }
                if ui.button(tr!(text, "settings-input-evdev-restore")).clicked() {
                    config.input.backend = InputBackendKind::Winit;
                }
            }
            #[cfg(all(target_os = "macos", feature = "macos-iohid"))]
            if config.input.backend == InputBackendKind::MacOsHid {
                let status = crate::input::macos::status();
                let key = match status {
                    1 => "settings-input-macos-active",
                    2 => "settings-input-macos-permission",
                    3 => "settings-input-macos-failed",
                    4 => "settings-input-macos-exclusive",
                    _ => "settings-input-macos-inactive",
                };
                ui.label(text.text(key));
                if status == 2 && ui.button(tr!(text, "settings-input-macos-request")).clicked() {
                    crate::input::macos::request_permission();
                }
                if matches!(status, 2..=4) {
                    ui.label(tr!(text, "settings-input-macos-retry"));
                }
            }
            ui.horizontal_wrapped(|ui| {
                let label = tr!(text, "settings-input-gamepad-backend");
                egui::ComboBox::new("gamepad_backend", &label)
                    .selected_text(gamepad_backend_label(&config.input.gamepad_backend, text))
                    .show_ui(ui, |ui| {
                        for backend in available.gamepads() {
                            let label = gamepad_backend_label(&backend, text);
                            ui.selectable_value(&mut config.input.gamepad_backend, backend, label);
                        }
                    });
                setting_help(ui, text, &label, "settings-input-gamepad-backend-help");
            });
            let backend = match state.devices.active_gamepad_backend {
                Some(name) if name != crate::input::capture::InputCapture::KEYBOARD_ONLY => {
                    name.to_owned()
                }
                _ => text.text("settings-input-gamepad-inactive"),
            };
            ui.label(tr!(text, "settings-input-gamepad-active", "backend" => backend.as_str()));
            #[cfg(target_os = "macos")]
            if config.input.gamepad_backend == GamepadBackendKind::GameController {
                ui.label(text.text(match crate::input::gamecontroller::pad_status() {
                    1 | 2 => "settings-input-gc-pad-active",
                    3 => "settings-input-gc-pad-waiting",
                    4 => "settings-input-gc-failed",
                    _ => "settings-input-gc-unavailable",
                }));
            }
        });

    SettingsSection::new(SettingsPage::InputDevices, tr!(text, "settings-input-enabled-title"))
        .scope(tr!(text, "settings-scope-app"))
        .id_salt("settings_input_enabled")
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(
                    &mut config.input.keyboard_enabled,
                    tr!(text, "settings-input-keyboard"),
                );
                ui.checkbox(&mut config.input.gamepad_enabled, tr!(text, "settings-input-gamepad"));
                ui.checkbox(&mut config.input.midi.enabled, "MIDI");
            });
        });

    let assignment_title = tr!(text, "settings-input-controller-assignment");
    SettingsSection::new(SettingsPage::InputDevices, assignment_title)
        .scope(tr!(text, "settings-scope-app"))
        .id_salt("settings_gamepad_assignment")
        .show(ui, |ui| {
            let connected_gamepads = state.devices.connected_gamepads;
            ui.label(tr!(
                text,
                "settings-input-connected-count",
                "count" => connected_gamepads.iter().filter(|pad| pad.is_connected).count()
            ));
            if connected_gamepads.is_empty() {
                ui.label(tr!(text, "settings-input-no-gamepads"));
            } else {
                for pad in connected_gamepads {
                    let status = if pad.is_connected {
                        tr!(text, "common-connected")
                    } else {
                        tr!(text, "common-disconnected")
                    };
                    ui.label(format!("#{} {} ({})", pad.backend_id, pad.name, status));
                }
            }
            for (slot_index, label) in [
                (0usize, tr!(text, "settings-input-controller-1p")),
                (1usize, tr!(text, "settings-input-controller-2p")),
            ] {
                let current = config.input.gamepad_slot_device_ids[slot_index].as_deref();
                let selected_text = match current {
                    Some(stable_id) => connected_gamepads
                        .iter()
                        .find(|pad| pad.stable_id == stable_id)
                        .map(|pad| format!("#{} {}", pad.backend_id, pad.name))
                        .unwrap_or_else(|| {
                            tr!(
                                text,
                                "settings-input-device-disconnected",
                                "device" => disconnected_gamepad_id(stable_id)
                            )
                        }),
                    None => config.input.gamepad_slot_gilrs_ids[slot_index]
                        .and_then(|id| {
                            connected_gamepads.iter().find(|pad| pad.backend_id == id).map(|pad| {
                                tr!(
                                    text,
                                    "settings-input-legacy-device",
                                    "device" => format!("#{} {}", pad.backend_id, pad.name)
                                )
                            })
                        })
                        .unwrap_or_else(|| tr!(text, "settings-input-auto-order")),
                };
                egui::ComboBox::from_label(label).selected_text(selected_text).show_ui(ui, |ui| {
                    if ui
                        .selectable_value(
                            &mut config.input.gamepad_slot_device_ids[slot_index],
                            None,
                            tr!(text, "settings-input-auto-order"),
                        )
                        .clicked()
                    {
                        config.input.gamepad_slot_gilrs_ids[slot_index] = None;
                    }
                    for pad in connected_gamepads {
                        if ui
                            .selectable_value(
                                &mut config.input.gamepad_slot_device_ids[slot_index],
                                Some(pad.stable_id.clone()),
                                format!("#{} {}", pad.backend_id, pad.name),
                            )
                            .clicked()
                        {
                            config.input.gamepad_slot_gilrs_ids[slot_index] = None;
                        }
                    }
                });
            }
            ui.horizontal(|ui| {
                if ui.button(tr!(text, "settings-input-auto-assign")).clicked() {
                    let connected: Vec<String> = connected_gamepads
                        .iter()
                        .filter(|pad| pad.is_connected)
                        .map(|pad| pad.stable_id.clone())
                        .collect();
                    config.input.gamepad_slot_device_ids[0] = connected.first().cloned();
                    config.input.gamepad_slot_device_ids[1] = connected.get(1).cloned();
                    config.input.gamepad_slot_gilrs_ids = [None, None];
                }
                if ui.button(tr!(text, "settings-input-swap")).clicked() {
                    config.input.gamepad_slot_device_ids.swap(0, 1);
                    config.input.gamepad_slot_gilrs_ids.swap(0, 1);
                }
                if ui.button(tr!(text, "settings-input-clear-assignment")).clicked() {
                    config.input.gamepad_slot_device_ids = [None, None];
                    config.input.gamepad_slot_gilrs_ids = [None, None];
                }
            });
            if config.input.gamepad_backend == GamepadBackendKind::GameController {
                ui.label(tr!(text, "settings-input-gc-assignment-help"));
            } else {
                ui.label(tr!(text, "settings-input-assignment-help"));
            }
        });

    SettingsSection::new(SettingsPage::InputDevices, "MIDI")
        .scope(tr!(text, "settings-scope-app"))
        .id_salt("settings_midi")
        .show(ui, |ui| {
            let status = &state.key_config.midi;
            let midi = &mut config.input.midi;
            ui.small(tr!(text, "settings-midi-help"));
            ui.add_enabled_ui(midi.enabled, |ui| {
                let all = tr!(text, "settings-midi-all");
                ui.horizontal_wrapped(|ui| {
                    let current =
                        midi.port.as_ref().map_or_else(|| all.clone(), |p| p.name.clone());
                    egui::ComboBox::new("midi_port", tr!(text, "settings-midi-port"))
                        .selected_text(current)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut midi.port, None, &all);
                            for port in &status.ports {
                                ui.selectable_value(
                                    &mut midi.port,
                                    Some(port.choice.clone()),
                                    &port.choice.name,
                                )
                                .on_hover_text(&port.choice.id);
                            }
                        });
                    egui::ComboBox::new("midi_channel", tr!(text, "settings-midi-channel"))
                        .selected_text(if midi.channel == 0 {
                            all.clone()
                        } else {
                            midi.channel.to_string()
                        })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut midi.channel, 0, all);
                            for ch in 1..=16 {
                                ui.selectable_value(&mut midi.channel, ch, ch.to_string());
                            }
                        });
                    if ui.button(tr!(text, "settings-midi-reconnect")).clicked() {
                        state.key_config.reconnect_midi = true;
                    }
                });
            });
            if midi.enabled {
                let names: Vec<_> = status
                    .ports
                    .iter()
                    .filter(|p| p.connected)
                    .map(|p| p.choice.name.as_str())
                    .collect();
                if names.is_empty() {
                    ui.label(tr!(text, "common-disconnected"));
                } else {
                    ui.label(format!("{}  {}", tr!(text, "common-connected"), names.join(", ")));
                }
                if !status.pressed.is_empty() {
                    ui.monospace(status.pressed.join("   "));
                }
                if let Some(error) = &status.error {
                    ui.colored_label(ui.visuals().warn_fg_color, error);
                }
            }
        });

    SettingsSection::new(SettingsPage::General, tr!(text, "settings-logging-title"))
        .scope(tr!(text, "settings-scope-app"))
        .id_salt("settings_logging")
        .show(ui, |ui| {
            egui::ComboBox::new("logging_level", tr!(text, "settings-logging-level"))
                .selected_text(log_level_label(&config.logging.level))
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        &mut config.logging.level,
                        LogLevel::Trace,
                        log_level_label(&LogLevel::Trace),
                    );
                    ui.selectable_value(
                        &mut config.logging.level,
                        LogLevel::Debug,
                        log_level_label(&LogLevel::Debug),
                    );
                    ui.selectable_value(
                        &mut config.logging.level,
                        LogLevel::Info,
                        log_level_label(&LogLevel::Info),
                    );
                    ui.selectable_value(
                        &mut config.logging.level,
                        LogLevel::Warn,
                        log_level_label(&LogLevel::Warn),
                    );
                    ui.selectable_value(
                        &mut config.logging.level,
                        LogLevel::Error,
                        log_level_label(&LogLevel::Error),
                    );
                });
            ui.checkbox(&mut config.logging.file_logging, tr!(text, "settings-logging-file"));
            ui.label(tr!(text, "settings-logging-help"));
        });

    ui.separator();
}
