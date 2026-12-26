use super::*;
mod download_sources;

#[derive(Default)]
pub(super) struct LibrarySettingsState {
    new_root_path: String,
    add_root_error: String,
    new_table_url: String,
    add_table_error: String,
    pub(super) table_list_picker: TableListPickerState,
    pub(super) score: ScoreImportForm,
    pub(super) replay: ReplayImportForm,
}

impl LibrarySettingsState {
    /// 入力中のパスやデバイスは維持し、前のプロファイルの処理結果だけを消す。
    pub(super) fn clear_import_feedback(&mut self) {
        self.score.feedback = ImportFeedback::default();
        self.score.replace_device_kind = false;
        self.score.deletion = Default::default();
        self.replay.replace_device_kind = false;
        self.replay.feedback = ImportFeedback::default();
        self.replay.progress = None;
    }
}

#[derive(Default)]
pub(super) struct ScoreImportForm {
    pub(super) deletion: ImportDeleteForm,
    path: String,
    kind: ScoreImportKind,
    device_type: InputDeviceKind,
    replace_device_kind: bool,
    pub(super) feedback: ImportFeedback,
}

#[derive(Default)]
pub(super) struct ImportDeleteForm {
    rule: Option<RuleMode>,
    preview: Option<Box<crate::storage::score_db::delete_imports::ImportDeletion>>,
    pending: Option<ImportDeleteTask>,
    feedback: ImportFeedback,
}

enum ImportDeleteTask {
    Preview,
    DismissedPreview,
    Delete,
}

impl ImportDeleteForm {
    pub(super) fn blocks_game_input(&self) -> bool {
        self.preview.is_some() || matches!(self.pending, Some(ImportDeleteTask::Delete))
    }

    pub(super) fn begin(&mut self, request: &ImportDeleteRequest) {
        self.preview = None;
        self.feedback = ImportFeedback::default();
        self.pending = Some(match request {
            ImportDeleteRequest::Preview(_) => ImportDeleteTask::Preview,
            ImportDeleteRequest::Confirm(_) => ImportDeleteTask::Delete,
        });
    }

    pub(super) fn dismiss_preview(&mut self) {
        // The plan owns the SQLite connection used to check data_version.
        self.preview = None;
        if matches!(self.pending, Some(ImportDeleteTask::Preview)) {
            self.pending = Some(ImportDeleteTask::DismissedPreview);
        }
    }

    pub(super) fn finish(
        &mut self,
        preview: Option<Box<crate::storage::score_db::delete_imports::ImportDeletion>>,
        feedback: ImportFeedback,
    ) {
        match self.pending.take() {
            Some(ImportDeleteTask::Preview) => self.preview = preview,
            Some(ImportDeleteTask::Delete) => {}
            Some(ImportDeleteTask::DismissedPreview) | None => return,
        }
        self.feedback = feedback;
    }
}

#[derive(Default)]
pub(super) struct ReplayImportForm {
    path: String,
    device_type: InputDeviceKind,
    replace_device_kind: bool,
    overwrite: bool,
    pub(super) feedback: ImportFeedback,
    pub(super) progress: Option<ReplayImportProgress>,
}

#[derive(Default)]
pub(super) struct ImportFeedback {
    pub(super) message: String,
    pub(super) error: bool,
}

pub(super) struct SettingsPanelState<'a> {
    pub(super) window: &'a Window,
    pub(super) library_input: &'a EguiLibraryInput<'a>,
    pub(super) library: &'a mut LibrarySettingsState,
    pub(super) devices: &'a EguiDeviceStatus<'a>,
    pub(super) audio_device_picker: &'a mut AudioDevicePickerState,
    pub(super) obs_scene_picker: &'a mut ObsScenePickerState,
    pub(super) key_config: &'a mut EguiKeyConfigUiState,
    pub(super) data_dir: &'a Path,
    pub(super) profile_root: &'a Path,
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
/// Height of the registered table list and of the table list picker, so a long
/// list scrolls in place instead of pushing the sections below it away.
const SETTINGS_TABLES_LIST_MAX_HEIGHT: f32 = 340.0;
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
mod mixer;
#[path = "settings_panel/obs.rs"]
mod obs;
#[path = "settings_panel/score_import.rs"]
mod score_import;
#[path = "settings_panel/table_list.rs"]
mod table_list;

use audio_video::{AudioVideoSectionContext, build_audio_video_settings_sections};
use integration::build_integration_settings_sections;
pub(super) use labels::*;
use library::build_library_settings_sections;
pub(super) use main::build_settings_panel;
pub(super) use obs::build_obs_settings_section;
use score_import::{build_replay_import_section, build_score_import_section};
use table_list::{TableListPickerState, build_table_list_import};

#[cfg(test)]
mod library_state_tests {
    use super::*;

    #[test]
    fn a_later_panel_pass_replaces_imports_and_keeps_queued_library_work() {
        let ctx = egui::Context::default();
        SettingsNavigation::select(&ctx, SettingsPage::Import);
        let mut actions = EguiLibraryActions {
            table_fetch_urls: vec!["table".into()],
            song_scans: vec![SongScanRequest {
                roots: vec![],
                force: false,
                label: "merge".into(),
            }],
            imports: EguiImportActions {
                delete: None,
                score: Some(ScoreImportRequest {
                    path: "score.db".into(),
                    kind: ScoreImportKind::default(),
                    device_type: InputDeviceKind::Keyboard,
                    replace_device_kind: false,
                }),
                replay: Some(ImportBeatorajaReplaysRequest::new("replay")),
                cancel_replay: true,
            },
            ..Default::default()
        };
        let library = EguiLibraryInput {
            can_delete_imports: true,
            downloads: &Default::default(),
            download_preview: &Default::default(),
            download_scope: None,
            difficulty_tables: &[],
            song_scan_status: None,
            table_fetch_status: None,
        };
        let _ = ctx.run_ui(Default::default(), |ui| {
            assert!(!build_library_settings_sections(
                ui,
                &mut AppConfig::default(),
                &library,
                Localizer::new(AppLocale::En),
                &mut LibrarySettingsState::default(),
                Path::new("."),
                Path::new("profiles/default"),
                &mut actions,
            ));
        });
        assert!(actions.imports.score.is_none() && actions.imports.replay.is_none());
        assert!(!actions.imports.cancel_replay);
        assert_eq!(actions.table_fetch_urls, ["table"]);
        assert_eq!(actions.song_scans.len(), 1);
        assert_eq!(actions.song_scans[0].label, "merge");
    }

    #[test]
    fn switching_profiles_clears_import_feedback_but_keeps_form_inputs() {
        let mut state = LibrarySettingsState::default();
        assert_eq!(state.score.device_type, InputDeviceKind::Keyboard);
        assert_eq!(state.replay.device_type, InputDeviceKind::Keyboard);
        assert!(!state.replay.overwrite);

        state.new_root_path = "songs".into();
        state.score.path = "score.db".into();
        state.score.device_type = InputDeviceKind::Midi;
        state.score.feedback = ImportFeedback { message: "done".into(), error: false };
        state.replay.path = "replay".into();
        state.replay.device_type = InputDeviceKind::Controller;
        state.replay.overwrite = true;
        state.replay.feedback = ImportFeedback { message: "failed".into(), error: true };
        state.replay.progress = Some(ReplayImportProgress { done: 1, total: 2 });
        state.clear_import_feedback();

        assert!(state.score.feedback.message.is_empty());
        assert!(state.replay.feedback.message.is_empty());
        assert!(state.replay.progress.is_none());
        assert_eq!(state.new_root_path, "songs");
        assert_eq!(state.score.path, "score.db");
        assert_eq!(state.score.device_type, InputDeviceKind::Midi);
        assert_eq!(state.replay.path, "replay");
        assert_eq!(state.replay.device_type, InputDeviceKind::Controller);
        assert!(state.replay.overwrite);
    }

    #[test]
    fn tables_page_smoke_render_keeps_registered_sources_in_order() {
        let ctx = egui::Context::default();
        SettingsNavigation::select(&ctx, SettingsPage::Tables);
        let mut config = AppConfig::default();
        config.tables.sources = vec![
            DifficultyTableSource { url: "https://example.com/default".into(), enabled: true },
            DifficultyTableSource { url: "https://example.com/sp".into(), enabled: true },
        ];
        let library = EguiLibraryInput {
            can_delete_imports: false,
            downloads: &Default::default(),
            download_preview: &Default::default(),
            download_scope: None,
            difficulty_tables: &[],
            song_scan_status: None,
            table_fetch_status: None,
        };
        let mut state = LibrarySettingsState::default();
        let mut actions = EguiLibraryActions::default();
        let _ = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(960.0, 540.0),
                )),
                ..Default::default()
            },
            |ui| {
                let _ = build_library_settings_sections(
                    ui,
                    &mut config,
                    &library,
                    Localizer::new(AppLocale::En),
                    &mut state,
                    Path::new("."),
                    Path::new("profiles/default"),
                    &mut actions,
                );
            },
        );
        let urls: Vec<&str> =
            config.tables.sources.iter().map(|source| source.url.as_str()).collect();
        assert_eq!(urls, ["https://example.com/default", "https://example.com/sp"]);
        assert!(actions.table_fetch_urls.is_empty());
    }
}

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
