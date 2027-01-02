//! アプリと egui が 1 フレームで受け渡すデータ。
use super::*;
use crate::screens::practice::PracticeCursorAction;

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
    /// `None` はアリーナのページを出さない。
    pub(crate) arena: Option<ArenaUiView>,
}

pub struct EguiSettingsInput<'a> {
    pub player2: Option<&'a mut crate::local_battle::Player2Options>,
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
    pub can_delete_imports: bool,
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
    pub removal_review: Option<usize>,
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

/// 描画データと、1 フレーム分の操作要求。
pub struct EguiOutput {
    pub frame: EguiFrame,
    pub settings: EguiSettingsActions,
    pub library: EguiLibraryActions,
    pub scene: EguiSceneActions,
}

#[derive(Default)]
pub struct EguiSettingsActions {
    pub save_app: bool,
    pub save_profile: bool,
    pub profile_change: Option<ProfileManagerAction>,
    pub devices: EguiDeviceActions,
    pub skin: SkinConfigAction,
    pub check_for_update: bool,
    pub update_dialog: Option<UpdateDialogAction>,
}

#[derive(Default)]
pub struct EguiDeviceActions {
    pub key_config: Option<EguiKeyConfigAction>,
    pub sync_obs: bool,
    pub reopen_audio: bool,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub enum SkinConfigAction {
    #[default]
    None,
    /// profile.toml を読み直し、未保存のスキン設定を戻す。
    Reset,
    Apply(SkinReloadRequest),
}

impl EguiSettingsActions {
    pub(super) fn record_profile(&mut self, panel: ProfileSettingsPanelActions) {
        // egui の複数パスで編集は蓄積し、操作は最後にパネルを描いたパスの値を使う。
        self.save_app |= panel.save_app_config;
        self.save_profile |= panel.save;
        self.devices.key_config = panel.key_config_action;
        self.profile_change = panel.profile_action;
    }

    pub(super) fn record_skin(&mut self, panel: SkinPanelActions) {
        self.save_profile |= panel.save;
        if panel.reset {
            self.skin = SkinConfigAction::Reset;
        } else if panel.reload.any() {
            match &mut self.skin {
                SkinConfigAction::None => self.skin = SkinConfigAction::Apply(panel.reload),
                SkinConfigAction::Apply(request) => request.union(panel.reload),
                SkinConfigAction::Reset => {}
            }
        }
    }

    /// 編集フラグを、保存待ち時間とメニュー開閉状態を反映した保存要求に変換する。
    pub(super) fn resolve_autosave(&mut self, ctx: &egui::Context, closed: bool) {
        SettingsFeedback::changed(ctx, self.save_app, self.save_profile);
        (self.save_app, self.save_profile) = SettingsFeedback::autosave(ctx, closed);
    }
}

#[derive(Default)]
pub struct EguiLibraryActions {
    pub downloads: Vec<DownloadUiCommand>,
    pub table_fetch_urls: Vec<String>,
    /// フォルダ統合または難易度表ソースの変更を選曲一覧へ反映する。
    pub refresh_select: bool,
    pub song_scans: Vec<SongScanRequest>,
    pub rescan: Option<SongRescan>,
    pub imports: EguiImportActions,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SongRescan {
    Changed,
    All,
}

impl EguiLibraryActions {
    pub(super) fn request_rescan(&mut self, mode: SongRescan) {
        if self.rescan != Some(SongRescan::All) {
            self.rescan = Some(mode);
        }
    }
}

#[derive(Default)]
pub struct EguiImportActions {
    pub(crate) delete: Option<ImportDeleteRequest>,
    pub score: Option<ScoreImportRequest>,
    pub replay: Option<ImportBeatorajaReplaysRequest>,
    pub cancel_replay: bool,
}

pub(crate) enum ImportDeleteRequest {
    Preview(Option<RuleMode>),
    Confirm(Box<crate::storage::score_db::delete_imports::ImportDeletion>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum RemovalAction {
    Keep,
    Rescan,
    Remove,
}

#[derive(Default)]
pub struct EguiSceneActions {
    pub practice: PracticeCursorAction,
    pub course_editor: Option<CourseEditorAction>,
    pub course_builder: Option<SelectCourseBuilderAction>,
    pub removal_action: Option<RemovalAction>,
    pub open_delete_score_dialog: bool,
    pub delete_score_dialog: Option<DeleteScoreDialogAction>,
    pub(crate) arena: Vec<ArenaUiAction>,
}

impl EguiSceneActions {
    pub(super) fn record_practice(&mut self, panel: crate::practice_ui::PracticePanelOutput) {
        if panel.leave {
            self.practice = PracticeCursorAction::Leave;
        } else if panel.start_play && self.practice != PracticeCursorAction::Leave {
            self.practice = PracticeCursorAction::Start;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::practice_ui::PracticePanelOutput;

    #[test]
    fn repeated_passes_keep_edits_but_take_the_last_profile_and_key_commands() {
        let ctx = egui::Context::default();
        let mut settings = EguiSettingsActions::default();
        let mut passes = 0;
        let _ = ctx.run_ui(Default::default(), |ui| {
            passes += 1;
            let first = passes == 1;
            settings.record_profile(ProfileSettingsPanelActions {
                save: first,
                save_app_config: !first,
                profile_action: first.then(|| ProfileManagerAction::Switch("other".into())),
                key_config_action: first.then_some(EguiKeyConfigAction::RestoreDefaults {
                    section: EguiKeyConfigSection::Play,
                    slot: KeyBindingSlot::KeyboardPrimary,
                }),
            });
            if first {
                assert!(settings.profile_change.is_some() && settings.devices.key_config.is_some());
                ui.ctx().request_discard("exercise a second menu pass");
            }
        });
        assert_eq!(passes, 2);
        assert!(settings.profile_change.is_none() && settings.devices.key_config.is_none());
        assert!(settings.save_profile && settings.save_app);
        settings.resolve_autosave(&ctx, false);
        assert!(!settings.save_profile && !settings.save_app);
        let mut next = EguiSettingsActions::default();
        next.resolve_autosave(&ctx, true);
        assert!(next.save_profile && next.save_app);
    }

    #[test]
    fn skin_reset_wins_over_accumulated_reloads_without_losing_profile_edits() {
        let mut settings = EguiSettingsActions::default();
        let offsets = SkinReloadRequest { offsets: true, ..Default::default() };
        let select = SkinReloadRequest { select: true, ..Default::default() };
        settings.record_skin(SkinPanelActions { save: true, reset: false, reload: offsets });
        settings.record_skin(SkinPanelActions { save: false, reset: false, reload: select });
        assert_eq!(
            settings.skin,
            SkinConfigAction::Apply(SkinReloadRequest { select: true, ..offsets })
        );
        settings.record_skin(SkinPanelActions { save: false, reset: true, reload: select });
        settings.record_skin(SkinPanelActions { save: false, reset: false, reload: offsets });
        assert_eq!(settings.skin, SkinConfigAction::Reset);
        assert!(settings.save_profile);
    }

    #[test]
    fn leaving_practice_takes_priority_over_starting_even_across_passes() {
        let mut scene = EguiSceneActions::default();
        assert_eq!(scene.practice, PracticeCursorAction::None);
        scene.record_practice(PracticePanelOutput { start_play: true, leave: false });
        scene.record_practice(PracticePanelOutput { start_play: false, leave: false });
        assert_eq!(scene.practice, PracticeCursorAction::Start);
        scene.record_practice(PracticePanelOutput { start_play: true, leave: true });
        scene.record_practice(PracticePanelOutput { start_play: true, leave: false });
        assert_eq!(scene.practice, PracticeCursorAction::Leave);
    }

    #[test]
    fn full_rescan_subsumes_earlier_and_later_incremental_requests() {
        let mut library = EguiLibraryActions::default();
        assert_eq!(library.rescan, None);
        library.request_rescan(SongRescan::Changed);
        assert_eq!(library.rescan, Some(SongRescan::Changed));
        library.request_rescan(SongRescan::All);
        library.request_rescan(SongRescan::Changed);
        assert_eq!(library.rescan, Some(SongRescan::All));
    }
}
