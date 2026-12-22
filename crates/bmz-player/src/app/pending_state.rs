use super::*;

pub(super) struct SystemSoundLoadWorkerResult {
    pub(super) generation: u64,
    pub(super) prepared: crate::system_sound_manager::PreparedSystemSoundSet,
}

pub(super) struct PendingSystemSoundLoad {
    pub(super) generation: u64,
    pub(super) started_at: Instant,
    pub(super) finished: Receiver<SystemSoundLoadWorkerResult>,
}

type ScanRootCheck = (Vec<PathEntry>, Receiver<mpsc::Sender<Result<()>>>);

pub(super) struct PendingSongScan {
    pub(super) finished: Receiver<Result<SongScanResult>>,
    /// Only the running worker owns progress. The result can wait for Select after it exits.
    pub(super) progress: std::sync::Weak<Mutex<ScanProgress>>,
    pub(super) library_roots: Option<ScanRootCheck>,
    pub(super) scope: SongScanScope,
    pub(super) download_ids: Vec<u64>,
    pub(super) download_dirs: Vec<PathBuf>,
}

pub(super) struct SongScanResult {
    pub(super) report: ScanReport,
    pub(super) cleanup_error: Option<anyhow::Error>,
    pub(super) downloaded: Vec<crate::song_download::DownloadScanRegistration>,
}

pub(super) struct DownloadSelection {
    pub(super) task_id: u64,
    pub(super) selected_index: usize,
    pub(super) request_id: u64,
    pub(super) identity: crate::song_download::ChartDownloadIdentity,
    pub(super) folder_stack: Vec<String>,
    pub(super) selected_key: Option<SelectItemKey>,
    pub(super) generation: u64,
}

pub(super) struct PendingReplayImport {
    pub(super) finished: Receiver<Result<ReplayImportReport>>,
    pub(super) done: Arc<AtomicU32>,
    pub(super) total: Arc<AtomicU32>,
    pub(super) cancel: Arc<AtomicBool>,
}

pub(super) enum UpdateCheckWorkerResult {
    Available(Box<UpdateCandidate>),
    UpToDate,
    Failed(anyhow::Error),
    Paused,
}

pub(super) struct PracticeChartDefaults {
    pub(super) property: crate::screens::practice::PracticeProperty,
    pub(super) rules: crate::screens::practice::PracticeRuleContext,
    pub(super) title: String,
    pub(super) sha256: [u8; 32],
    pub(super) graph: std::sync::Arc<bmz_render::snapshot::ResultGraphSnapshot>,
    pub(super) max_end_time_ms: u32,
    pub(super) is_double: bool,
}

pub(super) struct PlayEndingTransition {
    pub(super) started_at: Instant,
    /// beatoraja の TIMER_MUSIC_END (timer 143) を開始した時刻。
    ///
    /// 最終ノーツ後の手動終了や Practice 設定画面からの退出は timer 2 だけを
    /// 開始するため、終了状態であってもここは `None` になる。
    pub(super) music_end_started_at: Option<Instant>,
    pub(super) fadeout_started_at: Option<Instant>,
    pub(super) finished: Option<FinishedPlaySession>,
    pub(super) failed: bool,
    /// The exit fade of an abort made before the chart started (loading / READY).
    /// Quick-retry controls are accepted during it; see `quick_retry_ending`.
    pub(super) pre_start_abort: bool,
    /// The settled arrangement of the aborted attempt, kept so E2 can reproduce it even
    /// when the preload is discarded. Dropped with the ending.
    pub(super) pre_start_abort_arrange: Option<AppliedArrange>,
    /// The aborted attempt was a replay playback. It never offers a quick retry, which
    /// would turn it into a manual play.
    pub(super) pre_start_abort_replay: bool,
    pub(super) completion: PlayEndingCompletion,
    /// Effect time still outstanding when this transition started.
    pub(super) completion_remaining_ms: i32,
    pub(super) result_settled_elapsed_at_finish_ms: Option<i32>,
}

impl PlayEndingTransition {
    /// E1 / E2 / Escape during the ending start the exit fade at once. A replay that
    /// reached its recorded exit waits for this, as it never requested the fade itself.
    ///
    /// `None` keeps a FAILED close animation; otherwise whether this call started the fade.
    pub(super) fn request_fadeout(&mut self, now: Instant) -> Option<bool> {
        if self.failed {
            return None;
        }
        let started = self.fadeout_started_at.is_none();
        if started {
            self.fadeout_started_at = Some(now);
        }
        Some(started)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PlayEndingCompletion {
    Result,
    AdvanceAutoplayFolder,
    RetiredCourse,
    ViewerWait,
    ViewerExit,
    Select,
    PracticeConfig,
    PracticeLeave,
}

pub(super) fn viewer_exit_ending(started_at: Instant) -> PlayEndingTransition {
    PlayEndingTransition {
        started_at,
        music_end_started_at: None,
        fadeout_started_at: Some(started_at),
        finished: None,
        failed: false,
        pre_start_abort: false,
        pre_start_abort_arrange: None,
        pre_start_abort_replay: false,
        completion: PlayEndingCompletion::ViewerExit,
        completion_remaining_ms: 0,
        result_settled_elapsed_at_finish_ms: None,
    }
}

pub(super) fn pre_play_abort_ending(
    started_at: Instant,
    has_completed_course_stage: bool,
) -> PlayEndingTransition {
    PlayEndingTransition {
        started_at,
        music_end_started_at: None,
        fadeout_started_at: Some(started_at),
        finished: None,
        failed: false,
        pre_start_abort: true,
        pre_start_abort_arrange: None,
        pre_start_abort_replay: false,
        completion: if has_completed_course_stage {
            PlayEndingCompletion::RetiredCourse
        } else {
            PlayEndingCompletion::Select
        },
        completion_remaining_ms: 0,
        result_settled_elapsed_at_finish_ms: None,
    }
}

pub(super) fn result_play_ending(
    started_at: Instant,
    failed: bool,
    finish_requested: bool,
    completion: PlayEndingCompletion,
) -> PlayEndingTransition {
    PlayEndingTransition {
        started_at,
        music_end_started_at: (!failed).then_some(started_at),
        fadeout_started_at: (!failed && finish_requested).then_some(started_at),
        finished: None,
        failed,
        pre_start_abort: false,
        pre_start_abort_arrange: None,
        pre_start_abort_replay: false,
        completion,
        completion_remaining_ms: 0,
        result_settled_elapsed_at_finish_ms: None,
    }
}

pub(super) fn practice_natural_finish_ending(started_at: Instant) -> PlayEndingTransition {
    PlayEndingTransition {
        started_at,
        music_end_started_at: Some(started_at),
        fadeout_started_at: None,
        finished: None,
        failed: false,
        pre_start_abort: false,
        pre_start_abort_arrange: None,
        pre_start_abort_replay: false,
        completion: PlayEndingCompletion::PracticeConfig,
        completion_remaining_ms: 0,
        result_settled_elapsed_at_finish_ms: None,
    }
}

pub(super) fn practice_requested_finish_ending(started_at: Instant) -> PlayEndingTransition {
    PlayEndingTransition {
        started_at,
        music_end_started_at: None,
        fadeout_started_at: Some(started_at),
        finished: None,
        failed: false,
        pre_start_abort: false,
        pre_start_abort_arrange: None,
        pre_start_abort_replay: false,
        completion: PlayEndingCompletion::PracticeConfig,
        completion_remaining_ms: 0,
        result_settled_elapsed_at_finish_ms: None,
    }
}

pub(super) fn practice_failed_ending(started_at: Instant) -> PlayEndingTransition {
    PlayEndingTransition {
        started_at,
        music_end_started_at: None,
        fadeout_started_at: None,
        finished: None,
        failed: true,
        pre_start_abort: false,
        pre_start_abort_arrange: None,
        pre_start_abort_replay: false,
        completion: PlayEndingCompletion::PracticeConfig,
        completion_remaining_ms: 0,
        result_settled_elapsed_at_finish_ms: None,
    }
}

pub(super) fn practice_leave_ending(started_at: Instant) -> PlayEndingTransition {
    PlayEndingTransition {
        started_at,
        music_end_started_at: None,
        fadeout_started_at: Some(started_at),
        finished: None,
        failed: false,
        pre_start_abort: false,
        pre_start_abort_arrange: None,
        pre_start_abort_replay: false,
        completion: PlayEndingCompletion::PracticeLeave,
        completion_remaining_ms: 0,
        result_settled_elapsed_at_finish_ms: None,
    }
}

/// リザルト画面終了フェードアウトの進行状態。
/// 通常はフェードアウト時間が経過したら、スキップ要求時は実アニメーションの
/// 最終フレームを1フレーム保持してから `action` を実行して画面を切り替える。
pub(super) struct ResultExit {
    pub(super) started_at: Instant,
    pub(super) action: ResultExitAction,
    pub(super) skip_requested: bool,
    pub(super) skip_final_frame_held: bool,
}

/// F10 で開始したフォルダ内 Autoplay の進行状態。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct AutoplayFolderSession {
    pub(super) chart_ids: Vec<i64>,
    pub(super) next_index: usize,
}

/// リザルト画面を抜けたあとに実行する遷移。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ResultExitAction {
    /// 選曲画面へ戻る。
    Leave,
    /// 直前と同じ譜面を、指定した arrange でもう一度プレイする。
    Retry(ResultRetryMode),
    /// レーンキー (Key1-4 / Key5 / Key7) 押下で開始した遷移。
    /// フェードアウト終了時の Key5/Key7 押下状態で、retry(arrange) か
    /// 選曲へ戻るかを決める (beatoraja の REPLAY_SAME / REPLAY_DIFFERENT / OK 相当)。
    HeldLanes,
    /// コース（段位）リザルトから、コース全体を同配置で再プレイする。
    RetryCourseSameArrange,
    /// コース（段位）リザルトから、Key5/Key7 の押下状態で arrange を決める。
    HeldCourseLanes,
    /// コース曲間の中間リザルトを閉じて、コースの次の曲を開始する。
    /// リトライは発生させず次譜面へ進むだけ (beatoraja の MusicResult コース分岐相当)。
    AdvanceCourse,
    /// コース途中落ちの単曲リザルトを閉じて、コース最終リザルトへ進む。
    FinishCourse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ResultRetryMode {
    SameArrange,
    DifferentArrange,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RetryPreloadKind {
    CachedChartWithFreshAudio,
    ReimportedChartWithFreshAudio,
}

#[cfg(test)]
pub(super) const SELECT_EXIT_HOLD_DURATION: Duration =
    Duration::from_millis(crate::config::profile_config::default_select_exit_hold_ms() as u64);
pub(super) const FALLBACK_RESULT_SCENE_DURATION: Duration = Duration::from_secs(10);
/// プレイ中の Start ボタンを「2回連続押し」と判定する間隔上限。
pub(super) const PLAY_START_DOUBLE_PRESS_WINDOW: Duration = Duration::from_millis(400);
/// リザルト退出時にプレイ残響(draining_audio)を絞り切るまでの上限時間。
/// スキンの終了アニメーション (`fadeout`) が長くても (例: Starseeker は 3000ms)、
/// 音声はこの時間内でフェードし切る。スキンの fadeout がこれより短ければそちらを優先。
pub(super) const RESULT_EXIT_AUDIO_FADE: Duration = Duration::from_millis(1_500);
pub(super) const AUDIO_DIAGNOSTICS_LOG_INTERVAL: Duration = Duration::from_secs(1);
/// beatoraja PreviewMusicProcessor fades select BGM over 10 * 15ms steps.
/// beatoraja MusicSelector waits this long after a song-bar change before preview starts.
pub(super) const SELECT_PREVIEW_START_DELAY: Duration = Duration::from_millis(400);
/// レーンカバー / LIFT を上下キーで動かす際のステップ幅。
pub(super) const LANE_COVER_STEP: f32 = 0.001;
/// アナログスクラッチの tick が途切れたとみなし、端数バッファを捨てるまでの時間 (ms)。
/// beatoraja の `getAnalogDiffAndReset(i, 200)` の tolerance に相当。
pub(super) const SELECT_ANALOG_SCROLL_TOLERANCE_MS: u64 = 200;
pub(super) const SKIN_RELOAD_REDRAW_PROFILE_THRESHOLD: Duration = Duration::from_millis(8);
/// GPU texture の登録を伴う完了結果は、通常描画を止めないよう少量ずつ処理する。
/// BGA worker 側も同じ数で backpressure を掛け、先行した `Queue::write_texture` が
/// GPU queue を埋め続けないようにする。
pub(super) const MAX_PENDING_BGA_TEXTURE_UPLOADS: usize = 2;
pub(super) const MAX_BGA_TEXTURE_RESULTS_PER_REDRAW: usize = 2;
pub(super) const MAX_SKIN_UPLOADS_PER_REDRAW: usize = 1;

pub(super) fn bounded_gpu_upload_channel<T>(capacity: usize) -> (mpsc::SyncSender<T>, Receiver<T>) {
    debug_assert!(capacity > 0);
    mpsc::sync_channel(capacity)
}

pub(super) struct PendingSkinResult {
    pub(super) generation: u64,
    pub(super) path: PathBuf,
    pub(super) kind: SkinKind,
    pub(super) queued_at: Instant,
    pub(super) decode_started_at: Instant,
    pub(super) decode_finished_at: Instant,
    pub(super) result: Result<DecodedSkin>,
}

/// upload worker が GPU アップロードまで終えた結果を main へ返すメッセージ。
/// `UploadedSkin` 内の `PreparedTexture` は `Send` なのでスレッド間で渡せる。
/// main は受信後、テクスチャを差し込んで `SkinContext` を組むだけ (軽量)。
pub(super) struct PendingUploadResult {
    pub(super) generation: u64,
    pub(super) path: PathBuf,
    pub(super) kind: SkinKind,
    pub(super) queued_at: Instant,
    pub(super) decode_started_at: Instant,
    pub(super) decode_finished_at: Instant,
    pub(super) upload_started_at: Instant,
    pub(super) upload_finished_at: Instant,
    pub(super) uploaded: Result<UploadedSkin>,
}

#[derive(Debug, Default, Clone, Copy)]
pub(super) struct SkinDrainStats {
    pub(super) received_count: usize,
    pub(super) applied_count: usize,
    pub(super) max_upload_wait_us: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum DeferredBoot {
    Chart {
        chart_id: i64,
        replay_slot: Option<u8>,
        skip_decide: bool,
        score_save_disabled: bool,
        start_time_us: Option<i64>,
        bms_random_seed: Option<u64>,
    },
    Practice {
        chart_id: i64,
        start_time_ms: Option<u32>,
        end_time_ms: Option<u32>,
    },
    /// `--boot-replay-file <PATH>`: リプレイファイル直接指定の再生。
    ReplayFile {
        path: String,
    },
    CourseReplay {
        course_id: i64,
    },
    Course {
        course_id: i64,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum AppViewState {
    Select,
    Decide,
    Play,
    Result,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AppSceneKind {
    Select,
    Decide,
    Play,
    Result,
}
