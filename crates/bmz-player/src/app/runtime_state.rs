use super::*;
use bmz_core::key_mode::InputKeyMode;

/// Only the auto-exit deadline pauses. Skin timers and input keep their scene clock.
#[derive(Default)]
pub(super) struct ResultAutoExitPause {
    scene: Option<Instant>,
    since: Option<Instant>,
    total: Duration,
}

impl ResultAutoExitPause {
    pub(super) fn elapsed(&mut self, scene: Instant, now: Instant, paused: bool) -> Duration {
        if self.scene != Some(scene) {
            *self = Self { scene: Some(scene), ..Default::default() };
        }
        if paused {
            self.since.get_or_insert(now);
        } else if let Some(since) = self.since.take() {
            self.total += now.saturating_duration_since(since);
        }
        self.since.unwrap_or(now).saturating_duration_since(scene).saturating_sub(self.total)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) enum SkinSliderDrag {
    #[default]
    Idle,
    /// The left button is down, with the target set on the first slider hit.
    Select(Option<SkinSliderHit>),
    /// The result slider captured on the press.
    Result(SkinSliderHit),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SelectHoldMove {
    List(SelectMove),
    DetailOption(i32),
}

pub(super) struct SelectRuntimeState {
    /// 選曲画面の F10 で開始したフォルダ内 Autoplay。
    pub(super) autoplay_folder: Option<AutoplayFolderSession>,
    /// 選曲カーソル譜面の IR ランキングキャッシュ。
    pub(super) select_ir: crate::screens::select_ir::SelectIrRanking,
    pub(super) applied_ir_roots: Vec<PathEntry>,
    /// LR2-style temporary IR ranking list used to choose a G-BATTLE ghost.
    pub(super) ir_battle: crate::app::select_ir_battle::SelectIrBattleRuntime,
    /// profile 全体の player statistics。Select / Result skin の NUMBER_TOTAL* 系に渡す。
    pub(super) player_stats: PlayerStatsSnapshot,
    /// 選曲リストをブラウズしながら課題曲を積む LR2-style course creation state。
    pub(super) course_builder: Option<SelectCourseBuilderState>,
    /// 選択中譜面のローカルスコア削除確認モーダル状態。
    pub(super) delete_score_dialog: Option<crate::ui::DeleteScoreDialogState>,
    pub(super) select_items: Vec<SelectItem>,
    pub(super) list_loader: Box<super::select_list_loader::SelectListLoader>,
    pub(super) virtual_folders: Result<crate::screens::select_model::VirtualFolderCatalog, String>,
    pub(super) replay_slot_cache: RefCell<Option<(crate::storage::score_db::ScoreKey, [bool; 4])>>,
    pub(super) select_distribution_cache: RefCell<HashMap<i64, CachedSelectChartDistribution>>,
    /// LR2 select data of the selected chart, cleared when the select list reloads.
    /// Boxed to keep `WinitApp` small.
    pub(super) details: Box<RefCell<super::select_same_folder::DetailLoader>>,
    pub(super) lr2_select_cache: Box<RefCell<super::select_same_folder::Lr2SelectCache>>,
    /// LR2 select skins' embedded skin settings. Boxed to keep `WinitApp` small.
    pub(super) lr2_skin_settings: Box<super::select_lr2_skin_settings::Lr2SkinSettingsRuntime>,
    pub(super) select_distributions: RefCell<select_distribution::SelectDistributionRuntime>,
    pub(super) difficulty_tables: Vec<DifficultyTableRecord>,
    pub(super) difficulty_table_memberships:
        RefCell<Option<super::difficulty_table_memberships::SelectedChartDifficultyTables>>,
    /// Revision of the stored difficulty tables, shared by the Play membership cache.
    pub(super) difficulty_table_revision: u64,
    pub(super) table_breadcrumb_cache: RefCell<HashMap<String, TableBreadcrumb>>,
    /// Bar title at each depth of the current navigation history.
    pub(super) entered_folder_titles: Vec<Option<String>>,
    pub(super) select_folder_summaries: SelectFolderSummaryRuntime,
    pub(super) folder_stack: Vec<String>,
    /// `folder_stack` の各階層に入る直前の `selected_index`。
    /// フォルダから出た時にカーソル位置を復元するために使う。長さは `folder_stack` と一致。
    pub(super) selected_index_stack: Vec<usize>,
    pub(super) selected_index: usize,
    pub(super) selection_generation: u64,
    pub(super) arrange_option: ArrangeOption,
    pub(super) arrange_option_2p: ArrangeOption,
    /// Endless Dream 互換の7K RANDOM固定配置。profileへは保存しない。
    pub(super) random_trainer: RandomTrainerState,
    pub(super) target_option: TargetOption,
    pub(super) gauge_option: GaugeTypeConfig,
    pub(super) gauge_auto_shift_option: GaugeAutoShiftConfig,
    pub(super) bottom_shiftable_gauge_option: BottomShiftableGaugeConfig,
    pub(super) double_option: DoubleOption,
    pub(super) hs_fix_option: HsFixOption,
    pub(super) session_mode: SessionMode,
    /// AUTO / PRACTICE ボタンとコースのリトライが指定する、今の開始だけの SESSION MODE。
    /// 開始処理を抜けると必ず外れる。
    pub(super) session_mode_once: Option<SessionMode>,
    /// SESSION MODE 設定の AUTOPLAY / AUTOPLAY BATTLE で始めたプレイがあり、
    /// 選曲へ戻ったら設定を NORMAL にする。
    pub(super) reset_autoplay_on_return: bool,
    /// CLI で AUTOPLAY を指定した起動。この間は設定を NORMAL に戻さない。
    pub(super) autoplay_from_cli: bool,
    pub(super) select_mode_filter: SelectModeFilter,
    pub(super) select_difficulty_filter: SelectDifficultyFilter,
    /// Currently selected replay slot for the highlighted chart or course.
    pub(super) selected_replay_slot: Option<u8>,
    pub(super) select_sort: SelectSort,
    pub(super) select_keys: SceneInputResolver,
    pub(super) select_bar_scroll: SelectBarScroll,
    pub(super) select_hold_move: Option<SelectHoldMove>,
    pub(super) select_hold_started_at: Option<Instant>,
    pub(super) select_hold_last_trigger_at: Option<Instant>,
    pub(super) select_hold_control: Option<InputSource>,
    pub(super) select_analog_scroll_buffer: i32,
    pub(super) select_analog_last_tick_at: Option<Instant>,
    /// キーコンフィグ確定/キャンセル直後、スクラッチが止まるまでアナログスクロールを抑止する。
    pub(super) select_analog_suppress_until_idle: bool,
    /// Select の先頭 frame が surface へ正常に描画された後だけ scene 系 timer を進める。
    pub(super) select_scene_timer_armed: bool,
    pub(super) select_scene_started_at: Instant,
    pub(super) left_first_select: bool,
    pub(super) select_bar_started_at: Instant,
    pub(super) option_panel_started_at: Instant,
    pub(super) option_panel_off_started_at: [Option<Instant>; 7],
    pub(super) select_option_panel: u8,
    pub(super) option_session: super::select_flow_panel_session::OptionPanelSession,
    pub(super) detail_options: super::select_flow_detail_options::DetailOptionsState,
    /// 選曲画面でESCを長押し中の開始時刻。離されたり画面を抜けると None になる。
    pub(super) select_exit_hold_started_at: Option<Instant>,
    pub(super) select_exit_requested: bool,
    /// 選曲画面のメタ画像・試聴音源のキャッシュと非同期ロード状態。
    pub(super) select_assets: SelectAssetRuntime,
    /// 設定画面で編集中の項目。`None` なら一覧操作モード。
    pub(super) settings_edit: Option<SelectSettingsEditSession>,
    /// キー設定の待ち受け状態。
    pub(super) key_config_edit: Option<KeyConfigEditSession>,
    /// 選曲画面の検索文字列、IME、cursor、履歴、feedback状態。
    pub(super) search: SelectSearchRuntime,
    /// 左ボタンを押している間の Select / Result スキンのスライダー操作。
    pub(super) slider_drag: SkinSliderDrag,
}

pub(super) struct SelectCourseBuilderState {
    pub(super) definition: bmz_core::course::CourseDefinition,
    /// Library names of the added charts, shown in the builder window.
    pub(super) chart_titles: ChartTitles,
    pub(super) return_folder_stack: Vec<String>,
    pub(super) return_folder_titles: Vec<Option<String>>,
    pub(super) return_selected_index_stack: Vec<usize>,
    pub(super) return_selected_index: usize,
}

pub(super) struct PlayRuntimeState {
    pub(super) active_play: Option<StartedInputPlaySession>,
    pub(super) key_press_profile: Option<crate::gameplay_runtime::KeyPressProfile>,
    /// コースプレイ中のセッション。単曲プレイ時は None。
    pub(super) active_course: Option<ActiveCourseSession>,
    pub(super) last_play_snapshot: Option<RenderSnapshot>,
    /// Boxed: it carries a full `RenderSnapshot` only during the decide screen,
    /// and `WinitApp` must stay below the stack-size bound.
    pub(super) pending_decide: Option<Box<DecideTransition>>,
    pub(super) pending_play_start: Option<PendingPlayStart>,
    pub(super) pending_play_preload: Option<PendingPlayPreload>,
    /// Result saves that had started when a renderer failure left their play.
    /// They finish on their own; exit waits for them like `pending_finished`.
    pub(super) result_saves_left_by_renderer_loss:
        Vec<crate::screens::play_finish::PendingFinishedPlaySession>,
    pub(super) pending_practice_audio: Option<Box<super::play_flow_practice::PendingPracticeAudio>>,
    /// May outlive the draining source handle while the output reaper owns the PCM.
    pub(super) previous_play_pcm: Option<bmz_audio::sample::StretchPcmRelease>,
    /// 中間リザルト表示中に開始した次コース譜面の先読み要求。
    pub(super) pending_course_stage_launch: Option<PendingCourseStageLaunch>,
    /// Decide中に先頭譜面の変換結果を再利用して計算する、厳密なコース全体metrics。
    pub(super) pending_course_metrics: Option<PendingCourseMetrics>,
    /// Decide 演出中に preload worker から受け取った結果を退避し、
    /// `start_chart_with_options` で再利用するためのバッファ。
    /// 既に裏で完了している譜面/音源ロードを main で再度同期実行するのを避ける。
    pub(super) preloaded_play_session: Option<PreloadedInputPlaySession>,
    pub(super) play_preload_generation: u64,
    /// Serializes chart audio preparation through result publication, including Practice.
    pub(super) play_audio_preparation: Arc<std::sync::Mutex<()>>,
    pub(super) course_metrics_generation: u64,
    /// 同曲リトライ用に残すキー音 / 静止画 BGA / 動画デコーダ。
    pub(super) play_media_cache: Option<PlayMediaCache>,
    pub(super) play_ending: Option<PlayEndingTransition>,
    pub(super) last_started_chart_id: Option<i64>,
    /// Unconsumed single-chart replay input and settings, retained through Result.
    pub(super) replay_retry: Option<Box<PlayStartOptions>>,
    /// Retained across Result retry so the same IR ghost remains selected.
    pub(super) battle_bests: [crate::screens::result_model::BattleBest; 2],
    pub(super) last_player2_profile: Option<(String, i64)>,
    pub(super) started_with_local_setting: bool,
    pub(super) last_battle_target: Option<crate::screens::play_start::BattleTarget>,
    /// プレイ開始時点の難易度表テキスト (beatoraja TEXT_TABLE1..3)。
    pub(super) play_table_text_primary: String,
    pub(super) play_table_text_secondary: String,
    pub(super) play_table_text_fallback: String,
    pub(super) difficulty_table_memberships:
        super::difficulty_table_memberships::PlayDifficultyTables,
    /// 現在のプレイ譜面の KEY MODE と device-aware lane binding。
    /// 選曲用 binding と分離し、10K/14K の同名 gamepad control も側別に解決する。
    pub(super) play_option_input: Option<PlayOptionInput>,
    pub(super) play_analog_scroll_buffer: i32,
    pub(super) play_analog_last_tick_at: Option<Instant>,
    /// ↑↓によるレーンカバー操作の長押し状態。
    pub(super) lane_cover_key_hold: Option<super::play_control::LaneCoverKeyHold>,
    /// プレイ中のマウスホイール回転量の端数。
    pub(super) lane_cover_wheel: super::play_control::LaneCoverWheelAccumulator,
    /// 現在のPlay入場で開始/READY演出を表示するかを表すapp側の表現状態。
    pub(super) play_entry_presentation: PlayEntryPresentation,
    pub(super) play_scene_started_at: Instant,
    pub(super) play_ready_sound_started_at: Option<Instant>,
    /// アニメーション `#STAGEFILE` のLoading / READY待機と表示。
    pub(super) presentation: super::presentation::PresentationRuntime,
    /// Viewer の timer 40 用経過時間。READY 音や開始待ちには適用しない。
    pub(super) viewer_ready_timer_offset: TimeUs,
    /// READY 前に E1/E2 が最後に押されていた時刻。
    /// beatoraja と同様、解放後 1 秒間は PRELOAD を維持する。
    pub(super) play_ready_last_control_hold_at: Option<Instant>,
    pub(super) decide_sound_stopped_for_chart_start: bool,
    pub(super) bga_preload: BgaPreloadRuntime,
    /// プレイ開始時にロードした `#STAGEFILE` のキャッシュキー。
    /// Result でも同じ runtime image 100 を使うため、Result 終了まで保持する。
    pub(super) play_stagefile_source: Option<String>,
    pub(super) play_stagefile_loaded: bool,
    pub(super) play_stagefile_size: Option<SkinImageSize>,
    /// プレイ `#BACKBMP` のロード済みキャッシュキー。
    pub(super) play_backbmp_source: Option<String>,
    pub(super) play_backbmp_loaded: bool,
    /// プレイ中の Start キー直近の押下時刻。連続押し判定で使用。
    pub(super) last_play_start_press_at: Option<Instant>,
    /// LIFT/HIDDEN+同時有効時に、SUDDEN+非表示中の変更対象を保持する。
    pub(super) play_lane_target: PlayLaneTarget,
    pub(super) player2_controls: super::local_battle::Player2Controls,
    /// Decide 中の E1 押下状態。E1+E2 キャンセルに使う。
    pub(super) decide_e1_held: bool,
    /// プレイ開始待ち/プレイ中の E1 押下状態。READY 前の緑数字表示にも使う。
    pub(super) play_e1_held: bool,
    /// プレイ中の E2 押下状態。E2+E3 即終了 / E1+E2 長押し終了に使う。
    pub(super) play_e2_held: bool,
    /// プレイ中の E3 押下状態。E2+E3 即終了に使う。
    pub(super) play_e3_held: bool,
    /// READY前のE3で別配置の引き直しを、ロード中に1回分だけ記録した要求。
    pub(super) pre_start_rearrange_requested: bool,
    /// E1+E2 が押され続けている開始時刻。beatoraja 既定 1000ms で途中終了。
    pub(super) play_exit_hold_started_at: Option<Instant>,
    /// CLI または選曲スキンの PRACTICE 操作から入ったプラクティスセッション。
    pub(super) practice_session: Option<PracticeSession>,
    /// 次の `RunningPlaySession::start` で使う chart zero（区間先頭の 1 秒前）。
    pub(super) practice_chart_zero_time: Option<TimeUs>,
}

pub(super) struct ResultRuntimeState {
    /// 最終曲の判定確定時に保存・IR enqueue まで済ませたコース結果。
    /// 単曲リザルトを表示し終えるまでは `finished_course` に昇格させず、従来の
    /// 「最終曲リザルト → コースリザルト」の表示順を維持する。
    pub(super) prepared_course_finish: Option<PreparedCourseFinish>,
    /// コース全体完了時のリザルト。リザルト画面から抜けるまで保持する。
    pub(super) finished_course: Option<CourseResultSummary>,
    pub(super) course_replay_retry: Option<Box<super::course_flow_start::CourseReplayStart>>,
    /// `finished_course` から Result skin 用に集約した結果。
    ///
    /// コースの graph は全ステージ分を連結するため構築コストが高い。コース完了時に
    /// 一度だけ生成し、リザルト表示中はこの値を参照する。
    pub(super) finished_course_skin_summary: Option<Box<ResultSummary>>,
    /// 完了したコースの canonical hash。IR ranking の起動や replay slot 保存で
    /// course 定義を DB から再走査しないため、identity 解決時に保持する。
    pub(super) finished_course_hash: Option<String>,
    /// 完了したcourseのrianIR/beatoraja connector互換hash。
    pub(super) finished_course_rian_hash_v1: Option<String>,
    /// 完了したcourseのBMS-IR/LR2互換course key。
    pub(super) finished_course_bms_ir_key: Option<String>,
    /// IR 無効時も course ranking task の起動判定を毎フレーム繰り返さないための印。
    pub(super) finished_course_ir_attempted: bool,
    pub(super) finished_play: Option<FinishedPlaySession>,
    /// Result skin の favorite_chart (image ref 90) に渡す現在譜面の状態。
    /// BMZ は beatoraja の invisible を持たないため false/true の2状態だけを使う。
    pub(super) result_favorite_chart: bool,
    /// Result skin の favorite_song (image ref 89) に渡す現在曲の状態。
    pub(super) result_favorite_song: bool,
    /// リザルト画面の IR 送信・ランキング表示状態。
    /// 通常プレイでは play ending 中に早期起動し、Result 画面まで保持する。
    pub(super) result_ir: Option<crate::screens::result_ir::ResultIrState>,
    /// 直近に開始したプレイのsession mode。Play / Resultの常時表示に使う。
    pub(super) last_play_session_mode: SessionMode,
    /// 直近に開始したプレイのFREQ。course Resultのように `finished_play` が
    /// 無い場面でも、実際の再生速度をskinへ渡すために保持する。
    pub(super) last_play_freq_semitones: i8,
    pub(super) result_scene_started_at: Instant,
    pub(super) auto_exit_pause: ResultAutoExitPause,
    pub(super) result_rule_switched_at: Option<Instant>,
    pub(super) lr2_result_progress: bmz_render::skin::Lr2ResultProgress,
    pub(super) lr2_result_epoch: Option<Instant>,
    /// 現在インストール済みの Result skin が宣言した BGM / SE ランタイム。
    pub(super) result_skin_audio: Option<crate::skin_audio::SkinAudioRuntime>,
    /// リザルト画面終了アニメーションの進行状態。
    /// Some のあいだは終了フェードアウト中で、入力は受け付けない。
    pub(super) result_exit: Option<ResultExit>,
    /// リザルト画面で Key5 が現在押されているか。
    /// 終了アニメーション終了時に retry arrange を決める判定に使う。
    pub(super) result_key5_held: bool,
    /// リザルト画面で Key7 が現在押されているか。
    pub(super) result_key7_held: bool,
    pub(super) result_gauge_graph_type: i32,
    /// Lua Result スキンの展開パネル (0=非表示、1=IR、2=グラフ)。
    pub(super) result_panel: i32,
    pub(super) result_panel_changed_at_ms: Option<i32>,
    /// Result IR のキー長押し・アナログスクラッチ用入力状態。
    pub(super) result_ir_scroll: ResultIrScrollRuntime,
}

pub(super) struct PreparedCourseFinish {
    pub(super) course_id: i64,
    pub(super) course_result: CourseResultSummary,
    pub(super) score_save_failed: bool,
    pub(super) replay_save_failed: bool,
    pub(super) course_hash: Option<String>,
    pub(super) rian_course_hash_v1: Option<String>,
    pub(super) bms_ir_course_key: Option<String>,
    pub(super) last_finished: Option<FinishedPlaySession>,
}

#[derive(Default)]
pub(super) struct ResultIrScrollRuntime {
    pub(super) hold_rows: i32,
    pub(super) hold_started_at: Option<Instant>,
    pub(super) hold_last_trigger_at: Option<Instant>,
    pub(super) hold_control: Option<InputSource>,
    pub(super) analog_buffer: i32,
    pub(super) analog_last_tick_at: Option<Instant>,
}

pub(super) struct AppJobs {
    pub(super) config_saver: config_saver::ConfigSaver,
    pub(super) profile_change: Option<profile_switch::PendingProfileChange>,
    pub(super) ir_sync: Option<IrSyncWorker>,
    /// 設定画面から起動する手動IR操作（一括送信・取得・キュー再送）。
    pub(super) ir_manual: crate::ir::manual_job::IrManualHandle,
    pub(super) pending_locale_refresh: bool,
    /// 通常表・rianIR表の取得channel、queue、progress、世代状態。
    pub(super) table_fetch: TableFetchRuntime,
    pub(super) song_scan: SongScanRuntime,
    pub(super) pending_replay_import: Option<PendingReplayImport>,
    pub(super) import_deletion: Option<Box<background_jobs::PendingImportDeletion>>,
    pub(super) dropped_replay: Option<super::play_flow_replay::DroppedReplay>,
    pub(super) chart_downloads: crate::song_download::ChartDownloadManager,
    pub(super) bulk_download: crate::song_download::BulkDownloadPreview,
    pub(super) pending_bulk_download:
        Option<Receiver<Result<crate::song_download::BulkDownloadPlan>>>,
    pub(super) download_request_id: u64,
    pub(super) download_selections: Vec<DownloadSelection>,
    pub(super) download_registrations: Vec<(u64, crate::song_download::ChartDownloadResult)>,
    pub(super) updates: update_runtime::AppUpdateRuntime,
    /// 起動時に1回だけ実行するrianIRライバル一覧同期。
    pub(super) startup_rival_sync: Option<RianRivalSyncRequest>,
    pub(super) pending_rival_sync: Option<Receiver<RianRivalSyncWorkerResult>>,
    /// 0.3.0以前の全course link修復を初回描画後に一度だけ開始する。
    pub(super) startup_course_link_repair: bool,
    pub(super) pending_course_link_repair:
        Option<Receiver<Result<crate::storage::migration::CourseLinkRepairRun>>>,
    /// worker群へ、Selectかつ直接起動待ちでない期間だけ実行許可を通知する。
    pub(super) maintenance_select_tx: tokio::sync::watch::Sender<bool>,
}

pub(super) struct IntegrationRuntimeState {
    pub(super) playback: Option<super::playback::Publisher>,
    pub(super) oraja_helper: super::oraja_helper::HelperClient,
    /// 演奏中に編集されたOBS設定は、録画の保存判定を守るため次回起動へ保留する。
    pub(super) obs_config_deferred: bool,
    pub(super) obs_controller: Option<crate::obs::ObsController>,
    pub(super) applied_obs_config: ObsConfig,
    pub(super) exit_configs_saved: bool,
    /// Sparkle の再起動継続前と通常の `exiting` から共有する終了準備の冪等ガード。
    pub(super) exit_prepared: bool,
    pub(super) last_scene_kind: Option<AppSceneKind>,
    pub(super) discord_presence: Option<DiscordPresenceHandle>,
    pub(super) discord_presence_config: Option<DiscordPresenceConfig>,
    pub(super) last_obs_event_key: Option<crate::obs::ObsEventKey>,
    pub(super) last_obs_viewer_play: Option<(PathBuf, InputKeyMode)>,
}

pub(super) struct SmokeRuntime {
    pub(super) smoke_exit_after_frames: Option<u32>,
    pub(super) smoke_exit_after_play_frames: Option<u32>,
    pub(super) smoke_exit_after_result_frames: Option<u32>,
    pub(super) smoke_exit_on_result: bool,
    pub(super) smoke_screenshot_path: Option<PathBuf>,
    /// 左上へ出す一時メッセージ。
    pub(super) left_overlay_toast: Option<LeftOverlayToast>,
    pub(super) rendered_frames: u32,
    pub(super) rendered_play_frames: u32,
    pub(super) rendered_result_frames: u32,
    pub(super) app_started_at: Instant,
    pub(super) startup_started_at: Instant,
    pub(super) first_present_logged: bool,
    pub(super) first_present_phase: Option<StartupPhase>,
}

pub(super) struct SkinRuntimeState {
    /// Scene entry waits are polled between frames; they never block the window thread.
    pub(super) scene_entry_waits: HashSet<SkinKind>,
    pub(super) lua_runtime_mode: bmz_skin::LuaSkinRuntimeMode,
    pub(super) skin_catalog: SkinCatalogState,
    /// Path, Play flag and, for Qwilight play skins, the options they were evaluated with.
    pub(super) skin_defs_cache:
        BTreeMap<(String, bool, Option<BTreeMap<String, String>>), SceneSkinDefs>,
    pub(super) skin_header_checks: BTreeMap<String, Result<(), String>>,
    pub(super) default_skin_manifest: Option<SkinManifest>,
    /// skin decode/upload channel、共有cache、pending世代をまとめた非同期pipeline。
    pub(super) skin_pipeline: Box<SkinPipelineRuntime>,
    pub(super) skin_video_sources: HashMap<SkinKind, Vec<ActiveSkinVideoSource>>,
    pub(super) pending_skin_render_probe: Option<PendingSkinRenderProbe>,
    /// 直近 install をリクエストしたプレイスキンの key_mode と設定 fingerprint。
    /// 同じ mode かつ同じ path/options/files なら再 decode をスキップする。
    pub(super) last_play_skin_signature: Option<PlaySkinSignature>,
    /// 直近 install をリクエストした Result context の用途と設定 fingerprint。
    /// Renderer の Result context は 1 本だけなので、通常/コース最終結果で差し替える。
    pub(super) last_result_skin_signature: Option<Box<ResultSkinSignature>>,
    /// Result skin decoded once the play's score was final.
    pub(super) result_skin_prewarm: Option<Box<PrewarmedSceneSkin>>,
    /// Select skin decoded while Result is shown.
    pub(super) select_skin_prewarm: Option<Box<PrewarmedSceneSkin>>,
}

pub(super) struct AppAudioRuntimeState {
    pub(super) pending_audio_apply: bool,
    /// プレイ終了でリザルトへ移った後、曲の余韻を鳴らし切るために保持する音声出力。
    /// ドレインが完了するか、選曲復帰・次プレイ開始で解放される。
    pub(super) draining_audio: Option<AppAudioOutput>,
    pub(super) audio_runtime: Option<AudioRuntime>,
    pub(super) audio_output_open_attempted: bool,
    pub(super) audio_diagnostics_last_log_at: Instant,
    pub(super) audio_diagnostics_last: Option<AudioOutputDiagnostics>,
    pub(super) audio_open_error: Option<String>,
    /// システム SE / BGM を再生する cpal ストリーム。
    /// 開けない環境では `None` で、システム音はサイレント。
    pub(super) system_audio: Option<crate::audio::SystemAudio>,
    /// 起動時にスキャンしたシステム BGM / SE セット候補。
    /// 選曲画面へ戻る際の再抽選では再スキャンせず、この一覧を使う。
    pub(super) system_sound_catalog: crate::system_sound::SoundSetCatalog,
    /// The requested set, including one still loading. Reopening at a new rate must not reroll it.
    pub(super) system_sound_selection: Option<crate::system_sound::SoundSetSelection>,
    /// `system_audio` 上にデコード済みサンプルを乗せて再生・停止する facade。
    /// `system_audio` が `None` の場合や、サウンドセット未指定の場合も `Some` で
    /// 構築されるが id_map が空なので各 play/stop は no-op になる。
    pub(super) system_sound: Option<crate::system_sound_manager::SystemSoundManager>,
    pub(super) select_enter_pending: bool,
    pub(super) select_bgm_pending: bool,
    /// decode / loudness解析中のシステム音セット。重いファイルI/Oをapp threadから外す。
    pub(super) pending_system_sound: Option<PendingSystemSoundLoad>,
    /// 適用済みセットを対象にする正規化解析。セット差し替えworkerと並行して保持する。
    pub(super) pending_system_sound_normalization: Option<PendingSystemSoundLoad>,
    /// サウンドセット再抽選や設定変更で古いworker結果を破棄する世代番号。
    pub(super) system_sound_generation: u64,
    pub(super) system_sound_normalization_generation: u64,
    /// Select / Decide / Playのskinが`act` / `customEvents`で鳴らすLuaの`audio_*`。
    pub(super) skin_lua_audio: super::skin_lua_effects::SkinLuaAudio,
}

pub(super) struct UiRuntimeState {
    /// 本体設定 / スキン設定 / デバッグ表示用の egui レイヤ。
    /// ウィンドウ生成時に初期化される。
    pub(super) egui: Option<EguiLayer>,
    pub(super) video_export: Box<crate::ui::chart_tools::VideoExportPanel>,
    #[cfg(target_os = "linux")]
    pub(super) wayland_clipboard: Option<Arc<crate::wayland_clipboard::WaylandClipboard>>,
    #[cfg(target_os = "linux")]
    pub(super) idle_inhibitor: Option<crate::idle_inhibit::IdleInhibitor>,
    /// デバッグ表示へ渡す bounded tracing ログバッファ。
    pub(super) log_buffer: LogBuffer,
    /// 現在ウィンドウへ適用済みのウィンドウモード。
    /// config 側との差分検出でライブ反映の要否を判定する。
    pub(super) applied_window_mode: WindowMode,
    pub(super) skin_display_toggles: skin_display_events::SkinDisplayToggles,
    /// 現在ウィンドウへ適用済みのモニター設定値。モニターだけの変更もライブ反映する。
    pub(super) applied_monitor_name: String,
    /// 排他surface初期化失敗後、この起動セッションだけBorderlessを維持する。
    pub(super) exclusive_fullscreen_fallback_active: bool,
    /// ウィンドウがフォーカスを持っているか。フレームレート上限の切替に使う。
    pub(super) focused: bool,
    /// 直近のマウスカーソル移動 / 操作時刻。カーソル非表示判定に使う。
    pub(super) last_cursor_action_at: Instant,
    /// 直近のウィンドウ内マウスカーソル位置。skin の hover / hit-test に使う。
    pub(super) last_cursor_position: Option<PhysicalPosition<f64>>,
    /// 現在マウスカーソルが表示されているか。
    pub(super) cursor_visible: Option<bool>,
}

#[derive(Clone)]
pub(super) struct QueuedSongScan {
    pub(super) roots: Vec<PathEntry>,
    pub(super) force: bool,
    pub(super) label: String,
    pub(super) scope: SongScanScope,
    pub(super) start_failures: u8,
    pub(super) approved: Option<Arc<crate::storage::scan::RemovalCandidates>>,
}

#[derive(Default)]
pub(super) struct SongScanRuntime {
    pub(super) running: Option<QueuedSongScan>,
    pub(super) review: Option<QueuedSongScan>,
    pub(super) pending: Option<PendingSongScan>,
    /// Select外の要求とworker起動待ちをFIFOで保持する。
    pub(super) queued: VecDeque<QueuedSongScan>,
    /// Survives a request reaching its attempt limit; cleared only after a worker starts.
    pub(super) retry_at: Option<Instant>,
    /// Holds the running startup rescan outside Select. Other scans get an inert handle.
    pub(super) pause: crate::storage::scan::ScanPause,
}

impl SongScanRuntime {
    pub(super) fn active_progress(&self) -> Option<ScanProgress> {
        let progress = self.pending.as_ref()?.progress.upgrade()?;
        Some(*progress.lock().unwrap())
    }

    pub(super) fn take_ready(&mut self, now: Instant) -> Option<QueuedSongScan> {
        if self.review.is_some()
            || self.pending.is_some()
            || self.retry_at.is_some_and(|at| now < at)
        {
            return None;
        }
        self.queued.pop_front()
    }

    pub(super) fn has_download_scan_for(&self, dir: &Path) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|pending| pending.download_dirs.iter().any(|path| path == dir))
            || self.queued.iter().any(|request| {
                request
                    .roots
                    .iter()
                    .any(|root| root.enabled && root.recursive && Path::new(&root.path) == dir)
            })
    }
}
