use super::start_control::timing::{ready_lead, real_duration_us};
use super::*;
use crate::audio::RunningPlaySession;
use crate::screens::play_finish::{FinishResultMode, FinishSessionResultOnceRequest};
use bmz_gameplay::session::PlayEndRequest;

// Split the cache from the fields borrowed by the request. The background
// worker publishes its result later, while a terminal save uses the cache now.
fn play_result_request<'a>(
    running: &'a mut RunningPlaySession,
    paths: &'a crate::paths::ProfilePaths,
    profile: &'a ProfileConfig,
    in_course: bool,
    play_duration_ms: u64,
) -> (FinishSessionResultOnceRequest<'a>, &'a mut Option<FinishedPlaySession>) {
    let request = FinishSessionResultOnceRequest {
        ir_privacy: Some(&running.ir_privacy),
        profile_paths: paths,
        replay_config: &profile.replay,
        ir_config: &profile.ir,
        session: &running.gameplay,
        played_at: now_unix_seconds(),
        applied_arrange: &running.applied_arrange,
        source_ln_profile: running.source_ln_profile,
        chart_length_ms: Some(running.chart_length_ms),
        play_duration_ms: Some(play_duration_ms),
        effective_target: running.effective_target.as_ref(),
        target: running.target_option,
        score_key: running.score_key,
        practice_mode: running.practice_mode || running.score_save_disabled,
        finish_mode: if in_course {
            FinishResultMode::CourseStage
        } else {
            FinishResultMode::Normal
        },
    };
    (request, &mut running.finished)
}

pub(super) fn finish_terminal_play(
    boot: &mut BootstrappedApp,
    running: &mut RunningPlaySession,
    in_course: bool,
    play_duration_ms: u64,
) -> Result<FinishedPlaySession> {
    let (request, cached) = play_result_request(
        running,
        &boot.profile_paths,
        &boot.profile_config,
        in_course,
        play_duration_ms,
    );
    let mut finished = crate::screens::play_finish::finish_session_result_once(
        cached,
        &mut boot.score_db,
        &mut boot.network_db,
        request,
    )?;
    finished.summary.skin_attempt = running.skin_attempt;
    finished.summary.graph = Arc::new(running.result_graph.snapshot_for_source(&running.gameplay));
    Ok(finished)
}

/// プレイ中の E1〜E3 の押下状態を更新した結果。
#[derive(Debug, Clone, Copy)]
pub(super) struct PlayHoldControlUpdate {
    /// 入力が E1 だったか。
    pub(super) e1: bool,
    /// E2+E3 でプレイを中断したか。
    pub(super) stopped: bool,
}

impl WinitApp {
    pub(super) fn consume_active_play(&mut self) {
        if self.viewer_mode
            && (self.viewer_waiting
                || (self.viewer_paused
                    && self
                        .play
                        .active_play
                        .as_ref()
                        .is_some_and(|play| play.running.gameplay.is_running())))
        {
            if self.stop_play_if_exit_hold_elapsed() {
                self.clear_play_control_holds();
            }
            if self.play.play_ending.is_some() {
                self.update_play_ending_snapshot();
            } else if !self.viewer_waiting {
                self.refresh_viewer_play_snapshot();
            }
            return;
        }
        self.restore_presentation_playback_rate();
        self.sync_autoplay_replay_playback_rate();
        self.poll_pending_finished_play();
        if self.play.play_ending.is_some() {
            self.update_play_ending_snapshot();
            return;
        }
        self.apply_lane_cover_key_hold(Instant::now());
        if self.play.pending_play_start.is_some() {
            self.update_pending_play_snapshot_timers();
        }
        if self.stop_play_if_exit_hold_elapsed() {
            self.clear_play_control_holds();
            if self.play.play_ending.is_some() {
                return;
            }
        }
        if self.play.active_play.is_none() {
            return;
        }
        self.maybe_start_ready_phase();
        self.stop_decide_system_sound_after_chart_start();
        if !self.play.active_play.as_ref().is_some_and(|play| play.running.gameplay.is_running()) {
            self.update_pre_ready_play_state();
            self.update_pending_play_snapshot_timers();
            return;
        }
        let course_titles = self.current_course_titles();
        let course_stage = self.current_course_stage_marker();
        let play_elapsed_time = self.play_elapsed_time();
        let ready_elapsed_time = self.play_ready_animation_elapsed_time();
        let seamless_play_entry = self.play.play_entry_presentation.is_seamless();
        let stagefile_background = self.play.play_stagefile_loaded;
        let stagefile_image_size = self.play.play_stagefile_size;
        let backbmp_background = self.play.play_backbmp_loaded;
        let Some(active_play) = &mut self.play.active_play else {
            return;
        };

        let advance_outcome =
            consume_running_play_snapshot(&mut active_play.running, play_elapsed_time);
        if let Ok(frame) = &advance_outcome {
            self.arena_observe_play(&frame.render_snapshot);
        }
        let Some(active_play) = &mut self.play.active_play else {
            return;
        };
        match advance_outcome {
            Ok(frame)
                if !matches!(
                    frame.state,
                    bmz_gameplay::session::PlayState::Finished
                        | bmz_gameplay::session::PlayState::Failed
                ) =>
            {
                let save_settled = active_play.running.gameplay.result.is_some()
                    && !active_play.running.practice_mode
                    && !active_play.running.score_save_disabled;
                let mut snapshot = frame.render_snapshot;
                update_play_snapshot_bga(
                    &mut self.renderer,
                    &mut active_play.running,
                    &mut snapshot,
                );
                self.apply_profile_fast_slow_filter(&mut snapshot);
                snapshot.ready_elapsed_time = ready_elapsed_time;
                snapshot.seamless_play_entry = seamless_play_entry;
                snapshot.stagefile_background = stagefile_background;
                snapshot.stagefile_image_size = stagefile_image_size;
                snapshot.backbmp_background = backbmp_background;
                snapshot.course_stage = course_stage;
                snapshot.course_titles = course_titles.clone();
                self.apply_play_table_text(&mut snapshot);
                self.play.last_play_snapshot = Some(snapshot);
                if save_settled {
                    self.start_play_result_save();
                }
            }
            Ok(frame) => {
                // Finish, save and notify only if a queued seek did not replace this play.
                if self.apply_pending_viewer_seek(true) {
                    return;
                }
                let Some(active_play) = &mut self.play.active_play else { return };
                if self
                    .play
                    .practice_session
                    .as_ref()
                    .is_some_and(|practice| practice.phase == PracticePhase::Playing)
                {
                    let failed = frame.state == bmz_gameplay::session::PlayState::Failed;
                    let mut snapshot = frame.render_snapshot;
                    snapshot.ready_elapsed_time = ready_elapsed_time;
                    snapshot.seamless_play_entry = seamless_play_entry;
                    snapshot.stagefile_background = stagefile_background;
                    snapshot.stagefile_image_size = stagefile_image_size;
                    snapshot.backbmp_background = backbmp_background;
                    snapshot.course_stage = course_stage;
                    snapshot.course_titles = course_titles.clone();
                    if let Err(error) = active_play.running.pause_audio() {
                        tracing::warn!(%error, "failed to stop practice audio at round end");
                    }
                    let result_settled_elapsed_at_finish_ms = snapshot.result_settled_elapsed_ms;
                    let completion_remaining_ms =
                        self.natural_finish_completion_remaining_ms(&snapshot);
                    self.apply_profile_fast_slow_filter(&mut snapshot);
                    self.apply_play_table_text(&mut snapshot);
                    self.play.last_play_snapshot = Some(snapshot);
                    self.commit_active_play_lane_state_to_profile();
                    self.clear_play_control_holds();
                    self.notify_obs_play_ended();
                    let now = Instant::now();
                    self.play.play_ending = Some(if failed {
                        practice_failed_ending(now)
                    } else {
                        PlayEndingTransition {
                            completion_remaining_ms,
                            result_settled_elapsed_at_finish_ms,
                            ..practice_natural_finish_ending(now)
                        }
                    });
                    self.update_play_ending_snapshot();
                    return;
                }
                let play_duration_ms = active_play.running.finish_play_duration_ms();
                let finish_requested = active_play.running.gameplay.finish_requested();
                let failed = frame.state == bmz_gameplay::session::PlayState::Failed;
                let requested_fade = finish_requested && !failed;
                let autoplay_folder_active = self.select.autoplay_folder.is_some();
                let early_finished = if autoplay_folder_active {
                    None
                } else if let Some(finished) = active_play.running.finished.clone() {
                    Some(finished)
                } else if requested_fade || active_play.running.pending_finished.is_some() {
                    None
                } else {
                    match finish_terminal_play(
                        &mut self.boot,
                        &mut active_play.running,
                        self.play.active_course.is_some(),
                        play_duration_ms,
                    ) {
                        Ok(finished) => Some(finished),
                        Err(error) => {
                            tracing::error!(%error, "failed to finish play session at play end");
                            None
                        }
                    }
                };
                let hispeed = Some(active_play.running.session.display_hispeed);
                let mut snapshot = frame.render_snapshot;
                snapshot.ready_elapsed_time = ready_elapsed_time;
                snapshot.seamless_play_entry = seamless_play_entry;
                snapshot.stagefile_background = stagefile_background;
                snapshot.stagefile_image_size = stagefile_image_size;
                snapshot.backbmp_background = backbmp_background;
                snapshot.course_stage = course_stage;
                snapshot.course_titles = course_titles.clone();
                let completion_remaining_ms =
                    self.natural_finish_completion_remaining_ms(&snapshot);
                let result_settled_elapsed_at_finish_ms = snapshot.result_settled_elapsed_ms;
                self.apply_profile_fast_slow_filter(&mut snapshot);
                self.apply_play_table_text(&mut snapshot);
                self.play.last_play_snapshot = Some(snapshot);
                // active_play がまだ残っている内に hispeed/lane_cover/lift を profile に保存する。
                self.save_configs_after_play(hispeed, "play finished");
                if let Some(finished) = &early_finished {
                    if let Some(chart_id) = self.play.last_started_chart_id {
                        self.prepare_terminal_course_finish(chart_id, finished);
                    }
                    self.start_result_ir_for_finished_play(finished);
                    self.prewarm_result_skin_for_finished_play(finished);
                }
                self.notify_obs_play_ended();
                let now = Instant::now();
                self.play.play_ending = Some(PlayEndingTransition {
                    completion_remaining_ms,
                    result_settled_elapsed_at_finish_ms,
                    finished: early_finished,
                    ..result_play_ending(
                        now,
                        failed,
                        finish_requested,
                        crate::app::result_flow_ending::play_ending_completion(
                            self.viewer_mode,
                            self.skip_result && self.select_viewer.is_none(),
                            autoplay_folder_active,
                        ),
                    )
                });
                self.update_play_ending_snapshot();
                if requested_fade {
                    self.start_play_result_save();
                }
            }
            Err(error) => {
                tracing::error!(%error, "failed to advance play session");
                if self.return_from_select_viewer() {
                    self.show_play_load_error(&format!("{error:#}"));
                    return;
                }
                if self.select.autoplay_folder.is_some() {
                    self.abort_pending_play_start();
                    return;
                }
                self.play.active_play = None;
                self.clear_play_meta_image_state();
                self.play.last_play_snapshot = None;
                self.reset_autoplay_session_mode_on_select();
            }
        }
        self.sync_profile_visual_offset_from_active_play();
    }

    /// Save the owner's settled result while Play or its exit fade continues.
    fn start_play_result_save(&mut self) {
        if self.select.autoplay_folder.is_some() {
            return;
        }
        let Some(active_play) = &mut self.play.active_play else {
            return;
        };
        let running = &mut active_play.running;
        if running.finished.is_some()
            || running.pending_finished.is_some()
            || running.finish_error.is_some()
        {
            return;
        }
        let Some(settled_at) = running.gameplay.result.as_ref().map(|result| result.settled_at)
        else {
            return;
        };
        // 判定確定後の先行保存では、Finished/Failed 時点のプレイ時間をまだ凍結しない。
        let play_duration_ms =
            running.play_duration_ms.unwrap_or_else(|| running.audio_elapsed_ms());
        let graph = running.result_graph.clone();
        let (request, _) = play_result_request(
            running,
            &self.boot.profile_paths,
            &self.boot.profile_config,
            self.play.active_course.is_some(),
            play_duration_ms,
        );
        match crate::screens::play_finish::spawn_settled_session_result(request, settled_at, graph)
        {
            Ok(pending) => running.pending_finished = Some(pending),
            Err(error) => {
                running.finish_error = Some(error.to_string());
                tracing::error!(%error, "failed to start settled play result save");
            }
        }
    }

    pub(super) fn poll_pending_finished_play(&mut self) {
        let completed = {
            let Some(active_play) = &mut self.play.active_play else {
                return;
            };
            let Some(pending) = &active_play.running.pending_finished else {
                return;
            };
            let elapsed_ms = pending.elapsed().as_millis();
            match pending.try_recv() {
                Ok(Some(finished)) => Some((Ok(finished), elapsed_ms)),
                Ok(None) => None,
                Err(error) => Some((Err(error), elapsed_ms)),
            }
        };
        let Some((result, elapsed_ms)) = completed else {
            return;
        };
        let finished = match result {
            Ok(mut finished) => {
                let Some(active_play) = &mut self.play.active_play else {
                    return;
                };
                finished.summary.skin_attempt = active_play.running.skin_attempt;
                active_play.running.pending_finished = None;
                active_play.running.finished = Some(finished.clone());
                active_play.running.finish_error = None;
                finished
            }
            Err(error) => {
                if let Some(active_play) = &mut self.play.active_play {
                    active_play.running.pending_finished = None;
                    active_play.running.finish_error = Some(error.to_string());
                }
                tracing::error!(%error, elapsed_ms, "background play result save failed");
                return;
            }
        };
        if let Some(ending) = &mut self.play.play_ending
            && ending.finished.is_none()
        {
            ending.finished = Some(finished.clone());
        }
        if let Some(chart_id) = self.play.last_started_chart_id {
            self.prepare_terminal_course_finish(chart_id, &finished);
        }
        self.start_result_ir_for_finished_play(&finished);
        self.prewarm_result_skin_for_finished_play(&finished);
        tracing::info!(elapsed_ms, "background play result save completed");
    }

    pub(super) fn finish_pending_play_start(&mut self) {
        // Gameplay advances its own copy. Keep the original cursor at the start,
        // even if the slot is replaced or the dropped file disappears.
        self.play.replay_retry = self
            .play
            .pending_play_start
            .take()
            .filter(|pending| {
                !self.viewer_mode
                    && self.play.active_course.is_none()
                    && pending.options.replay_player.is_some()
            })
            .map(|pending| Box::new(pending.options));
    }

    pub(super) fn maybe_start_ready_phase(&mut self) {
        if self.scene_skin_entry_loading() {
            return;
        }
        if self.play.active_play.as_ref().is_some_and(|play| play.running.gameplay.is_running()) {
            return;
        }
        let shows_ready_presentation = self.play.play_entry_presentation.shows_ready_presentation();
        let seamless_play_entry = !shows_ready_presentation;
        let now = Instant::now();
        if shows_ready_presentation && self.play.play_ready_sound_started_at.is_none() {
            self.sync_play_control_holds_from_pressed_controls();
            // After reporting READY, lane cover adjustments must not delay a scheduled start.
            let holds_wait = !self.arena_start_ready_sent() && !self.control.ready_sent();
            if holds_wait
                && (play_ready_blocked_by_control_holds(
                    self.play.play_e1_held,
                    self.play.play_e2_held,
                ) || self.play.player2_controls.changing())
            {
                self.play.play_ready_last_control_hold_at = Some(now);
            }
            if holds_wait
                && play_ready_blocked_by_recent_control_hold(
                    self.play.play_ready_last_control_hold_at,
                    now,
                )
            {
                if let Some(id) = self.control.defer_ready_check()
                    && let Some(events) = &mut self.integrations.playback
                {
                    events.withdraw_start(id);
                }
                self.update_pending_play_snapshot_timers();
                return;
            }
            if self.play_elapsed_time().0 < self.play_skin_ready_delay().as_micros() as i64 {
                return;
            }
        }
        let chart_id = self
            .play
            .pending_play_start
            .as_ref()
            .map(|start| start.chart_id)
            .or(self.play.last_started_chart_id);
        let Some(active_play) = &self.play.active_play else {
            return;
        };
        if !self.play.bga_preload.ready_for(chart_id, active_play.running.session.bga_enabled) {
            return;
        }
        // An animated STAGEFILE decodes in the background; its cycle decides the waits.
        if !self.sync_play_presentation() {
            return;
        }
        if self.play.play_ready_sound_started_at.is_none() {
            if shows_ready_presentation {
                self.draw_play_presentation(false);
                if !self.play.presentation.playback.loading_complete(self.play_elapsed_time().0) {
                    return;
                }
            }
            let skin_us = -self.play_skin_playstart_offset().0;
            let ready_cycle_us = |app: &Self| {
                if shows_ready_presentation {
                    app.play.presentation.playback.images.ready_us()
                } else {
                    0
                }
            };
            // Both scheduled starts wait before drawing READY. The first draw starts
            // the clock of an animated STAGEFILE, which runs at 100% during READY.
            let rate = self
                .play
                .active_play
                .as_ref()
                .map_or(100, |active| active.running.playback_rate_percent);
            let lead = ready_lead(skin_us, ready_cycle_us(self), rate);
            if !self.arena_ready_may_begin(lead) || !self.permit_ready(lead) {
                self.update_pending_play_snapshot_timers();
                return;
            }
            self.draw_play_presentation(true);
            let now = Instant::now();
            let cycle_us = ready_cycle_us(self);
            let mut wait_us = crate::play_presentation::ready_wait_us(skin_us, cycle_us);
            // The real time the countdown takes within READY.
            let mut countdown_us = skin_us;
            if let Some(deadline) =
                self.arena_chart_zero_deadline().or_else(|| self.control.chart_zero_deadline())
            {
                if cycle_us <= 0 {
                    countdown_us = real_duration_us(skin_us, rate);
                    wait_us = countdown_us;
                }
                // READY ends at the deadline, however long it would be and however late this is.
                let left_us = i64::try_from(deadline.saturating_duration_since(now).as_micros())
                    .unwrap_or(i64::MAX);
                self.play.presentation.ready_cut_short = left_us < wait_us;
                wait_us = wait_us.min(left_us);
                countdown_us = countdown_us.min(wait_us);
                self.play.presentation.chart_zero_deadline = Some(deadline);
            }
            // An explicit Viewer position starts immediately at that position;
            // unlike normal/Practice playback it has no built-in READY countdown.
            let direct_viewer_start =
                self.viewer_mode && self.play.practice_chart_zero_time.is_some();
            self.play.presentation.extra_ready_hold_us =
                if cycle_us > 0 && direct_viewer_start { wait_us } else { wait_us - countdown_us };
            self.play.play_ready_sound_started_at = Some(now);
            if !self.control.reserved() {
                self.prepare_playback_events(None);
            }
            if cycle_us > 0
                // Practice already compensates its start position for its fixed rate.
                && self.play.practice_session.is_none()
                && let Some(active) = &mut self.play.active_play
            {
                self.play.presentation.rate_restore = Some((
                    now + Duration::from_micros(wait_us.max(0) as u64),
                    active.running.playback_rate_percent,
                ));
                active.running.set_playback_rate_percent(100);
            }
            if shows_ready_presentation {
                self.play_system_sound(crate::system_sound::SoundType::PlayReady);
            }
            self.update_pending_play_snapshot_timers();
        }
        if self.play.play_ready_sound_started_at.is_some_and(|start| {
            start.elapsed().as_micros() < self.play.presentation.extra_ready_hold_us.max(0) as u128
        }) {
            return;
        }
        if !self.controlled_launch_allowed() {
            return;
        }
        let mut chart_zero_time = self
            .play
            .practice_chart_zero_time
            .take()
            .unwrap_or_else(|| self.play_skin_playstart_offset());
        // The chart time left until the deadline, at the rate the clock runs at now.
        if let Some(deadline) = self.play.presentation.chart_zero_deadline
            && let Some(active) = &self.play.active_play
        {
            let left_us =
                i64::try_from(deadline.saturating_duration_since(Instant::now()).as_micros())
                    .unwrap_or(i64::MAX);
            let lead_us =
                left_us.saturating_mul(i64::from(active.running.playback_rate_percent)) / 100;
            chart_zero_time = TimeUs(chart_zero_time.0.max(-lead_us));
        }
        let play_elapsed_time = self.play_elapsed_time();
        let Some(active_play) = &mut self.play.active_play else {
            return;
        };
        active_play.running.gameplay.configure_prepared(|session| {
            bmz_gameplay::session::drain_pre_ready_visual_inputs(session, play_elapsed_time);
        });
        let start_result = if self.viewer_mode {
            active_play.running.start_viewer_seek(chart_zero_time, self.viewer_paused, None).map(
                |carryover_count| {
                    tracing::info!(
                        chart_time_us = chart_zero_time.0,
                        carryover_count,
                        paused = self.viewer_paused,
                        "started viewer audio from requested chart position"
                    );
                },
            )
        } else {
            active_play.running.start(chart_zero_time)
        };
        if let Err(error) = start_result {
            tracing::error!(%error, "failed to start preloaded play audio");
            self.abort_pending_play_start();
            self.show_play_load_error(&format!("{error:#}"));
            return;
        }
        let decide_fade_out_frames =
            decide_bgm_fade_out_frames(chart_zero_time, self.play_output_sample_rate());
        self.stop_system_sound_with_fade_out(
            crate::system_sound::SoundType::Decide,
            decide_fade_out_frames,
        );
        self.finish_pending_play_start();
        let ready_elapsed = self.play.play_ready_sound_started_at.map(elapsed_since);
        if let Some(snapshot) = &mut self.play.last_play_snapshot {
            snapshot.play_elapsed_time = play_elapsed_time;
            snapshot.ready_elapsed_time = play_ready_skin_elapsed_time(
                self.play.play_entry_presentation,
                ready_elapsed,
                self.play.viewer_ready_timer_offset,
            );
            snapshot.seamless_play_entry = seamless_play_entry;
            snapshot.time = chart_zero_time;
            if let Some(active_play) = &self.play.active_play {
                crate::screens::play_snapshot::refresh_play_skin_visuals_with_input_elapsed(
                    snapshot,
                    active_play.running.gameplay.prepared_session().expect("READY is prepared"),
                    play_elapsed_time,
                );
            }
        }
        let effects = self.gameplay_sound_output();
        self.sync_input_capture_target();
        if let Some(active_play) = &mut self.play.active_play
            && let Err(error) = active_play.running.start_gameplay_runtime(
                effects,
                self.boot.profile_config.lane.hispeed_transition_ms,
            )
        {
            tracing::error!(%error, "failed to start gameplay runtime");
            self.abort_pending_play_start();
            self.show_play_load_error(&format!("{error:#}"));
        } else {
            self.control.play_started();
            self.arena_play_started();
        }
    }

    pub(super) fn stop_decide_system_sound_after_chart_start(&mut self) {
        if self.play.decide_sound_stopped_for_chart_start {
            return;
        }
        let Some(active_play) = &self.play.active_play else {
            return;
        };
        if !active_play.running.session.chart_started() {
            return;
        }
        self.stop_system_sound(crate::system_sound::SoundType::Decide);
        self.play.decide_sound_stopped_for_chart_start = true;
    }

    pub(super) fn update_pending_play_snapshot_timers(&mut self) {
        let play_elapsed_time = self.play_elapsed_time();
        let ready_elapsed_time = self.play_ready_animation_elapsed_time();
        let seamless_play_entry = self.play.play_entry_presentation.is_seamless();
        let resource_load_progress = self.current_play_resource_load_progress();
        let chart_id = self
            .play
            .pending_play_start
            .as_ref()
            .map(|start| start.chart_id)
            .or(self.play.last_started_chart_id);
        let applied_arrange = chart_id
            .and_then(|chart_id| self.play_preload_applied_arrange(chart_id))
            .map(|(arrange, _)| arrange.clone());
        if let Some(snapshot) = &mut self.play.last_play_snapshot {
            snapshot.play_elapsed_time = play_elapsed_time;
            snapshot.ready_elapsed_time = ready_elapsed_time;
            snapshot.seamless_play_entry = seamless_play_entry;
            snapshot.resource_load_progress = resource_load_progress;
            if let Some(applied_arrange) = &applied_arrange {
                apply_play_arrange_to_snapshot(snapshot, applied_arrange);
            }
        }
        self.refresh_pending_play_visual_snapshot(play_elapsed_time);
    }

    /// preload 済み・preload 中のセッションが使う 1P / 2P の割り当て。
    pub(super) fn play_preload_gamepad_slots(
        &self,
        chart_id: i64,
    ) -> Option<crate::input::gamepad::GamepadSlotMap> {
        self.play
            .preloaded_play_session
            .as_ref()
            .filter(|preloaded| preloaded.chart_id == chart_id)
            .map(|preloaded| preloaded.session_options.gamepad_slots)
            .or_else(|| {
                self.play
                    .pending_play_preload
                    .as_ref()
                    .filter(|pending| {
                        pending.chart_id == chart_id
                            && pending.generation == self.play.play_preload_generation
                    })
                    .map(|pending| pending.gamepad_slots)
            })
    }

    pub(super) fn play_preload_prepared_chart(&self, chart_id: i64) -> Option<PreparedPlayChart> {
        self.play
            .preloaded_play_session
            .as_ref()
            .filter(|preloaded| preloaded.chart_id == chart_id)
            .map(|preloaded| preloaded.preloaded.prepared_chart())
            .or_else(|| {
                self.play
                    .pending_play_preload
                    .as_ref()
                    .filter(|pending| {
                        pending.chart_id == chart_id
                            && pending.generation == self.play.play_preload_generation
                    })
                    .and_then(|pending| pending.prepared_chart.get().cloned())
            })
    }

    fn play_preload_applied_arrange(&self, chart_id: i64) -> Option<(&AppliedArrange, &[u8; 32])> {
        self.play
            .preloaded_play_session
            .as_ref()
            .filter(|preloaded| preloaded.chart_id == chart_id)
            .map(|preloaded| {
                let play = &preloaded.preloaded;
                (&play.applied_arrange, &play.chart.identity.file_sha256)
            })
            .or_else(|| {
                self.play
                    .pending_play_preload
                    .as_ref()
                    .filter(|pending| pending.chart_id == chart_id)
                    .and_then(|pending| {
                        pending.prepared_chart.get().map(|chart| {
                            (&chart.applied_arrange, &chart.chart.identity.file_sha256)
                        })
                    })
            })
    }

    pub(super) fn current_play_resource_load_progress(&self) -> f32 {
        let chart_id = self
            .play
            .pending_play_start
            .as_ref()
            .map(|start| start.chart_id)
            .or(self.play.last_started_chart_id);
        let audio_progress = self
            .play
            .pending_play_preload
            .as_ref()
            .filter(|pending| Some(pending.chart_id) == chart_id)
            .map(|pending| {
                pending.audio_progress.load(Ordering::Relaxed) as f32
                    / RESOURCE_LOAD_PROGRESS_SCALE as f32
            })
            .unwrap_or_else(|| {
                if self.play.preloaded_play_session.is_some() || self.play.active_play.is_some() {
                    1.0
                } else {
                    0.0
                }
            });
        let bga_progress = self.play.bga_preload.progress(chart_id);
        let bga_enabled =
            self.play.last_play_snapshot.as_ref().is_some_and(|snapshot| snapshot.bga_enabled);
        combined_resource_load_progress(audio_progress, bga_progress, bga_enabled)
    }

    pub(super) fn update_pre_ready_play_state(&mut self) {
        let play_elapsed_time = self.play_elapsed_time();
        let Some(active_play) = &mut self.play.active_play else {
            return;
        };
        active_play.running.gameplay.configure_prepared(|session| {
            bmz_gameplay::session::drain_pre_ready_visual_inputs(session, play_elapsed_time);
        });
        let Some(snapshot) = &mut self.play.last_play_snapshot else {
            return;
        };
        snapshot.play_elapsed_time = play_elapsed_time;
        crate::screens::play_snapshot::refresh_play_skin_visuals_with_input_elapsed(
            snapshot,
            active_play.running.gameplay.prepared_session().expect("pre-READY session"),
            play_elapsed_time,
        );
    }

    pub(super) fn apply_play_lane_action(&mut self, action: PlayLaneAction) -> bool {
        match action {
            PlayLaneAction::VisualOffsetDelta(delta) => {
                return self.adjust_visual_offset_ms(delta);
            }
            PlayLaneAction::ToggleVisualOffsetAutoAdjust => {
                self.toggle_visual_offset_auto_adjust();
                return true;
            }
            _ => {}
        }
        if self.play.active_play.is_none() {
            return self.apply_pending_play_lane_action(action);
        }
        let speed_locked = active_course_speed_locked(self.play.active_course.as_ref());
        let lane_target = &mut self.play.play_lane_target;
        let Some(active_play) = &mut self.play.active_play else {
            return false;
        };
        let adjustments =
            active_play_adjustments(&self.boot.profile_config, &active_play.running.session);
        if matches!(action, PlayLaneAction::LaneCoverStep(step) if step.units(adjustments) == 0) {
            // 長押しの待機中はゲームプレイスレッドに操作を送らない。
            return false;
        }
        if speed_locked {
            tracing::debug!("play lane change ignored: course NoSpeed constraint");
            return false;
        }
        if active_play.running.gameplay.is_running() {
            if matches!(action, PlayLaneAction::ToggleHispeedMode)
                && active_play.running.session.lift_enabled
                && active_play.running.session.hidden_enabled
            {
                *lane_target = lane_target.toggled_lift_hidden();
            } else {
                let mut target = *lane_target;
                if !active_play.running.gameplay.edit(move |session| {
                    apply_play_lane_action_to_session(
                        session,
                        &mut target,
                        action,
                        speed_locked,
                        adjustments,
                    );
                }) {
                    return false;
                }
            }
        } else if !active_play.running.gameplay.configure_prepared(|session| {
            apply_play_lane_action_to_session(
                session,
                lane_target,
                action,
                speed_locked,
                adjustments,
            )
        }) {
            return false;
        }
        tracing::info!(
            hispeed = active_play.running.session.hispeed,
            hispeed_mode = ?active_play.running.session.hispeed_mode,
            target_green_number = active_play.running.session.target_green_number,
            lane_cover = active_play.running.session.lane_cover,
            lift = active_play.running.session.lift,
            hidden = active_play.running.session.hidden_cover,
            lane_target = ?lane_target,
            lane_cover_visible = active_play.running.session.lane_cover_visible,
            "adjusted play lane settings"
        );
        update_pre_ready_play_snapshot_options_for_runtime(
            &mut self.play.last_play_snapshot,
            &active_play.running.gameplay,
            &active_play.running.applied_arrange,
        );
        true
    }

    pub(super) fn apply_pending_play_lane_action(&mut self, action: PlayLaneAction) -> bool {
        let speed_locked = active_course_speed_locked(self.play.active_course.as_ref());
        let Some(pending) = &mut self.play.pending_play_start else {
            return false;
        };
        let lane = &mut pending.lane;
        if !apply_pending_play_lane_action_to_state(
            lane,
            action,
            self.boot.profile_config.mode_adjustments(pending.key_modes.input()),
            pending.start_bpm,
            speed_locked,
        ) {
            if speed_locked {
                tracing::debug!("pending play lane change ignored: course NoSpeed constraint");
            } else if pending.prepared_lane_time.is_none()
                && matches!(action, PlayLaneAction::LaneCoverStep(LaneCoverStep::Hold { .. }))
            {
                // 仮の待機時間に届かなくても、確定後のキー数では動く区間かもしれない。
                pending.lane_actions.push(action);
            }
            return false;
        }
        pending.lane_actions.push(action);
        if let Some(snapshot) = &mut self.play.last_play_snapshot {
            lane.apply_to_snapshot(snapshot);
        }
        tracing::info!(
            hispeed = lane.hispeed,
            hispeed_mode = ?lane.hispeed_mode,
            target_green_number = lane.target_green_number,
            lane_cover = lane.active_lane_cover(),
            lift = lane.lift,
            "adjusted pending play lane settings"
        );
        true
    }

    pub(super) fn stop_play_like_escape(&mut self, reason: &'static str) -> bool {
        if self.viewer_mode {
            return self.begin_viewer_exit_transition(reason);
        }
        let practice_phase = self.play.practice_session.as_ref().map(|practice| practice.phase);
        if play_exit_should_leave_practice(practice_phase) {
            self.begin_practice_leave_transition(reason);
            return true;
        }
        if let Some(ending) = &mut self.play.play_ending {
            if ending.completion == PlayEndingCompletion::AdvanceAutoplayFolder {
                ending.completion = PlayEndingCompletion::Select;
                ending.request_fadeout(Instant::now());
            }
            return true;
        }
        if self.play.active_play.is_none() && self.play.pending_play_start.is_none() {
            return false;
        }
        let chart_started = self
            .play
            .active_play
            .as_ref()
            .is_some_and(|active_play| active_play.running.session.chart_started());
        if !chart_started || self.select.autoplay_folder.is_some() {
            if practice_phase == Some(PracticePhase::Playing) {
                self.begin_practice_leave_transition(reason);
                return true;
            }
            tracing::info!(reason, "fading out play to return to select");
            if chart_started {
                let hispeed = self
                    .play
                    .active_play
                    .as_ref()
                    .map(|active| active.running.session.display_hispeed);
                self.save_configs_after_play(hispeed, reason);
            }
            if let Some(active_play) = &mut self.play.active_play
                && let Err(error) = active_play.running.pause_audio()
            {
                tracing::warn!(%error, "failed to pause play audio during exit");
            }
            // Save the settled arrangement before the preload that holds it is discarded.
            let saved_arrange = self
                .play
                .active_play
                .as_ref()
                .map(|active| {
                    let play = &active.running;
                    (&play.applied_arrange, &play.session.chart.identity.file_sha256)
                })
                .or_else(|| {
                    self.play
                        .last_started_chart_id
                        .or_else(|| self.play.pending_play_start.as_ref().map(|s| s.chart_id))
                        .and_then(|chart_id| self.play_preload_applied_arrange(chart_id))
                })
                .map(|(arrange, sha)| (arrange.clone(), *sha));
            self.commit_player2_lane();
            let replay_playback = self.replay_playback_in_progress();
            self.invalidate_play_preload();
            self.play.pre_start_rearrange_requested = false;
            self.clear_play_control_holds();
            self.stop_system_sound(crate::system_sound::SoundType::PlayReady);
            self.notify_obs_play_ended();
            let has_completed_course_stage = self
                .play
                .active_course
                .as_ref()
                .is_some_and(|course| !course.entry_results.is_empty());
            let mut ending = pre_play_abort_ending(Instant::now(), has_completed_course_stage);
            ending.pre_start_abort_arrange = saved_arrange;
            ending.pre_start_abort_replay = replay_playback;
            self.play.play_ending = Some(ending);
            self.update_play_ending_snapshot();
            return true;
        }

        let stopped = {
            let Some(active_play) = &mut self.play.active_play else {
                return false;
            };
            let session = &active_play.running.session;
            if session.exhausted
                || matches!(
                    session.state,
                    bmz_gameplay::session::PlayState::Failed
                        | bmz_gameplay::session::PlayState::Finished
                )
            {
                return false;
            }
            tracing::info!(reason, "stopping active play");
            // The observation can be one gameplay wake old. The owner re-checks
            // the request so a settled result is never reclassified as FAILED.
            // Practice pauses the clock and ends the round right after this, so a
            // refused stop there becomes an explicit finish instead of staying
            // Playing with no reachable result.
            let request = if practice_phase == Some(PracticePhase::Playing) {
                PlayEndRequest::PracticeRoundEnd
            } else {
                PlayEndRequest::ManualStop
            };
            active_play.running.gameplay.request_play_end(request)
        };
        if !stopped {
            return false;
        }
        self.cancel_pending_viewer_seek();
        self.clear_play_control_holds();
        if practice_phase == Some(PracticePhase::Playing) {
            if let Some(active_play) = &mut self.play.active_play
                && let Err(error) = active_play.running.pause_audio()
            {
                tracing::warn!(%error, "failed to stop practice audio after abort");
            }
            self.notify_obs_play_ended();
            self.play.play_ending = Some(practice_failed_ending(Instant::now()));
            self.update_play_ending_snapshot();
        }
        stopped
    }

    pub(super) fn update_play_exit_hold_timer(&mut self) {
        update_play_exit_hold_started_at(
            &mut self.play.play_exit_hold_started_at,
            self.play.play_e1_held,
            self.play.play_e2_held,
            Instant::now(),
        );
    }

    /// プレイ中のマウスホイールでレーンカバーを動かす。上回しでカバーが上がる
    /// (beatoraja / LR2 と同じ向き)。カバーが全て無効なときのHS操作を1ノッチ1段階に
    /// するため、ノッチごとに適用する。
    pub(super) fn apply_lane_cover_wheel(&mut self, delta: MouseScrollDelta) {
        let notches = self.play.lane_cover_wheel.take_whole_notches(delta, Instant::now());
        if notches == 0 {
            return;
        }
        let step = LaneCoverStep::Wheel {
            direction: notches.signum(),
            fine: self.lane_cover_fine_adjust_held(),
        };
        for _ in 0..notches.abs() {
            if !self.apply_play_lane_action(PlayLaneAction::LaneCoverStep(step)) {
                break;
            }
        }
    }

    /// E2 hold中は、↑↓とホイールでレーンカバーを1ずつ微調整する。
    pub(super) fn lane_cover_fine_adjust_held(&self) -> bool {
        self.play.play_e2_held
    }

    /// ↑↓と9KのE1/E2 + KEY8/9で長押し状態を開始し、同じ入力の解放で終える。
    pub(super) fn update_lane_cover_key_hold(
        &mut self,
        input: &ResolvedInput,
        applied_press: bool,
    ) {
        if input.repeat() {
            return;
        }
        let (Some(device), Some(physical)) = (input.device(), input.physical()) else {
            return;
        };
        let control = (device, physical.clone());
        if input.pressed() {
            let option = play_option_control_for_input(
                input,
                self.play.play_e1_held,
                self.play.play_e2_held,
                self.play.play_option_input.as_ref(),
                &self.boot.profile_config.input,
            );
            let (direction, requires_modifier) =
                if let Some(PlayOptionControl::LaneCoverKey { direction, .. }) = option {
                    (direction, true)
                } else if let Some(direction) = keyboard_lane_cover_direction(input) {
                    (direction, false)
                } else {
                    return;
                };
            self.play.lane_cover_key_hold = (applied_press || requires_modifier).then(|| {
                LaneCoverKeyHold::new(
                    control,
                    direction,
                    self.lane_cover_fine_adjust_held(),
                    requires_modifier,
                    Instant::now(),
                )
            });
        } else if self.play.lane_cover_key_hold.as_ref().is_some_and(|hold| hold.control == control)
        {
            self.play.lane_cover_key_hold = None;
        }
    }

    /// 長押し待機時間を過ぎた↑↓に、1/60秒ごとの連続変化を加える。
    pub(super) fn apply_lane_cover_key_hold(&mut self, now: Instant) {
        let Some(hold) = &mut self.play.lane_cover_key_hold else {
            return;
        };
        let step = hold.sample(now);
        self.apply_play_lane_action(PlayLaneAction::LaneCoverStep(step));
    }

    pub(super) fn clear_play_control_holds(&mut self) {
        self.play.lane_cover_key_hold = None;
        self.play.lane_cover_wheel.reset();
        self.play.last_play_start_press_at = None;
        self.play.player2_controls = Default::default();
        self.play.decide_e1_held = false;
        self.play.play_e1_held = false;
        self.play.play_e2_held = false;
        self.play.play_e3_held = false;
        self.play.play_ready_last_control_hold_at = None;
        self.play.play_exit_hold_started_at = None;
        self.reset_play_analog_scroll();
        self.refresh_play_lane_value_changing();
    }

    pub(super) fn active_play_uses_playback_rate_keys(&self) -> bool {
        self.play.active_play.as_ref().is_some_and(|active_play| {
            session_uses_playback_rate_keys(&active_play.running.session)
        })
    }

    pub(super) fn sync_autoplay_replay_playback_rate(&mut self) {
        let Some(active_play) = &mut self.play.active_play else {
            return;
        };
        if !session_uses_playback_rate_keys(&active_play.running.session) {
            return;
        }
        // Speed keys multiply the session's base rate for as long as they are held.
        let rate = effective_autoplay_replay_playback_rate(
            &self.input.pressed_play_inputs,
            self.play.play_option_input.as_ref(),
            active_play.running.base_playback_rate_percent(),
        );
        // The READY hold runs at 1x; the requested rate applies once it ends.
        if let Some((_, requested_rate)) = &mut self.play.presentation.rate_restore {
            *requested_rate = rate;
            return;
        }
        if active_play.running.playback_rate_percent != rate {
            active_play.running.set_playback_rate_percent(rate);
        }
    }

    pub(super) fn sync_play_control_holds_from_pressed_controls(&mut self) {
        let second = self
            .play
            .play_option_input
            .as_ref()
            .filter(|input| input.local_battle)
            .map(|input| play_holds_for_side(&self.input.pressed_play_inputs, input, true))
            .unwrap_or_default();
        let now = Instant::now();
        if self.play.player2_controls.changing() || second.0 || second.1 {
            self.play.play_ready_last_control_hold_at = Some(now);
        }
        let second_changed = self.play.player2_controls.update(second, now);
        let (e1_held, e2_held, e3_held) = self
            .play
            .play_option_input
            .as_ref()
            .map(|input| {
                play_control_hold_state_from_pressed_inputs(&self.input.pressed_play_inputs, input)
            })
            .unwrap_or((false, false, false));
        if self
            .play
            .lane_cover_key_hold
            .as_ref()
            .is_some_and(|hold| !hold.is_held(&self.input.pressed_play_inputs, e1_held, e2_held))
        {
            self.play.lane_cover_key_hold = None;
        }
        let was_ready_blocked =
            play_ready_blocked_by_control_holds(self.play.play_e1_held, self.play.play_e2_held);
        if !second_changed
            && self.play.play_e1_held == e1_held
            && self.play.play_e2_held == e2_held
            && self.play.play_e3_held == e3_held
        {
            if was_ready_blocked {
                self.play.play_ready_last_control_hold_at = Some(Instant::now());
            }
            return;
        }
        if self.play.play_e1_held != e1_held || self.play.play_e2_held != e2_held {
            self.reset_play_analog_scroll();
        }
        self.play.play_e1_held = e1_held;
        self.play.play_e2_held = e2_held;
        self.play.play_e3_held = e3_held;
        if was_ready_blocked || play_ready_blocked_by_control_holds(e1_held, e2_held) {
            self.play.play_ready_last_control_hold_at = Some(Instant::now());
        }
        self.refresh_play_lane_value_changing();
        self.update_play_exit_hold_timer();
    }

    pub(super) fn play_lane_value_changing(&self) -> bool {
        self.play.play_e1_held || self.play.play_e2_held
    }

    pub(super) fn refresh_play_lane_value_changing(&mut self) {
        let changing = self.play_lane_value_changing();
        let second_changing = self.play.player2_controls.changing();
        if let Some(active_play) = &mut self.play.active_play {
            active_play.running.gameplay.edit(move |session| {
                session.lane_cover_changing = changing;
                if let Some(other) = session.local_player_mut() {
                    other.lane_cover_changing = second_changing;
                }
            });
            update_pre_ready_play_snapshot_options_for_runtime(
                &mut self.play.last_play_snapshot,
                &active_play.running.gameplay,
                &active_play.running.applied_arrange,
            );
        } else if self.play.play_ready_sound_started_at.is_none()
            && let Some(pending) = &mut self.play.pending_play_start
        {
            pending.lane.lane_cover_changing = changing;
            if let Some(second) = pending.local_lane.as_mut() {
                second.lane.lane_cover_changing = second_changing;
                if let Some(snapshot) = &mut self.play.last_play_snapshot {
                    second.lane.apply_to_player2(snapshot);
                }
            }
            if let Some(snapshot) = &mut self.play.last_play_snapshot {
                pending.lane.apply_to_snapshot(snapshot);
            }
        }
    }

    pub(super) fn update_play_e1_control_state(&mut self, input: &ResolvedInput) -> bool {
        let (Some(device), Some(control)) = (input.device(), input.physical()) else {
            return false;
        };
        let pressed = input.pressed();
        let Some(pressed) = self.play.play_option_input.as_ref().and_then(|input| {
            play_e1_held_after_input(
                &self.input.pressed_play_inputs,
                input,
                device,
                control,
                pressed,
            )
        }) else {
            return false;
        };
        let was_ready_blocked =
            play_ready_blocked_by_control_holds(self.play.play_e1_held, self.play.play_e2_held);
        if self.play.play_e1_held != pressed {
            self.reset_play_analog_scroll();
        }
        self.play.play_e1_held = pressed;
        if was_ready_blocked
            || play_ready_blocked_by_control_holds(self.play.play_e1_held, self.play.play_e2_held)
        {
            self.play.play_ready_last_control_hold_at = Some(Instant::now());
        }
        self.refresh_play_lane_value_changing();
        self.update_play_exit_hold_timer();
        true
    }

    /// Start / E1 の2回連続押しでレーンカバー (SUDDEN+) 表示を切り替える。
    /// キーボード・ゲームパッド共通。トグルした場合は true。
    pub(super) fn handle_play_start_double_press(&mut self) -> bool {
        let sudden_enabled = self
            .play
            .active_play
            .as_ref()
            .is_some_and(|active| active.running.session.lanecover_enabled)
            || self
                .play
                .pending_play_start
                .as_ref()
                .is_some_and(|pending| pending.lane.sudden_enabled);
        if !sudden_enabled {
            self.play.last_play_start_press_at = None;
            return false;
        }
        let now = Instant::now();
        if !register_play_start_double_press(&mut self.play.last_play_start_press_at, now) {
            return false;
        }
        self.apply_play_lane_action(PlayLaneAction::ToggleLaneCoverVisibility)
    }

    /// フォルダ内Autoplayのプレイ中か。最終ノーツ後に E1 / E2 を押すと終了待ちを
    /// 飛ばして次の曲へ進むため、その押下より先に E1〜E3 の押下状態を更新し、
    /// 終了演出中も E1+E2 長押し / E2+E3 でキューを止められるようにする。
    pub(super) fn tracks_autoplay_folder_exit_controls(&self) -> bool {
        self.select.autoplay_folder.is_some()
            && (self.play.active_play.is_some() || self.play.pending_play_start.is_some())
    }

    /// プレイ中の E1〜E3 の押下状態を更新する。
    pub(super) fn update_play_hold_controls(
        &mut self,
        input: &ResolvedInput,
    ) -> PlayHoldControlUpdate {
        // Local holds have already been resolved per side from the full pressed set.
        // Never combine E1/E2 or E2/E3 belonging to different people.
        if self.play.play_option_input.as_ref().is_some_and(|play| play.local_battle) {
            let control = input.play().unwrap_or(input.scene());
            let e1 = control.lane().is_none() && control.is_play_start();
            let e3 =
                input.pressed() && !input.repeat() && control.lane().is_none() && control.is_e3();
            let (_, e2, e3_held) = if self.input_is_player2(input) {
                self.play.player2_controls.holds
            } else {
                (self.play.play_e1_held, self.play.play_e2_held, self.play.play_e3_held)
            };
            let stopped = if input.pressed() && play_exit_chord_pressed(e2, e3_held) {
                self.stop_play_like_escape("local battle E2+E3")
            } else if self.boot.profile_config.play.play_exit_hold_ms == 0 {
                self.stop_play_if_exit_hold_elapsed()
            } else {
                false
            };
            if !stopped && e3 {
                self.handle_pre_start_rearrange_press(true, e2);
            }
            return PlayHoldControlUpdate { e1, stopped };
        }
        let e1 = self.update_play_e1_control_state(input);
        let mut stopped = self.update_play_exit_control_state(input);
        if !stopped
            && self.boot.profile_config.play.play_exit_hold_ms == 0
            && self.stop_play_if_exit_hold_elapsed()
        {
            self.clear_play_control_holds();
            stopped = true;
        }
        PlayHoldControlUpdate { e1, stopped }
    }

    pub(super) fn update_play_exit_control_state(&mut self, input: &ResolvedInput) -> bool {
        let (Some(device), Some(control)) = (input.device(), input.physical()) else {
            return false;
        };
        let pressed = input.pressed();
        let was_ready_blocked =
            play_ready_blocked_by_control_holds(self.play.play_e1_held, self.play.play_e2_held);
        let (is_e2, is_e3) = self
            .play
            .play_option_input
            .as_ref()
            .map(|input| {
                if input.resolves_lane(device, control) {
                    (false, false)
                } else {
                    (
                        input.is_action(device, control, InputActionConfig::E2),
                        input.is_action(device, control, InputActionConfig::E3),
                    )
                }
            })
            .unwrap_or((false, false));
        // The physical hold is synced before routing, so `play_e3_held` is already
        // true here; the press edge comes from the event itself.
        let e3_pressed_edge = is_e3 && pressed && !input.repeat();
        let mut changed = false;
        if is_e2 {
            if self.play.play_e2_held != pressed {
                self.reset_play_analog_scroll();
            }
            self.play.play_e2_held = pressed;
            changed = true;
        }
        if is_e3 {
            self.play.play_e3_held = pressed;
            changed = true;
        }
        if !changed {
            return false;
        }
        if was_ready_blocked
            || play_ready_blocked_by_control_holds(self.play.play_e1_held, self.play.play_e2_held)
        {
            self.play.play_ready_last_control_hold_at = Some(Instant::now());
        }
        self.refresh_play_lane_value_changing();
        self.update_play_exit_hold_timer();
        if play_exit_chord_pressed(self.play.play_e2_held, self.play.play_e3_held) {
            return self.stop_play_like_escape("E2+E3 pressed during play");
        }
        // E2+E3 above wins; this only fires for a fresh E3 press without E2.
        self.handle_pre_start_rearrange_press(e3_pressed_edge, self.play.play_e2_held);
        false
    }

    pub(super) fn stop_play_if_exit_hold_elapsed(&mut self) -> bool {
        let hold_duration =
            Duration::from_millis(self.boot.profile_config.play.play_exit_hold_ms as u64);
        if play_exit_hold_elapsed(
            self.play.play_exit_hold_started_at,
            Instant::now(),
            hold_duration,
        ) || play_exit_hold_elapsed(
            self.play.player2_controls.exit_since,
            Instant::now(),
            hold_duration,
        ) {
            self.play.player2_controls.exit_since = None;
            self.play.play_exit_hold_started_at = None;
            return self.stop_play_like_escape("E1+E2 held during play");
        }
        false
    }

    pub(super) fn update_play_ending_snapshot(&mut self) {
        let Some(ending) = &self.play.play_ending else {
            return;
        };
        let play_elapsed_time = self.play_elapsed_time();
        let ready_elapsed_time = self.play_ready_animation_elapsed_time();
        let seamless_play_entry = self.play.play_entry_presentation.is_seamless();
        let stagefile_background = self.play.play_stagefile_loaded;
        let stagefile_image_size = self.play.play_stagefile_size;
        let timers = PlayEndingSkinTimers {
            play_elapsed_time,
            ready_elapsed_time,
            backbmp_background: self.play.play_backbmp_loaded,
            failed_elapsed_ms: ending.failed.then_some(elapsed_since_ms(ending.started_at)),
            music_end_elapsed_ms: ending.music_end_started_at.map(elapsed_since_ms),
            result_settled_elapsed_ms: ending
                .result_settled_elapsed_at_finish_ms
                .map(|elapsed| elapsed.saturating_add(elapsed_since_ms(ending.started_at))),
            fadeout_elapsed_ms: ending.fadeout_started_at.map(elapsed_since_ms),
        };

        // A cancelled preload can still be showing its placeholder, before a
        // GameSession exists. Keep its input timers and turntable phase moving too.
        self.refresh_pending_play_visual_snapshot(play_elapsed_time);
        let Some(active_play) = &mut self.play.active_play else {
            let Some(snapshot) = &mut self.play.last_play_snapshot else {
                return;
            };
            snapshot.play_elapsed_time = timers.play_elapsed_time;
            snapshot.ready_elapsed_time = timers.ready_elapsed_time;
            snapshot.seamless_play_entry = seamless_play_entry;
            snapshot.stagefile_background = stagefile_background;
            snapshot.stagefile_image_size = stagefile_image_size;
            snapshot.failed_elapsed_ms = timers.failed_elapsed_ms;
            snapshot.music_end_elapsed_ms = timers.music_end_elapsed_ms;
            snapshot.result_settled_elapsed_ms = timers.result_settled_elapsed_ms;
            snapshot.fadeout_elapsed_ms = timers.fadeout_elapsed_ms;
            return;
        };

        let video_update_time = active_play.running.session.audio_clock.now();
        crate::video_bga::update_video_bga_frames(
            &mut self.renderer,
            &mut active_play.running,
            video_update_time,
        );
        let channel_textures = crate::animated_bga::update_animated_bga_frames(
            &mut self.renderer,
            &mut active_play.running,
            video_update_time,
        );

        let mut snapshot = refresh_play_ending_snapshot(&mut active_play.running, timers);
        crate::video_bga::resolve_snapshot_textures(&mut snapshot, &active_play.running.bga_frames);
        crate::animated_bga::apply_channel_textures(&mut snapshot, &channel_textures);
        snapshot.seamless_play_entry = seamless_play_entry;
        snapshot.stagefile_background = stagefile_background;
        snapshot.stagefile_image_size = stagefile_image_size;
        self.apply_profile_fast_slow_filter(&mut snapshot);
        self.apply_course_skin_context(&mut snapshot);
        self.apply_play_table_text(&mut snapshot);
        self.play.last_play_snapshot = Some(snapshot);
    }
}

pub(super) fn update_play_snapshot_bga(
    renderer: &mut Renderer,
    running: &mut crate::audio::RunningPlaySession,
    snapshot: &mut RenderSnapshot,
) {
    // Use the snapshot's chart time, including when the clock is paused.
    let now = snapshot.time;
    crate::video_bga::update_video_bga_frames(renderer, running, now);
    let channel_textures = crate::animated_bga::update_animated_bga_frames(renderer, running, now);
    crate::video_bga::resolve_snapshot_textures(snapshot, &running.bga_frames);
    crate::animated_bga::apply_channel_textures(snapshot, &channel_textures);
}
