use crate::gameplay_runtime::{GameplayClient, RuntimeRenderConfig};
use anyhow::{Context, Result, bail};
use bmz_audio::backend::cpal::{
    CpalBackend, CpalCommandedOutputSource, CpalHostId, CpalOutputConfig, CpalOutputDiagnostics,
    CpalOutputSourceKind, CpalSharedOutput,
};
use bmz_audio::clock::AudioClock;
use bmz_audio::command::{AudioCommandQueueDiagnostics, AudioEngineHandle};
use bmz_audio::engine::AudioEngine;
use bmz_audio::loader::LoadedSampleReport;
use bmz_chart::model::BgaAssetId;
use bmz_core::time::TimeUs;
use bmz_gameplay::session::ReplaySeekCache;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::config::app_config::{
    AudioBackend, AudioBufferSizeMode, AudioConfig, AudioOutputMode, AudioSampleRateMode,
};
use crate::ln_policy::ChartLnProfile;
use crate::screens::play_finish::{FinishedPlaySession, PendingFinishedPlaySession};
use crate::screens::play_session::{AppliedArrange, PreparedPlaySession};
use crate::screens::play_snapshot::{BgaFrameCatalog, PlayRenderSnapshotCache};
use crate::screens::result_model::ResultGraphCollector;
use crate::select_options::{ResolvedTarget, TargetOption};
use crate::storage::score_db::ScoreKey;
use crate::video_bga::ActiveVideoBgaDecoder;
mod diagnostics;
pub use diagnostics::latency_json;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AudioOutputDiagnostics {
    pub timing: bmz_audio::backend::cpal::OutputTimingSummary,
    pub callback_count: u64,
    pub rendered_frames: u64,
    pub timeline_catch_up_count: u64,
    pub timeline_catch_up_frames: u64,
    pub stream_error_count: u64,
    pub processor_overload_count: u64,
    pub source_lock_miss_count: u64,
    pub engine_lock_miss_count: u64,
    pub engine_lock_miss_callback_count: u64,
    pub system_engine_lock_miss_count: u64,
    pub play_engine_lock_miss_count: u64,
    pub draining_engine_lock_miss_count: u64,
    pub other_engine_lock_miss_count: u64,
    pub clipped_sample_count: u64,
    pub peak_abs: f32,
    pub max_callback_ns: u64,
    pub command_submitted_count: u64,
    pub command_dropped_count: u64,
    pub command_drained_count: u64,
    pub command_coalesced_count: u64,
    pub command_drain_lock_miss_count: u64,
    pub command_engine_lock_miss_count: u64,
    pub command_queue_max_depth: u64,
    /// Sum of the current sources' cumulative late frames.
    pub scheduling_late_frames: u64,
    /// Peak late distance since the previous collect, across current and
    /// retired sources.
    pub scheduling_max_late_frames: u64,
}

impl AudioOutputDiagnostics {
    pub fn from_cpal(snapshot: CpalOutputDiagnostics) -> Self {
        Self {
            timing: snapshot.timing,
            callback_count: snapshot.callback_count,
            rendered_frames: snapshot.rendered_frames,
            timeline_catch_up_count: snapshot.timeline_catch_up_count,
            timeline_catch_up_frames: snapshot.timeline_catch_up_frames,
            stream_error_count: snapshot.stream_error_count,
            processor_overload_count: snapshot.processor_overload_count,
            source_lock_miss_count: snapshot.source_lock_miss_count,
            engine_lock_miss_count: snapshot.engine_lock_miss_count,
            engine_lock_miss_callback_count: snapshot.engine_lock_miss_callback_count,
            system_engine_lock_miss_count: snapshot.system_engine_lock_miss_count,
            play_engine_lock_miss_count: snapshot.play_engine_lock_miss_count,
            draining_engine_lock_miss_count: snapshot.draining_engine_lock_miss_count,
            other_engine_lock_miss_count: snapshot.other_engine_lock_miss_count,
            clipped_sample_count: snapshot.clipped_sample_count,
            peak_abs: snapshot.peak_abs,
            max_callback_ns: snapshot.max_callback_ns,
            ..Default::default()
        }
    }

    pub fn add_command_queue(&mut self, diagnostics: AudioCommandQueueDiagnostics) {
        self.command_submitted_count =
            self.command_submitted_count.saturating_add(diagnostics.submitted);
        self.command_dropped_count = self.command_dropped_count.saturating_add(diagnostics.dropped);
        self.command_drained_count = self.command_drained_count.saturating_add(diagnostics.drained);
        self.command_coalesced_count =
            self.command_coalesced_count.saturating_add(diagnostics.coalesced);
        self.command_drain_lock_miss_count =
            self.command_drain_lock_miss_count.saturating_add(diagnostics.drain_lock_misses);
        self.command_engine_lock_miss_count =
            self.command_engine_lock_miss_count.saturating_add(diagnostics.engine_lock_misses);
        self.command_queue_max_depth = self.command_queue_max_depth.max(diagnostics.max_depth);
        self.scheduling_late_frames =
            self.scheduling_late_frames.saturating_add(diagnostics.scheduling_late_frames);
        self.scheduling_max_late_frames =
            self.scheduling_max_late_frames.max(diagnostics.scheduling_max_late_frames);
    }
}

pub struct AppAudioOutput {
    pub engine: AudioEngineHandle,
    runtime: AudioRuntime,
    source: CpalCommandedOutputSource,
}

#[derive(Clone)]
pub struct AudioRuntime {
    output: CpalSharedOutput,
    applied_mixer: std::rc::Rc<std::cell::Cell<bmz_core::audio_mixer::MixerSettings>>,
    config: AudioConfig,
    /// Folded into the next [`Self::take_diagnostics`].
    retired_late_schedule: RetiredLateSchedule,
}

pub struct RunningPlaySession {
    pub(crate) ir_privacy: crate::ir::folder_privacy::PlayIrPrivacy,
    pub(crate) assist_options: crate::config::profile_config::AssistOptionConfig,
    pub gameplay: GameplayClient,
    replay_seek_cache: ReplaySeekCache,
    pub(crate) seek_chart_index: Option<Arc<bmz_gameplay::judge::engine::ChartIndex>>,
    /// The chart before any runtime branch changes its timing or sound slices.
    pub(crate) seek_chart: Arc<bmz_chart::model::PlayableChart>,
    pub(crate) seek_best_lamp: u8,
    pub(crate) seek_options: Option<Box<crate::screens::play_session::PlaySessionOptions>>,
    pub skin_attempt: bmz_render::snapshot::SkinAttemptState,
    pub source_ln_profile: ChartLnProfile,
    /// Duration recorded in `library.db` when this play was preloaded.
    pub chart_length_ms: u64,
    /// Frozen hardware-clock duration from chart time zero to the first terminal state.
    pub play_duration_ms: Option<u64>,
    pub audio: AppAudioOutput,
    seek_samples: bmz_audio::sample::SampleBank,
    chart_audio: (bmz_core::freq::FreqAudioMode, u16),
    pub sample_report: Vec<LoadedSampleReport>,
    pub finished: Option<FinishedPlaySession>,
    pub pending_finished: Option<PendingFinishedPlaySession>,
    pub finish_error: Option<String>,
    pub result_graph: ResultGraphCollector,
    pub score_key: ScoreKey,
    /// プレイ開始時に DB から取得したベスト EX スコア。未取得なら None。
    pub best_ex_score: Option<u32>,
    /// プレイ開始時に DB から取得した beatoraja 互換 ghost。
    pub best_ghost: Option<Vec<u8>>,
    /// スコアグラフが採用した EX SCORE と表示名。プレイ中に IR 取得で確定する場合がある。
    pub effective_target: Option<ResolvedTarget>,
    /// 実譜面と実スコアキーが確定してから EX 目標値を解決するための設定値。
    pub target_option: TargetOption,
    pub applied_arrange: AppliedArrange,
    pub practice_mode: bool,
    pub score_save_disabled: bool,
    pub playback_rate_percent: u16,
    pub bga_frames: BgaFrameCatalog,
    pub render_snapshot_cache: PlayRenderSnapshotCache,
    /// Keeps an archive chart's in-memory entries for video BGA opened during play.
    pub archive_resources: Option<Arc<bmz_song_resource::SongResourceSet>>,
    pub video_bga_decoders: HashMap<BgaAssetId, ActiveVideoBgaDecoder>,
    pub failed_video_bga: HashSet<BgaAssetId>,
    pub animated_bga: crate::animated_bga::AnimatedBgaState,
}

impl std::ops::Deref for RunningPlaySession {
    type Target = GameplayClient;
    fn deref(&self) -> &Self::Target {
        &self.gameplay
    }
}

impl std::ops::DerefMut for RunningPlaySession {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.gameplay
    }
}

impl AppAudioOutput {
    pub fn command_diagnostics(&self) -> AudioCommandQueueDiagnostics {
        self.engine.diagnostics()
    }

    /// Command-queue diagnostics with a per-interval scheduling-late maximum.
    pub fn take_command_diagnostics(&self) -> AudioCommandQueueDiagnostics {
        take_interval_command_diagnostics(&self.engine)
    }

    pub fn clock(&self) -> AudioClock {
        self.source.clock()
    }

    pub(crate) fn restore_clock(&mut self, clock: &AudioClock) {
        let now = std::time::Instant::now();
        let chart_time = clock.now_at(now);
        if clock.running {
            self.source.play_at(chart_time, now);
        } else {
            self.source.pause_at(chart_time);
        }
    }

    pub fn set_playback_rate_percent(&mut self, rate: u16) {
        if let Some(change) = self.source.set_playback_rate_percent(rate)
            && !self.engine.apply_playback_rate_change(change)
        {
            tracing::warn!(
                requested_rate_percent = change.new_rate_percent,
                "playback rate change was dropped by the audio command queue"
            );
            let _ = self.source.set_playback_rate_percent(change.old_rate_percent);
        }
    }

    pub fn pause(&mut self) -> Result<()> {
        self.source.pause();
        Ok(())
    }

    pub fn pause_playback_at(&mut self, chart_time: TimeUs) -> Result<()> {
        let at =
            self.source.clock().time_to_instant(chart_time).unwrap_or_else(std::time::Instant::now);
        if !self.engine.set_playback_paused_at(true, at) {
            bail!("playback pause was dropped by the audio command queue");
        }
        self.source.pause_at(chart_time);
        Ok(())
    }

    pub fn resume_playback(&mut self, chart_time: TimeUs) -> Result<()> {
        let at = std::time::Instant::now();
        if !self.engine.set_playback_paused_at(false, at) {
            bail!("playback resume was dropped by the audio command queue");
        }
        self.source.play_at(chart_time, at);
        Ok(())
    }

    pub fn play(&mut self, chart_zero_time: TimeUs) -> Result<()> {
        self.runtime.play().context("failed to start audio output stream")?;
        // A slow device costs some silence. Refusing to start would cost the play.
        if let Err(message) =
            self.runtime.output.wait_until_ready(std::time::Duration::from_secs(2))
        {
            tracing::warn!(message, "starting play without a confirmed audio callback");
        }
        self.source.play(chart_zero_time);
        Ok(())
    }

    pub fn mark_draining(&mut self) {
        self.source.set_kind(CpalOutputSourceKind::Draining);
        // Only Play enables the visualizer tap, once per frame while it exists.
        // A draining output is never drawn, so stop copying PCM in the callback.
        self.engine.spectrum().set_enabled(false);
    }
}

impl Drop for AppAudioOutput {
    fn drop(&mut self) {
        // Play / draining sources are replaced between diagnostics collects.
        // Keep their unreported interval peak for the next collect.
        self.runtime.retired_late_schedule.retire(&self.engine);
    }
}

/// Interval late-schedule peak of sources dropped before the next diagnostics
/// collect. Without it, a play source replaced mid-interval would lose its peak.
#[derive(Debug, Clone, Default)]
pub(crate) struct RetiredLateSchedule(Arc<AtomicU64>);

impl RetiredLateSchedule {
    pub(crate) fn retire(&self, engine: &AudioEngineHandle) {
        self.0.fetch_max(engine.take_scheduling_max_late_frames(), Ordering::Relaxed);
    }

    pub(crate) fn take(&self) -> u64 {
        self.0.swap(0, Ordering::Relaxed)
    }
}

/// Command-queue diagnostics whose late-schedule maximum covers only the
/// interval since the previous take. Cumulative counters stay unchanged.
pub(crate) fn take_interval_command_diagnostics(
    engine: &AudioEngineHandle,
) -> AudioCommandQueueDiagnostics {
    let scheduling_max_late_frames = engine.take_scheduling_max_late_frames();
    let mut diagnostics = engine.diagnostics();
    diagnostics.scheduling_max_late_frames = scheduling_max_late_frames;
    diagnostics
}

impl RunningPlaySession {
    pub fn start_gameplay_runtime(
        &mut self,
        effects: Option<crate::system_sound_manager::GameplaySoundOutput>,
        hispeed_transition_ms: u32,
    ) -> Result<()> {
        // Asset identity belongs to the immutable timeline. Texture readiness
        // and decoded video dimensions remain renderer-owned and may arrive later.
        let mut bga_frames = self.bga_frames.clone();
        for asset in &self.session.chart.bga_assets {
            bga_frames.entry(asset.id).or_insert_with(|| {
                if asset.kind == bmz_chart::model::BgaAssetKind::Video {
                    crate::screens::play_snapshot::display_video_bga_frame(asset.id, 1, 1)
                } else {
                    crate::screens::play_snapshot::display_bga_frame(asset.id, 1, 1)
                }
            });
        }
        let config = RuntimeRenderConfig {
            #[cfg(test)]
            probe: None,
            effects,
            hispeed_transition_ms,
            best_ex_score: self.best_ex_score,
            best_ghost: self.best_ghost.clone(),
            effective_target: self.effective_target.clone(),
            target: self.target_option.as_string(),
            applied_arrange: self.applied_arrange.clone(),
            source_ln_profile: self.source_ln_profile,
            skin_attempt: self.skin_attempt,
            score_key: self.score_key,
            practice_mode: self.practice_mode,
            score_save_disabled: self.score_save_disabled,
            bga_frames,
            cache: self.render_snapshot_cache.clone(),
        };
        self.gameplay.start(self.audio.engine.clone(), config)
    }

    fn sync_gameplay_clock(&mut self) {
        let clock = self.audio.clock();
        self.gameplay.edit(move |session| session.audio_clock = clock);
    }

    pub fn base_playback_rate_percent(&self) -> u16 {
        self.chart_audio.1
    }

    pub(crate) fn set_preplay_lamp_from_score(&mut self, lamp: u8) {
        self.seek_best_lamp = self.gameplay.configure_prepared(|session| {
            if session.replay_player.as_ref().is_none_or(|replay| replay.kaleid.is_none()) {
                session.conditional.best_lamp = lamp;
            }
            session.conditional.best_lamp
        });
    }

    pub(crate) fn stretch_pcm_release(&self) -> Option<bmz_audio::sample::StretchPcmRelease> {
        self.seek_samples.stretch_pcm_release()
    }

    pub fn set_playback_rate_percent(&mut self, rate: u16) {
        self.audio.set_playback_rate_percent(rate);
        self.sync_gameplay_clock();
        self.playback_rate_percent = self.audio.clock().playback_rate_percent();
    }

    pub fn start(&mut self, chart_zero_time: TimeUs) -> Result<()> {
        self.audio.play(chart_zero_time)?;
        self.sync_gameplay_clock();
        Ok(())
    }

    pub fn start_viewer_seek(
        &mut self,
        chart_zero_time: TimeUs,
        remain_paused: bool,
        audio_marker: Option<Arc<std::sync::OnceLock<std::time::Instant>>>,
    ) -> Result<usize> {
        let cache = &mut self.replay_seek_cache;
        self.gameplay.configure_prepared(|session| cache.prepare(session, chart_zero_time));
        self.start(chart_zero_time)?;
        if remain_paused {
            self.audio.source.pause_at(chart_zero_time);
            self.sync_gameplay_clock();
        }
        let bgm_volume = self.session.audio_mix.bgm_gain();
        let samples = &self.seek_samples;
        let (mode, base) = self.chart_audio;
        let carryover = self.gameplay.configure_prepared(|session| {
            let (scheduler, carryover) =
                session.bgm_after_seek(chart_zero_time, bgm_volume, |sound, elapsed| {
                    samples.seek_offset(sound, elapsed, mode, base)
                });
            session.bgm_scheduler = scheduler;
            session.clear_bgm_seek_history();
            carryover
        });
        let carryover_count = carryover.len();
        let replaced = if remain_paused {
            self.audio.engine.replace_playback_paused(carryover)
        } else {
            self.audio.engine.replace_playback_observed(carryover, audio_marker)
        };
        if !replaced {
            bail!(
                "viewer seek audio replacement was dropped ({carryover_count} carry-over voices)"
            );
        }
        Ok(carryover_count)
    }

    pub fn pause_viewer_playback(&mut self, chart_time: TimeUs) -> Result<()> {
        self.audio.pause_playback_at(chart_time)?;
        self.sync_gameplay_clock();
        Ok(())
    }

    pub fn resume_viewer_playback(&mut self) -> Result<()> {
        // The render observation may still contain the running clock while Viewer is
        // paused and no longer polls the worker. Resume from the source's frozen clock.
        let chart_time = self.audio.clock().now();
        self.audio.resume_playback(chart_time)?;
        self.sync_gameplay_clock();
        Ok(())
    }

    pub fn pause_audio(&mut self) -> Result<()> {
        self.audio.pause()?;
        self.sync_gameplay_clock();
        Ok(())
    }

    pub(crate) fn audio_elapsed_ms(&self) -> u64 {
        (self.audio.clock().elapsed_since(TimeUs(0)).0.max(0) / 1_000) as u64
    }

    pub fn finish_play_duration_ms(&mut self) -> u64 {
        if let Some(duration_ms) = self.play_duration_ms {
            return duration_ms;
        }

        let duration_ms = self
            .gameplay
            .result
            .as_ref()
            .map_or_else(|| self.audio_elapsed_ms(), |result| result.play_duration_ms);
        self.play_duration_ms = Some(duration_ms);
        duration_ms
    }
}

impl AudioRuntime {
    #[cfg(all(test, any(target_os = "linux", target_os = "windows")))]
    pub(crate) fn applied_mixer(&self) -> bmz_core::audio_mixer::MixerSettings {
        self.applied_mixer.get()
    }

    pub fn set_mixer(&self, settings: bmz_core::audio_mixer::MixerSettings) {
        if self.applied_mixer.replace(settings) != settings {
            self.output.set_mixer(settings);
        }
    }

    pub fn open(config: &AudioConfig) -> Result<Self> {
        let output_config = cpal_output_config(config)?;
        let output = CpalBackend::open_shared(output_config)
            .context("failed to open audio output stream")?;
        Ok(Self {
            output,
            applied_mixer: Default::default(),
            config: config.clone(),
            retired_late_schedule: RetiredLateSchedule::default(),
        })
    }

    pub fn play(&self) -> Result<()> {
        self.output.play().context("failed to start audio output stream")
    }

    pub fn config(&self) -> &AudioConfig {
        &self.config
    }

    pub fn sample_rate(&self) -> u32 {
        self.output.sample_rate()
    }

    pub fn uses_pulseaudio_host(&self) -> bool {
        self.output.uses_pulseaudio_host()
    }

    pub fn take_diagnostics(&self) -> AudioOutputDiagnostics {
        let mut diagnostics = AudioOutputDiagnostics::from_cpal(self.output.take_diagnostics());
        diagnostics.scheduling_max_late_frames = self.retired_late_schedule.take();
        diagnostics
    }
    pub fn stream_info(&self) -> &bmz_audio::backend::cpal::CpalStreamInfo {
        self.output.stream_info()
    }

    /// 音声 callback から退避した source を app thread で破棄する。
    pub fn reap_retired_sources(&self) {
        self.output.reap_retired_sources();
    }

    fn add_commanded_source(
        &self,
        handle: AudioEngineHandle,
        kind: CpalOutputSourceKind,
    ) -> CpalCommandedOutputSource {
        self.output.add_commanded_source_with_kind(handle, kind)
    }
}

pub fn open_app_audio_output(runtime: &AudioRuntime, engine: AudioEngine) -> AppAudioOutput {
    let engine = AudioEngineHandle::new(engine);
    let source = runtime.add_commanded_source(engine.clone(), CpalOutputSourceKind::Play);
    AppAudioOutput { engine, runtime: runtime.clone(), source }
}

/// アプリ全体で常時 ON のシステム SE / BGM 出力。
///
/// プレイセッションの [`AppAudioOutput`] と同じ shared cpal stream に source
/// として登録される。ASIO のようにデバイス側で複数 stream を開けない環境でも、
/// BMZ 側で system / preview / play 音を 1 本に mix する。
pub struct SystemAudio {
    engine: AudioEngineHandle,
    _runtime: AudioRuntime,
    _source: CpalCommandedOutputSource,
}

impl SystemAudio {
    pub fn command_diagnostics(&self) -> AudioCommandQueueDiagnostics {
        self.engine.diagnostics()
    }

    /// Command-queue diagnostics with a per-interval scheduling-late maximum.
    pub fn take_command_diagnostics(&self) -> AudioCommandQueueDiagnostics {
        take_interval_command_diagnostics(&self.engine)
    }

    /// クロックを開始してストリームを走らせ、`play_now` / `stop_sound` を即座に
    /// 反映できる状態にする。`chart_zero_time` 引数はシステム音のスケジューリング
    /// (`start_frame = 0`)には影響しないため `TimeUs(0)` 固定で良い。
    pub fn open(runtime: &AudioRuntime) -> Self {
        let engine = AudioEngineHandle::new(AudioEngine::default());
        Self::with_engine(runtime, engine)
    }

    /// 既存のシステムエンジンを別の `AudioRuntime`(新しい cpal ストリーム)へ
    /// 載せ替える。設定変更時に音声出力を開き直しても、`SystemSoundManager`
    /// や `SelectChartPreview` が共有している command handle をそのまま使い続けられる。
    pub fn reattach(runtime: &AudioRuntime, engine: AudioEngineHandle) -> Self {
        Self::with_engine(runtime, engine)
    }

    fn with_engine(runtime: &AudioRuntime, engine: AudioEngineHandle) -> Self {
        let mut source = runtime.add_commanded_source(engine.clone(), CpalOutputSourceKind::System);
        source.play(TimeUs(0));
        Self { engine, _runtime: runtime.clone(), _source: source }
    }

    pub fn engine(&self) -> AudioEngineHandle {
        self.engine.clone()
    }
}

pub fn open_prepared_play_audio(
    runtime: &AudioRuntime,
    prepared: PreparedPlaySession,
    score_key: ScoreKey,
) -> Result<RunningPlaySession> {
    AudioEngine::validate_output_sample_rate(runtime.sample_rate())
        .context("unsupported play output sample rate")?;
    let seek_samples = prepared.audio.samples.clone();
    let chart_audio = prepared.audio.chart_audio_settings();
    let mut audio = open_app_audio_output(runtime, prepared.audio);
    audio.set_playback_rate_percent(prepared.playback_rate_percent);
    let mut session = prepared.session;
    let seek_chart_index = session.judge.chart_index().cloned();
    let seek_chart = Arc::clone(&session.chart);
    let seek_best_lamp = session.conditional.best_lamp;
    session.audio_clock = audio.clock();
    let effective_target = ResolvedTarget::for_prepared_chart(
        prepared.resolved_target.as_ref(),
        prepared.target_option,
        session.scored_total_notes,
    );

    Ok(RunningPlaySession {
        replay_seek_cache: ReplaySeekCache::default(),
        assist_options: prepared.assist_options,
        render_snapshot_cache: prepared.render_snapshot_cache,
        archive_resources: prepared.archive_resources,
        ir_privacy: crate::ir::folder_privacy::PlayIrPrivacy {
            source: prepared.ir_source,
            ..Default::default()
        },
        gameplay: GameplayClient::new(session),
        seek_chart_index,
        seek_chart,
        seek_best_lamp,
        seek_options: prepared.seek_options,
        skin_attempt: prepared.skin_attempt,
        source_ln_profile: prepared.source_ln_profile,
        chart_length_ms: prepared.chart_length_ms,
        play_duration_ms: None,
        audio,
        seek_samples,
        chart_audio,
        sample_report: prepared.sample_report,
        finished: None,
        pending_finished: None,
        finish_error: None,
        result_graph: ResultGraphCollector::default(),
        score_key,
        best_ex_score: None,
        best_ghost: None,
        effective_target,
        target_option: prepared.target_option,
        applied_arrange: prepared.applied_arrange,
        practice_mode: prepared.practice_mode,
        score_save_disabled: prepared.score_save_disabled,
        playback_rate_percent: prepared.playback_rate_percent,
        bga_frames: BgaFrameCatalog::new(),
        video_bga_decoders: HashMap::new(),
        failed_video_bga: HashSet::new(),
        animated_bga: Default::default(),
    })
}

fn cpal_output_config(config: &AudioConfig) -> Result<CpalOutputConfig> {
    let host = cpal_host_for_backend(&config.backend)?;
    let output_device_name = cpal_output_device_name(config);
    let sample_rate = cpal_sample_rate(config);
    let buffer_size = cpal_buffer_size(config);
    // 出力モードは WASAPI 専用。バックエンドを切り替えても保存値は保持し、
    // ASIO などには渡さない。Windows の Auto は既定の WASAPI を使う。
    let uses_wasapi = matches!(host, Some(CpalHostId::Wasapi)) || (cfg!(windows) && host.is_none());
    let low_latency_shared = uses_wasapi && config.output_mode == AudioOutputMode::SharedLowLatency;
    let exclusive = uses_wasapi && config.output_mode == AudioOutputMode::Exclusive;
    // ペア番号(0=1-2ch, 1=3-4ch …)をインターリーブ先頭チャンネル位置へ変換する。
    let channel_offset = config.output_channel_pair.saturating_mul(2);

    Ok(CpalOutputConfig {
        host,
        output_device_name,
        sample_rate,
        buffer_size,
        low_latency_shared,
        exclusive,
        channel_offset,
    })
}

/// サンプルレートモードが `Fixed` のときだけ Hz を指定する。`Auto` は
/// ドライバ / OS 既定に任せるため `None`。
fn cpal_sample_rate(config: &AudioConfig) -> Option<u32> {
    match config.sample_rate_mode {
        AudioSampleRateMode::Fixed => Some(config.sample_rate),
        AudioSampleRateMode::Auto => None,
    }
}

/// バッファサイズモードが `Fixed` のときだけフレーム数を指定する。`Auto` は
/// デバイス既定に任せるため `None`。
fn cpal_buffer_size(config: &AudioConfig) -> Option<u32> {
    match config.buffer_size_mode {
        AudioBufferSizeMode::Fixed => Some(config.buffer_size),
        AudioBufferSizeMode::Auto => None,
    }
}

/// 設定 UI 用に、選択中バックエンドの出力デバイス名(ASIO ならドライバ名)を列挙する。
/// ホストが利用不可・列挙失敗なら空 Vec を返す。
pub fn list_output_devices(backend: &AudioBackend) -> Vec<String> {
    let Ok(host) = cpal_host_for_backend(backend) else {
        return Vec::new();
    };
    bmz_audio::backend::cpal::list_output_device_names(host)
}

/// 設定 UI に表示できる音声バックエンドを、現在の OS / feature 構成から返す。
///
/// `Auto` は cpal の既定ホストを使うため常に候補に含める。明示的なホストは
/// cpal が現在のビルドで提供している場合だけ表示する。
pub fn available_audio_backends() -> Vec<AudioBackend> {
    [
        AudioBackend::Auto,
        AudioBackend::Wasapi,
        AudioBackend::Asio,
        AudioBackend::CoreAudio,
        AudioBackend::CoreAudioIoProc,
        AudioBackend::Alsa,
        AudioBackend::Pulse,
        AudioBackend::PipeWire,
    ]
    .into_iter()
    .filter(|backend| *backend == AudioBackend::Auto || cpal_host_for_backend(backend).is_ok())
    .collect()
}

fn cpal_host_for_backend(backend: &AudioBackend) -> Result<Option<CpalHostId>> {
    match backend {
        AudioBackend::Auto => Ok(None),
        AudioBackend::Wasapi => cpal_host_for_platform(CpalHostId::Wasapi, "WASAPI"),
        AudioBackend::Asio => cpal_asio_host(),
        AudioBackend::CoreAudio => cpal_host_for_platform(CpalHostId::CoreAudio, "Core Audio"),
        AudioBackend::CoreAudioIoProc => {
            cpal_host_for_platform(CpalHostId::CoreAudioIoProc, "Core Audio IOProc")
        }
        AudioBackend::Alsa => cpal_host_for_platform(CpalHostId::Alsa, "ALSA"),
        AudioBackend::Pulse => cpal_host_for_platform(CpalHostId::Pulse, "PulseAudio"),
        AudioBackend::PipeWire => cpal_host_for_platform(CpalHostId::PipeWire, "PipeWire"),
    }
}

fn cpal_output_device_name(config: &AudioConfig) -> Option<String> {
    if matches!(config.backend, AudioBackend::Asio) && !config.asio_driver.trim().is_empty() {
        Some(config.asio_driver.trim().to_string())
    } else if !config.output_device.trim().is_empty() {
        Some(config.output_device.trim().to_string())
    } else {
        None
    }
}

fn cpal_host_for_platform(host: CpalHostId, label: &str) -> Result<Option<CpalHostId>> {
    if bmz_audio::backend::cpal::is_host_supported(host) {
        Ok(Some(host))
    } else {
        bail!("{label} audio backend is not available on this platform")
    }
}

#[cfg(all(windows, feature = "asio"))]
fn cpal_asio_host() -> Result<Option<CpalHostId>> {
    Ok(Some(CpalHostId::Asio))
}

#[cfg(not(all(windows, feature = "asio")))]
fn cpal_asio_host() -> Result<Option<CpalHostId>> {
    bail!("ASIO audio backend requires building bmz-player on Windows with the `asio` feature")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::app_config::AppConfig;

    #[test]
    fn linux_hosts_follow_compiled_features_without_changing_defaults() {
        let available = available_audio_backends();
        assert_eq!(
            available.contains(&AudioBackend::PipeWire),
            cfg!(all(
                any(
                    target_os = "linux",
                    target_os = "freebsd",
                    target_os = "dragonfly",
                    target_os = "netbsd"
                ),
                feature = "pipewire"
            ))
        );
        #[cfg(target_os = "linux")]
        {
            assert!(available.contains(&AudioBackend::Alsa));
            assert_eq!(available.contains(&AudioBackend::Pulse), cfg!(feature = "pulseaudio"));
            assert_eq!(AppConfig::default().audio.backend, AudioBackend::Auto);
            assert_eq!(AppConfig::default().audio.buffer_size, 256);
        }
    }

    #[test]
    #[ignore = "opens the default audio output device"]
    fn mixer_accepts_updates_on_running_output() {
        use bmz_core::audio_mixer::{Bus, Effect, MixerSettings, Slot};
        let runtime = AudioRuntime::open(&AppConfig::default().audio).unwrap();
        let mut settings = MixerSettings { eq_enabled: true, gains: [3; 7], ..Default::default() };
        settings.slots[0] =
            Slot { enabled: true, effect: Effect::Delay, target: Bus::Key, ..Default::default() };
        runtime.set_mixer(settings);
        runtime.play().unwrap();
        runtime.output.wait_until_ready(std::time::Duration::from_secs(2)).unwrap();
        runtime.set_mixer(MixerSettings::default());
    }

    #[test]
    #[ignore = "opens the default audio output device"]
    fn draining_play_audio_stops_the_spectrum_tap() {
        let runtime = AudioRuntime::open(&AppConfig::default().audio).unwrap();
        let mut audio = open_app_audio_output(&runtime, AudioEngine::new(runtime.sample_rate()));
        // Play enables the tap only while it exists; nothing disables it after Play.
        audio.engine.spectrum().set_enabled(true);
        audio.mark_draining();
        assert!(!audio.engine.spectrum().is_enabled());
    }

    #[test]
    fn default_audio_config_can_use_cpal_default_output() {
        let config = AppConfig::default();

        let output = cpal_output_config(&config.audio).unwrap();

        assert_eq!(output.host, None);
        assert_eq!(output.output_device_name, None);
        // 既定はサンプルレート Auto なので cpal へはレート未指定で渡す。
        assert_eq!(output.sample_rate, None);
    }

    #[test]
    fn auto_sample_rate_mode_leaves_driver_default() {
        let mut config = AppConfig::default().audio;
        config.sample_rate_mode = AudioSampleRateMode::Auto;
        config.sample_rate = 96_000;

        let output = cpal_output_config(&config).unwrap();

        assert_eq!(output.sample_rate, None);
    }

    #[test]
    fn fixed_sample_rate_mode_passes_requested_hz() {
        let mut config = AppConfig::default().audio;
        config.sample_rate_mode = AudioSampleRateMode::Fixed;
        config.sample_rate = 96_000;

        let output = cpal_output_config(&config).unwrap();

        assert_eq!(output.sample_rate, Some(96_000));
    }

    #[test]
    fn named_output_device_is_passed_to_cpal_config() {
        let mut config = AppConfig::default().audio;
        config.output_device = "External DAC".to_string();

        let output = cpal_output_config(&config).unwrap();

        assert_eq!(output.output_device_name.as_deref(), Some("External DAC"));
    }

    #[test]
    fn asio_driver_is_used_as_asio_device_name() {
        let mut config = AppConfig::default().audio;
        config.backend = AudioBackend::Asio;
        config.output_device = "External DAC".to_string();
        config.asio_driver = "ASIO Driver".to_string();

        let output = cpal_output_config(&config);

        #[cfg(all(windows, feature = "asio"))]
        {
            let output = output.unwrap();
            assert_eq!(output.host, Some(CpalHostId::Asio));
            assert_eq!(output.output_device_name.as_deref(), Some("ASIO Driver"));
        }

        #[cfg(not(all(windows, feature = "asio")))]
        assert!(output.is_err());
    }

    #[test]
    fn fixed_buffer_size_mode_passes_frame_count() {
        let mut config = AppConfig::default().audio;
        config.buffer_size_mode = AudioBufferSizeMode::Fixed;
        for frames in [16, 32, 96] {
            config.buffer_size = frames;
            let output = cpal_output_config(&config).unwrap();
            assert_eq!(output.buffer_size, Some(frames));
        }
    }

    #[test]
    fn ioproc_choice_requires_macos_and_its_feature() {
        let available = cfg!(all(target_os = "macos", feature = "experimental-coreaudio-ioproc"));
        assert_eq!(available_audio_backends().contains(&AudioBackend::CoreAudioIoProc), available);
        let mut config = AppConfig::default().audio;
        config.backend = AudioBackend::CoreAudioIoProc;
        assert_eq!(cpal_output_config(&config).is_ok(), available);
    }

    #[test]
    fn auto_buffer_size_mode_leaves_device_default() {
        let mut config = AppConfig::default().audio;
        config.buffer_size_mode = AudioBufferSizeMode::Auto;
        config.buffer_size = 96;

        let output = cpal_output_config(&config).unwrap();

        assert_eq!(output.buffer_size, None);
    }

    #[test]
    fn low_latency_shared_mode_is_passed_to_cpal_config() {
        let mut config = AppConfig::default().audio;
        config.output_mode = AudioOutputMode::SharedLowLatency;

        let output = cpal_output_config(&config).unwrap();

        assert_eq!(output.low_latency_shared, cfg!(windows));
        assert!(!output.exclusive);
    }

    #[test]
    fn exclusive_mode_is_passed_to_native_wasapi_config() {
        let mut config = AppConfig::default().audio;
        config.output_mode = AudioOutputMode::Exclusive;

        let output = cpal_output_config(&config).unwrap();

        assert!(!output.low_latency_shared);
        assert_eq!(output.exclusive, cfg!(windows));
    }

    #[cfg(all(windows, feature = "asio"))]
    #[test]
    fn switching_from_wasapi_to_asio_ignores_and_preserves_wasapi_output_mode() {
        let mut config = AppConfig::default().audio;
        config.asio_driver = "ASIO4ALL v2".to_string();
        for mode in [AudioOutputMode::SharedLowLatency, AudioOutputMode::Exclusive] {
            config.backend = AudioBackend::Wasapi;
            config.output_mode = mode.clone();
            let wasapi = cpal_output_config(&config).unwrap();
            assert_eq!(wasapi.low_latency_shared, mode == AudioOutputMode::SharedLowLatency);
            assert_eq!(wasapi.exclusive, mode == AudioOutputMode::Exclusive);

            config.backend = AudioBackend::Asio;
            let asio = cpal_output_config(&config).unwrap();
            assert_eq!(asio.host, Some(CpalHostId::Asio));
            assert_eq!(asio.output_device_name.as_deref(), Some("ASIO4ALL v2"));
            assert!(!asio.low_latency_shared);
            assert!(!asio.exclusive);
            assert_eq!(config.output_mode, mode);

            config.backend = AudioBackend::Wasapi;
            let restored = cpal_output_config(&config).unwrap();
            assert_eq!(restored.low_latency_shared, wasapi.low_latency_shared);
            assert_eq!(restored.exclusive, wasapi.exclusive);
        }
    }
}
