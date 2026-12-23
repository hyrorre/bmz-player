use super::*;

const VIEWER_SHORT_SEEK_US: i64 = 3_000_000;
const VIEWER_SNAPPED_SEEK_US: i64 = 5_000_000;
const VIEWER_SEEK_INTERVAL: Duration = Duration::from_millis(16);

pub(super) struct SelectViewer {
    pub(super) library: LibraryDatabase,
    pub(super) cleanup: Arc<bootstrap::ViewerLibraryCleanup>,
    pub(super) profile: ProfileConfig,
    session_mode: SessionMode,
    hs_fix_option: HsFixOption,
}

struct ViewerChart {
    id: i64,
    path: PathBuf,
    seed: u64,
    start_time: TimeUs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ViewerSeek {
    Measures(i32),
    Seconds(i64),
    SnappedSeconds(i64),
    Home,
}

#[derive(Default)]
pub(super) struct ViewerSeeks {
    pending: Option<SeekBatch>,
    last_started: Option<Instant>,
    latency: Option<SeekLatency>,
}

struct SeekBatch {
    input_generation: u64,
    target: TimeUs,
    input_at: Instant,
    count: u32,
}

struct SeekLatency {
    input_at: Instant,
    target: TimeUs,
    generation: u64,
    audio: Option<Arc<std::sync::OnceLock<Instant>>>,
    first_frame: Option<Instant>,
}

impl ViewerSeeks {
    fn push(
        &mut self,
        chart: &PlayableChart,
        input_generation: u64,
        current: TimeUs,
        seek: ViewerSeek,
        input_at: Instant,
    ) {
        let previous =
            self.pending.take().filter(|batch| batch.input_generation == input_generation);
        // Apply snapping and clamping to each operation in the order it arrived.
        let from = previous.as_ref().map_or(current, |batch| batch.target);
        self.pending = Some(SeekBatch {
            input_generation,
            target: viewer_seek_target(chart, from, seek),
            input_at,
            count: previous.map_or(1, |batch| batch.count.saturating_add(1)),
        });
    }

    fn deadline(&self) -> Option<Instant> {
        self.pending.as_ref()?;
        self.last_started.map(|at| at + VIEWER_SEEK_INTERVAL)
    }

    fn take_ready(&mut self, now: Instant, force: bool) -> Option<SeekBatch> {
        if !force && self.deadline().is_some_and(|at| at > now) {
            return None;
        }
        self.pending.take()
    }
}

impl WinitApp {
    pub(super) fn play_library(&self) -> &LibraryDatabase {
        self.select_viewer.as_ref().map_or(&self.boot.library_db, |viewer| &viewer.library)
    }

    pub(super) fn open_select_viewer(&mut self, path: &Path) -> Result<()> {
        let path = crate::chart_asset::canonical_chart_path(path)?;
        let cleanup = Arc::new(bootstrap::ViewerLibraryCleanup::new());
        crate::storage::migration::migrate_library_db(&cleanup.path)?;
        let mut library = LibraryDatabase::open(&cleanup.path)?;
        let seed = self.viewer_random_seed();
        let (id, start_time) = bootstrap::import_viewer_chart(
            &mut library,
            &path,
            0,
            seed,
            Some(&self.boot.app_paths.library_db),
        )?;
        self.select_viewer = Some(Box::new(SelectViewer {
            library,
            cleanup,
            profile: self.boot.profile_config.clone(),
            session_mode: self.select.session_mode,
            hs_fix_option: self.select.hs_fix_option,
        }));
        self.viewer_mode = true;
        self.clear_scene_input();
        self.start_viewer_chart(ViewerChart { id, path, seed, start_time }, false, None, None)
    }

    /// Restore settings before a Select return or process exit.
    pub(super) fn restore_select_viewer_state(&mut self) -> bool {
        let Some(viewer) = self.select_viewer.take() else { return false };
        self.reset_viewer_playback();
        self.viewer_mode = false;
        self.viewer_waiting = false;
        *self.viewer_seeks = ViewerSeeks::default();
        self.viewer_chart_path = None;
        self.viewer_bms_random_seed = None;
        self.play.practice_chart_zero_time = None;
        self.play.last_play_snapshot = None;
        self.play.last_started_chart_id = None;
        self.play.last_battle_target = None;
        self.clear_play_meta_image_state();
        self.boot.profile_config = viewer.profile;
        self.select.session_mode = viewer.session_mode;
        self.select.hs_fix_option = viewer.hs_fix_option;
        true
    }

    pub(super) fn return_from_select_viewer(&mut self) -> bool {
        if !self.restore_select_viewer_state() {
            return false;
        }
        self.clear_scene_input();
        self.sync_realtime_profile_settings();
        self.request_scene_skin(SkinKind::Select);
        self.restart_select_scene_timers();
        if self.integrations.last_scene_kind == Some(AppSceneKind::Select) {
            // The first Play frame may not have presented before an audio failure.
            self.audio.select_bgm_pending = true;
            self.play_pending_select_bgm();
        }
        self.request_redraw();
        true
    }

    pub(super) fn stop_viewer_playback(&mut self) {
        *self.viewer_seeks = ViewerSeeks::default();
        if self.play.active_play.is_some() {
            self.commit_active_play_lane_state_to_profile();
            let pause_result = {
                let active = self.play.active_play.as_mut().expect("checked above");
                let chart_time = active.running.audio.clock().now();
                active.running.pause_viewer_playback(chart_time)
            };
            if let Err(error) = pause_result {
                tracing::warn!(%error, "failed to pause viewer audio while waiting");
            }
            self.invalidate_play_preload();
            self.play.pending_play_start = None;
            self.play.play_ending = None;
            self.result.finished_play = None;
            self.result.result_exit = None;
            self.audio.draining_audio = None;
            self.viewer_paused = false;
            self.viewer_paused_play_elapsed = None;
            self.clear_play_control_holds();
            self.stop_system_sound(crate::system_sound::SoundType::PlayReady);
        } else {
            self.reset_viewer_playback();
        }
        self.viewer_waiting = true;
        if let Some(snapshot) = &mut self.play.last_play_snapshot {
            // 通常の Result 遷移用 fade を解除し、最終 Play frame を待機画面にする。
            snapshot.fadeout_elapsed_ms = None;
        }
    }

    pub(super) fn play_viewer_chart(
        &mut self,
        path: &Path,
        measure: u32,
        battle: bool,
    ) -> Result<()> {
        let path = crate::chart_asset::canonical_chart_path(path)?;

        // RANDOM分岐と実プレイで同じ譜面を使うため、importとPlayStartOptionsへ同じseedを渡す。
        // importが失敗した場合は現在の再生を維持し、成功してから差し替える。
        let bms_random_seed = self.viewer_random_seed();
        self.load_viewer_chart(&path, measure, bms_random_seed, battle, None, None)
    }

    fn viewer_random_seed(&self) -> u64 {
        self.boot
            .profile_config
            .cli_seed()
            .unwrap_or_else(crate::random_option_seed::fresh_bms_random_seed)
    }

    fn load_viewer_chart(
        &mut self,
        path: &Path,
        measure: u32,
        bms_random_seed: u64,
        battle: bool,
        preserved_options: Option<PlayStartOptions>,
        paused_play_elapsed: Option<TimeUs>,
    ) -> Result<()> {
        let (library, encoding_source) = if let Some(viewer) = &mut self.select_viewer {
            (&mut viewer.library, Some(self.boot.app_paths.library_db.as_path()))
        } else {
            (&mut self.boot.library_db, self.boot.viewer_source_library.as_deref())
        };
        let (id, start_time) = bootstrap::import_viewer_chart(
            library,
            path,
            measure,
            bms_random_seed,
            encoding_source,
        )?;
        self.start_viewer_chart(
            ViewerChart { id, path: path.to_path_buf(), seed: bms_random_seed, start_time },
            battle,
            preserved_options,
            paused_play_elapsed,
        )
    }

    fn start_viewer_chart(
        &mut self,
        chart: ViewerChart,
        battle: bool,
        preserved_options: Option<PlayStartOptions>,
        paused_play_elapsed: Option<TimeUs>,
    ) -> Result<()> {
        let ViewerChart { id, path, seed, start_time } = chart;
        let presentation = if self.viewer_chart_path.is_none() && self.select_viewer.is_some() {
            PlayEntryPresentation::Normal
        } else {
            PlayEntryPresentation::ViewerSeek
        };

        tracing::info!(
            chart_id = id,
            path = %path.display(),
            start_time_us = start_time.0,
            "replacing external viewer chart"
        );
        self.reset_viewer_playback();
        self.select.session_mode = viewer_session_mode(battle);
        self.viewer_waiting = false;
        let mut options = viewer_start_options(
            preserved_options.unwrap_or_else(|| self.play_start_options()),
            battle,
            seed,
        );
        if !self.prepare_session_mode_or_show_error(id, &mut options) {
            if !self.return_from_select_viewer() {
                self.viewer_waiting = true;
            }
            bail!("viewer chart is unavailable for the active session mode");
        }
        self.play.practice_chart_zero_time = Some(start_time);
        self.viewer_chart_path = Some(path);
        self.viewer_bms_random_seed = Some(seed);
        self.viewer_paused = paused_play_elapsed.is_some();
        self.viewer_paused_play_elapsed = paused_play_elapsed;
        // A resident viewer can replace Play without leaving it. Recheck the chart
        // on the first displayed frame, even if the audio is still loading.
        if self.integrations.applied_obs_config.rules.is_some() {
            self.integrations.last_obs_event_key = None;
        }
        self.start_play_preload(id, options.clone());
        self.begin_preloaded_play_scene_with_presentation(id, options, presentation);
        Ok(())
    }

    pub(super) fn route_viewer_keyboard(&mut self, event: &Stroke) -> bool {
        if self.viewer_mode
            && self
                .play
                .play_ending
                .as_ref()
                .is_some_and(|ending| ending.completion == PlayEndingCompletion::ViewerExit)
        {
            return true;
        }
        if self.viewer_mode
            && !self.viewer_waiting
            && event.state == ElementState::Pressed
            && event.physical_key == PhysicalKey::Code(KeyCode::Escape)
        {
            if !event.repeat {
                self.begin_viewer_exit_transition("escape pressed during viewer play");
            }
            return true;
        }
        if self.viewer_waiting
            || !self.can_seek_active_play()
            || event.state != ElementState::Pressed
        {
            return false;
        }

        let shift = self.viewer_modifier_held([StandardKey::LShift, StandardKey::RShift]);
        let control = self.viewer_modifier_held([StandardKey::LControl, StandardKey::RControl]);
        let seek = viewer_keyboard_seek(event.physical_key, shift, control);
        if let Some(seek) = seek {
            self.queue_viewer_seek(seek);
            return true;
        }

        if !self.viewer_mode {
            return false;
        }
        if event.repeat {
            return matches!(
                event.physical_key,
                PhysicalKey::Code(KeyCode::Space | KeyCode::F5 | KeyCode::Escape)
            );
        }
        match event.physical_key {
            PhysicalKey::Code(KeyCode::Space) => {
                self.apply_pending_viewer_seek(true);
                if let Err(error) = self.toggle_viewer_pause() {
                    tracing::warn!(%error, "viewer pause toggle failed");
                    self.show_play_toast(format!("Viewer pause failed: {error:#}"));
                }
                true
            }
            PhysicalKey::Code(KeyCode::F5) => {
                if let Err(error) = self.reload_active_viewer(shift) {
                    tracing::warn!(%error, reroll = shift, "viewer reload failed");
                    self.show_play_toast(format!("Viewer reload failed: {error:#}"));
                }
                true
            }
            _ => false,
        }
    }

    pub(super) fn route_waiting_viewer_keyboard(&mut self, event: &Stroke) -> bool {
        if !self.viewer_mode || !self.viewer_waiting {
            return false;
        }
        if self.play.play_ending.is_some() {
            return true;
        }
        if event.state != ElementState::Pressed
            || (self.play.active_play.is_none()
                && event.physical_key != PhysicalKey::Code(KeyCode::Escape))
        {
            return false;
        }

        let shift = self.viewer_modifier_held([StandardKey::LShift, StandardKey::RShift]);
        let control = self.viewer_modifier_held([StandardKey::LControl, StandardKey::RControl]);
        if let Some(seek) = viewer_keyboard_seek(event.physical_key, shift, control) {
            self.queue_viewer_seek(seek);
            return true;
        }
        if event.repeat {
            return matches!(
                event.physical_key,
                PhysicalKey::Code(KeyCode::Space | KeyCode::F5 | KeyCode::Escape)
            );
        }
        match event.physical_key {
            PhysicalKey::Code(KeyCode::Space) => {
                self.queue_viewer_seek(ViewerSeek::Seconds(0));
                self.apply_pending_viewer_seek(true);
                true
            }
            PhysicalKey::Code(KeyCode::F5) => {
                if let Err(error) = self.reload_active_viewer(shift) {
                    tracing::warn!(%error, reroll = shift, "viewer waiting reload failed");
                    self.show_play_toast(format!("Viewer reload failed: {error:#}"));
                }
                true
            }
            PhysicalKey::Code(KeyCode::Escape) => {
                self.begin_viewer_exit_transition("escape pressed while viewer waiting");
                true
            }
            _ => false,
        }
    }

    pub(super) fn route_viewer_mouse_wheel(&mut self, delta: MouseScrollDelta) -> bool {
        if !self.can_seek_active_play() {
            return false;
        }
        if self.play.play_ending.is_some() {
            return true;
        }
        let Some(direction) = viewer_wheel_direction(delta) else {
            return true;
        };
        let shift = self.viewer_modifier_held([StandardKey::LShift, StandardKey::RShift]);
        let control = self.viewer_modifier_held([StandardKey::LControl, StandardKey::RControl]);
        let seek = if control {
            ViewerSeek::SnappedSeconds(i64::from(direction) * VIEWER_SNAPPED_SEEK_US)
        } else if shift {
            ViewerSeek::Measures(direction * 4)
        } else {
            ViewerSeek::Measures(direction)
        };
        self.queue_viewer_seek(seek);
        true
    }

    pub(super) fn begin_viewer_exit_transition(&mut self, reason: &'static str) -> bool {
        if !self.viewer_mode
            || (!self.viewer_waiting
                && self.play.active_play.is_none()
                && self.play.pending_play_start.is_none())
        {
            return false;
        }
        if self
            .play
            .play_ending
            .as_ref()
            .is_some_and(|ending| ending.completion != PlayEndingCompletion::ViewerWait)
        {
            return true;
        }

        tracing::info!(reason, "started viewer exit fadeout");
        *self.viewer_seeks = ViewerSeeks::default();
        if let Some(active) = &mut self.play.active_play {
            let chart_time = active.running.audio.clock().now();
            if let Err(error) = active.running.pause_viewer_playback(chart_time) {
                tracing::warn!(%error, "failed to pause viewer audio during exit");
            }
        }
        self.invalidate_play_preload();
        self.clear_play_control_holds();
        self.stop_system_sound(crate::system_sound::SoundType::PlayReady);
        self.play.play_ending = Some(viewer_exit_ending(Instant::now()));
        self.update_play_ending_snapshot();
        true
    }

    fn viewer_modifier_held<const N: usize>(&self, keys: [StandardKey; N]) -> bool {
        // Viewer の修飾キーは resolver が持つキーボード既定操作。
        self.pressed_scene_controls()
            .any(|control| control.standard().is_some_and(|key| keys.contains(&key)))
    }

    fn can_seek_active_play(&self) -> bool {
        self.play.active_play.as_ref().is_some_and(|active| {
            self.viewer_mode
                || (active.running.seek_options.is_some()
                    && active.running.gameplay.is_running()
                    && self.play.play_ending.is_none())
        })
    }

    pub(super) fn cancel_pending_viewer_seek(&mut self) {
        self.viewer_seeks.pending = None;
    }

    fn queue_viewer_seek(&mut self, seek: ViewerSeek) {
        let Some(active) = &self.play.active_play else { return };
        let conditional_chart = active.running.session.chart.metadata.conditional.is_some();
        self.viewer_seeks.push(
            &active.running.session.chart,
            active.input.generation(),
            active.running.audio.clock().now(),
            seek,
            Instant::now(),
        );
        // The next input must see the bar lines selected by the restored branch.
        if conditional_chart {
            self.apply_pending_viewer_seek(true);
        }
    }

    pub(super) fn apply_pending_viewer_seek(&mut self, force: bool) -> bool {
        let now = Instant::now();
        let Some(batch) = self.viewer_seeks.take_ready(now, force) else { return false };
        if !self.can_seek_active_play()
            || self.play.play_ending.as_ref().is_some_and(|ending| {
                ending.completion != PlayEndingCompletion::ViewerWait
                    || ending.fadeout_started_at.is_some()
            })
            || !self.play.active_play.as_ref().is_some_and(|play| {
                play.input.generation() == batch.input_generation
                    && (self.viewer_waiting
                        || (!play.running.gameplay.finish_requested()
                            && !play.running.gameplay.end_request_active()))
            })
        {
            return false;
        }
        self.viewer_seeks.last_started = Some(now);
        let result = self.seek_active_viewer(&batch);
        if let Err(error) = &result {
            tracing::warn!(%error, target_time_us = batch.target.0, "viewer seek failed");
            self.show_play_toast(format!("Viewer seek failed: {error:#}"));
        }
        self.request_redraw();
        result.is_ok()
    }

    pub(super) fn schedule_pending_viewer_seek(
        &self,
        event_loop: &winit::event_loop::ActiveEventLoop,
    ) {
        if let Some(deadline) = self.viewer_seeks.deadline()
            && match event_loop.control_flow() {
                winit::event_loop::ControlFlow::Wait => true,
                winit::event_loop::ControlFlow::WaitUntil(earlier) => deadline < earlier,
                winit::event_loop::ControlFlow::Poll => false,
            }
        {
            event_loop.set_control_flow(winit::event_loop::ControlFlow::WaitUntil(deadline));
        }
    }

    fn seek_active_viewer(&mut self, batch: &SeekBatch) -> Result<()> {
        let started = Instant::now();
        self.commit_active_play_lane_state_to_profile();
        let target = batch.target;
        let active = self.play.active_play.as_ref().context("viewer play is not active")?;
        let running = &active.running;
        let mut session_options =
            viewer_seek_options(self.viewer_mode, running.seek_options.as_deref(), || {
                let mut options = self.active_play_retry_options(ResultRetryMode::SameArrange);
                options.freq_audio_mode = running.applied_arrange.freq_audio_mode;
                crate::screens::play_start::apply_freq_option(&mut options, 0);
                let mut session_options =
                    play_session_options_from_start(&self.play_session_app_config(), options);
                session_options.assist_runtime = running.session.assist;
                session_options.ln_policy_setting = self.boot.profile_config.play.ln_mode_policy;
                session_options.rule_mode = self.boot.profile_config.play.rule_mode;
                session_options
            })?;
        session_options.sample_rate = running.audio.engine.output_sample_rate();
        let input = SharedInputBackend::default();
        let mut session = build_viewer_seek_session(
            Arc::clone(&running.seek_chart),
            running.seek_best_lamp,
            running.session.play_config_key_mode,
            &self.boot.profile_config,
            session_options,
            input.clone(),
            running.seek_chart_index.as_ref(),
        );
        session.audio_clock.set_playback_rate_percent(running.playback_rate_percent);
        session.audio_mix.chart_normalization_gain =
            running.session.audio_mix.chart_normalization_gain;
        session.missed_note_fall = self.play_skin_has_missed_note_target();

        let effects = self.gameplay_sound_output();
        let profile_latency =
            tracing::enabled!(target: "bmz_player::viewer_seek", tracing::Level::DEBUG);
        let audio_marker = (profile_latency && !self.viewer_paused).then(Arc::default);
        let (carryover_count, feedback, generation) = {
            let active = self.play.active_play.as_mut().context("viewer play ended during seek")?;
            let chart_index = session.judge.chart_index().cloned();
            let previous = std::mem::replace(
                &mut active.running.gameplay,
                crate::gameplay_runtime::GameplayClient::new(session),
            );
            if !self.viewer_mode
                && let Some(profile) = &self.play.key_press_profile
            {
                // Autoplay/replay seeks replace the worker but keep the same profile.
                active.running.gameplay.track_key_presses(profile);
            }
            // The ending still needs its result if the replacement cannot start.
            let ending = if matches!(
                previous.session.state,
                bmz_gameplay::session::PlayState::Finished
                    | bmz_gameplay::session::PlayState::Failed
            ) {
                Some((previous, active.running.audio.clock()))
            } else {
                drop(previous);
                None
            };
            let restarted = active
                .running
                .start_viewer_seek(target, self.viewer_paused, audio_marker.clone())
                .and_then(|carryover_count| {
                    if let Err(error) = active.running.start_gameplay_runtime(
                        effects,
                        self.boot.profile_config.lane.hispeed_transition_ms,
                    ) {
                        active.running.audio.engine.set_playback_paused(true);
                        return Err(error);
                    }
                    Ok(carryover_count)
                });
            let carryover_count = match restarted {
                Ok(count) => count,
                Err(error) => {
                    if let Some((previous, clock)) = ending {
                        active.running.audio.restore_clock(&clock);
                        active.running.gameplay = previous;
                    } else {
                        self.abort_pending_play_start();
                    }
                    return Err(error);
                }
            };
            active.running.seek_chart_index = chart_index;
            active.input = input;
            active.running.play_duration_ms = None;
            active.running.finished = None;
            active.running.pending_finished = None;
            active.running.finish_error = None;
            active.running.result_graph =
                crate::screens::result_model::ResultGraphCollector::default();
            active.running.failed_video_bga.clear();
            crate::video_bga::prepare_reused_video_decoders_for_seek(
                &mut active.running.video_bga_decoders,
            );
            let feedback = viewer_seek_feedback(&active.running.session.chart, target);
            (carryover_count, feedback, active.input.generation())
        };
        self.viewer_seeks.latency = profile_latency.then_some(SeekLatency {
            input_at: batch.input_at,
            target,
            generation,
            audio: audio_marker,
            first_frame: None,
        });
        self.play.viewer_ready_timer_offset = self.viewer_ready_elapsed_time().unwrap_or(TimeUs(0));
        self.play.play_entry_presentation = PlayEntryPresentation::ViewerSeek;
        self.play.play_ready_sound_started_at = Some(Instant::now());
        // A successful seek out of ViewerWait resumes an already ended play.
        // Ordinary seeks within an active play must not fire another start.
        if self.viewer_mode
            && (self.viewer_waiting || self.play.play_ending.is_some())
            && self.integrations.applied_obs_config.rules.is_some()
        {
            self.integrations.last_obs_event_key = None;
        }
        self.play.play_ending = None;
        self.result.finished_play = None;
        self.viewer_waiting = false;
        // The replacement session numbers events from zero even on a
        // forward seek. Never feed the old pending snapshot into this stream.
        self.renderer.reset_play_key_log();
        if let Some(snapshot) = &mut self.play.last_play_snapshot {
            snapshot.skin_events.clear();
        }
        if !self.refresh_viewer_play_snapshot() {
            self.viewer_seeks.latency = None;
        }
        self.sync_input_capture_target();
        tracing::info!(
            target_time_us = target.0,
            carryover_count,
            inputs = batch.count,
            queue_us = started.duration_since(batch.input_at).as_micros() as u64,
            resume_us = batch.input_at.elapsed().as_micros() as u64,
            "viewer seek applied"
        );
        self.show_play_toast(feedback);
        Ok(())
    }

    pub(super) fn record_viewer_seek_present(&mut self) {
        let Some(mut seek) = self.viewer_seeks.latency.take() else { return };
        if !self
            .play
            .active_play
            .as_ref()
            .is_some_and(|play| play.input.generation() == seek.generation)
        {
            return;
        }
        let frame = *seek.first_frame.get_or_insert_with(Instant::now);
        let audio = match &seek.audio {
            Some(marker) => {
                let Some(&audio) = marker.get() else {
                    self.viewer_seeks.latency = Some(seek);
                    return;
                };
                Some(audio)
            }
            None => None,
        };
        let elapsed = |at: Instant| at.duration_since(seek.input_at).as_micros() as u64;
        tracing::debug!(target: "bmz_player::viewer_seek", target_time_us = seek.target.0,
            video_us = elapsed(frame), audio_us = ?audio.map(elapsed), "viewer seek latency");
    }

    fn reload_active_viewer(&mut self, reroll: bool) -> Result<()> {
        self.apply_pending_viewer_seek(true);
        let path = self.viewer_chart_path.clone().context("viewer chart path is unavailable")?;
        let active = self.play.active_play.as_ref().context("viewer play is not active")?;
        let measure = viewer_measure_at_time(
            &active.running.session.chart,
            active.running.audio.clock().now(),
        );
        let seed = if reroll {
            crate::random_option_seed::fresh_bms_random_seed()
        } else {
            self.viewer_bms_random_seed
                .unwrap_or_else(crate::random_option_seed::fresh_bms_random_seed)
        };
        let options =
            (!reroll).then(|| self.active_play_retry_options(ResultRetryMode::SameArrange));
        let paused_play_elapsed = self.viewer_paused.then_some(self.play_elapsed_time());
        let battle = self.select.session_mode == SessionMode::AutoplayBattle;
        self.load_viewer_chart(&path, measure, seed, battle, options, paused_play_elapsed)?;
        self.show_play_toast(if reroll {
            format!("Reloaded measure {measure} with a new RANDOM")
        } else {
            format!("Reloaded measure {measure}")
        });
        Ok(())
    }

    fn toggle_viewer_pause(&mut self) -> Result<()> {
        if !self.play.active_play.as_ref().is_some_and(|play| play.running.gameplay.is_running()) {
            return Ok(());
        }
        if self.viewer_paused {
            let frozen_play_elapsed =
                self.viewer_paused_play_elapsed.unwrap_or_else(|| self.play_elapsed_time());
            let chart_time = {
                let active = self.play.active_play.as_mut().context("viewer play is not active")?;
                active.running.resume_viewer_playback()?;
                active.running.audio.clock().now()
            };
            self.viewer_paused = false;
            self.viewer_paused_play_elapsed = None;
            self.play.play_scene_started_at = instant_for_elapsed(frozen_play_elapsed);
            self.show_play_toast(viewer_resume_feedback(chart_time));
        } else {
            let frozen_play_elapsed = self.play_elapsed_time();
            let chart_time = {
                let active = self.play.active_play.as_mut().context("viewer play is not active")?;
                let chart_time = active.running.audio.clock().now();
                active.running.pause_viewer_playback(chart_time)?;
                chart_time
            };
            self.viewer_paused = true;
            self.viewer_paused_play_elapsed = Some(frozen_play_elapsed);
            if let Some(snapshot) = &mut self.play.last_play_snapshot {
                snapshot.time = chart_time;
                snapshot.play_elapsed_time = frozen_play_elapsed;
            }
            self.show_play_toast(viewer_pause_feedback(chart_time));
        }
        Ok(())
    }

    pub(super) fn refresh_viewer_play_snapshot(&mut self) -> bool {
        let play_elapsed = self.play_elapsed_time();
        let ready_elapsed = self.viewer_ready_elapsed_time();
        let Some(active) = &mut self.play.active_play else { return false };
        let Ok(frame) = consume_running_play_snapshot(&mut active.running, play_elapsed) else {
            return false;
        };
        let mut snapshot = frame.render_snapshot;
        if self.viewer_paused {
            snapshot.time = active.running.audio.clock().now();
        }
        // Resolve texture IDs from the worker's original slots, even at the same time.
        super::play_loop_flow::update_play_snapshot_bga(
            &mut self.renderer,
            &mut active.running,
            &mut snapshot,
        );
        snapshot.ready_elapsed_time = ready_elapsed;
        snapshot.seamless_play_entry = self.play.play_entry_presentation.is_seamless();
        snapshot.stagefile_background = self.play.play_stagefile_loaded;
        snapshot.stagefile_image_size = self.play.play_stagefile_size;
        snapshot.backbmp_background = self.play.play_backbmp_loaded;
        self.apply_profile_fast_slow_filter(&mut snapshot);
        self.apply_course_skin_context(&mut snapshot);
        self.apply_play_table_text(&mut snapshot);
        self.play.last_play_snapshot = Some(snapshot);
        true
    }

    fn viewer_ready_elapsed_time(&self) -> Option<TimeUs> {
        if self.viewer_paused
            && let Some(snapshot) = &self.play.last_play_snapshot
        {
            return snapshot.ready_elapsed_time;
        }
        self.play_ready_animation_elapsed_time()
    }

    /// ViewerのPlay/待機画面を明示的に抜け、プロセスを終了する。
    pub(super) fn finish_viewer_exit(&mut self, reason: &'static str) -> bool {
        if !self.viewer_mode
            || (!self.viewer_waiting
                && self.play.active_play.is_none()
                && self.play.pending_play_start.is_none()
                && self.play.play_ending.is_none())
        {
            return false;
        }

        tracing::info!(reason, "leaving viewer playback");
        // 自然終了時は待機へ入る前に通知済み。保持中のactive_playだけを見て
        // Select退出時に二重通知しない。
        if !self.viewer_waiting
            && (self.play.active_play.is_some() || self.play.pending_play_start.is_some())
        {
            self.notify_obs_play_ended();
        }
        if self.return_from_select_viewer() {
            return true;
        }
        let completed_fadeout_ms = self
            .play_fadeout_duration(PlayEndingCompletion::ViewerExit)
            .as_millis()
            .min(i32::MAX as u128) as i32;
        self.reset_viewer_playback();
        self.viewer_waiting = false;
        self.viewer_chart_path = None;
        self.viewer_bms_random_seed = None;
        complete_viewer_exit_fade(&mut self.play.last_play_snapshot, completed_fadeout_ms);
        self.shutdown_requested.store(true, Ordering::SeqCst);
        self.request_redraw();
        true
    }

    /// 最終Play frameで待機中のE1/E2/E3物理holdを退出操作へ同期する。
    pub(super) fn sync_viewer_wait_exit_holds(&mut self) -> bool {
        if !self.viewer_mode || !self.viewer_waiting {
            return false;
        }
        let e1_held = self.input.select_e_action_holds.contains(&InputActionConfig::E1);
        let e2_held = self.input.select_e_action_holds.contains(&InputActionConfig::E2);
        let e3_held = self.input.select_e_action_holds.contains(&InputActionConfig::E3);
        self.play.play_e1_held = e1_held;
        self.play.play_e2_held = e2_held;
        self.play.play_e3_held = e3_held;
        self.update_play_exit_hold_timer();
        if self.boot.profile_config.play.play_exit_hold_ms == 0
            && self.stop_play_if_exit_hold_elapsed()
        {
            self.clear_play_control_holds();
            return true;
        }
        if play_exit_chord_pressed(e2_held, e3_held) {
            return self.begin_viewer_exit_transition("E2+E3 pressed while viewer waiting");
        }
        false
    }

    fn reset_viewer_playback(&mut self) {
        self.viewer_paused = false;
        self.viewer_paused_play_elapsed = None;
        self.stop_select_preview();
        if let Some(manager) = &self.audio.system_sound {
            manager.stop_all_bgm();
        }
        if let Some(audio) = &self.result.result_skin_audio {
            audio.stop_all();
        }
        self.play.pending_decide = None;
        self.result.finished_play = None;
        self.result.result_exit = None;
        self.clear_pending_play_start();
        self.audio.draining_audio = None;
        self.play.play_media_cache = None;
    }
}

pub(super) fn complete_viewer_exit_fade(snapshot: &mut Option<RenderSnapshot>, fadeout_ms: i32) {
    let snapshot = snapshot.get_or_insert_with(RenderSnapshot::default);
    snapshot.fadeout_elapsed_ms =
        Some(fadeout_ms.max(bmz_render::snapshot::DEFAULT_PLAY_FADEOUT_DURATION_MS));
}

const fn viewer_session_mode(battle: bool) -> SessionMode {
    if battle { SessionMode::AutoplayBattle } else { SessionMode::Autoplay }
}

fn viewer_start_options(
    mut options: PlayStartOptions,
    battle: bool,
    bms_random_seed: u64,
) -> PlayStartOptions {
    crate::screens::play_start::apply_freq_option(&mut options, 0);
    options.session_mode = viewer_session_mode(battle);
    options.autoplay = true;
    options.score_save_disabled = true;
    options.bms_random_seed = Some(bms_random_seed);
    options
}

fn instant_for_elapsed(elapsed: TimeUs) -> Instant {
    let micros = elapsed.0.max(0) as u64;
    Instant::now().checked_sub(Duration::from_micros(micros)).unwrap_or_else(Instant::now)
}

fn viewer_seek_options(
    viewer_mode: bool,
    started: Option<&crate::screens::play_session::PlaySessionOptions>,
    viewer_autoplay_options: impl FnOnce() -> crate::screens::play_session::PlaySessionOptions,
) -> Result<crate::screens::play_session::PlaySessionOptions> {
    match started {
        Some(options) if !viewer_mode || options.replay_player.is_some() => Ok(options.clone()),
        _ if viewer_mode => Ok(viewer_autoplay_options()),
        _ => anyhow::bail!("playback seek options are unavailable"),
    }
}

fn build_viewer_seek_session(
    chart: Arc<PlayableChart>,
    best_lamp: u8,
    play_config_key_mode: KeyMode,
    profile: &ProfileConfig,
    mut options: crate::screens::play_session::PlaySessionOptions,
    input: SharedInputBackend,
    chart_index: Option<&Arc<bmz_gameplay::judge::engine::ChartIndex>>,
) -> bmz_gameplay::session::GameSession {
    // The reused chart already contains the Battle presentation's duplicated 2P lanes.
    // Preserve the source mode so those lanes remain separate from the player's score.
    options.play_config_key_mode = Some(play_config_key_mode);
    let mut session = crate::screens::play_session::build_game_session_reusing_chart_index(
        chart,
        profile,
        options,
        Box::new(input),
        chart_index,
    );
    session.conditional.best_lamp = best_lamp;
    session
}

fn viewer_pause_feedback(chart_time: TimeUs) -> String {
    format!("Paused at {:.3} s", chart_time.0 as f64 / 1_000_000.0)
}

fn viewer_resume_feedback(chart_time: TimeUs) -> String {
    format!("Resumed at {:.3} s", chart_time.0 as f64 / 1_000_000.0)
}

fn viewer_wheel_direction(delta: MouseScrollDelta) -> Option<i32> {
    let amount = match delta {
        MouseScrollDelta::LineDelta(_, y) => f64::from(y),
        MouseScrollDelta::PixelDelta(position) => position.y,
    };
    (amount != 0.0).then_some(if amount > 0.0 { 1 } else { -1 })
}

fn viewer_keyboard_seek(key: PhysicalKey, shift: bool, control: bool) -> Option<ViewerSeek> {
    match key {
        PhysicalKey::Code(KeyCode::ArrowLeft) => Some(if shift {
            ViewerSeek::Seconds(-VIEWER_SHORT_SEEK_US)
        } else {
            ViewerSeek::Measures(-1)
        }),
        PhysicalKey::Code(KeyCode::ArrowRight) => Some(if shift {
            ViewerSeek::Seconds(VIEWER_SHORT_SEEK_US)
        } else {
            ViewerSeek::Measures(1)
        }),
        PhysicalKey::Code(KeyCode::ArrowUp) => Some(if control {
            ViewerSeek::SnappedSeconds(VIEWER_SNAPPED_SEEK_US)
        } else if shift {
            ViewerSeek::Measures(4)
        } else {
            ViewerSeek::Measures(1)
        }),
        PhysicalKey::Code(KeyCode::ArrowDown) => Some(if control {
            ViewerSeek::SnappedSeconds(-VIEWER_SNAPPED_SEEK_US)
        } else if shift {
            ViewerSeek::Measures(-4)
        } else {
            ViewerSeek::Measures(-1)
        }),
        PhysicalKey::Code(KeyCode::Home) => Some(ViewerSeek::Home),
        _ => None,
    }
}

fn viewer_measure_at_time(chart: &PlayableChart, time: TimeUs) -> u32 {
    chart.bar_lines.iter().take_while(|bar| bar.time <= time).last().map_or(0, |bar| bar.measure)
}

fn viewer_seek_target(chart: &PlayableChart, current: TimeUs, seek: ViewerSeek) -> TimeUs {
    let clamp = |time: TimeUs| TimeUs(time.0.clamp(0, chart.end_time.0.max(0)));
    match seek {
        ViewerSeek::Home => chart.bar_lines.first().map_or(TimeUs(0), |bar| bar.time),
        ViewerSeek::Seconds(delta) => clamp(TimeUs(current.0.saturating_add(delta))),
        ViewerSeek::SnappedSeconds(delta) => {
            let raw = clamp(TimeUs(current.0.saturating_add(delta)));
            chart.bar_lines.iter().take_while(|bar| bar.time <= raw).last().map_or_else(
                || chart.bar_lines.first().map_or(TimeUs(0), |bar| bar.time),
                |bar| bar.time,
            )
        }
        ViewerSeek::Measures(delta) => {
            let bars = &chart.bar_lines;
            if bars.is_empty() {
                return TimeUs(0);
            }
            let current_index = bars.partition_point(|bar| bar.time <= current).saturating_sub(1);
            let target_index = if delta < 0 {
                current_index.saturating_sub(delta.unsigned_abs() as usize)
            } else {
                current_index.saturating_add(delta as usize).min(bars.len() - 1)
            };
            bars[target_index].time
        }
    }
}

fn viewer_seek_feedback(chart: &PlayableChart, target: TimeUs) -> String {
    let measure = viewer_measure_at_time(chart, target);
    format!("Measure {measure}  {:.3}s", target.0 as f64 / 1_000_000.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bmz_chart::model::BarLine;
    use bmz_core::time::ChartTick;

    fn chart_with_bars() -> PlayableChart {
        let mut chart = crate::app::tests::app_test_chart();
        chart.bar_lines = (0..=5)
            .map(|measure| BarLine {
                measure,
                sub_tick: 0,
                tick: ChartTick(u64::from(measure) * 192),
                time: TimeUs(1_000_000 + i64::from(measure) * 2_000_000),
            })
            .collect();
        chart.end_time = TimeUs(12_000_000);
        chart
    }

    #[test]
    fn seek_burst_keeps_sequential_snapping_and_waits_for_the_next_slot() {
        let now = Instant::now();
        let chart = chart_with_bars();
        let mut seeks = ViewerSeeks { last_started: Some(now), ..Default::default() };
        let steps = [
            ViewerSeek::Home,
            ViewerSeek::Measures(-1),
            ViewerSeek::SnappedSeconds(5_000_000),
            ViewerSeek::Seconds(1_400_000),
            ViewerSeek::Measures(1),
        ];
        let original = TimeUs(5_200_000);
        let expected =
            steps.into_iter().fold(original, |from, seek| viewer_seek_target(&chart, from, seek));
        for (i, seek) in steps.into_iter().enumerate() {
            seeks.push(&chart, 1, original, seek, now + Duration::from_millis(i as u64));
        }
        let deadline = now + VIEWER_SEEK_INTERVAL;
        assert!(seeks.take_ready(deadline - Duration::from_millis(1), false).is_none());
        let batch = seeks.take_ready(deadline, false).unwrap();
        assert_eq!(batch.target, expected);
        assert_eq!(batch.count, steps.len() as u32);
        assert!(seeks.take_ready(deadline, false).is_none());
    }

    #[test]
    fn seek_burst_drops_an_old_play_and_allows_an_immediate_first_seek() {
        let now = Instant::now();
        let chart = chart_with_bars();
        let mut seeks = ViewerSeeks::default();
        seeks.push(&chart, 1, TimeUs(7_000_000), ViewerSeek::Home, now);
        seeks.push(&chart, 2, TimeUs(7_000_000), ViewerSeek::Measures(1), now);
        let batch = seeks.take_ready(now, false).unwrap();
        assert_eq!(batch.input_generation, 2);
        assert_eq!(batch.target, TimeUs(9_000_000));
        assert_eq!(batch.count, 1);
    }

    #[test]
    fn external_viewer_start_and_reload_use_neutral_freq() {
        use crate::screens::play_start::apply_freq_option;
        use bmz_core::freq::FreqAudioMode;

        let mut profile_options =
            PlayStartOptions { freq_audio_mode: FreqAudioMode::Speed, ..Default::default() };
        apply_freq_option(&mut profile_options, 12);
        assert_eq!(profile_options.playback_rate_percent, 200);
        let first = viewer_start_options(profile_options, false, 17);
        let mut preserved = first.clone();
        preserved.playback_rate_percent = 300;
        let reloaded = viewer_start_options(preserved, true, 17);
        for start in [first, reloaded] {
            let session_options = play_session_options_from_start(&AppConfig::default(), start);
            assert_eq!(session_options.freq_semitones, 0);
            assert_eq!(session_options.playback_rate_percent, 100);
            assert_eq!(session_options.freq_audio_mode, FreqAudioMode::Speed);
        }
    }

    #[test]
    fn external_viewer_reseeks_with_the_bmson_slice_from_before_the_branch() {
        assert_external_viewer_reseeks_with_bmson_slice("AUTO==1", 0);
    }

    #[test]
    fn external_viewer_reseeks_with_the_preplay_lamp() {
        assert_external_viewer_reseeks_with_bmson_slice("LAMP>0", 5);
    }

    fn viewer_bmson_with_bpm_branch(condition: &str) -> Arc<PlayableChart> {
        let source = r#"{
                "version":"1.0.0",
                "info":{"title":"Seek","artist":"Test","genre":"Test","level":1,
                    "mode_hint":"beat-7k","init_bpm":120,"resolution":240},
                "sound_channels":[{"name":"a.wav","notes":[
                    {"x":0,"y":0,"l":0,"c":false},{"x":1,"y":480,"l":0,"c":true}
                ]}],
                "conditional_blocks":[{"y":120,"branches":[
                    {"when":"CONDITION","bpm_events":[{"y":120,"bpm":240}]},{"default":true}
                ]}]
            }"#
        .replace("CONDITION", condition);
        let chart = bmz_chart::import::import_chart_bytes_with_random_source(
            Path::new("seek.bmson"),
            source.as_bytes(),
            bmz_chart::import::BmsRandomSource::Seed(None),
            false,
        )
        .unwrap()
        .chart;
        Arc::new(chart)
    }

    fn assert_external_viewer_reseeks_with_bmson_slice(condition: &str, best_lamp: u8) {
        use bmz_audio::{engine::AudioEngine, sample::DecodedSample};
        use bmz_core::freq::FreqAudioMode::Frequency;
        use bmz_gameplay::session::{ReplaySeekCache, advance_session_frame};

        let seek_chart = viewer_bmson_with_bpm_branch(condition);
        let id = seek_chart.bgm_events[0].sound;
        let slice_duration = |chart: &PlayableChart| {
            chart.sounds.iter().find(|asset| asset.id == id).unwrap().slice.unwrap().duration_us
        };
        let profile = ProfileConfig::new_default("test", "Test", 1);
        let options = play_session_options_from_start(
            &AppConfig::default(),
            viewer_start_options(PlayStartOptions::default(), false, 17),
        );
        let open_seek = |index: Option<&Arc<bmz_gameplay::judge::engine::ChartIndex>>| {
            build_viewer_seek_session(
                seek_chart.clone(),
                best_lamp,
                KeyMode::K7,
                &profile,
                options.clone(),
                SharedInputBackend::default(),
                index,
            )
        };
        let mut live = open_seek(None);
        let mut cache = ReplaySeekCache::default();
        let mut audio = AudioEngine::new(8_000);
        audio.insert_sample(
            id,
            DecodedSample { channels: 1, sample_rate: 8_000, frames: vec![0.5; 16_000] },
        );
        live.audio_clock.pause_at(TimeUs(400_000));
        live.audio_clock.running = true;
        advance_session_frame(&mut live, &mut audio);
        assert!(!live.conditional.decisions.is_empty());
        assert_eq!(slice_duration(&live.chart), Some(625_000));
        assert_eq!(slice_duration(&seek_chart), Some(1_000_000));

        for target in [TimeUs(800_000), TimeUs(100_000), TimeUs(800_000)] {
            let mut seek = open_seek(live.judge.chart_index());
            cache.prepare(&mut seek, target);
            assert_eq!(seek.conditional.best_lamp, best_lamp);
            if target.0 == 100_000 {
                assert!(seek.conditional.decisions.is_empty());
                assert_eq!(slice_duration(&seek.chart), Some(1_000_000));
            } else {
                let (_, carryover) = seek.bgm_after_seek(target, 1.0, |sound, elapsed| {
                    audio.samples.seek_offset(sound, elapsed, Frequency, 100)
                });
                assert_eq!(seek.audio_clock.playback_rate_percent(), 100);
                assert_eq!(slice_duration(&seek.chart), Some(625_000));
                assert_eq!(carryover.len(), 1);
                assert_eq!(carryover[0].source_slice.unwrap().duration_us, Some(1_000_000));
                assert_eq!(carryover[0].sample_offset_frames, 6_400);
            }
            live = seek;
        }
    }

    #[test]
    fn external_viewer_replay_seek_restores_recorded_inputs_branch_and_freq() {
        use crate::screens::play_session::{
            PreloadedPlaySession, build_prepared_play_session_from_preloaded,
        };
        use bmz_audio::{engine::AudioEngine, sample::DecodedSample};
        use bmz_core::{
            freq::FreqAudioMode::Speed,
            input::{InputDeviceKind, InputKind},
            replay::{BranchDecision, ReplayEvent},
        };
        use bmz_gameplay::{replay::ReplayPlayer, session::ReplaySeekCache};

        let chart = viewer_bmson_with_bpm_branch("LAMP>0");
        let decision = BranchDecision { block: 0, branch: 0, time: TimeUs(250_000) };
        let replay = ReplayPlayer {
            branch_decisions: Some(vec![decision]),
            ..ReplayPlayer::new(vec![ReplayEvent {
                time: TimeUs(625_000),
                lane: Lane::Key1,
                kind: InputKind::Press,
                applied_after: None,
                device_kind: InputDeviceKind::Keyboard,
                scratch_direction: None,
            }])
        };
        let mut start = PlayStartOptions {
            replay_player: Some(replay),
            freq_audio_mode: Speed,
            ..Default::default()
        };
        crate::screens::play_start::apply_freq_option(&mut start, 12);
        let mut options = play_session_options_from_start(&AppConfig::default(), start);
        options.viewer_replay_seek = true;
        let profile = ProfileConfig::new_default("test", "Test", 1);
        assert!(!profile.play.playback_seek_controls);
        let mut audio = AudioEngine::new(8_000);
        for asset in &chart.sounds {
            audio.insert_sample(
                asset.id,
                DecodedSample { channels: 1, sample_rate: 8_000, frames: vec![0.5; 8_000] },
            );
        }
        audio.prepare_chart_audio(&chart, Speed, 200, || false).unwrap();
        let prepared = build_prepared_play_session_from_preloaded(
            PreloadedPlaySession {
                chart: chart.clone(),
                skin_attempt: Default::default(),
                source_ln_profile: Default::default(),
                chart_length_ms: 1_000,
                audio,
                sample_report: Vec::new(),
                chart_normalization_gain: 1.0,
                render_snapshot_cache:
                    crate::screens::play_snapshot::PlayRenderSnapshotCache::from_chart(&chart),
                applied_arrange: Default::default(),
                score_key: crate::storage::score_db::ScoreKey::new(
                    chart.identity.file_sha256,
                    crate::ln_policy::LnScorePolicy::AutoLn,
                ),
                assist_runtime: Default::default(),
                score_save_disabled: true,
                opponent_chart: None,
                ir_source: None,
                archive_resources: None,
            },
            &profile,
            options,
            Box::new(SharedInputBackend::default()),
        );
        let mut cache = ReplaySeekCache::default();
        let mut chart_index = prepared.session.judge.chart_index().cloned();
        for target in [TimeUs(800_000), TimeUs(400_000), TimeUs(800_000)] {
            let options = viewer_seek_options(true, prepared.seek_options.as_deref(), || {
                panic!("Viewer replay must use its recorded start options")
            })
            .unwrap();
            assert_eq!((options.freq_semitones, options.freq_audio_mode), (12, Speed));
            let mut seek = build_viewer_seek_session(
                chart.clone(),
                0,
                KeyMode::K7,
                &profile,
                options,
                SharedInputBackend::default(),
                chart_index.as_ref(),
            );
            assert_eq!(seek.audio_clock.playback_rate_percent(), 200);
            assert_eq!(seek.replay_judge_rate_percent, 200);
            cache.prepare(&mut seek, target);
            assert_eq!(seek.conditional.decisions.as_slice(), std::slice::from_ref(&decision));
            assert!(seek.conditional.evaluations[0].from_replay);
            let past_note = target.0 > 625_000;
            assert_eq!(seek.score.ex_score(), if past_note { 2 } else { 0 });
            assert_eq!(seek.replay_player.as_ref().unwrap().next_index, usize::from(past_note));
            let (_, carryover) = seek.bgm_after_seek(target, 1.0, |sound, elapsed| {
                let (mode, base) = prepared.audio.chart_audio_settings();
                prepared.audio.samples.seek_offset(sound, elapsed, mode, base)
            });
            assert_eq!(carryover[0].sample_offset_frames, target.0 as u64 / 250);
            chart_index = seek.judge.chart_index().cloned();
        }
    }

    #[test]
    fn viewer_battle_seek_keeps_prefix_and_boundary_scores_separate() {
        use bmz_chart::model::{NoteEvent, NoteKind};
        use bmz_core::ids::NoteId;
        use bmz_gameplay::session::{advance_session_frame, prepare_viewer_seek};

        for (source_mode, expanded_mode) in
            [(KeyMode::K5, KeyMode::K10), (KeyMode::K7, KeyMode::K14)]
        {
            let mut chart = crate::app::tests::app_test_chart();
            chart.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(expanded_mode);
            for (index, lane) in [Lane::Key1, Lane::Key8].into_iter().enumerate() {
                for (note_index, time) in [1_000_000, 2_000_000].into_iter().enumerate() {
                    chart.lane_notes[lane.index()].push(NoteEvent {
                        id: NoteId((index * 2 + note_index + 1) as u32),
                        lane,
                        kind: NoteKind::Tap,
                        tick: ChartTick((note_index as u64 + 1) * 192),
                        sub_tick: 0,
                        time: TimeUs(time),
                        sound: None,
                        layered_sounds: Vec::new(),
                        damage: None,
                    });
                }
            }
            chart.total_notes = 4;
            chart.end_time = TimeUs(3_000_000);
            let profile = ProfileConfig::new_default("test", "Test", 1);
            let options = play_session_options_from_start(
                &AppConfig::default(),
                PlayStartOptions {
                    session_mode: SessionMode::AutoplayBattle,
                    autoplay: true,
                    ..Default::default()
                },
            );
            let chart = Arc::new(chart);
            let chart_index = Arc::new(bmz_gameplay::judge::engine::ChartIndex::new(chart.clone()));
            let mut session = build_viewer_seek_session(
                chart,
                0,
                source_mode,
                &profile,
                options,
                SharedInputBackend::default(),
                Some(&chart_index),
            );
            assert!(Arc::ptr_eq(session.judge.chart_index().unwrap(), &chart_index));
            assert!(Arc::ptr_eq(&session.timing_map, chart_index.timing_map()));
            assert_eq!(session.primary_key_mode, source_mode);
            assert_eq!(session.scored_total_notes, 2);
            assert!(session.display_only_lane_mask[Lane::Key8.index()]);

            prepare_viewer_seek(&mut session, TimeUs(2_000_000));
            assert_eq!((session.score.past_notes, session.score.ex_score()), (1, 2));
            let opponent = session.opponent.score.as_ref().unwrap();
            assert_eq!((opponent.past_notes, opponent.ex_score()), (1, 2));

            session.audio_clock = bmz_audio::clock::AudioClock::with_position(
                48_000,
                0,
                2_000_000,
                Arc::new(std::sync::atomic::AtomicU64::new(0)),
                true,
            );
            let mut audio = bmz_audio::engine::AudioEngine::new(48_000);
            advance_session_frame(&mut session, &mut audio);
            assert_eq!(
                (session.score.past_notes, session.score.combo, session.score.ex_score()),
                (2, 2, 4)
            );
            let opponent = session.opponent.score.as_ref().unwrap();
            assert_eq!((opponent.past_notes, opponent.combo, opponent.ex_score()), (2, 2, 4));
            advance_session_frame(&mut session, &mut audio);
            assert_eq!(session.score.ex_score(), 4);
        }
    }

    /// O17-1: an LR2 chart whose KEY1 is stored out of time order (LN end 2002, taps 2002.25 and
    /// 2001.5 ms), imported and built as an AUTOPLAY BATTLE: the 2P lanes score each note once
    /// whether the play starts at 0 or is seeked to 2001 / 2002 / 2003 ms.
    #[test]
    fn viewer_battle_seek_scores_a_2p_note_stored_after_the_resume_cursor_once() {
        use bmz_chart::import::{AssetLookup, BmsRandomSource, import_chart_bytes_with_assets};
        use bmz_chart::model::LongNotePair;
        use bmz_core::ids::NoteId;
        use bmz_gameplay::session::{advance_session_frame, prepare_viewer_seek};

        let text = "#BPM 120\n#WAV01 key.wav\n#00004:00\n#00051:0001\n#00102:0.001\n\
                    #00111:00000001\n#00202:0.001\n#00251:01\n#00211:0001000000000000\n\
                    #00311:0101\n";
        let path = std::path::Path::new("o17.bms");
        let source = BmsRandomSource::Lr2Seed(1);
        let mut imported = import_chart_bytes_with_assets(
            path,
            text.as_bytes(),
            source.clone(),
            AssetLookup::Declared,
        )
        .unwrap();
        bmz_chart::import::openlr2::apply_from_bytes(
            &mut imported.chart,
            path,
            text.as_bytes(),
            &source,
            None,
        )
        .unwrap();
        let mut chart = imported.chart;
        // The Battle presentation: KEY1 duplicated to the display-only 2P lane KEY8.
        let copies: Vec<_> = chart.lane_notes[Lane::Key1.index()]
            .iter()
            .map(|note| bmz_chart::model::NoteEvent {
                lane: Lane::Key8,
                id: NoteId(note.id.0 + 100),
                ..note.clone()
            })
            .collect();
        chart.lane_notes[Lane::Key8.index()] = copies;
        let pairs: Vec<_> = chart
            .long_notes
            .iter()
            .map(|pair| LongNotePair {
                lane: Lane::Key8,
                start_note_id: NoteId(pair.start_note_id.0 + 100),
                end_note_id: NoteId(pair.end_note_id.0 + 100),
                ..pair.clone()
            })
            .collect();
        chart.long_notes.extend(pairs);
        chart.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K14);
        let chart = Arc::new(chart);
        let mut profile = ProfileConfig::new_default("test", "Test", 1);
        profile.play.rule_mode = bmz_gameplay::rule::RuleMode::Lr2;
        let build = || {
            let options = play_session_options_from_start(
                &AppConfig::default(),
                PlayStartOptions {
                    session_mode: SessionMode::AutoplayBattle,
                    autoplay: true,
                    ..Default::default()
                },
            );
            build_viewer_seek_session(
                chart.clone(),
                0,
                KeyMode::K7,
                &profile,
                options,
                SharedInputBackend::default(),
                None,
            )
        };
        let play = |mut session: bmz_gameplay::session::GameSession, from: i64| {
            let mut audio = bmz_audio::engine::AudioEngine::new(48_000);
            let mut now = from;
            while now <= 6_000_000 {
                session.audio_clock.pause_at(TimeUs(now));
                advance_session_frame(&mut session, &mut audio);
                now += 16_667;
            }
            let opponent = session.opponent.score.as_ref().unwrap();
            (
                session.score.ex_score(),
                session.score.past_notes,
                opponent.ex_score(),
                opponent.past_notes,
                opponent.judges.fast_pgreat + opponent.judges.slow_pgreat,
            )
        };
        let full = play(build(), 0);
        assert_eq!(full.2, full.0, "{full:?}");
        for seek in [2_001_000, 2_002_000, 2_003_000] {
            let mut session = build();
            prepare_viewer_seek(&mut session, TimeUs(seek));
            assert_eq!(play(session, seek), full, "seek {seek}");
        }
    }

    /// PR #291 review: an LR2 AUTO seek into a chart with a FREE ZONE (`SG`) whose inner scratch
    /// taps are stored out of time order (2002.25 ms before 2001.5 ms). The seek keeps the past
    /// input suppressed, and the inner notes before the seek are consumed on the judge side, so
    /// the play from the seek ends with the EX score of the play from the start, whether or not
    /// a scratch tap closes the zone, at every update interval.
    #[test]
    fn viewer_lr2_auto_seek_into_a_free_zone_matches_the_play_from_the_start() {
        use bmz_chart::import::{AssetLookup, BmsRandomSource, import_chart_bytes_with_assets};
        use bmz_core::input::{InputKind, InputSource};
        use bmz_gameplay::session::{ReplaySeekCache, advance_session_frame};

        let base = "#PLAYER 1\n#TITLE PR291 FREE ZONE Seek\n#BPM 120\n#WAV01 key.wav\n\
                    #00004:00\n#00056:0001\n#00102:0.001\n#00116:00000001\n#00202:0.001\n\
                    #00256:01\n#00216:0001000000000000\n#00418:01\n#001SG:01\n#003SG:01\n";
        use bmz_gameplay::rule::RuleMode;
        for (name, text, rule) in [
            ("LR2 trailing scratch", format!("{base}#00316:01\n"), RuleMode::Lr2),
            ("LR2 no trailing", base.into(), RuleMode::Lr2),
            ("beatoraja trailing scratch", format!("{base}#00316:01\n"), RuleMode::Beatoraja),
            ("beatoraja no trailing", base.into(), RuleMode::Beatoraja),
        ] {
            let path = std::path::Path::new("pr291.bms");
            let source = BmsRandomSource::Lr2Seed(1);
            let mut imported = import_chart_bytes_with_assets(
                path,
                text.as_bytes(),
                source.clone(),
                AssetLookup::Declared,
            )
            .unwrap();
            bmz_chart::import::openlr2::apply_from_bytes(
                &mut imported.chart,
                path,
                text.as_bytes(),
                &source,
                None,
            )
            .unwrap();
            let chart = Arc::new(imported.chart);
            let mut profile = ProfileConfig::new_default("test", "Test", 1);
            profile.play.rule_mode = rule;
            let build = || {
                let options = play_session_options_from_start(
                    &AppConfig::default(),
                    PlayStartOptions { autoplay: true, ..Default::default() },
                );
                build_viewer_seek_session(
                    chart.clone(),
                    0,
                    KeyMode::K7,
                    &profile,
                    options,
                    SharedInputBackend::default(),
                    None,
                )
            };
            let play = |mut session: bmz_gameplay::session::GameSession, from: i64, step: i64| {
                let mut audio = bmz_audio::engine::AudioEngine::new(48_000);
                let mut past_press = false;
                let mut presses = 0;
                let mut now = from;
                while now <= 6_000_000 {
                    session.audio_clock.pause_at(TimeUs(now));
                    let frame = advance_session_frame(&mut session, &mut audio);
                    for event in frame.skin_events {
                        if let bmz_gameplay::session::SkinRuntimeEventKind::Input(input) =
                            event.kind
                            && input.kind == InputKind::Press
                            && input.source == InputSource::Auto
                        {
                            presses += 1;
                            past_press |= input.time.0 < from;
                        }
                    }
                    now += step;
                }
                (
                    session.score.ex_score(),
                    session.score.past_notes,
                    past_press,
                    presses,
                    session.state == bmz_gameplay::session::PlayState::Finished,
                )
            };
            for step in [16_667, 1_000, 400] {
                let full = play(build(), 0, step);
                if rule == RuleMode::Lr2 {
                    assert_eq!(full.0, 4, "{name} straight play, step {step}");
                }
                assert!(full.3 > 0, "{name} step {step}: AUTO pressed nothing");
                // A seek strictly inside the zone after one inner tap (2002.1 ms) does not settle the
                // zone in the other rules (#285); LR2 does.
                let seeks: &[i64] = if rule == RuleMode::Lr2 {
                    &[2_002_000, 2_001_000, 2_002_100, 2_004_500]
                } else {
                    &[2_002_000, 2_001_000, 2_004_500]
                };
                for &seek in seeks {
                    let mut session = build();
                    ReplaySeekCache::default().prepare(&mut session, TimeUs(seek));
                    let seeked = play(session, seek, step);
                    assert!(!seeked.2, "{name} seek {seek} step {step}: a past press was emitted");
                    assert_eq!(
                        seeked.4, full.4,
                        "{name} seek {seek} step {step}: the play end differs"
                    );
                    // Only LR2 settles a seek like the play from the start; the other rules
                    // score the zone differently there (PGREAT by the seek, GOOD in play).
                    if rule == RuleMode::Lr2 {
                        assert_eq!(
                            (seeked.0, seeked.1),
                            (full.0, full.1),
                            "{name} seek {seek} step {step}"
                        );
                    }
                }
            }
        }
    }

    /// #285 and #291: an AUTOPLAY seek to the start, the inside or the end of a FREE ZONE, or past
    /// it, lets the song finish as the play from the start does, in every rule: 2 judgements, EX
    /// 4, the judge exhausted, the same gauge and no press for a note before the seek, at the
    /// update intervals of 16.667 ms and 1 ms. Each chart is loaded as the play start loads it
    /// (`preload.rs`): imported, and read again with OpenLR2's clock only under LR2. (The
    /// beatoraja GOOD of #291's chart needs the LR2-read chart judged by beatoraja's rules, which
    /// no play start produces; it is covered by the gameplay test `fz285_3b`.)
    #[test]
    fn viewer_auto_seek_into_a_free_zone_finishes_like_the_play_from_the_start() {
        use bmz_chart::import::{AssetLookup, BmsRandomSource, import_chart_bytes_with_assets};
        use bmz_core::input::{InputKind, InputSource};
        use bmz_gameplay::rule::RuleMode;
        use bmz_gameplay::session::{
            PlayState, ReplaySeekCache, SkinRuntimeEventKind, advance_session_frame,
        };

        let issue_285 = "#PLAYER 1\n#TITLE Issue 285\n#BPM 120\n#WAV01 a.wav\n#WAV02 b.wav\n\
                         #001SG:01\n#00116:01\n#003SG:01\n#00411:01\n";
        let issue_291 = "#PLAYER 1\n#TITLE PR291 FREE ZONE Seek\n#BPM 120\n#WAV01 key.wav\n\
                         #00004:00\n#00056:0001\n#00102:0.001\n#00116:00000001\n#00202:0.001\n\
                         #00256:01\n#00216:0001000000000000\n#00418:01\n#001SG:01\n#003SG:01\n";
        let issue_291_trailing = format!("{issue_291}#00316:01\n");
        let charts: [(&str, &str, &[i64]); 3] = [
            (
                "#285",
                issue_285,
                &[2_000_000, 2_500_000, 4_000_000, 5_000_000, 6_000_000, 6_001_000, 7_000_000],
            ),
            (
                "#291",
                issue_291,
                &[1_999_000, 2_001_000, 2_002_100, 2_004_000, 2_004_500, 3_000_000],
            ),
            (
                "#291 with the trailing scratch",
                &issue_291_trailing,
                &[1_999_000, 2_001_000, 2_002_100, 2_004_000, 2_004_500, 3_000_000],
            ),
        ];
        for (name, text, seeks) in charts {
            for rule in [RuleMode::Beatoraja, RuleMode::Lr2Oraja, RuleMode::Dx, RuleMode::Lr2] {
                let path = std::path::Path::new("free_zone.bms");
                let source = BmsRandomSource::Lr2Seed(1);
                let mut imported = import_chart_bytes_with_assets(
                    path,
                    text.as_bytes(),
                    source.clone(),
                    AssetLookup::Declared,
                )
                .unwrap();
                if rule == RuleMode::Lr2 {
                    bmz_chart::import::openlr2::apply_from_bytes(
                        &mut imported.chart,
                        path,
                        text.as_bytes(),
                        &source,
                        None,
                    )
                    .unwrap();
                }
                let chart = Arc::new(imported.chart);
                let mut profile = ProfileConfig::new_default("test", "Test", 1);
                profile.play.rule_mode = rule;
                let build = || {
                    let options = play_session_options_from_start(
                        &AppConfig::default(),
                        PlayStartOptions { autoplay: true, ..Default::default() },
                    );
                    build_viewer_seek_session(
                        chart.clone(),
                        0,
                        KeyMode::K7,
                        &profile,
                        options,
                        SharedInputBackend::default(),
                        None,
                    )
                };
                let play =
                    |mut session: bmz_gameplay::session::GameSession, from: i64, step: i64| {
                        let mut audio = bmz_audio::engine::AudioEngine::new(48_000);
                        let mut past_press = false;
                        let mut now = from;
                        while now <= 16_000_000 {
                            session.audio_clock.pause_at(TimeUs(now));
                            let frame = advance_session_frame(&mut session, &mut audio);
                            for event in frame.skin_events {
                                if let SkinRuntimeEventKind::Input(input) = event.kind
                                    && input.kind == InputKind::Press
                                    && input.source == InputSource::Auto
                                {
                                    past_press |= input.time.0 < from;
                                }
                            }
                            now += step;
                        }
                        (
                            session.state == PlayState::Finished,
                            session.judge.is_exhausted(&session.chart),
                            session.score.past_notes,
                            session.score.ex_score(),
                            format!("{:.4}", session.gauge.current().value),
                            past_press,
                        )
                    };
                for step in [16_667, 1_000] {
                    let full = play(build(), 0, step);
                    assert_eq!(
                        (full.0, full.1, full.2, full.3),
                        (true, true, 2, 4),
                        "{name} {rule:?} straight play, step {step}"
                    );
                    for &seek in seeks {
                        let mut session = build();
                        ReplaySeekCache::default().prepare(&mut session, TimeUs(seek));
                        assert_eq!(
                            play(session, seek, step),
                            full,
                            "{name} {rule:?} seek {seek} step {step}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    #[ignore = "release CPU benchmark; run alone with --ignored --nocapture"]
    fn profile_replay_seek_chart_index() {
        use bmz_chart::model::{LongNoteMode, LongNotePair, LongNoteStyle, NoteEvent, NoteKind};
        use bmz_core::{
            ids::NoteId,
            input::{InputDeviceKind, InputKind},
            replay::ReplayEvent,
        };
        use bmz_gameplay::{replay::ReplayPlayer, session::ReplaySeekCache};

        let mut chart = crate::app::tests::app_test_chart();
        chart.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7);
        chart.end_time = TimeUs(600_000_000);
        let mut events = Vec::new();
        let mut note_id = 0;
        for cycle in 0..2_000 {
            for lane in
                [Lane::Key1, Lane::Key2, Lane::Key3, Lane::Key4, Lane::Key5, Lane::Key6, Lane::Key7]
            {
                let start = TimeUs(cycle * 300_000 + lane.index() as i64 * 5_000 + 1_000);
                let long = lane == Lane::Key1;
                let end = TimeUs(start.0 + if long { 240_000 } else { 30_000 });
                for (kind, time) in [(InputKind::Press, start), (InputKind::Release, end)] {
                    events.push(ReplayEvent {
                        time,
                        lane,
                        kind,
                        applied_after: None,
                        device_kind: InputDeviceKind::Keyboard,
                        scratch_direction: None,
                    });
                }
                let mut note = |time: TimeUs, kind| {
                    note_id += 1;
                    let id = NoteId(note_id);
                    let tick = ChartTick(time.0 as u64 * 960 / 500_000);
                    chart.lane_notes[lane.index()].push(NoteEvent {
                        id,
                        lane,
                        kind,
                        time,
                        tick,
                        sub_tick: 0,
                        sound: None,
                        layered_sounds: Vec::new(),
                        damage: None,
                    });
                    (id, tick)
                };
                if long {
                    let (start_note_id, start_tick) = note(start, NoteKind::LongStart);
                    let (end_note_id, end_tick) = note(end, NoteKind::LongEnd);
                    chart.long_notes.push(LongNotePair {
                        lane,
                        style: LongNoteStyle::ChannelPair,
                        mode: Some(LongNoteMode::Hcn),
                        start_note_id,
                        end_note_id,
                        start_tick,
                        start_sub_tick: 0,
                        end_tick,
                        end_sub_tick: 0,
                        start_time: start,
                        end_time: end,
                        sound: None,
                    });
                } else {
                    note(start, NoteKind::Tap);
                }
                chart.total_notes += 1;
            }
        }
        events.sort_by_key(|event| event.time);
        let chart = Arc::new(chart);
        let profile = ProfileConfig::new_default("test", "Test", 1);
        let mut options =
            play_session_options_from_start(&AppConfig::default(), Default::default());
        options.replay_player = Some(ReplayPlayer::new(events));
        let index = Arc::new(bmz_gameplay::judge::engine::ChartIndex::new(chart.clone()));
        let build = |cached: bool| {
            build_viewer_seek_session(
                chart.clone(),
                0,
                KeyMode::K7,
                &profile,
                options.clone(),
                SharedInputBackend::default(),
                cached.then_some(&index),
            )
        };
        let mut checkpoint = ReplaySeekCache::default();
        checkpoint.prepare(&mut build(true), TimeUs(596_100_000));
        let mut build_times = [Vec::new(), Vec::new()];
        let mut seek_times = [Vec::new(), Vec::new()];
        let mut reference = None;
        for run in 0..40 {
            let variant = run % 2;
            let started = Instant::now();
            let mut session = build(variant == 1);
            build_times[variant].push(started.elapsed().as_micros());
            checkpoint.prepare(&mut session, TimeUs(596_200_000));
            seek_times[variant].push(started.elapsed().as_micros());
            let signature = (
                session.result_judgements,
                session.gauge,
                format!("{:?}", session.score),
                format!("{:?}", session.lane_key_hold),
                format!("{:?}", session.judge.core.lanes[Lane::Key1.index()].active_long),
            );
            assert!(session.judge.core.lanes[Lane::Key1.index()].active_long.is_some());
            match &reference {
                Some(reference) => assert_eq!(reference, &signature),
                None => reference = Some(signature),
            }
        }
        for (variant, (build, seek)) in build_times.iter_mut().zip(&mut seek_times).enumerate() {
            build.sort_unstable();
            seek.sort_unstable();
            println!(
                "reuse={variant}: build={} us, build+warm seek={} us",
                (build[9] + build[10]) / 2,
                (seek[9] + seek[10]) / 2
            );
        }
    }

    #[test]
    fn measure_seek_uses_containing_bar_and_clamps() {
        let chart = chart_with_bars();
        assert_eq!(
            viewer_seek_target(&chart, TimeUs(4_500_000), ViewerSeek::Measures(1)),
            TimeUs(5_000_000)
        );
        assert_eq!(
            viewer_seek_target(&chart, TimeUs(4_500_000), ViewerSeek::Measures(-9)),
            TimeUs(1_000_000)
        );
    }

    #[test]
    fn left_right_bind_measure_and_shift_three_second_seeks() {
        assert_eq!(
            viewer_keyboard_seek(PhysicalKey::Code(KeyCode::ArrowLeft), false, false),
            Some(ViewerSeek::Measures(-1))
        );
        assert_eq!(
            viewer_keyboard_seek(PhysicalKey::Code(KeyCode::ArrowRight), false, false),
            Some(ViewerSeek::Measures(1))
        );
        assert_eq!(
            viewer_keyboard_seek(PhysicalKey::Code(KeyCode::ArrowLeft), true, false),
            Some(ViewerSeek::Seconds(-3_000_000))
        );
        assert_eq!(
            viewer_keyboard_seek(PhysicalKey::Code(KeyCode::ArrowRight), true, false),
            Some(ViewerSeek::Seconds(3_000_000))
        );
    }

    #[test]
    fn second_seek_is_exact_and_snapped_seek_uses_previous_bar() {
        let chart = chart_with_bars();
        assert_eq!(
            viewer_seek_target(&chart, TimeUs(4_500_000), ViewerSeek::Seconds(3_000_000)),
            TimeUs(7_500_000)
        );
        assert_eq!(
            viewer_seek_target(&chart, TimeUs(4_500_000), ViewerSeek::SnappedSeconds(5_000_000)),
            TimeUs(9_000_000)
        );
    }
}
