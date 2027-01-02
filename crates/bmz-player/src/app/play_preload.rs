use super::*;
use crate::screens::play_session::{PlaySessionOptions, PreloadedPlaySession};
use bmz_audio::sample::StretchPcmRelease;

pub(super) fn wait_for_previous_play_pcm(
    previous: Option<&StretchPcmRelease>,
    cancelled: impl Fn() -> bool,
) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(5);
    while previous.is_some_and(|pcm| !pcm.is_released()) {
        anyhow::ensure!(!cancelled(), "play audio preparation cancelled");
        anyhow::ensure!(Instant::now() < deadline, "previous play audio did not retire");
        thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

pub(super) enum PlayPreloadSource {
    Import {
        library_db_path: PathBuf,
        // Keep the temporary database openable until cancelled workers release it.
        viewer_library: Option<Arc<bootstrap::ViewerLibraryCleanup>>,
        verified_chart_bytes: Option<Arc<Vec<u8>>>,
    },
    Cached {
        chart: Box<PreparedPlayChart>,
        normalization_gain: f32,
    },
}

impl PendingPlayPreload {
    pub(super) fn spawn(
        generation: u64,
        chart_id: i64,
        mut session_options: PlaySessionOptions,
        profile: &ProfileConfig,
        source: PlayPreloadSource,
        audio_preparation: Arc<std::sync::Mutex<()>>,
        previous_pcm: Option<StretchPcmRelease>,
    ) -> Self {
        let input = SharedInputBackend::default();
        let replay_profile =
            session_options.needs_replay_presses().then(|| Box::new(profile.clone()));
        let gamepad_slots = session_options.gamepad_slots;
        let audio_progress = Arc::new(AtomicU32::new(0));
        let prepared_chart = Arc::new(OnceLock::new());
        let skin_chart_state = PlaySkinChartState::default();
        // A reused chart is available before the audio worker starts, just like
        // an imported chart is published before its first audio progress update.
        if let PlayPreloadSource::Cached { chart, .. } = &source {
            let _ = prepared_chart.set(chart.as_ref().clone());
            skin_chart_state.finish(Ok(Arc::clone(&chart.render_snapshot_cache.skin_chart)));
        }
        let worker_input = input.clone();
        let worker_progress = Arc::clone(&audio_progress);
        let worker_chart = Arc::clone(&prepared_chart);
        let worker_skin_chart = skin_chart_state.clone();
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_cancelled = cancelled.clone();
        let (tx, rx) = mpsc::channel();
        thread::Builder::new()
            .name(format!("play-preload-{chart_id}"))
            .spawn(move || {
                let mut preparation_guard = None;
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let cancelled = || worker_cancelled.load(Ordering::Relaxed);
                    let mut preloaded = source.load(
                        chart_id,
                        &session_options,
                        &worker_chart,
                        &worker_skin_chart,
                        &worker_progress,
                        cancelled,
                    )?;
                    // Do not block the window thread or hold the audio preparation
                    // lock during replay scoring. Cancellation discards the whole trace.
                    if let Some(profile) = replay_profile {
                        preloaded.prepare_replay_presses(
                            &profile,
                            &mut session_options,
                            cancelled,
                        )?;
                    }
                    if !session_options.session_mode.is_practice()
                        && session_options.freq_audio_mode == bmz_core::freq::FreqAudioMode::Speed
                        && session_options.playback_rate_percent != 100
                    {
                        wait_for_previous_play_pcm(previous_pcm.as_ref(), cancelled)?;
                    }
                    // Hold through publication so a superseded result releases its PCM
                    // even if cancellation races with the end of preparation.
                    preparation_guard =
                        Some(audio_preparation.lock().unwrap_or_else(|error| error.into_inner()));
                    crate::screens::play_session::prepare_preloaded_play_audio(
                        &mut preloaded,
                        &session_options,
                        cancelled,
                    )?;
                    Ok(preloaded)
                }))
                .unwrap_or_else(|_| Err(anyhow::anyhow!("play preload worker panicked")))
                .map(|preloaded| PreloadedInputPlaySession {
                    chart_id,
                    preloaded,
                    input: worker_input,
                    session_options,
                })
                .map_err(|error| format!("{error:#}"));
                if let Err(error) = &result {
                    worker_skin_chart.finish(Err(error.clone()));
                }
                let _ = tx.send(PlayPreloadResult { generation, chart_id, result });
                drop(preparation_guard);
            })
            .expect("failed to spawn play preload thread");
        Self {
            #[cfg(windows)]
            pad_deadline: None,
            generation,
            chart_id,
            gamepad_slots,
            input,
            audio_progress,
            prepared_chart,
            skin_chart_state,
            cancelled,
            rx,
        }
    }
}

impl PlayPreloadSource {
    fn load(
        self,
        chart_id: i64,
        options: &PlaySessionOptions,
        prepared: &OnceLock<PreparedPlayChart>,
        skin_chart_state: &PlaySkinChartState,
        progress: &AtomicU32,
        cancelled: impl Fn() -> bool + Sync,
    ) -> Result<PreloadedPlaySession> {
        anyhow::ensure!(!cancelled(), "play preload cancelled");
        let report_progress = |loaded, total| {
            progress.store(resource_load_progress_units(loaded, total), Ordering::Relaxed);
        };
        match self {
            Self::Import {
                library_db_path,
                viewer_library: _viewer_library,
                verified_chart_bytes,
            } => {
                let library = LibraryDatabase::open(&library_db_path)?;
                crate::screens::play_session::load_play_session_for_chart_with_verified_bytes_and_callbacks(
                    &library,
                    chart_id,
                    options,
                    verified_chart_bytes.as_deref().map(Vec::as_slice),
                    |chart| {
                        let _ = prepared.set(chart.clone());
                        skin_chart_state
                            .finish(Ok(Arc::clone(&chart.render_snapshot_cache.skin_chart)));
                    },
                    report_progress,
                    cancelled,
                )
            }
            Self::Cached { chart, normalization_gain } => {
                crate::screens::play_session::load_play_session_reloading_audio_with_progress(
                    *chart,
                    options,
                    normalization_gain,
                    report_progress,
                    cancelled,
                )
            }
        }
    }
}

impl WinitApp {
    /// Resolve once per launch path so the Decide count, Lua load state,
    /// retry cache and the chart worker use the same score identity.
    pub(super) fn play_scoring_settings(
        &self,
        options: &PlayStartOptions,
        source: bmz_core::key_mode::SourceKeyMode,
    ) -> (LnPolicySetting, RuleMode) {
        let profile = self.boot.profile_config.source_options_for(source);
        let (ln, rule) = self.play.active_course.as_ref().map_or_else(
            || (options.replay_ln_setting.unwrap_or(profile.ln_mode_policy), profile.rule_mode),
            |course| (course.ln_policy_setting, course.rule_mode),
        );
        (ln, options.playback_rule(rule))
    }

    pub(super) fn spawn_play_preload(
        &mut self,
        chart_id: i64,
        options: PlayStartOptions,
        source: PlayPreloadSource,
    ) -> u64 {
        if self.arena_refuses_at_lowest_level(chart_id, options.arena) {
            self.invalidate_play_preload();
            return self.play.play_preload_generation;
        }
        #[cfg(windows)]
        let pad_deadline = {
            let deadline = Instant::now() + Duration::from_secs(5);
            (self.play_session_gamepad_slots().is_none()
                && self.gamepad.as_ref().is_some_and(|pad| !pad.gamepad_ready(deadline)))
            .then_some(deadline)
        };
        let (source_mode, play_mode) = self.chart_modes_for_start(chart_id, Some(&options));
        let input_mode = options.key_options().resolve(play_mode).modes().input();
        let scoring = self.play_scoring_settings(&options, source_mode);
        let profile = &self.boot.profile_config;
        let mut options = play_preload_session_options(
            &self.play_session_app_config(),
            profile,
            input_mode,
            options,
        );
        (options.ln_policy_setting, options.rule_mode) = scoring;
        options.read_archive_assets = true;
        self.skin.skin_pipeline.bump_generation(SkinKind::Play);
        self.skin.skin_pipeline.set_pending(SkinKind::Play, false);
        self.skin.last_play_skin_signature = None;
        if let Some(pending) = &self.play.pending_play_preload {
            pending.skin_chart_state.finish(Err("play preload superseded".into()));
        }
        // Course launch metadata is installed by its caller after receiving the
        // generation. Every other launch replaces any previous course preload.
        self.play.pending_course_stage_launch = None;
        self.play.play_preload_generation = self.play.play_preload_generation.wrapping_add(1);
        let generation = self.play.play_preload_generation;
        self.play.preloaded_play_session = None;
        self.play.pending_play_preload = None;
        self.play.pending_practice_audio = None;
        // Course preloads may run while the previous output is still playing.
        // Once the app drops that output, only the retiring callback can still own it.
        let previous_pcm = if self.play.active_play.is_none() && self.audio.draining_audio.is_none()
        {
            self.play.previous_play_pcm.clone()
        } else {
            None
        };
        self.play.pending_play_preload = Some(PendingPlayPreload::spawn(
            generation,
            chart_id,
            options,
            profile,
            source,
            self.play.play_audio_preparation.clone(),
            previous_pcm,
        ));
        #[cfg(windows)]
        if let Some(pending) = &mut self.play.pending_play_preload {
            pending.pad_deadline = pad_deadline;
        }
        tracing::info!(chart_id, generation, "play preload started");
        generation
    }
}

pub(super) fn play_preload_session_options(
    app_config: &AppConfig,
    profile: &ProfileConfig,
    mode: bmz_core::key_mode::InputKeyMode,
    mut options: PlayStartOptions,
) -> PlaySessionOptions {
    options.hs_fix = hs_fix_option_from_profile(profile.play_mode_config(mode).hs_fix);
    play_session_options_from_start(app_config, options)
}
