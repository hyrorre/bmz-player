//! Gameplay owns mutable session state. The window thread sends commands and
//! consumes detached observations; it never holds a gameplay lock while drawing.
use std::collections::VecDeque;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
    mpsc,
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::screens::{
    play_finish::FinishSessionSnapshot,
    play_session::AppliedArrange,
    play_snapshot::{
        BgaFrameCatalog, HispeedTransition, PlayRenderSnapshotCache, PlayfieldProjection,
        ProjectionClock,
    },
    result_model::{PlayJudgeGraphTracker, ResultGraphCollector},
};
use anyhow::{Result, anyhow};
use bmz_audio::command::AudioEngineHandle;
use bmz_core::time::TimeUs;
use bmz_gameplay::runtime::GameplayRuntime;
use bmz_gameplay::session::{
    FrameOutput, GameSession, PlayEndRequest, PlayEndSignal, PlayState, SkinRuntimeEvent,
};
use bmz_render::snapshot::RenderSnapshot;

mod key_presses;
pub(crate) use key_presses::KeyPressProfile;
use key_presses::PlayKeyPressCounter;
mod observation;
pub use observation::PlaySessionObservation;

static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);
const COMMAND_CAPACITY: usize = 64;
const PRESENTATION_HISTORY_CAPACITY: usize = 8192;
const SAFETY_WAKE: Duration = Duration::from_millis(2);

pub struct RuntimeRenderConfig {
    #[cfg(test)]
    pub probe: Option<Arc<tests::RuntimeProbe>>,
    pub effects: Option<crate::system_sound_manager::GameplaySoundOutput>,
    pub hispeed_transition_ms: u32,
    pub best_ex_score: Option<u32>,
    pub best_ghost: Option<Vec<u8>>,
    pub effective_target: Option<crate::select_options::ResolvedTarget>,
    pub target: String,
    pub applied_arrange: AppliedArrange,
    pub source_ln_profile: crate::ln_policy::ChartLnProfile,
    pub skin_attempt: bmz_render::snapshot::SkinAttemptState,
    pub score_key: crate::storage::score_db::ScoreKey,
    pub practice_mode: bool,
    pub score_save_disabled: bool,
    pub bga_frames: BgaFrameCatalog,
    pub cache: PlayRenderSnapshotCache,
}

#[derive(Clone)]
pub struct RuntimeResult {
    pub snapshot: FinishSessionSnapshot,
    pub graph: ResultGraphCollector,
    pub settled_at: TimeUs,
    pub play_duration_ms: u64,
}

struct Publication {
    generation: u64,
    session: PlaySessionObservation,
    frame: Arc<FrameOutput<RenderSnapshot>>,
    projection: Arc<PlayfieldProjection>,
    result: Option<Arc<RuntimeResult>>,
}

type EditSession = Box<dyn FnOnce(&mut GameSession) + Send>;
struct Worker {
    commands: mpsc::SyncSender<EditSession>,
    play_end: Arc<PlayEndSignal>,
    finish_requested: AtomicBool,
    latest: Arc<Mutex<Option<Publication>>>,
    stop: Arc<AtomicBool>,
    snapshot_requested: Arc<AtomicBool>,
    event_ack: Arc<AtomicU64>,
    hispeed_transition_ms: Arc<AtomicU32>,
    thread: JoinHandle<()>,
}

/// Prepared sessions stay local until READY. During play this is a command
/// endpoint plus immutable observations, with no access to the live GameSession.
pub struct GameplayClient {
    pub session: PlaySessionObservation,
    /// Prepared here so READY can display the saved values, then moved to the worker.
    key_presses: Option<PlayKeyPressCounter>,
    final_notes_processed: Arc<AtomicBool>,
    local: Option<Box<GameplayRuntime>>,
    worker: Option<Worker>,
    generation: u64,
    latest_frame: Option<Arc<FrameOutput<RenderSnapshot>>>,
    projection: Option<Arc<PlayfieldProjection>>,
    projection_clock: ProjectionClock,
    snapshot_diagnostics: Box<SnapshotDiagnostics>,
    pub result: Option<Arc<RuntimeResult>>,
}

impl GameplayClient {
    pub fn new(session: GameSession) -> Self {
        let final_notes_processed = Arc::new(AtomicBool::new(session.all_notes_processed()));
        Self {
            session: PlaySessionObservation::from_session(&session),
            key_presses: None,
            final_notes_processed,
            local: Some(Box::new(GameplayRuntime::new(session))),
            worker: None,
            generation: NEXT_GENERATION.fetch_add(1, Ordering::Relaxed),
            latest_frame: None,
            projection: None,
            projection_clock: ProjectionClock::default(),
            snapshot_diagnostics: Box::default(),
            result: None,
        }
    }

    pub fn prepared_session(&self) -> Option<&GameSession> {
        self.local.as_ref().map(|runtime| &runtime.session)
    }

    pub(crate) fn track_key_presses(&mut self, profile: &KeyPressProfile) {
        self.key_presses = Some(profile.begin());
    }

    pub(crate) fn apply_prepared_key_press_totals(&self, snapshot: &mut RenderSnapshot) {
        if let Some(presses) = &self.key_presses {
            snapshot.key_press_totals = Some(presses.snapshot.clone());
        }
    }

    pub fn configure_prepared<R>(&mut self, edit: impl FnOnce(&mut GameSession) -> R) -> R {
        let runtime =
            self.local.as_mut().expect("prepared session cannot be edited after runtime start");
        let result = edit(&mut runtime.session);
        self.session = PlaySessionObservation::from_session(&runtime.session);
        self.final_notes_processed.store(runtime.session.all_notes_processed(), Ordering::Release);
        result
    }

    pub fn edit(&mut self, edit: impl FnOnce(&mut GameSession) + Send + 'static) -> bool {
        if let Some(runtime) = &mut self.local {
            edit(&mut runtime.session);
            self.session = PlaySessionObservation::from_session(&runtime.session);
            self.final_notes_processed
                .store(runtime.session.all_notes_processed(), Ordering::Release);
            return true;
        }
        let Some(worker) = &self.worker else {
            return false;
        };
        match worker.commands.try_send(Box::new(edit)) {
            Ok(()) => {
                worker.thread.thread().unpark();
                true
            }
            Err(_) => {
                tracing::error!(generation = self.generation, "gameplay control queue unavailable");
                false
            }
        }
    }

    pub fn request_play_end(&self, request: PlayEndRequest) -> bool {
        let Some(worker) = &self.worker else {
            return false;
        };
        if matches!(request, PlayEndRequest::Finish) {
            worker.finish_requested.store(true, Ordering::Relaxed);
        }
        worker.play_end.request(request);
        worker.thread.thread().unpark();
        true
    }

    pub(crate) fn finish_requested(&self) -> bool {
        self.worker.as_ref().is_some_and(|worker| worker.finish_requested.load(Ordering::Relaxed))
    }

    pub(crate) fn end_request_active(&self) -> bool {
        self.worker.as_ref().is_some_and(|worker| worker.play_end.is_pending_or_accepted())
    }

    /// Latest render-only setting wins even when the session command queue is full.
    pub fn set_hispeed_transition_ms(&self, duration_ms: u32) {
        let duration_ms = duration_ms.min(1000);
        if let Some(worker) = &self.worker
            && worker.hispeed_transition_ms.swap(duration_ms, Ordering::Relaxed) != duration_ms
        {
            worker.snapshot_requested.store(true, Ordering::Release);
            worker.thread.thread().unpark();
        }
    }

    pub fn start(&mut self, audio: AudioEngineHandle, config: RuntimeRenderConfig) -> Result<()> {
        if self.worker.is_some() {
            return Ok(());
        }
        let runtime = self.local.take().ok_or_else(|| anyhow!("gameplay is not prepared"))?;
        audio.set_chart_limiter_enabled(runtime.session.audio_mix.normalize_chart_volume);
        let play_end = runtime.session.play_end.clone();
        let times = bmz_gameplay::session::compute_frame_times(&runtime.session);
        let projection_pool = PlayfieldProjection::pool(&runtime.session, &config.cache);
        self.projection = Some(projection_pool[0].clone());
        let mut initial_frame = crate::screens::play_loop::frame_output_from_session_frame_cached(
            &runtime.session,
            bmz_gameplay::session::SessionFrame {
                times,
                judgements: Vec::new(),
                mine_hits: Vec::new(),
                keysound_volumes: Vec::new(),
                skin_events: Vec::new(),
                state: runtime.session.play_state(),
            },
            config.best_ex_score,
            config.best_ghost.as_deref(),
            config.effective_target.as_ref().map(|target| target.ex_score),
            &config.bga_frames,
            &config.cache,
            false,
        );
        apply_runtime_render_config_to_snapshot(
            &mut initial_frame.render_snapshot,
            &runtime.session,
            &config,
        );
        self.apply_prepared_key_press_totals(&mut initial_frame.render_snapshot);
        let key_presses = self.key_presses.take();
        self.latest_frame = Some(Arc::new(initial_frame));
        let latest = Arc::new(Mutex::new(None));
        let stop = Arc::new(AtomicBool::new(false));
        let (commands, receiver) = mpsc::sync_channel(COMMAND_CAPACITY);
        let worker_latest = Arc::clone(&latest);
        let worker_stop = Arc::clone(&stop);
        let generation = self.generation;
        let snapshot_requested = Arc::new(AtomicBool::new(true));
        let request = snapshot_requested.clone();
        let event_ack = Arc::new(AtomicU64::new(0));
        let worker_ack = event_ack.clone();
        let worker_final_notes_processed = self.final_notes_processed.clone();
        let hispeed_transition_ms =
            Arc::new(AtomicU32::new(config.hispeed_transition_ms.min(1000)));
        let worker_hispeed_transition_ms = hispeed_transition_ms.clone();
        let thread =
            thread::Builder::new().name(format!("bmz-gameplay-{generation}")).spawn(move || {
                run(
                    *runtime,
                    audio,
                    config,
                    receiver,
                    worker_latest,
                    generation,
                    WorkerSignals {
                        key_presses,
                        stop: worker_stop,
                        snapshot_requested: request,
                        event_ack: worker_ack,
                        final_notes_processed: worker_final_notes_processed,
                        hispeed_transition_ms: worker_hispeed_transition_ms,
                    },
                    projection_pool,
                )
            })?;
        self.worker = Some(Worker {
            commands,
            play_end,
            finish_requested: AtomicBool::new(false),
            latest,
            stop,
            snapshot_requested,
            event_ack,
            hispeed_transition_ms,
            thread,
        });
        tracing::info!(
            generation,
            "gameplay runtime: dedicated thread; audio scheduling: gameplay runtime"
        );
        Ok(())
    }

    pub fn final_notes_processed(&self) -> bool {
        self.final_notes_processed.load(Ordering::Acquire)
    }

    /// Project visual motion at the consumer's Play scene time, independent of chart time.
    /// A seek or ending can replace this frame before drawing. Call
    /// [`Self::acknowledge_skin_events`] after the renderer consumes the latest frame.
    pub fn poll_with_play_elapsed(
        &mut self,
        play_elapsed_time: TimeUs,
    ) -> Option<FrameOutput<RenderSnapshot>> {
        let mut frame = self.poll_frame()?;
        self.projection
            .as_ref()?
            .apply_play_elapsed_time(&mut frame.render_snapshot, play_elapsed_time);
        Some(frame)
    }

    /// The last publication, before visual projection. Does not request a
    /// new snapshot or acknowledge any rendering events.
    pub(crate) fn published_snapshot(&self) -> Option<&RenderSnapshot> {
        self.latest_frame.as_ref().map(|frame| &frame.render_snapshot)
    }

    /// A direct consumer takes ownership of the events along with the frame.
    pub fn poll(&mut self) -> Option<FrameOutput<RenderSnapshot>> {
        let frame = self.poll_frame()?;
        self.acknowledge_skin_events();
        Some(frame)
    }

    /// Only this client's own latest publication can advance its acknowledgement.
    pub fn acknowledge_skin_events(&self) {
        if let Some(worker) = &self.worker
            && let Some(frame) = &self.latest_frame
            && let Some(event) = frame.render_snapshot.skin_events.last()
        {
            worker.event_ack.store(event.sequence.saturating_add(1), Ordering::Release);
        }
    }

    fn poll_frame(&mut self) -> Option<FrameOutput<RenderSnapshot>> {
        let worker = self.worker.as_ref()?;
        worker.snapshot_requested.store(true, Ordering::Release);
        // Rendering requests a publication at the next independent gameplay
        // wake; it must not add gameplay advances or alter HCN update cadence.
        let publication = worker.latest.try_lock().ok().and_then(|mut latest| latest.take());
        if let Some(publication) = publication {
            if publication.generation != self.generation {
                return None;
            }
            self.session = publication.session;
            self.result = publication.result;
            self.latest_frame = Some(publication.frame);
            self.projection = Some(publication.projection);
        }
        let mut frame = self.latest_frame.as_deref()?.clone();
        let published_time = frame.render_snapshot.time;
        let now = self.session.audio_clock.now();
        self.projection.as_ref()?.project(
            &mut frame.render_snapshot,
            now,
            &mut self.projection_clock,
        );
        self.snapshot_diagnostics.record(
            self.generation,
            now,
            frame.render_snapshot.time,
            published_time,
        );
        Some(frame)
    }

    pub fn is_running(&self) -> bool {
        self.worker.is_some()
    }

    pub fn shutdown(&mut self) {
        self.key_presses = None;
        if let Some(worker) = self.worker.take() {
            worker.stop.store(true, Ordering::Release);
            worker.thread.thread().unpark();
            // No device calls or renderer work runs in this thread. Never wait
            // on it in the window callback; its owned session is retired there.
            if worker.thread.is_finished() {
                let _ = worker.thread.join();
            }
        }
    }
}

#[derive(Default)]
struct SnapshotDiagnostics {
    started: Option<Instant>,
    previous: Option<TimeUs>,
    age: bmz_core::latency::LatencyHistogram,
    publication_age: bmz_core::latency::LatencyHistogram,
    step: bmz_core::latency::LatencyHistogram,
    repeats: u64,
}

impl SnapshotDiagnostics {
    fn record(
        &mut self,
        generation: u64,
        audio_now: TimeUs,
        snapshot_time: TimeUs,
        published_time: TimeUs,
    ) {
        if !tracing::enabled!(target: "bmz_player::frame_pacing", tracing::Level::DEBUG) {
            return;
        }
        let now = Instant::now();
        let started = *self.started.get_or_insert(now);
        let age_us = audio_now.0.saturating_sub(snapshot_time.0).max(0) as u64;
        self.age.record(age_us);
        let publication_age_us = audio_now.0.saturating_sub(published_time.0).max(0) as u64;
        self.publication_age.record(publication_age_us);
        if let Some(previous) = self.previous.replace(snapshot_time) {
            let step_us = snapshot_time.0.saturating_sub(previous.0);
            self.repeats += u64::from(step_us == 0);
            self.step.record(step_us.max(0) as u64);
            tracing::trace!(target: "bmz_player::frame_pacing", generation, age_us, step_us, publication_age_us, "snapshot cadence sample");
        }
        if now.duration_since(started) >= Duration::from_secs(5) {
            tracing::debug!(target: "bmz_player::frame_pacing", generation, age_us = ?self.age.summary(), step_us = ?self.step.summary(), publication_age_us = ?self.publication_age.summary(), repeats = self.repeats, "snapshot cadence");
            self.age = Default::default();
            self.publication_age = Default::default();
            self.step = Default::default();
            self.repeats = 0;
            self.started = Some(now);
        }
    }
}

impl Drop for GameplayClient {
    fn drop(&mut self) {
        self.shutdown();
    }
}

struct WorkerSignals {
    key_presses: Option<PlayKeyPressCounter>,
    stop: Arc<AtomicBool>,
    snapshot_requested: Arc<AtomicBool>,
    event_ack: Arc<AtomicU64>,
    final_notes_processed: Arc<AtomicBool>,
    hispeed_transition_ms: Arc<AtomicU32>,
}

fn run(
    mut runtime: GameplayRuntime,
    audio: AudioEngineHandle,
    mut config: RuntimeRenderConfig,
    commands: mpsc::Receiver<EditSession>,
    latest: Arc<Mutex<Option<Publication>>>,
    generation: u64,
    signals: WorkerSignals,
    mut projection_pool: [Arc<PlayfieldProjection>; 3],
) {
    let WorkerSignals {
        mut key_presses,
        stop,
        snapshot_requested,
        event_ack,
        final_notes_processed,
        hispeed_transition_ms,
    } = signals;
    let audio = audio.for_play(stop.clone());
    if let Some(effects) = &mut config.effects {
        effects.bind_play(stop.clone());
    }
    let mut graph = ResultGraphCollector::for_runtime(&runtime.session.chart);
    let mut local_graph =
        runtime.session.local_player().map(|s| ResultGraphCollector::for_runtime(&s.chart));
    let mut comparison_graphs: Vec<_> = runtime
        .session
        .comparisons
        .iter()
        .map(|rule| ResultGraphCollector::for_runtime(&rule.session.chart))
        .collect();
    let judge_graph_started = Instant::now();
    let mut note_graphs = config.cache.play_note_graphs.clone();
    let mut judge_graph = PlayJudgeGraphTracker::new(
        &runtime.session.chart,
        &runtime.session.result_judgements,
        &note_graphs,
    );
    let mut history = VecDeque::<SkinRuntimeEvent>::with_capacity(PRESENTATION_HISTORY_CAPACITY);
    let mut result = None;
    let mut terminal_result = false;
    let mut last_time = TimeUs(i64::MIN);
    let mut last_publication = Instant::now() - Duration::from_secs(1);
    let mut hispeed_transition = HispeedTransition::new(runtime.session.hispeed);
    let mut second_hispeed =
        runtime.session.local_player().map(|s| HispeedTransition::new(s.hispeed));
    runtime.session.input_system.backend.set_waker(Some(thread::current()));
    while !stop.load(Ordering::Acquire) {
        let iteration_started = Instant::now();
        let previous_state = runtime.session.play_state();
        for edit in commands.try_iter().take(COMMAND_CAPACITY) {
            edit(&mut runtime.session);
        }
        if !runtime.session.audio_clock.running && runtime.session.audio_clock.now() < last_time {
            // A pause request can cross an already completed gameplay wake.
            // Freeze at the last observed instant, never rewind the same play.
            runtime.session.audio_clock.pause_at(last_time);
        }
        if stop.load(Ordering::Acquire) {
            break;
        }
        let previous_chart = runtime.session.chart.clone();
        let mut frame = runtime.advance(&audio);
        // Consume the fresh events once, before the bounded presentation
        // history can discard or redeliver them to a stalled renderer.
        if let Some(presses) = &mut key_presses {
            presses.advance(&runtime.session, &frame, iteration_started);
        }
        final_notes_processed.store(runtime.session.all_notes_processed(), Ordering::Release);
        if !Arc::ptr_eq(&previous_chart, &runtime.session.chart) {
            config.cache = PlayRenderSnapshotCache::from_chart(&runtime.session.chart);
            judge_graph.rebind_chart(
                &runtime.session,
                &config.cache.play_note_graphs,
                &mut note_graphs,
            );
        } else {
            judge_graph.record(&runtime.session.result_judgements, &frame.judgements);
        }
        hispeed_transition.retarget(
            runtime.session.hispeed,
            Instant::now(),
            Duration::from_millis(u64::from(hispeed_transition_ms.load(Ordering::Relaxed))),
        );
        if let (Some(other), Some(transition)) =
            (&runtime.session.opponent.local, &mut second_hispeed)
        {
            transition.retarget(
                other.session.hispeed,
                Instant::now(),
                Duration::from_millis(u64::from(other.hispeed_transition_ms)),
            );
        }
        if let Some(effects) = &config.effects {
            if runtime.session.guide_se_enabled {
                // Guide SE is a shared output option, including temporary
                // CLI overrides and changes made during play.
                let second = runtime
                    .session
                    .opponent
                    .local
                    .as_ref()
                    .map_or(&[][..], |other| other.frame_judgements.as_slice());
                for event in frame.judgements.iter().chain(second) {
                    effects.play(crate::system_sound::guide_se_for_judge(event.judge));
                }
            }
            let mix = runtime.session.audio_mix;
            if (!mix.auto_keysound || mix.auto_keysound_mine)
                && frame.mine_hits.iter().any(|hit| hit.sound.is_none())
            {
                effects.play(crate::system_sound::SoundType::Landmine);
            }
            if previous_state != PlayState::Failed && frame.state == PlayState::Failed {
                effects.play(crate::system_sound::SoundType::PlayStop);
            }
        }
        crate::screens::play_loop::log_audio_scheduling_latency(&audio);
        debug_assert!(
            frame.times.audio_now >= last_time,
            "gameplay clock moved backwards within a generation"
        );
        last_time = frame.times.audio_now;
        graph.record_runtime_frame(&runtime.session, &frame);
        if let Some(at) = runtime.session.scoring_closed_at {
            graph.record_terminal_gauges(&runtime.session.gauge, at);
        }
        for (rule, collector) in runtime.session.comparisons.iter().zip(&mut comparison_graphs) {
            collector.record_scoring_frame(
                &rule.session,
                frame.times.audio_now,
                &rule.frame_judgements,
            );
            if let Some(end) = rule.session.scoring_closed_at {
                collector.record_terminal_gauges(&rule.session.gauge, end);
            }
        }
        #[cfg(test)]
        if let Some(probe) = &config.probe {
            probe.record(&runtime.session, &audio);
        }
        if let (Some(other), Some(collector)) = (&runtime.session.opponent.local, &mut local_graph)
        {
            collector.record_scoring_frame(
                &other.session,
                frame.times.audio_now,
                &other.frame_judgements,
            );
            if let Some(at) = other.session.scoring_closed_at {
                collector.record_terminal_gauges(&other.session.gauge, at);
            }
        }
        let terminal = matches!(frame.state, PlayState::Finished | PlayState::Failed);
        let play_duration_ms =
            (runtime.session.audio_clock.elapsed_since(TimeUs(0)).0.max(0) / 1000) as u64;
        if result.is_none()
            && runtime
                .session
                .comparisons
                .iter()
                .all(|rule| rule.session.scoring_closed_at.is_some())
            && let Some(settled_at) = runtime.session.battle_settled_at()
        {
            // The session closed scoring after this update's last input batch.
            // Score, lamp, every gauge, combo, judgements, replay and course carry
            // all come from this one state, and the gauge history gets the same
            // values as its end point instead of waiting for the next 500ms sample.
            let mut result_graph = graph.clone();
            result_graph.record_terminal_gauges(
                &runtime.session.gauge,
                runtime.session.scoring_closed_at.unwrap_or(settled_at),
            );
            result = Some(Arc::new(RuntimeResult {
                snapshot: FinishSessionSnapshot::from_session_with_graphs(
                    &runtime.session,
                    config.source_ln_profile,
                    &config.applied_arrange,
                    &comparison_graphs,
                    local_graph.as_ref(),
                ),
                graph: result_graph,
                settled_at,
                play_duration_ms,
            }));
            terminal_result = terminal;
        } else if terminal && !terminal_result {
            // A later Finished keeps the settled scoring. Only the exit-time play
            // duration keeps its existing meaning of the actual terminal instant.
            if let Some(settled) = &result {
                result = Some(Arc::new(RuntimeResult { play_duration_ms, ..(**settled).clone() }));
            }
            terminal_result = true;
        }
        for event in frame.skin_events.drain(..) {
            if history.len() == PRESENTATION_HISTORY_CAPACITY {
                history.pop_front();
            }
            history.push_back(event);
        }

        // Acknowledgement means the renderer owns a detached event copy.
        // Its timers use event timestamps, so expired animations are not replayed
        // as new effects after a stall; stateful observers still see every event.
        let ack = event_ack.load(Ordering::Acquire);
        while history.front().is_some_and(|event| event.sequence < ack) {
            history.pop_front();
        }
        let publish = snapshot_requested.swap(false, Ordering::AcqRel)
            || last_publication.elapsed() >= Duration::from_millis(8)
            || previous_state != frame.state;
        if !publish {
            wait_for_next_update(&runtime, iteration_started);
            continue;
        }
        last_publication = Instant::now();
        // The consumer and exchange slot can each hold one buffer. Never modify
        // an observed buffer and never wait for the rendering thread to release it.
        let Some(projection) = projection_pool.iter_mut().find(|slot| Arc::strong_count(slot) == 1)
        else {
            wait_for_next_update(&runtime, iteration_started);
            continue;
        };
        let projection_state = Arc::get_mut(projection).expect("unobserved projection");
        projection_state.update(&runtime.session, last_time);
        projection_state.set_hispeed_transition(hispeed_transition);
        projection_state.set_second_hispeed_transition(second_hispeed);
        let mut frame = crate::screens::play_loop::frame_output_from_session_frame_cached(
            &runtime.session,
            frame,
            config.best_ex_score,
            config.best_ghost.as_deref(),
            config.effective_target.as_ref().map(|target| target.ex_score),
            &config.bga_frames,
            &config.cache,
            false,
        );
        let snapshot = &mut frame.render_snapshot;
        judge_graph.publish(judge_graph_started.elapsed(), &mut note_graphs);
        snapshot.play_note_graphs.clone_from(&note_graphs);
        apply_runtime_render_config_to_snapshot(snapshot, &runtime.session, &config);
        snapshot.key_press_totals = key_presses.as_ref().map(|presses| presses.snapshot.clone());
        frame.render_snapshot.skin_events = history.iter().cloned().collect();
        let publication = Publication {
            generation,
            session: PlaySessionObservation::from_session(&runtime.session),
            frame: Arc::new(frame),
            projection: projection.clone(),
            result: result.clone(),
        };
        // The lock protects only the pointer exchange, never computation or GPU
        // work. try_lock on both ends means neither thread waits for the other.
        let old =
            if let Ok(mut slot) = latest.try_lock() { slot.replace(publication) } else { None };
        drop(old);
        wait_for_next_update(&runtime, iteration_started);
    }
}

fn apply_runtime_render_config_to_snapshot(
    snapshot: &mut RenderSnapshot,
    session: &GameSession,
    config: &RuntimeRenderConfig,
) {
    crate::screens::play_loop::apply_play_arrange_to_snapshot(snapshot, &config.applied_arrange);
    snapshot.target.clone_from(&config.target);
    snapshot.effective_target_name =
        config.effective_target.as_ref().map(|target| target.display_name().to_string());
    crate::screens::play_loop::apply_play_mode_to_snapshot(
        snapshot,
        config.skin_attempt,
        config.score_key,
        config.practice_mode,
        config.score_save_disabled,
        session.result_assist().score_update_enabled(),
    );
    crate::screens::play_snapshot::refresh_play_skin_visuals(snapshot, session);
}

fn wait_for_next_update(runtime: &GameplayRuntime, iteration_started: Instant) {
    let remaining =
        runtime.next_wake_after(SAFETY_WAKE.saturating_sub(iteration_started.elapsed()));
    if !remaining.is_zero() {
        thread::park_timeout(remaining);
    }
}

#[cfg(test)]
mod tests;
