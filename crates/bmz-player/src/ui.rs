//! 本体設定 / スキン設定 / デバッグ表示のための egui レイヤ。
//!
//! `egui::Context` と winit 連携状態 (`egui_winit::State`) を所有し、毎フレーム
//! UI を構築して描画プリミティブ (`EguiFrame`) を生成する。bmz-render はその
//! プリミティブをゲーム / スキン描画の上にペイントするだけにする。

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
#[cfg(target_os = "windows")]
use std::process::Command;

use bmz_core::input::InputDeviceKind;
use bmz_core::lane::KeyMode;
use bmz_gameplay::rule::RuleMode;
use bmz_render::skin::{
    NotesOffsetCenter, SkinDocument, SkinFilepathDef, SkinNumberDef, SkinNumericConfig,
    SkinOffsetDef, SkinPropertyDef, SkinPropertyLabels,
};
use bmz_render::skin_offset::SKIN_OFFSET_BAR_LINE;
use bmz_render::ui::EguiFrame;
use egui::{NumExt, ViewportId};
use winit::event::WindowEvent;
use winit::window::Window;

use crate::config::app_config::{
    AppConfig, AudioBackend, AudioBufferSizeMode, AudioOutputMode, AudioSampleRateMode,
    DifficultyTableSource, FrameLatencyModeConfig, GamepadBackendKind, InputBackendKind,
    InternalResolutionModeConfig, LogLevel, ObsRecordingMode, PathEntry, RendererBackend,
    UpdateChannelConfig, VsyncModeConfig, WindowMode,
};
use crate::config::key_config::{KeyBindingSlot, KeyBindingTarget};
use crate::config::play::{TARGET_GREEN_NUMBER_MAX, TARGET_GREEN_NUMBER_MIN};
use crate::config::profile_config::IrProviderRoleConfig;
use crate::config::profile_config::{
    AssistLongNoteMode, AssistMineMode, AssistScrollMode, BUILTIN_IR_PROVIDER_COUNT,
    BgaExpandConfig, BgaModeConfig, BottomShiftableGaugeConfig, CLASSIC_HISPEED_STEP_MIN,
    DifficultyTableLevelDisplay, DoubleOptionConfig, FLOATING_HISPEED_STEP_MIN,
    FastSlowDisplayScope, GaugeAutoShiftConfig, GaugeTypeConfig, HISPEED_CHANGE_RATIO_MAX,
    HISPEED_CHANGE_RATIO_MIN, HISPEED_CHANGE_RATIO_UNIT, HISPEED_STEP_MAX, HispeedChangeTypeConfig,
    HispeedConfigPreset, HsFixConfig, IrConfig, IrCredentialStoreConfig, IrProviderConfig,
    IrSendPolicyConfig, JudgeAlgorithmConfig, ProfileConfig, RELEASE_BOUNCE_MS_MAX,
    RandomOptionConfig, ReplaySlotRule, SkinConfig, SkinHistoryEntryConfig, SkinOffsetConfig,
    SkinSlot, TargetOptionConfig, normalize_classic_hispeed_step, normalized_ir_base_url,
};
use crate::config::settings_registry::SettingsEntryId;
use crate::distribution::{Distribution, DistributionKind, PackageDataLocation, UpdateMethod};
use crate::i18n::{AppLocale, FluentArgs, Localizer};
use crate::ir::provider_key::sync_ir_provider_roles;
use crate::ln_policy::LnPolicySetting;
use crate::logging::{LogBuffer, LogEntry, LogLevel as TracingLogLevel};
use crate::paths::AppPaths;
use crate::practice_ui::{PracticePanelContext, build_practice_panel};
use crate::profile_cmd;
use crate::random_trainer::RandomTrainerState;
use crate::screens::course_session::CourseResultSummary;
use crate::screens::play_finish::FinishedPlaySession;
use crate::screens::select_model::SelectCourseRow;
use crate::select_options::SessionMode;
use crate::skin_loader::RANDOM_FILE_SELECTION;
use crate::songs_cmd::add_song_root_entry;
use crate::storage::difficulty_table_db::DifficultyTableRecord;
use crate::storage::replay_import::{ImportBeatorajaReplaysRequest, ReplayImportProgress};
use crate::storage::score_import::{ScoreImportKind, ScoreImportRequest};
use crate::update::{UpdateAssetKind, UpdateCandidate, current_version};
use crate::window_config::{describe_monitors, match_configured_monitor, monitor_config_summary};

const BUNDLED_THIRD_PARTY_NOTICES: &str = include_str!("../../../THIRD-PARTY-NOTICES.txt");
const THIRD_PARTY_NOTICE_PATH: &str = "licenses/third-party-notices.txt";
const RUST_DEPENDENCY_LICENSE_PATH: &str = "licenses/rust-dependency-licenses.txt";
const LOCAL_RUST_DEPENDENCY_LICENSE_FILE: &str = "rust-dependency-licenses.txt";

macro_rules! tr {
    ($text:expr, $key:literal) => {
        $text.text($key)
    };
    ($text:expr, $key:literal, $($name:literal => $value:expr),+ $(,)?) => {{
        let mut args = FluentArgs::new();
        $(args.set($name, $value);)+
        $text.format($key, &args)
    }};
}

#[path = "ui/auxiliary_panels/course.rs"]
mod auxiliary_course;
#[path = "ui/auxiliary_panels/debug.rs"]
mod auxiliary_debug;
#[path = "ui/auxiliary_panels/notice.rs"]
mod auxiliary_notice;
#[path = "ui/auxiliary_panels/result.rs"]
mod auxiliary_result;
#[path = "ui/auxiliary_panels/result_ir.rs"]
mod auxiliary_result_ir;
#[path = "ui/auxiliary_panels/update.rs"]
mod auxiliary_update;
#[path = "ui/auxiliary_panels/window.rs"]
mod auxiliary_window;
#[path = "ui/course_editor.rs"]
mod course_editor;
mod course_form;
pub(crate) mod offset_check;
mod play_mode_copy;
mod play_mode_tab;
mod profile_panel;
mod select_course_builder;
mod settings_navigation;
mod settings_panel;
mod skin_panel;

use auxiliary_course::*;
use auxiliary_debug::*;
use auxiliary_notice::*;
use auxiliary_result::*;
use auxiliary_result_ir::*;
use auxiliary_update::*;
use auxiliary_window::*;
use course_editor::*;
use offset_check::{OffsetCheckUi, offset_check_button};
use play_mode_copy::select_group;
use play_mode_tab::PlayModeTab;
use profile_panel::*;
use select_course_builder::*;
use settings_navigation::*;
use settings_panel::*;
use skin_panel::*;
pub(crate) use skin_panel::{Lr2SkinTarget, lr2_cycle_skin_item, lr2_skin_items};

mod arena_panel;
pub(crate) mod chart_tools;
mod delete_score_dialog;
mod download_task_list;
mod downloads;
mod fonts;
pub(crate) use arena_panel::{
    ArenaHealth, ArenaJoinedView, ArenaPanelState, ArenaRoomView, ArenaSeatView, ArenaUiAction,
    ArenaUiView,
};
pub(crate) use frame::ImportDeleteRequest;
mod frame;
mod ir_manual_ui;
mod ir_state;
mod menu;
mod model;
mod profile_runtime;
mod runtime;
mod song_merge;
mod widgets;

use delete_score_dialog::*;
pub use delete_score_dialog::{
    DeleteScoreBucketSummary, DeleteScoreDialogAction, DeleteScoreDialogState,
    DeleteScoreScopeChoice,
};
pub(crate) use frame::EguiChartTools;
pub use frame::{
    EguiDeviceActions, EguiDeviceStatus, EguiImportActions, EguiLibraryActions, EguiLibraryInput,
    EguiOutput, EguiResultInput, EguiRunContext, EguiSceneActions, EguiSelectInput,
    EguiSettingsActions, EguiSettingsInput, RemovalAction, SkinConfigAction, SongRescan,
};
use ir_manual_ui::*;
use ir_state::*;
use menu::*;
use model::*;
pub use model::{
    COURSE_EDITOR_CHART_LIMIT, ChartTitles, CourseEditorAction, CourseEditorChart,
    CourseEditorData, CourseEditorResult, DebugInfo, DownloadUiCommand, EguiKeyConfigAction,
    EguiKeyConfigInput, EguiKeyConfigSection, EguiLayer, ProfileManagerAction, SceneSkinDefs,
    SelectCourseBuilderAction, SelectCourseBuilderData, SkinCandidate, SkinCandidateOrigin,
    SkinCatalog, SkinConfigMeta, SkinLoadErrorMeta, SkinReloadRequest, SongScanRequest,
    UpdateDialog, UpdateDialogAction,
};
use runtime::AudioDevicePickerState;
pub use runtime::MenuEscape;

/// Registers the CJK fonts for `coverage` as egui fallbacks, as the BMZ menu does.
#[cfg(target_os = "linux")]
pub(crate) fn install_egui_cjk_fonts(
    ctx: &egui::Context,
    coverage: bmz_render::FontCoverage,
    font_search_paths: &[std::path::PathBuf],
) {
    runtime::install_cjk_fonts(ctx, coverage, font_search_paths);
}
#[cfg(test)]
use runtime::{
    blocks_game_input_for_modal_state, egui_consumed_game_input, egui_frame_needs_full_state,
    menu_escape_action,
};

#[cfg(test)]
#[path = "ui/tests.rs"]
mod tests;
