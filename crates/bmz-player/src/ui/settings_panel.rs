use super::*;
mod download_sources;

/// 本体設定パネルからのアクション要求。
pub(super) struct SettingsPanelActions {
    pub(super) save: bool,
    pub(super) obs_enabled_changed: bool,
    pub(super) save_profile: bool,
    pub(super) check_update: bool,
    pub(super) rescan: bool,
    /// Re-parse every chart, including unchanged ones.
    pub(super) full_rescan: bool,
    pub(super) song_scan_requests: Vec<SongScanRequest>,
    pub(super) table_fetch_urls: Vec<String>,
    pub(super) score_import_request: Option<ScoreImportRequest>,
    pub(super) replay_import_request: Option<ImportBeatorajaReplaysRequest>,
    pub(super) cancel_replay_import: bool,
    /// 音声出力(cpal ストリーム)を現在の設定で開き直す要求。
    pub(super) apply_audio: bool,
}

pub(super) struct SettingsPanelState<'a> {
    pub(super) new_root_path: &'a mut String,
    pub(super) add_root_error: &'a mut String,
    pub(super) new_table_url: &'a mut String,
    pub(super) add_table_error: &'a mut String,
    pub(super) score_import_path: &'a mut String,
    pub(super) score_import_kind: &'a mut ScoreImportKind,
    pub(super) score_import_device_type: &'a mut InputDeviceKind,
    pub(super) score_import_status: &'a str,
    pub(super) score_import_error: &'a str,
    pub(super) replay_import_path: &'a mut String,
    pub(super) replay_import_device_type: &'a mut InputDeviceKind,
    pub(super) replay_import_overwrite: &'a mut bool,
    pub(super) replay_import_status: &'a str,
    pub(super) replay_import_error: &'a str,
    pub(super) replay_import_progress: Option<ReplayImportProgress>,
    pub(super) song_scan_status: Option<&'a str>,
    pub(super) table_fetch_status: Option<&'a str>,
    pub(super) audio_device_picker: &'a mut AudioDevicePickerState,
    pub(super) obs_scene_picker: &'a mut ObsScenePickerState,
    pub(super) obs_connection_status: &'a crate::obs::ObsConnectionStatus,
    pub(super) connected_gamepads: &'a [crate::input::gamepad::ConnectedGamepad],
    pub(super) active_keyboard_backend: &'static str,
    pub(super) active_gamepad_backend: Option<&'static str>,
    pub(super) key_config: &'a mut EguiKeyConfigUiState,
    pub(super) audio_stream_info: Option<&'a bmz_audio::backend::cpal::CpalStreamInfo>,
    pub(super) audio_open_error: Option<&'a str>,
    pub(super) data_dir: &'a std::path::Path,
}

#[derive(Default)]
pub(super) struct ObsScenePickerState {
    busy: bool,
    scenes: Vec<String>,
    sources: std::collections::HashMap<String, Vec<String>>,
    message: String,
    error: String,
    receiver: Option<std::sync::mpsc::Receiver<Result<crate::obs::ObsSceneList, String>>>,
    connection: Option<(String, u16, String)>,
    confirm_clear_commands: bool,
}

impl ObsScenePickerState {
    fn poll(&mut self, text: Localizer, config: &crate::config::app_config::ObsConfig) {
        if self.connection.as_ref().is_some_and(|(host, port, password)| {
            host != &config.host || *port != config.port || password != &config.password
        }) {
            self.receiver = None;
            self.connection = None;
            self.busy = false;
            self.scenes.clear();
            self.sources.clear();
            self.message.clear();
            self.error.clear();
        }
        let Some(receiver) = &self.receiver else {
            return;
        };
        let Ok(result) = receiver.try_recv() else {
            return;
        };
        self.receiver = None;
        self.busy = false;
        match result {
            Ok(list) => {
                self.scenes = list.scenes;
                self.sources = list.sources;
                self.error.clear();
                self.message = tr!(
                    text,
                    "settings-obs-scenes-loaded",
                    "count" => self.scenes.len(),
                    "version" => list.version,
                    "recording" => if list.recording_active { "ON" } else { "OFF" }
                );
            }
            Err(error) => {
                self.message.clear();
                self.error = error;
            }
        }
    }

    fn start_load(&mut self, config: crate::config::app_config::ObsConfig) {
        self.connection = Some((config.host.clone(), config.port, config.password.clone()));
        let (sender, receiver) = std::sync::mpsc::channel();
        self.receiver = Some(receiver);
        self.busy = true;
        self.message.clear();
        self.error.clear();
        tokio::spawn(async move {
            let result =
                crate::obs::load_scenes(config).await.map_err(|error| format!("{error:#}"));
            let _ = sender.send(result);
        });
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SettingsListAction {
    MoveUp(usize),
    MoveDown(usize),
    MoveTo { from: usize, to: usize },
    Remove(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SettingsDragList {
    SongRoots,
    TableSources,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct SettingsDragPayload {
    list: SettingsDragList,
    index: usize,
}

const SETTINGS_LIST_BUTTONS_WIDTH: f32 = 224.0;
const SETTINGS_TABLE_LIST_BUTTONS_WIDTH: f32 = 224.0;
const SETTINGS_TABLE_ENABLED_WIDTH: f32 = 56.0;
const SETTINGS_LIST_DRAG_HANDLE_WIDTH: f32 = 28.0;
const SETTINGS_LIST_MIN_LABEL_WIDTH: f32 = 96.0;

pub(super) fn apply_settings_list_action<T>(items: &mut Vec<T>, action: SettingsListAction) {
    match action {
        SettingsListAction::MoveUp(index) if index > 0 && index < items.len() => {
            items.swap(index - 1, index);
        }
        SettingsListAction::MoveDown(index) if index + 1 < items.len() => {
            items.swap(index, index + 1);
        }
        SettingsListAction::MoveTo { from, to }
            if from < items.len() && to < items.len() && from != to =>
        {
            let item = items.remove(from);
            items.insert(to.min(items.len()), item);
        }
        SettingsListAction::Remove(index) if index < items.len() => {
            items.remove(index);
        }
        _ => {}
    }
}

pub(super) fn settings_list_label_width(ui: &egui::Ui) -> f32 {
    (ui.available_width() - SETTINGS_LIST_BUTTONS_WIDTH).max(SETTINGS_LIST_MIN_LABEL_WIDTH)
}

pub(super) fn settings_list_label(ui: &mut egui::Ui, text: &str, width: f32) {
    settings_list_label_with_tooltip(ui, text, width, text);
}

pub(super) fn settings_list_label_with_tooltip(
    ui: &mut egui::Ui,
    text: &str,
    width: f32,
    tooltip: &str,
) {
    let response = ui
        .allocate_ui_with_layout(
            egui::vec2(width, ui.spacing().interact_size.y),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| ui.add(egui::Label::new(text).truncate().halign(egui::Align::Min)),
        )
        .inner;
    response.on_hover_text(tooltip);
}

pub(super) fn settings_drag_handle(
    ui: &mut egui::Ui,
    payload: SettingsDragPayload,
    text: Localizer,
) {
    let response = ui.add_sized(
        [SETTINGS_LIST_DRAG_HANDLE_WIDTH, ui.spacing().interact_size.y],
        egui::Button::new(egui::RichText::new("≡").size(18.0)).sense(egui::Sense::drag()),
    );
    response.dnd_set_drag_payload(payload);
    response
        .on_hover_cursor(egui::CursorIcon::Grab)
        .on_hover_text(tr!(text, "settings-drag-to-reorder"));
}

pub(super) fn settings_drag_ghost(
    ctx: &egui::Context,
    id: egui::Id,
    label: &str,
    label_width: f32,
    song_root: Option<&crate::config::app_config::PathEntry>,
    text: Localizer,
) {
    let Some(pointer_pos) = ctx.pointer_interact_pos() else {
        return;
    };
    egui::Area::new(id)
        .order(egui::Order::Tooltip)
        .interactable(false)
        .fixed_pos(pointer_pos + egui::vec2(10.0, 8.0))
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.add_sized(
                        [SETTINGS_LIST_DRAG_HANDLE_WIDTH, ui.spacing().interact_size.y],
                        egui::Label::new(egui::RichText::new("≡").size(18.0)),
                    );
                    settings_list_label(ui, label, label_width);
                });
                if let Some(root) = song_root {
                    let mut enabled = root.enabled;
                    let mut recursive = root.recursive;
                    let mut disable_ir = root.disable_ir;
                    ui.horizontal(|ui| {
                        ui.add_enabled(
                            false,
                            egui::Checkbox::new(&mut enabled, tr!(text, "common-enabled")),
                        );
                        ui.add_enabled(
                            false,
                            egui::Checkbox::new(
                                &mut recursive,
                                tr!(text, "settings-song-recursive"),
                            ),
                        );
                        ui.add_enabled(
                            false,
                            egui::Checkbox::new(
                                &mut disable_ir,
                                tr!(text, "settings-song-disable-ir"),
                            ),
                        );
                    });
                }
            });
        });
}

#[path = "settings_panel/audio_video.rs"]
mod audio_video;
#[path = "settings_panel/integration.rs"]
mod integration;
#[path = "settings_panel/labels.rs"]
mod labels;
#[path = "settings_panel/library.rs"]
mod library;
/// `AppConfig` を編集する本体設定パネル。
#[path = "settings_panel/main.rs"]
mod main;
#[path = "settings_panel/obs.rs"]
mod obs;
#[path = "settings_panel/score_import.rs"]
mod score_import;

use audio_video::{AudioVideoSectionContext, build_audio_video_settings_sections};
use integration::build_integration_settings_sections;
pub(super) use labels::*;
use library::{LibrarySettingsActions, build_library_settings_sections};
pub(super) use main::build_settings_panel;
pub(super) use obs::build_obs_settings_section;
pub(super) use score_import::{build_replay_import_section, build_score_import_section};

#[cfg(test)]
mod list_label_tests {
    use super::*;

    #[test]
    fn fixed_width_list_labels_start_at_the_left_edge() {
        let ctx = egui::Context::default();
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(640.0, 480.0),
                )),
                ..Default::default()
            },
            |ui| {
                settings_list_label_with_tooltip(ui, "Folder", 240.0, "/library/bms");
            },
        );
        let text = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.job.text == "Folder" => Some(text),
                _ => None,
            })
            .expect("list label text");
        assert!(text.pos.x < 5.0, "label text should be left aligned: {}", text.pos.x);
    }
}
