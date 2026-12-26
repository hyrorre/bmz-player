use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, TryLockError, Weak};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use bmz_audio_contract::PlaybackAudioSink;
use bmz_core::ids::{NoteId, SoundId};

use crate::engine::AudioEngine;
use crate::queue::{AudioScheduler, ScheduledSound};
use crate::sample::{DecodedSample, SampleBank};

pub const DEFAULT_AUDIO_COMMAND_QUEUE_CAPACITY: usize = 8_192;

/// コマンド drop 警告の最小間隔。キューが詰まりっぱなしのときに
/// フレーム毎の warn でログを溢れさせないための rate limit。
const DROP_WARN_INTERVAL_MS: u64 = 1_000;

#[derive(Debug)]
pub enum AudioEngineCommand {
    InsertSample {
        id: SoundId,
        sample: DecodedSample,
    },
    ReserveSampleSlot {
        id: SoundId,
    },
    /// Sharing the PCM lets a playing voice switch between equal-length sources
    /// without copying audio, restarting, or changing its fade and playback watch.
    InsertPreparedSample {
        id: SoundId,
        sample: Arc<DecodedSample>,
    },
    Schedule(ScheduledSound),
    ScheduleAll(Vec<ScheduledSound>),
    ClearPlayback,
    MarkPlaybackReplaced(Arc<OnceLock<Instant>>),
    SetPlaybackPaused {
        paused: bool,
        at: std::time::Instant,
    },
    StopSound {
        id: SoundId,
    },
    StopSoundWithFadeOut {
        id: SoundId,
        fade_out_frames: u32,
    },
    SetMasterGain {
        gain: f32,
    },
    ApplyPlaybackRateChange {
        change: crate::clock::PlaybackRateChange,
    },
    SetSoundVolume {
        id: SoundId,
        volume: f32,
    },
    SetNoteVolume {
        id: NoteId,
        volume: f32,
    },
    PlayNow {
        sound_id: SoundId,
        volume: f32,
        loop_playback: bool,
    },
    PlayNowWithFadeIn {
        sound_id: SoundId,
        volume: f32,
        loop_playback: bool,
        fade_in_frames: u32,
    },
    PlayNowWithFadeInAndFadeOut {
        sound_id: SoundId,
        volume: f32,
        loop_playback: bool,
        fade_in_frames: u32,
        fade_out_frames: u32,
    },
    WatchSound {
        sound_id: SoundId,
        marker: Arc<()>,
    },
}

/// Playback observation that can be read without locking the audio engine.
#[derive(Debug)]
pub struct SoundPlaybackWatch(Weak<()>);

impl SoundPlaybackWatch {
    pub fn is_finished(&self) -> bool {
        self.0.strong_count() == 0
    }
}

impl AudioEngineCommand {
    /// Append this after the play command in the same batch. The watch stays
    /// live while the batch is queued and until the sound drains, is stopped,
    /// or is replaced by a newer watch in the same engine.
    pub fn watch_sound(sound_id: SoundId) -> (Self, SoundPlaybackWatch) {
        let marker = Arc::new(());
        let watch = SoundPlaybackWatch(Arc::downgrade(&marker));
        (Self::WatchSound { sound_id, marker }, watch)
    }

    pub fn apply(self, engine: &mut AudioEngine, output_frame: u64) {
        match self {
            Self::InsertSample { id, sample } => engine.insert_sample(id, sample),
            Self::ReserveSampleSlot { id } => engine.reserve_sample_slot(id),
            Self::InsertPreparedSample { id, sample } => {
                // A command can outlive the output it was prepared for. Preserve
                // source-frame cursors and never resample a whole file in the callback.
                if let Some(previous) = engine.samples.get(id)
                    && previous.sample_rate() != sample.sample_rate
                    && previous.sample_rate() != 0
                {
                    // The next sound set can reuse an ID before its old SE has ended.
                    let ratio = f64::from(sample.sample_rate) / f64::from(previous.sample_rate());
                    for voice in &mut engine.mixer.voices {
                        if voice.sound.sound_id == id {
                            voice.sample_position *= ratio;
                        }
                    }
                }
                let frames = sample.frame_count();
                engine.insert_shared_sample_region(id, sample, 0, frames);
            }
            Self::Schedule(sound) => engine.schedule(sound),
            Self::ScheduleAll(sounds) => engine.schedule_all(sounds),
            Self::ClearPlayback => engine.clear_playback(),
            Self::MarkPlaybackReplaced(marker) => {
                let _ = marker.set(Instant::now());
            }
            Self::SetPlaybackPaused { paused, at } => {
                engine.set_playback_paused_at(paused, output_frame, at);
            }
            Self::StopSound { id } => engine.stop_sound(id),
            Self::StopSoundWithFadeOut { id, fade_out_frames } => {
                engine.stop_sound_with_fade_out(id, fade_out_frames);
            }
            Self::SetMasterGain { gain } => engine.set_master_gain(gain),
            Self::ApplyPlaybackRateChange { change } => {
                engine.apply_playback_rate_change(change);
            }
            Self::SetSoundVolume { id, volume } => engine.set_sound_volume(id, volume),
            Self::SetNoteVolume { id, volume } => engine.set_note_volume(id, volume),
            Self::PlayNow { sound_id, volume, loop_playback } => {
                engine.play_now(sound_id, volume, loop_playback);
            }
            Self::PlayNowWithFadeIn { sound_id, volume, loop_playback, fade_in_frames } => {
                engine.play_now_with_fade_in(sound_id, volume, loop_playback, fade_in_frames);
            }
            Self::PlayNowWithFadeInAndFadeOut {
                sound_id,
                volume,
                loop_playback,
                fade_in_frames,
                fade_out_frames,
            } => {
                engine.play_now_with_fade_in_and_fade_out(
                    sound_id,
                    volume,
                    loop_playback,
                    fade_in_frames,
                    fade_out_frames,
                );
            }
            Self::WatchSound { sound_id, marker } => engine.watch_sound(sound_id, marker),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AudioCommandQueueDiagnostics {
    pub enqueue_to_apply_ns: bmz_core::latency::DistributionSummary,
    pub scheduled_sound_count: u64,
    pub scheduling_late_frames: u64,
    pub scheduling_max_late_frames: u64,
    pub submitted: u64,
    pub dropped: u64,
    pub drained: u64,
    pub coalesced: u64,
    pub drain_lock_misses: u64,
    pub engine_lock_misses: u64,
    pub max_depth: u64,
}

#[derive(Debug)]
struct AudioCommandQueueCounters {
    enqueue_to_apply_ns: bmz_core::latency::AtomicLatencyHistogram,
    scheduled_sound_count: AtomicU64,
    scheduling_late_frames: AtomicU64,
    scheduling_max_late_frames: AtomicU64,
    scheduling_interval_max_late_frames: AtomicU64,
    submitted: AtomicU64,
    dropped: AtomicU64,
    drained: AtomicU64,
    coalesced: AtomicU64,
    drain_lock_misses: AtomicU64,
    engine_lock_misses: AtomicU64,
    max_depth: AtomicU64,
}

impl Default for AudioCommandQueueCounters {
    fn default() -> Self {
        Self {
            enqueue_to_apply_ns: Default::default(),
            scheduled_sound_count: AtomicU64::new(0),
            scheduling_late_frames: AtomicU64::new(0),
            scheduling_max_late_frames: AtomicU64::new(0),
            scheduling_interval_max_late_frames: AtomicU64::new(0),
            submitted: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            drained: AtomicU64::new(0),
            coalesced: AtomicU64::new(0),
            drain_lock_misses: AtomicU64::new(0),
            engine_lock_misses: AtomicU64::new(0),
            max_depth: AtomicU64::new(0),
        }
    }
}

#[derive(Debug)]
struct QueuedCommand {
    enqueued: Option<std::time::Instant>,
    command: AudioEngineCommand,
    cancelled: Option<Arc<AtomicBool>>,
}

#[cfg(test)]
mod delivery_timing_tests {
    use super::*;
    #[test]
    fn command_age_is_observed_at_apply_without_changing_command() {
        let handle = AudioEngineHandle::new(AudioEngine::new(48_000));
        handle.inner.queue.lock().unwrap().push_back(QueuedCommand {
            enqueued: Some(std::time::Instant::now() - std::time::Duration::from_millis(1)),
            command: AudioEngineCommand::SetMasterGain { gain: 0.5 },
            cancelled: None,
        });
        handle.processor().apply_pending_commands_for_tests();
        let summary = handle.diagnostics().enqueue_to_apply_ns;
        assert_eq!(summary.count, 1);
        assert!(summary.max >= 1_000_000);
        assert_eq!(handle.diagnostics().drained, 1);
    }

    fn queue_immediate_sound(handle: &AudioEngineHandle, age: std::time::Duration) {
        handle.inner.queue.lock().unwrap().push_back(QueuedCommand {
            enqueued: Some(std::time::Instant::now() - age),
            command: AudioEngineCommand::Schedule(ScheduledSound::immediate(SoundId(1), 1.0, 0.0)),
            cancelled: None,
        });
    }

    #[test]
    fn immediate_sound_is_late_only_past_one_buffer_of_waiting() {
        let handle = AudioEngineHandle::new(AudioEngine::new(48_000));
        let mut processor = handle.processor();
        queue_immediate_sound(&handle, std::time::Duration::from_millis(10));
        processor.render_stereo(1_000, &mut vec![0.0; 48_000 * 2]);
        assert_eq!(handle.diagnostics().scheduling_late_frames, 0);
        queue_immediate_sound(&handle, std::time::Duration::from_millis(10));
        processor.render_stereo(50_000, &mut [0.0; 240 * 2]);
        assert!(handle.diagnostics().scheduling_late_frames >= 240);
    }
}
impl QueuedCommand {
    fn is_cancelled(&self) -> bool {
        self.cancelled.as_ref().is_some_and(|cancelled| cancelled.load(Ordering::Acquire))
    }
}

#[derive(Debug)]
struct AudioCommandQueueInner {
    queue: Mutex<VecDeque<QueuedCommand>>,
    capacity: usize,
    counters: AudioCommandQueueCounters,
    output_sample_rate: AtomicU32,
    chart_limiter_enabled: AtomicBool,
    idle: AtomicBool,
    playback_stopped: AtomicBool,
    last_drop_warn_ms: AtomicU64,
}

impl AudioCommandQueueInner {
    /// drop カウンタを進めつつ、rate limit 付きで警告ログを出す。
    /// silent drop のままだとキー音の欠落が診断できないため。
    fn note_dropped(&self, count: u64, reason: &'static str) {
        let dropped_total = self.counters.dropped.fetch_add(count, Ordering::Relaxed) + count;
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_millis() as u64)
            .unwrap_or(0);
        let last = self.last_drop_warn_ms.load(Ordering::Relaxed);
        if now_ms.saturating_sub(last) >= DROP_WARN_INTERVAL_MS
            && self
                .last_drop_warn_ms
                .compare_exchange(last, now_ms, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
        {
            tracing::warn!(dropped = count, dropped_total, reason, "audio engine command dropped");
        }
    }
}

#[derive(Debug, Clone)]
pub struct AudioEngineHandle {
    engine: Arc<Mutex<AudioEngine>>,
    spectrum: Arc<crate::spectrum::AudioSpectrum>,
    inner: Arc<AudioCommandQueueInner>,
    cancelled: Option<Arc<AtomicBool>>,
}

#[derive(Debug)]
pub struct CommandedAudioEngine {
    engine: Arc<Mutex<AudioEngine>>,
    inner: Arc<AudioCommandQueueInner>,
    command_scratch: Vec<QueuedCommand>,
}

impl AudioEngineHandle {
    /// Commands retain the play lifetime. Retirement rejects both queued commands
    /// and concurrent producers without waiting for gameplay or the callback.
    pub fn for_play(&self, cancelled: Arc<AtomicBool>) -> Self {
        Self {
            engine: self.engine.clone(),
            spectrum: self.spectrum.clone(),
            inner: self.inner.clone(),
            cancelled: Some(cancelled),
        }
    }
    pub fn new(engine: AudioEngine) -> Self {
        Self::with_capacity(engine, DEFAULT_AUDIO_COMMAND_QUEUE_CAPACITY)
    }

    pub fn with_capacity(mut engine: AudioEngine, capacity: usize) -> Self {
        // Allocate the ordinary playback working set before attaching a callback.
        // A whole command batch can become due in the same audio buffer.
        engine.queue.reserve(capacity.max(1));
        engine.mixer.voices.reserve(capacity.max(1));
        let output_sample_rate = engine.output_sample_rate();
        let chart_limiter_enabled = engine.chart_limiter_enabled();
        let idle = engine.is_idle();
        Self {
            spectrum: engine.spectrum().clone(),
            engine: Arc::new(Mutex::new(engine)),
            inner: Arc::new(AudioCommandQueueInner {
                queue: Mutex::new(VecDeque::with_capacity(capacity.max(1))),
                capacity: capacity.max(1),
                counters: AudioCommandQueueCounters::default(),
                output_sample_rate: AtomicU32::new(output_sample_rate),
                chart_limiter_enabled: AtomicBool::new(chart_limiter_enabled),
                idle: AtomicBool::new(idle),
                playback_stopped: AtomicBool::new(false),
                last_drop_warn_ms: AtomicU64::new(0),
            }),
            cancelled: None,
        }
    }

    pub fn processor(&self) -> CommandedAudioEngine {
        CommandedAudioEngine {
            engine: Arc::clone(&self.engine),
            inner: Arc::clone(&self.inner),
            command_scratch: Vec::with_capacity(self.inner.capacity),
        }
    }

    pub fn spectrum(&self) -> &Arc<crate::spectrum::AudioSpectrum> {
        &self.spectrum
    }

    pub fn output_sample_rate(&self) -> u32 {
        self.inner.output_sample_rate.load(Ordering::Relaxed)
    }

    /// The source owner controls the limiter even when the sound queue is full.
    /// A worker from a previous play must never overwrite a later setting.
    pub fn set_chart_limiter_enabled(&self, enabled: bool) {
        if self.cancelled.is_none() && !self.commands_cancelled() {
            self.inner.chart_limiter_enabled.store(enabled, Ordering::Relaxed);
        }
    }

    pub fn is_idle(&self) -> bool {
        self.inner.idle.load(Ordering::Relaxed)
    }

    /// Permanently stop this source's playback, retaining its decoded sample bank.
    /// This latch bypasses the bounded command queue and play cancellation: even
    /// a full/contended queue or a retired worker cannot lose the stop request.
    /// All clones reject later commands. A retry uses a new source/handle with
    /// the shared sample bank; never reuse a stopped source for a new play.
    pub fn stop_playback(&self) {
        self.inner.playback_stopped.store(true, Ordering::Release);
    }

    fn commands_cancelled(&self) -> bool {
        self.inner.playback_stopped.load(Ordering::Acquire)
            || self.cancelled.as_ref().is_some_and(|flag| flag.load(Ordering::Acquire))
    }

    pub fn diagnostics(&self) -> AudioCommandQueueDiagnostics {
        self.inner.diagnostics()
    }

    /// Read and reset the max late-schedule distance since the previous take.
    ///
    /// This uses a dedicated interval counter. [`Self::diagnostics`] keeps reporting the
    /// cumulative late frames and the lifetime maximum, so other readers never lose them
    /// when a reporter takes its interval maximum.
    pub fn take_scheduling_max_late_frames(&self) -> u64 {
        self.inner.counters.scheduling_interval_max_late_frames.swap(0, Ordering::Relaxed)
    }

    pub fn set_output_sample_rate(&self, rate: u32) {
        self.update_output_rate(|engine| engine.set_output_sample_rate(rate));
    }

    /// Keep the shared system bank and the voices' positions in source frames
    /// across device changes. The mixer handles the ratio until fresh PCM arrives.
    pub(crate) fn set_system_output_sample_rate(&self, rate: u32) {
        if AudioEngine::validate_output_sample_rate(rate).is_ok() {
            self.update_output_rate(|engine| engine.mixer.output_sample_rate = rate);
        }
    }

    fn update_output_rate(&self, update: impl FnOnce(&mut AudioEngine)) {
        let Ok(mut engine) = self.engine.lock() else {
            return;
        };
        update(&mut engine);
        self.inner.output_sample_rate.store(engine.output_sample_rate(), Ordering::Relaxed);
        self.inner.idle.store(engine.is_idle(), Ordering::Relaxed);
    }

    pub fn clone_sample_bank(&self) -> Option<(u32, SampleBank)> {
        let Ok(engine) = self.engine.try_lock() else {
            return None;
        };
        Some((engine.output_sample_rate(), engine.samples.clone()))
    }

    /// 現在の voice / schedule を破棄し、その直後にシーク位置の carry-over 音を
    /// 同じ command batch で登録して再開する。古い frame 基準の音が新しい再生へ漏れない。
    pub fn replace_playback(&self, sounds: Vec<ScheduledSound>) -> bool {
        self.replace_playback_observed(sounds, None)
    }

    /// Optionally records when the audio callback applies the replacement batch.
    pub fn replace_playback_observed(
        &self,
        sounds: Vec<ScheduledSound>,
        marker: Option<Arc<OnceLock<Instant>>>,
    ) -> bool {
        let mut commands =
            Vec::with_capacity(usize::from(!sounds.is_empty()) + usize::from(marker.is_some()) + 2);
        commands.push(AudioEngineCommand::SetPlaybackPaused {
            paused: false,
            at: std::time::Instant::now(),
        });
        commands.push(AudioEngineCommand::ClearPlayback);
        if !sounds.is_empty() {
            commands.push(AudioEngineCommand::ScheduleAll(sounds));
        }
        if let Some(marker) = marker {
            commands.push(AudioEngineCommand::MarkPlaybackReplaced(marker));
        }
        self.push_commands(commands)
    }

    /// 一時停止中のviewer seek用。既存のpause区間を閉じて再生内容を差し替え、
    /// 同じcallback frameを新しいpause開始点として設定する。
    pub fn replace_playback_paused(&self, sounds: Vec<ScheduledSound>) -> bool {
        let mut commands = Vec::with_capacity(usize::from(!sounds.is_empty()) + 3);
        commands.push(AudioEngineCommand::SetPlaybackPaused {
            paused: false,
            at: std::time::Instant::now(),
        });
        commands.push(AudioEngineCommand::ClearPlayback);
        if !sounds.is_empty() {
            commands.push(AudioEngineCommand::ScheduleAll(sounds));
        }
        commands.push(AudioEngineCommand::SetPlaybackPaused {
            paused: true,
            at: std::time::Instant::now(),
        });
        self.push_commands(commands)
    }

    pub fn push_command(&self, command: AudioEngineCommand) -> bool {
        self.push_command_or_return(command).is_ok()
    }

    pub fn push_commands(&self, commands: Vec<AudioEngineCommand>) -> bool {
        if commands.is_empty() {
            return true;
        }
        match self.inner.queue.lock() {
            Ok(mut queue) => {
                if self.commands_cancelled() {
                    return false;
                }
                let coalescible = count_coalescible_pending_commands(&queue, &commands);
                if queue.len().saturating_sub(coalescible).saturating_add(commands.len())
                    > self.inner.capacity
                {
                    self.inner.note_dropped(commands.len() as u64, "queue full");
                    return false;
                }
                let coalesced = coalesce_pending_commands(&mut queue, &commands);
                if coalesced != 0 {
                    self.inner.counters.coalesced.fetch_add(coalesced as u64, Ordering::Relaxed);
                }
                let command_count = commands.len() as u64;
                queue.extend(commands.into_iter().map(|command| QueuedCommand {
                    enqueued:
                        bmz_core::latency::diagnostics_enabled().then(std::time::Instant::now),
                    command,
                    cancelled: self.cancelled.clone(),
                }));
                self.inner.counters.submitted.fetch_add(command_count, Ordering::Relaxed);
                update_atomic_max(&self.inner.counters.max_depth, queue.len() as u64);
                true
            }
            Err(_) => {
                self.inner.note_dropped(commands.len() as u64, "queue lock poisoned");
                false
            }
        }
    }

    pub fn insert_sample(&self, id: SoundId, sample: DecodedSample) -> bool {
        self.push_command(AudioEngineCommand::InsertSample { id, sample })
    }

    pub fn reserve_sample_slot(&self, id: SoundId) -> bool {
        self.push_command(AudioEngineCommand::ReserveSampleSlot { id })
    }

    pub fn insert_prepared_sample(&self, id: SoundId, sample: DecodedSample) -> bool {
        self.push_command(self.prepared_sample_command(id, Arc::new(sample)))
    }

    /// Convert a new standalone sample before queueing playback. Swaps of
    /// equal-length waveforms use their shared source rate even after a reopen.
    pub fn prepared_sample_command(
        &self,
        id: SoundId,
        sample: Arc<DecodedSample>,
    ) -> AudioEngineCommand {
        AudioEngineCommand::InsertPreparedSample {
            id,
            sample: sample.at_sample_rate(self.output_sample_rate()),
        }
    }

    pub fn schedule_sound(&self, sound: ScheduledSound) -> bool {
        self.push_command(AudioEngineCommand::Schedule(sound))
    }

    pub fn schedule_all(&self, sounds: Vec<ScheduledSound>) -> bool {
        if sounds.is_empty() {
            return true;
        }
        self.push_command(AudioEngineCommand::ScheduleAll(sounds))
    }

    pub fn try_schedule_all(&self, sounds: Vec<ScheduledSound>) -> Result<(), Vec<ScheduledSound>> {
        if sounds.is_empty() {
            return Ok(());
        }
        match self.push_command_or_return(AudioEngineCommand::ScheduleAll(sounds)) {
            Ok(()) => Ok(()),
            Err(AudioEngineCommand::ScheduleAll(sounds)) => Err(sounds),
            Err(_) => unreachable!("schedule_all command returned a different command"),
        }
    }

    pub fn stop_sound(&self, id: SoundId) -> bool {
        self.push_command(AudioEngineCommand::StopSound { id })
    }

    pub fn stop_sound_with_fade_out(&self, id: SoundId, fade_out_frames: u32) -> bool {
        self.push_command(AudioEngineCommand::StopSoundWithFadeOut { id, fade_out_frames })
    }

    pub fn set_master_gain(&self, gain: f32) -> bool {
        self.push_command(AudioEngineCommand::SetMasterGain { gain })
    }

    pub fn set_playback_paused(&self, paused: bool) -> bool {
        self.set_playback_paused_at(paused, std::time::Instant::now())
    }

    pub fn set_playback_paused_at(&self, paused: bool, at: std::time::Instant) -> bool {
        self.push_command(AudioEngineCommand::SetPlaybackPaused { paused, at })
    }

    pub fn apply_playback_rate_change(&self, change: crate::clock::PlaybackRateChange) -> bool {
        self.push_command(AudioEngineCommand::ApplyPlaybackRateChange { change })
    }

    pub fn set_sound_volume(&self, id: SoundId, volume: f32) -> bool {
        self.push_command(AudioEngineCommand::SetSoundVolume { id, volume })
    }

    pub fn set_note_volume(&self, id: NoteId, volume: f32) -> bool {
        self.push_command(AudioEngineCommand::SetNoteVolume { id, volume })
    }

    pub fn play_now(&self, sound_id: SoundId, volume: f32, loop_playback: bool) -> bool {
        self.push_command(AudioEngineCommand::PlayNow { sound_id, volume, loop_playback })
    }

    pub fn play_now_with_fade_in(
        &self,
        sound_id: SoundId,
        volume: f32,
        loop_playback: bool,
        fade_in_frames: u32,
    ) -> bool {
        self.push_command(AudioEngineCommand::PlayNowWithFadeIn {
            sound_id,
            volume,
            loop_playback,
            fade_in_frames,
        })
    }

    pub fn play_now_with_fade_in_and_fade_out(
        &self,
        sound_id: SoundId,
        volume: f32,
        loop_playback: bool,
        fade_in_frames: u32,
        fade_out_frames: u32,
    ) -> bool {
        self.push_command(AudioEngineCommand::PlayNowWithFadeInAndFadeOut {
            sound_id,
            volume,
            loop_playback,
            fade_in_frames,
            fade_out_frames,
        })
    }

    fn push_command_or_return(
        &self,
        command: AudioEngineCommand,
    ) -> Result<(), AudioEngineCommand> {
        match self.inner.queue.lock() {
            Ok(mut queue) => {
                let coalescible = usize::from(is_pending_command_coalescible(&queue, &command));
                if self.commands_cancelled() {
                    return Err(command);
                }
                if queue.len().saturating_sub(coalescible).saturating_add(1) > self.inner.capacity {
                    self.inner.note_dropped(1, "queue full");
                    return Err(command);
                }
                let coalesced = coalesce_pending_command(&mut queue, &command);
                if coalesced != 0 {
                    self.inner.counters.coalesced.fetch_add(coalesced as u64, Ordering::Relaxed);
                }
                queue.push_back(QueuedCommand {
                    enqueued: bmz_core::latency::diagnostics_enabled()
                        .then(std::time::Instant::now),
                    command,
                    cancelled: self.cancelled.clone(),
                });
                self.inner.counters.submitted.fetch_add(1, Ordering::Relaxed);
                update_atomic_max(&self.inner.counters.max_depth, queue.len() as u64);
                Ok(())
            }
            Err(_) => {
                self.inner.note_dropped(1, "queue lock poisoned");
                Err(command)
            }
        }
    }
}

impl AudioScheduler for AudioEngineHandle {
    fn schedule(&mut self, sound: ScheduledSound) {
        self.schedule_sound(sound);
    }
}

impl PlaybackAudioSink for AudioEngineHandle {
    fn try_schedule_all(&self, sounds: Vec<ScheduledSound>) -> Result<(), Vec<ScheduledSound>> {
        AudioEngineHandle::try_schedule_all(self, sounds)
    }

    fn set_note_volume(&self, id: NoteId, volume: f32) -> bool {
        AudioEngineHandle::set_note_volume(self, id, volume)
    }

    fn stop_playback(&self) {
        AudioEngineHandle::stop_playback(self);
    }
}

impl CommandedAudioEngine {
    pub fn render_stereo(&mut self, output_start_frame: u64, output: &mut [f32]) -> bool {
        self.render_stereo_at(output_start_frame, output, None)
    }

    pub(crate) fn render_stereo_at(
        &mut self,
        output_start_frame: u64,
        output: &mut [f32],
        buffer_time: Option<crate::clock::OutputBufferTime>,
    ) -> bool {
        self.render_routed(output_start_frame, output, buffer_time, None)
    }

    pub(crate) fn render_routed(
        &mut self,
        output_start_frame: u64,
        output: &mut [f32],
        buffer_time: Option<crate::clock::OutputBufferTime>,
        buses: Option<&mut crate::buses::Buses>,
    ) -> bool {
        let engine = Arc::clone(&self.engine);
        let mut engine = match engine.try_lock() {
            Ok(engine) => engine,
            Err(TryLockError::WouldBlock) => {
                self.inner.counters.engine_lock_misses.fetch_add(1, Ordering::Relaxed);
                output.fill(0.0);
                return false;
            }
            Err(TryLockError::Poisoned(_)) => {
                self.inner.counters.engine_lock_misses.fetch_add(1, Ordering::Relaxed);
                output.fill(0.0);
                return false;
            }
        };
        self.apply_pending_commands(&mut engine, output_start_frame, output.len() as u64 / 2);
        self.apply_playback_stop(&mut engine);
        engine.set_chart_limiter_enabled(self.inner.chart_limiter_enabled.load(Ordering::Relaxed));
        engine.render_routed(output_start_frame, output, buffer_time, buses);
        self.inner.output_sample_rate.store(engine.output_sample_rate(), Ordering::Relaxed);
        self.inner.idle.store(engine.is_idle(), Ordering::Relaxed);
        true
    }

    pub fn apply_pending_commands_for_tests(&mut self) {
        let engine = Arc::clone(&self.engine);
        let Ok(mut engine) = engine.lock() else {
            return;
        };
        self.apply_pending_commands(&mut engine, 0, 0);
        self.apply_playback_stop(&mut engine);
        self.inner.output_sample_rate.store(engine.output_sample_rate(), Ordering::Relaxed);
        self.inner.idle.store(engine.is_idle(), Ordering::Relaxed);
    }

    fn apply_playback_stop(&self, engine: &mut AudioEngine) {
        if self.inner.playback_stopped.load(Ordering::Acquire) && !engine.is_idle() {
            // clear_playback resets gain for Viewer replacement. Terminal stop
            // must preserve gain, pause and playback rate, and leave the clock
            // running for the closing animation. PCM remains owned by the bank.
            let gain = engine.mixer.master_gain;
            engine.clear_playback();
            engine.set_master_gain(gain);
        }
    }

    fn apply_pending_commands(
        &mut self,
        engine: &mut AudioEngine,
        output_frame: u64,
        buffer_frames: u64,
    ) {
        self.command_scratch.clear();
        match self.inner.queue.try_lock() {
            Ok(mut queue) => {
                debug_assert!(self.command_scratch.capacity() >= queue.len());
                while let Some(command) = queue.pop_front() {
                    self.command_scratch.push(command);
                }
            }
            Err(TryLockError::WouldBlock) => {
                self.inner.counters.drain_lock_misses.fetch_add(1, Ordering::Relaxed);
                return;
            }
            Err(TryLockError::Poisoned(_)) => {
                self.inner.counters.drain_lock_misses.fetch_add(1, Ordering::Relaxed);
                return;
            }
        }

        let drained = self.command_scratch.len() as u64;
        for queued in self.command_scratch.drain(..) {
            if queued.is_cancelled() || self.inner.playback_stopped.load(Ordering::Acquire) {
                continue;
            }
            if let Some(enqueued) = queued.enqueued {
                self.inner
                    .counters
                    .enqueue_to_apply_ns
                    .record(enqueued.elapsed().as_nanos().min(u64::MAX as u128) as u64);
            }
            // An immediate request normally waits up to one buffer for this callback.
            let queue_wait_frames = queued.enqueued.map_or(0, |enqueued| {
                crate::clock::duration_to_frames(enqueued.elapsed(), engine.output_sample_rate())
                    .saturating_sub(buffer_frames)
            });
            let command = queued.command;
            // Only atomic counters here: the audio callback must never log,
            // allocate a diagnostic buffer, or wait for the diagnostics reader.
            let sounds = match &command {
                AudioEngineCommand::Schedule(sound) => std::slice::from_ref(sound),
                AudioEngineCommand::ScheduleAll(sounds) => sounds.as_slice(),
                _ => &[],
            };
            for sound in sounds {
                let late = if sound.immediate {
                    queue_wait_frames
                } else if let Some(deadline) = sound.start_time {
                    crate::clock::duration_to_frames(
                        deadline.elapsed(),
                        engine.output_sample_rate(),
                    )
                } else {
                    output_frame.saturating_sub(sound.start_frame)
                };
                self.inner.counters.scheduled_sound_count.fetch_add(1, Ordering::Relaxed);
                self.inner.counters.scheduling_late_frames.fetch_add(late, Ordering::Relaxed);
                self.inner.counters.scheduling_max_late_frames.fetch_max(late, Ordering::Relaxed);
                self.inner
                    .counters
                    .scheduling_interval_max_late_frames
                    .fetch_max(late, Ordering::Relaxed);
            }
            command.apply(engine, output_frame);
        }
        if drained != 0 {
            self.inner.counters.drained.fetch_add(drained, Ordering::Relaxed);
        }
    }
}

impl AudioCommandQueueInner {
    fn diagnostics(&self) -> AudioCommandQueueDiagnostics {
        AudioCommandQueueDiagnostics {
            enqueue_to_apply_ns: self.counters.enqueue_to_apply_ns.summary(),
            scheduled_sound_count: self.counters.scheduled_sound_count.load(Ordering::Relaxed),
            scheduling_late_frames: self.counters.scheduling_late_frames.load(Ordering::Relaxed),
            scheduling_max_late_frames: self
                .counters
                .scheduling_max_late_frames
                .load(Ordering::Relaxed),
            submitted: self.counters.submitted.load(Ordering::Relaxed),
            dropped: self.counters.dropped.load(Ordering::Relaxed),
            drained: self.counters.drained.load(Ordering::Relaxed),
            coalesced: self.counters.coalesced.load(Ordering::Relaxed),
            drain_lock_misses: self.counters.drain_lock_misses.load(Ordering::Relaxed),
            engine_lock_misses: self.counters.engine_lock_misses.load(Ordering::Relaxed),
            max_depth: self.counters.max_depth.load(Ordering::Relaxed),
        }
    }
}

fn count_coalescible_pending_commands(
    queue: &VecDeque<QueuedCommand>,
    incoming: &[AudioEngineCommand],
) -> usize {
    queue
        .iter()
        .filter(|pending| incoming.iter().any(|next| command_supersedes(next, &pending.command)))
        .count()
}

fn coalesce_pending_commands(
    queue: &mut VecDeque<QueuedCommand>,
    incoming: &[AudioEngineCommand],
) -> usize {
    let before = queue.len();
    queue.retain(|pending| !incoming.iter().any(|next| command_supersedes(next, &pending.command)));
    before.saturating_sub(queue.len())
}

fn is_pending_command_coalescible(
    queue: &VecDeque<QueuedCommand>,
    incoming: &AudioEngineCommand,
) -> bool {
    queue.iter().any(|pending| command_supersedes(incoming, &pending.command))
}

fn coalesce_pending_command(
    queue: &mut VecDeque<QueuedCommand>,
    incoming: &AudioEngineCommand,
) -> usize {
    let before = queue.len();
    queue.retain(|pending| !command_supersedes(incoming, &pending.command));
    before.saturating_sub(queue.len())
}

fn command_supersedes(incoming: &AudioEngineCommand, pending: &AudioEngineCommand) -> bool {
    match (incoming, pending) {
        (AudioEngineCommand::SetMasterGain { .. }, AudioEngineCommand::SetMasterGain { .. }) => {
            true
        }
        (
            AudioEngineCommand::SetSoundVolume { id: incoming_id, .. },
            AudioEngineCommand::SetSoundVolume { id: pending_id, .. },
        ) => incoming_id == pending_id,
        (
            AudioEngineCommand::SetNoteVolume { id: incoming_id, .. },
            AudioEngineCommand::SetNoteVolume { id: pending_id, .. },
        ) => incoming_id == pending_id,
        _ => false,
    }
}

fn update_atomic_max(atomic: &AtomicU64, value: u64) {
    let mut current = atomic.load(Ordering::Relaxed);
    while value > current {
        match atomic.compare_exchange(current, value, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => break,
            Err(next) => current = next,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::queue::RestartPolicy;
    use crate::sample::DecodedSample;
    use std::time::{Duration, Instant};

    fn restart(mut sound: ScheduledSound) -> ScheduledSound {
        sound.restart_policy = RestartPolicy::StopSameSound;
        sound
    }

    fn render_live(
        processor: &mut CommandedAudioEngine,
        frame: u64,
        start: Instant,
        pcm: &mut [f32],
    ) {
        let time = crate::output_buffer_time(start, pcm.len() / 2, 48_000);
        assert!(processor.render_stereo_at(frame, pcm, Some(time)));
    }

    #[test]
    fn system_rate_change_keeps_loop_one_shot_and_queued_swap_in_source_frames() {
        let handle = AudioEngineHandle::new(AudioEngine::new(24_000));
        let mut first = handle.processor();
        let preview = SoundId(1);
        let bgm = SoundId(2);
        let sample = |frames| Arc::new(DecodedSample { channels: 1, sample_rate: 24_000, frames });
        let original = sample(vec![0.0, 0.25, 0.5, 0.75]);
        let normalized = sample(vec![0.0, -0.25, -0.5, -0.75]);
        let looping = sample(vec![0.125, 0.25]);
        let (command, watch) = AudioEngineCommand::watch_sound(preview);
        assert!(handle.push_commands(vec![
            handle.prepared_sample_command(bgm, looping.clone()),
            handle.prepared_sample_command(preview, original.clone()),
            AudioEngineCommand::PlayNow { sound_id: bgm, volume: 1.0, loop_playback: true },
            AudioEngineCommand::PlayNow { sound_id: preview, volume: 1.0, loop_playback: false },
            command,
        ]));
        let mut frame = [0.0; 2];
        assert!(first.render_stereo(0, &mut frame));
        assert_eq!(frame, [0.125; 2]);
        assert!(handle.push_command(handle.prepared_sample_command(preview, normalized.clone())));
        drop(first);
        handle.set_system_output_sample_rate(48_000);
        assert_eq!(handle.output_sample_rate(), 48_000);
        assert_eq!(Arc::strong_count(&looping), 2);
        let mut reopened = handle.processor();
        let mut frames = [0.0; 4];
        assert!(reopened.render_stereo(0, &mut frames));
        // Frame 1.5 mixes the preview with the midpoint of the last and first BGM frames.
        assert_eq!(frames, [0.0, 0.0, -0.1875, -0.1875]);
        assert_eq!(Arc::strong_count(&normalized), 2);
        assert!(!watch.is_finished());
        assert!(handle.push_command(AudioEngineCommand::InsertPreparedSample {
            id: preview,
            sample: original,
        }));
        assert!(reopened.render_stereo(2, &mut frames));
        assert_eq!(frames, [0.625, 0.625, 0.8125, 0.8125]);
        assert!(!watch.is_finished());
        assert!(reopened.render_stereo(4, &mut frames));
        assert!(watch.is_finished());
        assert!(reopened.render_stereo(6, &mut frame));
        assert_eq!(frame, [0.125; 2]);
    }

    #[test]
    fn replacement_at_a_different_rate_keeps_the_playing_effect_at_the_same_time() {
        for (old, new) in [(24_000, 48_000), (48_000, 24_000)] {
            let handle = AudioEngineHandle::new(AudioEngine::new(old));
            let id = SoundId(1);
            let effect = |rate: u32| DecodedSample {
                channels: 1,
                sample_rate: rate,
                frames: (0..(rate / 1000)).map(|i| (i * 1000) as f32 / rate as f32).collect(),
            };
            assert!(handle.insert_prepared_sample(id, effect(old)));
            assert!(handle.play_now(id, 1.0, false));
            let mut first = handle.processor();
            assert!(first.render_stereo(0, &mut vec![0.0; old as usize / 1000]));
            handle.set_system_output_sample_rate(new);
            assert!(handle.insert_prepared_sample(id, effect(new)));
            let mut frame = [0.0; 2];
            assert!(handle.processor().render_stereo(0, &mut frame));
            assert_eq!(frame, [0.5; 2]);
        }
    }

    #[test]
    fn late_short_bgm_cannot_cancel_the_new_key_attack() {
        let start = Instant::now();
        let mut bgm = restart(ScheduledSound::one_shot(0, SoundId(1), 0.5, 0.0));
        bgm.start_time = Some(start - Duration::from_millis(60));
        let key = restart(ScheduledSound::immediate(SoundId(1), 1.0, 0.0));
        for requests in [[bgm, key], [key, bgm]] {
            let handle = AudioEngineHandle::new(AudioEngine::new(48_000));
            assert!(handle.insert_sample(
                SoundId(1),
                DecodedSample { channels: 1, sample_rate: 48_000, frames: vec![0.75; 1_440] },
            ));
            for sound in requests {
                assert!(handle.schedule_all(vec![sound]));
            }
            let mut pcm = [0.0; 4];
            render_live(&mut handle.processor(), 48_000, start, &mut pcm);
            assert_eq!(pcm, [0.75; 4]);
        }
    }

    #[test]
    fn tied_deadlines_keep_request_order_across_batches_and_staging() {
        let start = Instant::now();
        for immediate_last in [false, true] {
            let mut engine = AudioEngine::new(48_000);
            for id in [1, 2] {
                engine.insert_sample(
                    SoundId(id),
                    DecodedSample { channels: 1, sample_rate: 48_000, frames: vec![1.0] },
                );
            }
            let handle = AudioEngineHandle::new(engine);
            let immediate = restart(ScheduledSound::immediate(SoundId(1), 0.5, 0.0));
            let mut timed = restart(ScheduledSound::one_shot(900, SoundId(1), 0.25, 0.0));
            timed.start_time = Some(start);
            let pair = if immediate_last { [timed, immediate] } else { [immediate, timed] };
            let mut staging = crate::queue::ScheduledSoundQueue::new();
            staging.schedule(pair[0]);
            staging.schedule(ScheduledSound::one_shot(48_000, SoundId(2), 0.125, 0.0));
            staging.schedule(pair[1]);
            let mut requests = staging.drain_in_request_order();
            assert!(handle.schedule_all(requests.by_ref().take(1).collect()));
            assert!(handle.schedule_all(requests.collect()));
            let mut pcm = [0.0; 4];
            render_live(&mut handle.processor(), 48_000, start, &mut pcm);
            let head = if immediate_last { 0.625 } else { 0.375 };
            assert_eq!(pcm, [head, head, 0.0, 0.0]);
        }
    }

    #[test]
    fn long_bgm_catches_up_and_restarts_at_later_deadlines() {
        let start = Instant::now();
        let mut engine = AudioEngine::new(48_000);
        let mut frames = vec![0.125; 4_800];
        frames[0] = 0.75;
        frames[2_880] = 0.5;
        engine
            .insert_sample(SoundId(1), DecodedSample { channels: 1, sample_rate: 48_000, frames });
        let handle = AudioEngineHandle::new(engine);
        let mut processor = handle.processor();
        let mut bgm = restart(ScheduledSound::one_shot(0, SoundId(1), 1.0, 0.0));
        bgm.start_time = Some(start - Duration::from_millis(60));
        assert!(handle.schedule_sound(bgm));
        let mut pcm = [0.0; 2];
        render_live(&mut processor, 48_000, start, &mut pcm);
        assert_eq!(pcm, [0.5; 2]);

        let next = start + Duration::from_millis(1);
        let key = restart(ScheduledSound::immediate(SoundId(1), 1.0, 0.0));
        let mut later = bgm;
        later.volume = 0.5;
        later.start_time = Some(next + Duration::from_millis(1));
        assert!(handle.schedule_all(vec![key, bgm]));
        assert!(handle.schedule_sound(later));
        let mut pcm = [0.0; 192];
        render_live(&mut processor, 48_048, next, &mut pcm);
        assert_eq!(pcm[..4], [0.75, 0.75, 0.125, 0.125]);
        assert_eq!(pcm[94..100], [0.125, 0.125, 0.375, 0.375, 0.0625, 0.0625]);

        // A separate callback receives another older BGM after the restart
        // has already reached the mixer. The active, newer voice wins.
        assert!(handle.schedule_sound(bgm));
        render_live(&mut processor, 48_144, next + Duration::from_millis(2), &mut pcm);
        assert!(pcm.iter().all(|&sample| sample == 0.0625));
    }

    #[test]
    fn offline_frame_zero_still_catches_up_but_immediate_starts_at_head() {
        let mut engine = AudioEngine::new(48_000);
        let sample =
            DecodedSample { channels: 1, sample_rate: 48_000, frames: vec![0.5, 0.125, 0.25] };
        engine.insert_sample(SoundId(1), sample.clone());
        engine.insert_sample(SoundId(2), sample);
        engine.schedule(ScheduledSound::one_shot(0, SoundId(1), 1.0, -1.0));
        engine.schedule(ScheduledSound::immediate(SoundId(2), 1.0, 1.0));
        let mut pcm = [0.0; 4];
        engine.render_stereo(2, &mut pcm);
        assert_eq!(pcm, [0.25, 0.5, 0.0, 0.125]);
    }

    #[test]
    fn queued_immediate_and_timed_requests_survive_pause_and_rate_change() {
        let start = Instant::now();
        let mut engine = AudioEngine::new(48_000);
        let mut frames = vec![0.125; 8_000];
        frames[0] = 0.75;
        engine
            .insert_sample(SoundId(1), DecodedSample { channels: 1, sample_rate: 48_000, frames });
        let handle = AudioEngineHandle::new(engine);
        let mut processor = handle.processor();
        let key = restart(ScheduledSound::immediate(SoundId(1), 0.5, 0.0));
        let mut later = restart(ScheduledSound::one_shot(0, SoundId(1), 1.0, 0.0));
        later.start_time = Some(start + Duration::from_millis(100));
        assert!(handle.schedule_all(vec![key, later]));
        assert!(handle.set_playback_paused_at(true, start));
        let mut pcm = [0.0; 192];
        render_live(&mut processor, 48_000, start, &mut pcm);
        assert_eq!(pcm, [0.0; 192]);

        assert!(handle.apply_playback_rate_change(crate::clock::PlaybackRateChange {
            changed_at: Some(start + Duration::from_millis(500)),
            anchor_output_frame: 72_000,
            old_rate_percent: 100,
            new_rate_percent: 200,
        }));
        let resume = start + Duration::from_secs(1);
        assert!(handle.set_playback_paused_at(false, resume));
        assert!(handle.schedule_sound(ScheduledSound { volume: 1.0, ..key }));
        render_live(&mut processor, 96_000, resume, &mut pcm);
        assert_eq!(pcm[..4], [0.75, 0.75, 0.125, 0.125]);
        render_live(&mut processor, 98_352, resume + Duration::from_millis(49), &mut pcm);
        assert_eq!(pcm[94..100], [0.125, 0.125, 0.75, 0.75, 0.125, 0.125]);
    }

    #[test]
    fn terminal_stop_survives_full_queue_contention_and_worker_retirement() {
        let mut engine = AudioEngine::new(48_000);
        engine.insert_sample(
            SoundId(1),
            DecodedSample { channels: 1, sample_rate: 48_000, frames: vec![1.0; 48_000 * 45] },
        );
        engine.set_master_gain(0.5);
        engine.set_playback_rate_percent(150);
        engine.schedule(ScheduledSound::one_shot(0, SoundId(1), 0.25, 0.0));
        engine.schedule(ScheduledSound::one_shot(96_000, SoundId(1), 0.25, 0.0));
        let handle = AudioEngineHandle::with_capacity(engine, 1);
        let retired = Arc::new(AtomicBool::new(false));
        let play = handle.for_play(retired.clone());
        let mut processor = handle.processor();
        let mut output = [0.0; 2];
        assert!(processor.render_stereo(0, &mut output));
        assert_eq!(output, [0.125; 2]);
        assert!(play.play_now(SoundId(1), 0.25, false));
        assert!(!play.schedule_sound(ScheduledSound::one_shot(1, SoundId(1), 0.25, 0.0)));

        // Stop has no dependency on the queue mutex or capacity. The callback
        // still clears active voices and future events when it cannot drain.
        let queue = handle.inner.queue.lock().unwrap();
        play.stop_playback();
        retired.store(true, Ordering::Release);
        play.stop_playback();
        let locked_engine = handle.engine.lock().unwrap();
        assert!(!processor.render_stereo(1, &mut output));
        drop(locked_engine);
        assert!(processor.render_stereo(2, &mut output));
        assert_eq!(output, [0.0; 2]);
        drop(queue);
        assert!(processor.render_stereo(96_000, &mut output));
        assert_eq!(output, [0.0; 2]);
        // Even an unscoped clone cannot revive the stopped source.
        assert!(!handle.play_now(SoundId(1), 1.0, false));
        assert!(!handle.replace_playback(vec![ScheduledSound::one_shot(0, SoundId(1), 1.0, 0.0)]));
        let engine = handle.engine.lock().unwrap();
        assert!(engine.is_idle());
        assert_eq!(engine.mixer.master_gain, 0.5);
        assert_eq!(engine.mixer.playback_rate, 1.5);
        assert_eq!(engine.samples.source_count(), 1);
    }

    #[test]
    fn inserting_another_sound_keeps_the_active_speed_voice_on_prepared_pcm() {
        use bmz_core::freq::FreqAudioMode::Speed;

        let chart = bmz_chart::import::import_chart_bytes_with_random_source(
            std::path::Path::new("bgm.bms"),
            b"#TITLE BGM\n#BPM 120\n#WAV01 a.wav\n#00101:01\n",
            bmz_chart::import::BmsRandomSource::Seed(None),
            false,
        )
        .unwrap()
        .chart;
        let mut engine = AudioEngine::new(8_000);
        let bgm = chart.sounds[0].id;
        let added = SoundId(bgm.0 + 1);
        let sample =
            |value| DecodedSample { channels: 1, sample_rate: 8_000, frames: vec![value; 80] };
        engine.insert_sample(bgm, sample(0.25));
        engine.prepare_chart_audio(&chart, Speed, 200, || false).unwrap();
        let mut reference = engine.clone_loaded_samples();
        reference.play_now(bgm, 1.0, false);
        let mut expected = [0.0; 82];
        reference.render_stereo(0, &mut expected);
        assert!(expected[78] > 0.0);
        assert_eq!(expected[80..], [0.0; 2]);

        let handle = AudioEngineHandle::new(engine);
        let mut processor = handle.processor();
        assert!(handle.play_now(bgm, 1.0, false));
        let mut prefix = [0.0; 40];
        assert!(processor.render_stereo(0, &mut prefix));
        assert_eq!(prefix, expected[..40]);

        assert!(handle.insert_sample(added, sample(0.5)));
        let mut suffix = [0.0; 42];
        assert!(processor.render_stereo(20, &mut suffix));
        assert_eq!(suffix, expected[40..]);
        assert!(handle.play_now(added, 1.0, false));
        let mut new_sound = [0.0; 2];
        assert!(processor.render_stereo(41, &mut new_sound));
        assert_eq!(new_sound, [0.5; 2]);
    }

    #[test]
    fn terminal_stop_preserves_paused_state_and_shared_pcm_for_new_source() {
        let chart = bmz_chart::import::import_chart_bytes_with_random_source(
            std::path::Path::new("retry.bms"),
            b"#TITLE Retry\n#BPM 120\n#WAV01 a.wav\n#00111:01\n",
            bmz_chart::import::BmsRandomSource::Seed(None),
            false,
        )
        .unwrap()
        .chart;
        let id = chart.sounds[0].id;
        use bmz_core::freq::FreqAudioMode::{Frequency, Speed};
        let mut engine = AudioEngine::new(48_000);
        engine.insert_sample(
            id,
            DecodedSample { channels: 1, sample_rate: 48_000, frames: vec![0.25; 8] },
        );
        engine.prepare_chart_audio(&chart, Speed, 200, || false).unwrap();
        assert_eq!(engine.samples.playback_region(id, None).unwrap().frame_count(), 4);
        engine.schedule(ScheduledSound::one_shot(0, id, 1.0, 0.0));
        engine.set_playback_paused(true, 0);
        let old = AudioEngineHandle::new(engine);
        let mut old_processor = old.processor();
        old.stop_playback();
        old_processor.apply_pending_commands_for_tests();
        assert!(old.engine.lock().unwrap().playback_paused());
        let (rate, bank) = old.clone_sample_bank().unwrap();
        let retry = AudioEngine::with_sample_bank(rate, bank);
        assert_eq!(retry.chart_audio_settings(), (Frequency, 100));
        let retry = AudioEngineHandle::new(retry);
        let mut retry_processor = retry.processor();
        assert!(retry.play_now(id, 1.0, false));
        // A late, repeated stop belongs only to the old source.
        old.stop_playback();
        let mut output = [0.0; 16];
        assert!(retry_processor.render_stereo(0, &mut output));
        assert_eq!(output, [0.25; 16]);
        assert!(old_processor.render_stereo(0, &mut output));
        assert_eq!(output, [0.0; 16]);
    }

    #[test]
    fn retired_play_rejects_queued_and_concurrent_audio_commands() {
        let mut engine = AudioEngine::new(48_000);
        engine.insert_sample(
            SoundId(1),
            DecodedSample { channels: 1, sample_rate: 48_000, frames: vec![1.0; 8] },
        );
        let handle = AudioEngineHandle::new(engine);
        let retired = Arc::new(AtomicBool::new(false));
        let old = handle.for_play(retired.clone());
        assert!(old.schedule_sound(ScheduledSound::one_shot(0, SoundId(1), 0.25, 0.0)));
        retired.store(true, Ordering::Release);
        assert!(!old.schedule_sound(ScheduledSound::one_shot(0, SoundId(1), 0.25, 0.0)));
        let current = handle.for_play(Arc::new(AtomicBool::new(false)));
        assert!(current.schedule_sound(ScheduledSound::one_shot(0, SoundId(1), 0.75, 0.0)));
        let mut processor = handle.processor();
        let mut output = [0.0; 2];
        assert!(processor.render_stereo(0, &mut output));
        assert_eq!(output, [0.75; 2]);
        assert_eq!(handle.diagnostics().scheduled_sound_count, 1);
    }

    #[test]
    fn interval_late_maximum_resets_without_touching_cumulative_diagnostics() {
        let handle = AudioEngineHandle::new(AudioEngine::new(48_000));
        let mut processor = handle.processor();
        let mut output = [0.0; 2];

        // Callback at frame 1_000 drains sounds scheduled 480 and 10 frames earlier.
        assert!(handle.schedule_all(vec![
            ScheduledSound::one_shot(520, SoundId(1), 1.0, 0.0),
            ScheduledSound::one_shot(990, SoundId(1), 1.0, 0.0),
        ]));
        assert!(processor.render_stereo(1_000, &mut output));
        assert_eq!(handle.take_scheduling_max_late_frames(), 480);
        assert_eq!(handle.take_scheduling_max_late_frames(), 0);

        // The next interval reports only its own peak.
        assert!(handle.schedule_sound(ScheduledSound::one_shot(1_990, SoundId(1), 1.0, 0.0)));
        assert!(processor.render_stereo(2_000, &mut output));
        assert_eq!(handle.take_scheduling_max_late_frames(), 10);

        // Taking the interval maximum never resets the cumulative diagnostics.
        let diagnostics = handle.diagnostics();
        assert_eq!(diagnostics.scheduled_sound_count, 3);
        assert_eq!(diagnostics.scheduling_late_frames, 500);
        assert_eq!(diagnostics.scheduling_max_late_frames, 480);
    }

    #[test]
    fn chart_limiter_switch_survives_full_queue_and_is_owned_by_the_source() {
        let mut engine = AudioEngine::new(48_000);
        engine.insert_sample(
            SoundId(1),
            DecodedSample { channels: 1, sample_rate: 48_000, frames: vec![1.0; 3] },
        );
        let handle = AudioEngineHandle::with_capacity(engine, 1);
        let mut processor = handle.processor();
        assert!(handle.schedule_sound(ScheduledSound::one_shot(0, SoundId(1), 1.0, 0.0)));
        handle.set_chart_limiter_enabled(true);
        let retired = Arc::new(AtomicBool::new(false));
        let old = handle.for_play(retired.clone());
        old.set_chart_limiter_enabled(false);
        retired.store(true, Ordering::Release);
        old.set_chart_limiter_enabled(false);
        let mut output = [0.0; 2];
        assert!(processor.render_stereo(0, &mut output));
        assert!((output[0] - 10.0f32.powf(-2.0 / 20.0)).abs() < 1e-6);
        handle.set_chart_limiter_enabled(false);
        assert!(processor.render_stereo(1, &mut output));
        assert_eq!(output, [1.0; 2]);
    }

    #[test]
    fn command_queue_applies_commands_before_rendering() {
        let handle = AudioEngineHandle::with_capacity(AudioEngine::default(), 8);
        let mut processor = handle.processor();
        handle.insert_sample(
            SoundId(1),
            DecodedSample { channels: 1, sample_rate: 48_000, frames: vec![1.0, 1.0] },
        );
        handle.play_now(SoundId(1), 0.25, false);

        let mut output = vec![0.0; 4];
        assert!(processor.render_stereo(0, &mut output));

        assert_eq!(output, vec![0.25, 0.25, 0.25, 0.25]);
        assert_eq!(handle.diagnostics().submitted, 2);
        assert_eq!(handle.diagnostics().drained, 2);
    }

    #[test]
    fn replace_playback_clears_older_schedule_in_the_same_batch() {
        let mut engine = AudioEngine::new(48_000);
        engine.insert_sample(
            SoundId(1),
            DecodedSample { channels: 1, sample_rate: 48_000, frames: vec![0.25] },
        );
        engine.insert_sample(
            SoundId(2),
            DecodedSample { channels: 1, sample_rate: 48_000, frames: vec![0.75] },
        );
        let handle = AudioEngineHandle::with_capacity(engine, 8);
        let mut processor = handle.processor();
        assert!(handle.schedule_all(vec![ScheduledSound::one_shot(0, SoundId(1), 1.0, 0.0,)]));
        assert!(handle.replace_playback(vec![ScheduledSound::one_shot(0, SoundId(2), 1.0, 0.0,)]));

        let mut output = vec![0.0; 2];
        assert!(processor.render_stereo(0, &mut output));

        assert_eq!(output, vec![0.75, 0.75]);
    }

    #[test]
    fn replace_playback_resumes_a_waiting_engine() {
        let mut engine = AudioEngine::new(48_000);
        engine.insert_sample(
            SoundId(1),
            DecodedSample { channels: 1, sample_rate: 48_000, frames: vec![1.0] },
        );
        let handle = AudioEngineHandle::with_capacity(engine, 8);
        let mut processor = handle.processor();
        let mut output = vec![0.0; 2];

        assert!(handle.set_playback_paused(true));
        assert!(processor.render_stereo(0, &mut output));
        assert_eq!(output, vec![0.0, 0.0]);

        let marker = Arc::new(OnceLock::new());
        assert!(handle.replace_playback_observed(
            vec![ScheduledSound::one_shot(100, SoundId(1), 1.0, 0.0)],
            Some(marker.clone()),
        ));
        assert!(marker.get().is_none());
        assert!(processor.render_stereo(100, &mut output));
        assert_eq!(output, vec![1.0, 1.0]);
        assert!(marker.get().is_some());
    }

    #[test]
    fn playback_pause_freezes_active_voice_until_resume() {
        let mut engine = AudioEngine::new(48_000);
        engine.insert_sample(
            SoundId(1),
            DecodedSample { channels: 1, sample_rate: 48_000, frames: vec![1.0, 0.75, 0.5, 0.25] },
        );
        let handle = AudioEngineHandle::with_capacity(engine, 8);
        let mut processor = handle.processor();
        assert!(handle.schedule_sound(ScheduledSound::one_shot(100, SoundId(1), 1.0, 0.0,)));

        let mut output = vec![0.0; 2];
        assert!(processor.render_stereo(100, &mut output));
        assert_eq!(output, vec![1.0, 1.0]);

        assert!(handle.set_playback_paused(true));
        assert!(processor.render_stereo(101, &mut output));
        assert_eq!(output, vec![0.0, 0.0]);
        assert!(processor.render_stereo(110, &mut output));
        assert_eq!(output, vec![0.0, 0.0]);

        assert!(handle.set_playback_paused(false));
        assert!(processor.render_stereo(111, &mut output));
        assert_eq!(output, vec![0.75, 0.75]);
    }

    #[test]
    fn paused_playback_replacement_reanchors_pause_for_new_schedule() {
        let mut engine = AudioEngine::new(48_000);
        engine.insert_sample(
            SoundId(1),
            DecodedSample { channels: 1, sample_rate: 48_000, frames: vec![1.0] },
        );
        let handle = AudioEngineHandle::with_capacity(engine, 8);
        let mut processor = handle.processor();

        assert!(handle.set_playback_paused(true));
        let mut output = vec![0.0; 2];
        assert!(processor.render_stereo(100, &mut output));
        assert!(handle.replace_playback_paused(vec![ScheduledSound::one_shot(
            200,
            SoundId(1),
            1.0,
            0.0,
        )]));
        assert!(processor.render_stereo(200, &mut output));
        assert_eq!(output, vec![0.0, 0.0]);

        assert!(handle.set_playback_paused(false));
        assert!(processor.render_stereo(300, &mut output));
        assert_eq!(output, vec![1.0, 1.0]);
    }

    #[test]
    fn command_queue_drops_when_capacity_is_full() {
        let handle = AudioEngineHandle::with_capacity(AudioEngine::default(), 1);

        assert!(handle.set_master_gain(0.5));
        assert!(!handle.play_now(SoundId(1), 0.25, false));

        let diagnostics = handle.diagnostics();
        assert_eq!(diagnostics.submitted, 1);
        assert_eq!(diagnostics.dropped, 1);
        assert_eq!(diagnostics.max_depth, 1);
    }

    #[test]
    fn note_volume_follows_its_layers_in_the_queue_and_mixer() {
        let handle = AudioEngineHandle::with_capacity(AudioEngine::default(), 16);
        let mut processor = handle.processor();
        for (id, value) in [(1, 0.25), (2, 0.125)] {
            assert!(handle.insert_sample(
                SoundId(id),
                DecodedSample { channels: 1, sample_rate: 48_000, frames: vec![value; 8] },
            ));
        }
        let key = |note, sound| ScheduledSound {
            note_id: Some(NoteId(note)),
            ..ScheduledSound::one_shot(0, SoundId(sound), 1.0, 0.0)
        };
        assert!(handle.schedule_all(vec![
            key(1, 1),
            key(1, 2),
            key(2, 1),
            ScheduledSound::one_shot(2, SoundId(1), 1.0, 0.0)
        ]));
        assert!(handle.set_note_volume(NoteId(1), 0.5));
        assert!(handle.set_note_volume(NoteId(1), 0.0));
        let mut output = [0.0; 2];
        processor.render_stereo(0, &mut output);
        assert_eq!(output, [0.25; 2]); // the other note alone
        assert_eq!(handle.diagnostics().coalesced, 1);
        assert!(handle.set_note_volume(NoteId(1), 1.0));
        processor.render_stereo(1, &mut output);
        assert_eq!(output, [0.625; 2]); // both layers restored
        assert!(handle.set_note_volume(NoteId(2), 0.0));
        assert!(handle.set_note_volume(NoteId(1), 0.0));
        processor.render_stereo(2, &mut output);
        assert_eq!(output, [0.25; 2]); // BGM alone
        assert!(handle.set_note_volume(NoteId(1), 1.5));
        processor.render_stereo(3, &mut output);
        assert_eq!(output, [0.8125; 2]); // both boosted layers, unchanged BGM
    }

    #[test]
    fn command_queue_coalesces_pending_volume_updates() {
        let handle = AudioEngineHandle::with_capacity(AudioEngine::default(), 8);
        let mut processor = handle.processor();
        handle.insert_sample(
            SoundId(1),
            DecodedSample { channels: 1, sample_rate: 48_000, frames: vec![1.0, 1.0] },
        );
        processor.apply_pending_commands_for_tests();
        handle.play_now(SoundId(1), 1.0, true);
        let mut output = vec![0.0; 2];
        processor.render_stereo(0, &mut output);

        assert!(handle.set_sound_volume(SoundId(1), 0.5));
        assert!(handle.set_sound_volume(SoundId(1), 0.25));
        let mut output = vec![0.0; 2];
        processor.render_stereo(1, &mut output);

        assert_eq!(output, vec![0.25, 0.25]);
        assert_eq!(handle.diagnostics().coalesced, 1);
    }

    #[test]
    fn command_queue_keeps_sequential_playback_rate_anchors() {
        let handle = AudioEngineHandle::with_capacity(AudioEngine::default(), 8);
        let mut processor = handle.processor();

        for change in [
            crate::clock::PlaybackRateChange {
                changed_at: None,
                anchor_output_frame: 100,
                old_rate_percent: 100,
                new_rate_percent: 25,
            },
            crate::clock::PlaybackRateChange {
                changed_at: None,
                anchor_output_frame: 120,
                old_rate_percent: 25,
                new_rate_percent: 50,
            },
        ] {
            assert!(handle.apply_playback_rate_change(change));
        }

        assert_eq!(handle.diagnostics().coalesced, 0);
        processor.apply_pending_commands_for_tests();
        assert_eq!(handle.diagnostics().drained, 2);
        assert_eq!(handle.engine.lock().unwrap().mixer.playback_rate, 0.5);
    }

    #[test]
    fn command_queue_applies_play_now_with_fade_out() {
        let handle = AudioEngineHandle::with_capacity(AudioEngine::default(), 8);
        let mut processor = handle.processor();
        handle.insert_sample(
            SoundId(1),
            DecodedSample { channels: 1, sample_rate: 48_000, frames: vec![1.0, 1.0, 1.0] },
        );
        handle.play_now_with_fade_in_and_fade_out(SoundId(1), 1.0, false, 0, 2);

        let mut output = vec![0.0; 6];
        assert!(processor.render_stereo(0, &mut output));

        assert_eq!(output, vec![1.0, 1.0, 0.5, 0.5, 0.0, 0.0]);
    }

    #[test]
    fn command_queue_updates_idle_snapshot_after_render() {
        let handle = AudioEngineHandle::with_capacity(AudioEngine::default(), 8);
        let mut processor = handle.processor();
        handle.insert_sample(
            SoundId(1),
            DecodedSample { channels: 1, sample_rate: 48_000, frames: vec![1.0] },
        );
        handle.play_now(SoundId(1), 1.0, true);

        let mut output = vec![0.0; 2];
        processor.render_stereo(0, &mut output);

        assert!(!handle.is_idle());
    }
}
