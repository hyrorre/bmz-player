use super::*;
use crate::window_config::{MonitorFacts, MonitorMatch};

pub(super) struct AudioVideoSectionContext<'a, 'state> {
    pub(super) unrestricted: bool,
    pub(super) window: &'a Window,
    pub(super) config: &'a mut AppConfig,
    pub(super) profile: &'a mut ProfileConfig,
    pub(super) show_fps: &'a mut bool,
    pub(super) text: Localizer,
    pub(super) state: &'a mut SettingsPanelState<'state>,
    pub(super) apply_audio: &'a mut bool,
    pub(super) save_profile: &'a mut bool,
}

pub(super) fn build_audio_video_settings_sections(
    ui: &mut egui::Ui,
    context: AudioVideoSectionContext<'_, '_>,
) {
    let AudioVideoSectionContext {
        unrestricted,
        window,
        config,
        profile,
        show_fps,
        text,
        state,
        apply_audio,
        save_profile,
    } = context;
    SettingsSection::new(SettingsPage::Audio, tr!(text, "settings-audio-title"))
        .scope(tr!(text, "settings-scope-app"))
        .id_salt("settings_audio")
        .show(ui, |ui| {
            if let Some(error) = state.devices.audio_open_error {
                ui.label(tr!(text, "settings-audio-open-error", "error" => error));
            }
            if let Some(info) = state.devices.audio_stream_info {
                ui.label(tr!(text, "settings-audio-stream-actual", "value" => format!("{} / {} / {} Hz", info.actual_host, info.actual_device, info.actual_rate)));
            }
            let available_audio_backends = crate::audio::available_audio_backends();
            if !available_audio_backends.contains(&config.audio.backend) {
                ui.label(tr!(text, "settings-audio-backend-unbuilt"));
            }
            let previous_backend = config.audio.backend.clone();
            egui::ComboBox::new("audio_backend", tr!(text, "settings-backend"))
                .selected_text(audio_backend_label(&config.audio.backend, text))
                .show_ui(ui, |ui| {
                    for backend in &available_audio_backends {
                        ui.selectable_value(
                            &mut config.audio.backend,
                            backend.clone(),
                            audio_backend_label(backend, text),
                        );
                    }
                });
            if config.audio.backend != previous_backend {
                // Device names belong to a host namespace. Re-select explicitly.
                config.audio.output_device.clear();
            }
            if config.audio.backend == AudioBackend::Wasapi {
                egui::ComboBox::new("audio_output_mode", tr!(text, "settings-audio-output-mode"))
                    .selected_text(audio_output_mode_label(&config.audio.output_mode, text))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut config.audio.output_mode,
                            AudioOutputMode::Shared,
                            tr!(text, "settings-audio-output-mode-shared"),
                        );
                        ui.selectable_value(
                            &mut config.audio.output_mode,
                            AudioOutputMode::SharedLowLatency,
                            tr!(text, "settings-audio-output-mode-low-latency"),
                        );
                        ui.selectable_value(
                            &mut config.audio.output_mode,
                            AudioOutputMode::Exclusive,
                            tr!(text, "settings-audio-output-mode-exclusive"),
                        );
                    });
                if config.audio.output_mode == AudioOutputMode::SharedLowLatency {
                    ui.label(tr!(text, "settings-audio-low-latency-help"));
                } else if config.audio.output_mode == AudioOutputMode::Exclusive {
                    ui.label(tr!(text, "settings-audio-exclusive-help"));
                }
            }
            let sample_rate_text = if config.audio.sample_rate_mode == AudioSampleRateMode::Auto {
                tr!(text, "settings-audio-auto-driver-default")
            } else {
                audio_sample_rate_label(config.audio.sample_rate)
            };
            egui::ComboBox::new("audio_sample_rate", tr!(text, "settings-audio-sample-rate"))
                .selected_text(sample_rate_text)
                .show_ui(ui, |ui| {
                    let is_auto = config.audio.sample_rate_mode == AudioSampleRateMode::Auto;
                    if ui
                        .selectable_label(is_auto, tr!(text, "settings-audio-auto-driver-default"))
                        .clicked()
                    {
                        config.audio.sample_rate_mode = AudioSampleRateMode::Auto;
                    }
                    for hz in [44_100u32, 48_000, 96_000, 192_000, 384_000] {
                        let selected = config.audio.sample_rate_mode == AudioSampleRateMode::Fixed
                            && config.audio.sample_rate == hz;
                        if ui.selectable_label(selected, audio_sample_rate_label(hz)).clicked() {
                            config.audio.sample_rate_mode = AudioSampleRateMode::Fixed;
                            config.audio.sample_rate = hz;
                        }
                    }
                });
            egui::ComboBox::new("audio_buffer_mode", tr!(text, "settings-audio-buffer-mode"))
                .selected_text(audio_buffer_size_mode_label(&config.audio.buffer_size_mode, text))
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        &mut config.audio.buffer_size_mode,
                        AudioBufferSizeMode::Auto,
                        tr!(text, "common-auto"),
                    );
                    ui.selectable_value(
                        &mut config.audio.buffer_size_mode,
                        AudioBufferSizeMode::Fixed,
                        tr!(text, "common-fixed"),
                    );
                });
            if config.audio.buffer_size_mode == AudioBufferSizeMode::Fixed {
                ui.add(
                    egui::Slider::new(&mut config.audio.buffer_size, 16..=4096)
                        .text(tr!(text, "settings-audio-buffer-frames")),
                );
                ui.horizontal(|ui| {
                    ui.label(tr!(text, "settings-audio-presets"));
                    for frames in [16u32, 32, 48, 64, 96, 128, 256] {
                        if ui.button(frames.to_string()).clicked() {
                            config.audio.buffer_size = frames;
                            config.audio.buffer_size_mode = AudioBufferSizeMode::Fixed;
                        }
                    }
                });
                ui.label(tr!(text, "settings-audio-buffer-stable-help"));
            }
            // ASIO 以外は安価なのでバックエンド変更時に自動列挙する。
            // ASIO はドライバ初期化を伴い得るため、更新ボタンでのみ列挙する。
            let backend = config.audio.backend.clone();
            if backend != AudioBackend::Asio
                && state.audio_device_picker.backend.as_ref() != Some(&backend)
            {
                state.audio_device_picker.names = crate::audio::list_output_devices(&backend);
                state.audio_device_picker.backend = Some(backend);
            }

            ui.horizontal(|ui| {
                if ui
                    .add_enabled(
                        unrestricted || config.audio.backend != AudioBackend::Asio,
                        egui::Button::new(tr!(text, "settings-audio-refresh-devices")),
                    )
                    .clicked()
                {
                    state.audio_device_picker.names =
                        crate::audio::list_output_devices(&config.audio.backend);
                    state.audio_device_picker.backend = Some(config.audio.backend.clone());
                }
                ui.label(tr!(
                    text,
                    "common-count",
                    "count" => state.audio_device_picker.names.len()
                ));
            });

            if config.audio.backend == AudioBackend::Asio {
                egui::ComboBox::new("audio_asio_driver", tr!(text, "settings-audio-asio-driver"))
                    .selected_text(if config.audio.asio_driver.is_empty() {
                        tr!(text, "common-unspecified")
                    } else {
                        config.audio.asio_driver.clone()
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut config.audio.asio_driver,
                            String::new(),
                            tr!(text, "common-unspecified"),
                        );
                        for name in state.audio_device_picker.names.iter() {
                            ui.selectable_value(&mut config.audio.asio_driver, name.clone(), name);
                        }
                    });
            } else {
                egui::ComboBox::new(
                    "audio_output_device",
                    tr!(text, "settings-audio-output-device"),
                )
                .selected_text(if config.audio.output_device.is_empty() {
                    tr!(text, "common-default")
                } else {
                    config.audio.output_device.clone()
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        &mut config.audio.output_device,
                        String::new(),
                        tr!(text, "common-default"),
                    );
                    for name in state.audio_device_picker.names.iter() {
                        ui.selectable_value(&mut config.audio.output_device, name.clone(), name);
                    }
                });
            }
            if config.audio.backend == AudioBackend::Asio {
                egui::ComboBox::new(
                    "audio_output_channel",
                    tr!(text, "settings-audio-output-channel"),
                )
                .selected_text(audio_channel_pair_label(config.audio.output_channel_pair))
                .show_ui(ui, |ui| {
                    for pair in 0u32..6 {
                        ui.selectable_value(
                            &mut config.audio.output_channel_pair,
                            pair,
                            audio_channel_pair_label(pair),
                        );
                    }
                });
                ui.label(tr!(text, "settings-audio-channel-help"));
            }
            ui.label(tr!(text, "settings-audio-asio-buffer-help"));
            if ui.button(tr!(text, "settings-audio-apply")).clicked() {
                *apply_audio = true;
            }
            ui.label(tr!(text, "settings-audio-apply-help"));
        });

    SettingsSection::new(SettingsPage::Video, tr!(text, "settings-video-title"))
        .scope(tr!(text, "settings-scope-app"))
        .id_salt("settings_video")
        .show(ui, |ui| {
            egui::ComboBox::new("video_window_mode", tr!(text, "settings-video-window-mode"))
                .selected_text(window_mode_label(&config.video.mode, text))
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        &mut config.video.mode,
                        WindowMode::Windowed,
                        tr!(text, "settings-windowed"),
                    );
                    ui.selectable_value(
                        &mut config.video.mode,
                        WindowMode::BorderlessFullscreen,
                        tr!(text, "settings-borderless-fullscreen"),
                    );
                    ui.selectable_value(
                        &mut config.video.mode,
                        WindowMode::ExclusiveFullscreen,
                        tr!(text, "settings-exclusive-fullscreen"),
                    );
                });
            ui.add(
                egui::Slider::new(&mut config.video.width, 640..=3840)
                    .text(tr!(text, "settings-video-width")),
            );
            ui.add(
                egui::Slider::new(&mut config.video.height, 480..=2160)
                    .text(tr!(text, "settings-video-height")),
            );
            ui.horizontal_wrapped(|ui| {
                let label = tr!(text, "settings-video-internal-resolution");
                egui::ComboBox::new("video_internal_resolution", &label)
                    .selected_text(internal_resolution_mode_label(
                        &config.video.internal_resolution,
                        text,
                    ))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut config.video.internal_resolution,
                            InternalResolutionModeConfig::Native,
                            tr!(text, "settings-video-internal-resolution-native"),
                        );
                        ui.selectable_value(
                            &mut config.video.internal_resolution,
                            InternalResolutionModeConfig::Skin,
                            tr!(text, "settings-video-internal-resolution-skin"),
                        );
                    });
                setting_help(ui, text, &label, "settings-video-internal-resolution-help");
            });
            let available_monitors = describe_monitors(window.available_monitors())
                .into_iter()
                .map(|monitor| monitor.facts)
                .collect::<Vec<_>>();
            egui::ComboBox::new("video_monitor", tr!(text, "settings-video-monitor"))
                .selected_text(fullscreen_monitor_label(
                    &config.video.monitor_name,
                    &available_monitors,
                    text,
                ))
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        &mut config.video.monitor_name,
                        String::new(),
                        tr!(text, "settings-video-primary-monitor"),
                    );
                    for monitor in &available_monitors {
                        ui.selectable_value(
                            &mut config.video.monitor_name,
                            monitor.config_value(),
                            monitor.label(),
                        );
                    }
                });
            egui::ComboBox::new("video_vsync_mode", tr!(text, "settings-video-vsync-mode"))
                .selected_text(vsync_mode_label(&config.video.vsync_mode))
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        &mut config.video.vsync_mode,
                        VsyncModeConfig::Vsync,
                        vsync_mode_label(&VsyncModeConfig::Vsync),
                    );
                    ui.selectable_value(
                        &mut config.video.vsync_mode,
                        VsyncModeConfig::AdaptiveVsync,
                        vsync_mode_label(&VsyncModeConfig::AdaptiveVsync),
                    );
                    ui.selectable_value(
                        &mut config.video.vsync_mode,
                        VsyncModeConfig::VsyncOff,
                        vsync_mode_label(&VsyncModeConfig::VsyncOff),
                    );
                    ui.selectable_value(
                        &mut config.video.vsync_mode,
                        VsyncModeConfig::FastVsync,
                        vsync_mode_label(&VsyncModeConfig::FastVsync),
                    );
                });
            egui::ComboBox::new(
                "video_frame_latency_mode",
                tr!(text, "settings-video-frame-latency"),
            )
            .selected_text(frame_latency_mode_label(config.video.frame_latency_mode, text))
            .show_ui(ui, |ui| {
                for mode in [
                    FrameLatencyModeConfig::Auto,
                    FrameLatencyModeConfig::LowLatency,
                    FrameLatencyModeConfig::Stable,
                ] {
                    ui.selectable_value(
                        &mut config.video.frame_latency_mode,
                        mode,
                        frame_latency_mode_label(mode, text),
                    );
                }
            });
            target_fps_editor(ui, &mut config.video.target_fps);
            ui.label(tr!(text, "settings-video-target-fps-unlimited"));
            if ui.checkbox(show_fps, tr!(text, "settings-show-fps")).changed() {
                profile.ui.show_fps = *show_fps;
                *save_profile = true;
            }
            if crate::ui::widgets::mouse_cursor_mode_editor(
                ui,
                &mut profile.ui.mouse_cursor_mode,
                text,
            ) {
                *save_profile = true;
            }
            ui.add(
                egui::Slider::new(&mut config.video.frame_limit_in_background, 1..=120)
                    .text(tr!(text, "settings-video-background-fps")),
            );
            let available_renderer_backends = available_renderer_backends();
            if !available_renderer_backends.contains(&config.video.renderer) {
                config.video.renderer = RendererBackend::Auto;
            }
            egui::ComboBox::new("video_renderer", tr!(text, "settings-video-renderer"))
                .selected_text(renderer_backend_label(&config.video.renderer, text))
                .show_ui(ui, |ui| {
                    for backend in &available_renderer_backends {
                        ui.selectable_value(
                            &mut config.video.renderer,
                            backend.clone(),
                            renderer_backend_label(backend, text),
                        );
                    }
                });
            ui.label(tr!(text, "settings-video-apply-help"));
        });
}

fn fullscreen_monitor_label(
    configured: &str,
    monitors: &[MonitorFacts],
    text: Localizer,
) -> String {
    if configured.is_empty() {
        return tr!(text, "settings-video-primary-monitor");
    }
    match match_configured_monitor(configured, monitors) {
        Some((index, MonitorMatch::Position)) => tr!(
            text,
            "settings-video-monitor-position-fallback",
            "name" => monitor_config_summary(configured),
            "fallback" => monitors[index].label(),
        ),
        Some((index, _)) => monitors[index].label(),
        None => tr!(
            text,
            "settings-video-monitor-disconnected",
            "name" => monitor_config_summary(configured),
        ),
    }
}

/// ドラッグ中の低い値でUI自体が低FPSにならないよう、確定時だけ設定へ反映する。
fn target_fps_editor(ui: &mut egui::Ui, target_fps: &mut u32) -> egui::Response {
    let id = ui.make_persistent_id("target_fps_draft");
    let mut draft = ui.data_mut(|data| data.get_temp::<u32>(id)).unwrap_or(*target_fps);
    let response = ui.add(
        egui::DragValue::new(&mut draft)
            .range(0..=u32::MAX)
            .speed(1.0)
            .suffix(" FPS")
            .update_while_editing(false),
    );
    if response.is_pointer_button_down_on() {
        ui.data_mut(|data| data.insert_temp(id, draft));
    } else {
        ui.data_mut(|data| data.remove::<u32>(id));
        *target_fps = draft;
    }
    response
}

#[cfg(test)]
mod monitor_label_tests {
    use super::*;
    use crate::window_config::PlatformMonitorIdentity;

    #[test]
    fn position_fallback_label_shows_saved_monitor_and_fallback() {
        let configured = r"\\?\DISPLAY#MONA#1#{GUID} [1920, 0]";
        let monitor = MonitorFacts {
            name: Some(r"\\.\DISPLAY1".to_owned()),
            position: (1920, 0),
            identity: Some(PlatformMonitorIdentity {
                device_path: r"\\?\DISPLAY#MONB#1#{GUID}".to_owned(),
                friendly_name: Some("Monitor B".to_owned()),
            }),
        };
        assert_eq!(
            fullscreen_monitor_label(configured, &[monitor], Localizer::new(AppLocale::Ja)),
            r"MONA [1920, 0]（未接続・代替先 Monitor B (\\.\DISPLAY1 [1920, 0])）"
        );
    }
}

#[cfg(test)]
mod fps_editor_tests {
    use super::*;

    #[test]
    fn typed_fps_waits_for_confirmation_and_escape_cancels() {
        for (key, expected) in [(egui::Key::Enter, 1), (egui::Key::Escape, 0)] {
            let ctx = egui::Context::default();
            let mut fps = 0;
            let mut frame = |events| {
                let mut rect = egui::Rect::NOTHING;
                let _ = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
                    rect = target_fps_editor(ui, &mut fps).rect;
                });
                (rect, fps)
            };
            let pos = frame(vec![]).0.center();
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
            frame(vec![]);
            assert_eq!(frame(vec![egui::Event::Text("1".into())]).1, 0);
            assert_eq!(
                frame(vec![egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }])
                .1,
                expected
            );
        }
    }

    #[test]
    fn fps_limit_is_unchanged_during_drag_and_committed_on_release() {
        let ctx = egui::Context::default();
        let mut fps = 0;
        let mut frame = |events| {
            let mut rect = egui::Rect::NOTHING;
            let _ = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
                rect = target_fps_editor(ui, &mut fps).rect;
            });
            (rect, fps)
        };
        let pos = frame(vec![]).0.center();
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(vec![egui::Event::PointerMoved(pos), button(pos, true)]);
        let end = pos + egui::vec2(30.0, 0.0);
        assert_eq!(frame(vec![egui::Event::PointerMoved(end)]).1, 0);
        assert_eq!(frame(vec![]).1, 0);
        assert!(frame(vec![button(end, false)]).1 > 0);
    }
}
