//! アプリと egui が 1 フレームで受け渡すデータ。
use super::*;

pub struct EguiRunContext<'a> {
    pub info: &'a DebugInfo,
    pub log_buffer: &'a LogBuffer,
    pub settings: EguiSettingsInput<'a>,
    pub devices: EguiDeviceStatus<'a>,
    pub library: EguiLibraryInput<'a>,
    pub select: EguiSelectInput<'a>,
    pub result: EguiResultInput<'a>,
    pub practice: Option<PracticePanelContext<'a>>,
    pub update_dialog: Option<UpdateDialog<'a>>,
    pub(crate) chart_tools: EguiChartTools<'a>,
}

pub struct EguiSettingsInput<'a> {
    pub app_config: &'a mut AppConfig,
    pub profile_config: &'a mut ProfileConfig,
    pub app_paths: &'a AppPaths,
    pub profile_root: &'a Path,
    pub skin_meta: &'a SkinConfigMeta,
    pub skin_catalog: &'a SkinCatalog,
}

/// 設定画面に表示する、実際に稼働中の機器と外部連携の状態。
pub struct EguiDeviceStatus<'a> {
    pub obs_connection_status: &'a crate::obs::ObsConnectionStatus,
    /// 現在の backend が認識しているゲームパッド一覧。未初期化時は空。
    pub connected_gamepads: &'a [crate::input::gamepad::ConnectedGamepad],
    pub active_keyboard_backend: &'static str,
    pub active_gamepad_backend: Option<&'static str>,
    pub audio_stream_info: Option<&'a bmz_audio::backend::cpal::CpalStreamInfo>,
    pub audio_open_error: Option<&'a str>,
}

pub struct EguiLibraryInput<'a> {
    pub downloads: &'a crate::song_download::ChartDownloadManager,
    pub download_preview: &'a crate::song_download::BulkDownloadPreview,
    pub download_scope: Option<crate::song_download::BulkDownloadScope>,
    /// 取得済み難易度表のメタデータ。設定済み URL の表示名解決に使う。
    pub difficulty_tables: &'a [DifficultyTableRecord],
    pub song_scan_status: Option<&'a str>,
    pub table_fetch_status: Option<&'a str>,
}

pub struct EguiSelectInput<'a> {
    pub random_trainer: &'a mut RandomTrainerState,
    pub course_preview: Option<&'a SelectCourseRow>,
    pub course_editor: &'a CourseEditorData,
    pub course_builder: Option<SelectCourseBuilderData<'a>>,
    pub delete_score_dialog: Option<&'a mut DeleteScoreDialogState>,
}

pub struct EguiResultInput<'a> {
    pub course: Option<&'a CourseResultSummary>,
    pub play: Option<&'a FinishedPlaySession>,
    pub started_at: std::time::Instant,
    pub course_stage: bool,
    pub ir: Option<&'a mut crate::screens::result_ir::ResultIrState>,
}

pub(crate) struct EguiChartTools<'a> {
    pub(crate) target: Option<chart_tools::VideoExportTarget<'a>>,
    pub(crate) profile: &'a dyn Fn(&ProfileConfig) -> ProfileConfig,
    pub(crate) video_export: &'a mut chart_tools::VideoExportPanel,
}
