use super::*;
use crate::app::difficulty_table_memberships::ChartTableHashes;

fn failed_preload_targets_launch(
    chart_id: i64,
    decide_chart: Option<i64>,
    play_chart: Option<i64>,
) -> bool {
    decide_chart == Some(chart_id) || play_chart == Some(chart_id)
}

impl WinitApp {
    pub(super) fn poll_play_preload(&mut self) {
        self.poll_practice_audio();
        if self.play.play_ending.as_ref().is_some_and(|ending| {
            matches!(
                ending.completion,
                PlayEndingCompletion::Select
                    | PlayEndingCompletion::RetiredCourse
                    | PlayEndingCompletion::ViewerExit
            )
        }) {
            return;
        }
        #[cfg(windows)]
        if let Some(pending) = &mut self.play.pending_play_preload
            && let Some(deadline) = pending.pad_deadline
        {
            if self.gamepad.as_ref().is_some_and(|pad| !pad.gamepad_ready(deadline)) {
                return;
            }
            pending.pad_deadline = None;
            let slots = crate::input::gamepad::GamepadSlotMap::from_device_ids(
                resolve_gamepad_runtime_slots(&self.boot.app_config.input, self.gamepad.as_ref()),
            );
            pending.gamepad_slots = slots;
            if let Some(start) = &mut self.play.pending_play_start
                && start.chart_id == pending.chart_id
            {
                self.play.play_option_input =
                    Some(start.refresh_input_bindings(&self.boot.profile_config.input, slots));
                self.sync_play_control_holds_from_pressed_controls();
            }
        }
        // 1) preload worker からの結果を受け取り (Decide 演出中でも受信して退避する)。
        if let Some(pending) = &self.play.pending_play_preload {
            match pending.rx.try_recv() {
                Ok(result) => {
                    let slots = pending.gamepad_slots;
                    self.play.pending_play_preload = None;
                    if result.generation != self.play.play_preload_generation {
                        tracing::debug!(
                            chart_id = result.chart_id,
                            generation = result.generation,
                            current_generation = self.play.play_preload_generation,
                            "discarding stale play preload result"
                        );
                        if self.play.pending_play_start.is_some() {
                            tracing::warn!(
                                chart_id = result.chart_id,
                                generation = result.generation,
                                current_generation = self.play.play_preload_generation,
                                "aborting pending play start after stale preload result"
                            );
                            self.abort_pending_play_start();
                            return;
                        }
                    } else {
                        match result.result {
                            Ok(mut prepared) => {
                                // The translator is built only when this session opens.
                                prepared.session_options.gamepad_slots = slots;
                                apply_preloaded_hs_fix(
                                    &self.boot.profile_config,
                                    &mut prepared.preloaded,
                                    &mut prepared.session_options,
                                );
                                if let Some(diagnostic) =
                                    prepared.preloaded.chart.metadata.kaleid.diagnostics.first()
                                {
                                    let mut args = FluentArgs::new();
                                    args.set("detail", diagnostic.clone());
                                    let text = Localizer::new(self.boot.profile_config.ui.locale());
                                    self.show_left_overlay_toast(
                                        text.format("toast-kaleid-partial", &args),
                                    );
                                }
                                tracing::info!(
                                    chart_id = result.chart_id,
                                    generation = result.generation,
                                    "play preload ready (buffered)"
                                );
                                self.play.preloaded_play_session = Some(prepared);
                            }
                            Err(error) => {
                                // preload 全体の失敗は譜面パース不能など再生不能なケースのみ
                                // (個別音源の欠落は load_chart_samples が warning で続行する)。
                                // Decide中・Play入場済みなら選曲へ戻す。中間リザルト中の
                                // course 次曲先読みは失敗を保持し、退出時に安全に中断する。
                                tracing::error!(
                                    chart_id = result.chart_id,
                                    error = %error,
                                    "play preload failed"
                                );
                                if let Some(launch) =
                                    self.play.pending_course_stage_launch.as_mut().filter(
                                        |launch| {
                                            launch.chart_id == result.chart_id
                                                && launch.preload_generation == result.generation
                                        },
                                    )
                                {
                                    launch.preload_error = Some(error.clone());
                                }
                                if self.abort_failed_play_preload(
                                    result.chart_id,
                                    result.generation,
                                    &error,
                                ) {
                                    return;
                                }
                            }
                        }
                    }
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    let pending_chart_id = pending.chart_id;
                    let pending_generation = pending.generation;
                    tracing::warn!(
                        chart_id = pending_chart_id,
                        generation = pending_generation,
                        "play preload worker disconnected"
                    );
                    self.play.pending_play_preload = None;
                    if let Some(launch) =
                        self.play.pending_course_stage_launch.as_mut().filter(|launch| {
                            launch.chart_id == pending_chart_id
                                && launch.preload_generation == pending_generation
                        })
                    {
                        launch.preload_error = Some("play preload worker disconnected".to_string());
                    }
                    if self.abort_failed_play_preload(
                        pending_chart_id,
                        pending_generation,
                        "play preload worker disconnected",
                    ) {
                        return;
                    }
                }
            }
        }

        self.publish_prepared_play_chart();
        // Course開始時の全譜面metricsは、ここで公開された先頭譜面を再利用して
        // background計算を始める。preloaded sessionをactiveへmoveする前に行う。
        self.poll_course_metrics();

        if self.scene_skin_entry_loading() {
            return;
        }

        // 2) Play 入場が確定 (pending_play_start) しており、バッファに preload があれば install。
        if self
            .play
            .practice_session
            .as_ref()
            .is_some_and(|practice| practice.phase == PracticePhase::Config)
        {
            self.refresh_practice_preview_snapshot();
            return;
        }
        let Some(play_start) = self.play.pending_play_start.as_ref() else {
            return;
        };
        let Some(mut prepared) = self.play.preloaded_play_session.take() else {
            return;
        };
        let chart_id = play_start.chart_id;
        let start_options = play_start.options.clone();
        let preload_matches = preloaded_matches_start(&prepared, chart_id, &start_options);
        if !preload_matches
            && self.play.pending_course_stage_launch.as_ref().is_some_and(|launch| {
                launch.chart_id == chart_id
                    && launch.preload_generation == self.play.play_preload_generation
            })
        {
            tracing::error!(chart_id, "discarding mismatched course next-stage preload");
            self.abort_pending_play_start();
            return;
        }
        let opened = if preload_matches {
            prepared.session_options.viewer_replay_seek = self.viewer_mode;
            let prepared =
                prepare_winit_play_session_from_preloaded(&self.boot.profile_config, prepared);
            self.open_prepared_winit_play_session(prepared)
        } else {
            tracing::warn!(chart_id, "discarding mismatched play preload");
            self.start_play_preload(chart_id, start_options.clone());
            self.begin_preloaded_play_scene(chart_id, start_options);
            return;
        };
        match opened {
            Ok(active_play) => {
                tracing::info!(chart_id, "play preload installed");
                self.install_active_play(chart_id, active_play);
                if self.play.pending_course_stage_launch.as_ref().is_some_and(|launch| {
                    launch.chart_id == chart_id
                        && launch.preload_generation == self.play.play_preload_generation
                }) {
                    self.play.pending_course_stage_launch = None;
                }
                // ロード中のE3で記録した別配置の引き直しは、READYを始める前に行う。
                // 引き直した場合は、新しいロードの完了を待つ。
                if self.apply_pending_pre_start_rearrange() {
                    return;
                }
                // スキン宣言のロード演出時間を既に超えていれば、同一フレーム内で
                // READY を開始して op 80→81 切り替えと timer 40 発火を揃える
                // (次フレームの consume_active_play まで待つと 1 フレーム
                // 曲名表示が途切れる)。
                self.maybe_start_ready_phase();
            }
            Err(error) => {
                tracing::error!(chart_id, %error, "failed to open preloaded play audio");
                self.abort_pending_play_start();
                self.show_play_load_error(&format!("{error:#}"));
            }
        }
    }

    /// 変換済み譜面を WAV 完了前に Play skin と BGA loader へ公開する。
    pub(in crate::app) fn publish_prepared_play_chart(&mut self) {
        let chart_id = self
            .play
            .pending_play_preload
            .as_ref()
            .map(|pending| pending.chart_id)
            .or_else(|| {
                self.play.preloaded_play_session.as_ref().map(|preloaded| preloaded.chart_id)
            })
            .or_else(|| self.play.pending_play_start.as_ref().map(|pending| pending.chart_id));
        let Some(chart_id) = chart_id else {
            return;
        };
        let Some(prepared) = self.play_preload_prepared_chart(chart_id) else {
            return;
        };

        self.publish_prepared_decide_chart(chart_id, &prepared);

        // Archive metadata becomes an absolute generation path in the worker.
        // Publish these images during Decide/LOAD, before audio completes.
        let folder = chart_asset_folder(&prepared.chart, prepared.ir_source.as_deref())
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_default();
        if Path::new(&prepared.chart.metadata.stage_file).is_absolute() {
            self.sync_play_stagefile_texture(&folder, &prepared.chart.metadata.stage_file);
        }
        if Path::new(&prepared.chart.metadata.backbmp_file).is_absolute() {
            self.sync_play_backbmp_texture(&folder, &prepared.chart.metadata.backbmp_file);
        }

        // BMP/BGA は WAV worker と同じ変換済み chart の manifest から開始する。
        // assets=None は begin_unresolved 後、まだ worker を起動していない状態を表す。
        if self.play.bga_preload.chart_id == Some(chart_id)
            && self.play.bga_preload.assets.is_none()
        {
            let frames = self.start_chart_bga_texture_load_for_chart(chart_id, &prepared.chart);
            if !frames.is_empty() {
                self.play.bga_preload.frames = frames;
            }
        }

        // Playのスキンが譜面より後に確定した場合も、READYと同じ時刻で表示する。
        let playstart = self.play_skin_playstart_offset();
        let Some(pending) =
            self.play.pending_play_start.as_ref().filter(|p| p.chart_id == chart_id)
        else {
            return;
        };
        let modes = prepared.key_modes();
        let mode_changed = pending.key_modes != modes;
        let input_changed = pending.key_modes.input() != modes.input();
        let skin_changed = self.play.last_play_snapshot.as_ref().is_some_and(|snapshot| {
            // A #RANDOM branch can resolve a different LN score bucket without
            // changing the key layout. Refresh the entry best in that case too.
            !snapshot.skin_attempt.keys.matches_play(prepared.skin_attempt.keys)
                || snapshot.ln_score_policy_index
                    != Some(crate::skin_extension::ln_score_policy_index(
                        prepared.score_key.ln_policy,
                    ))
                || snapshot.rule_mode_index
                    != crate::skin_extension::rule_mode_index(prepared.score_key.rule_mode)
        });
        if !mode_changed
            && !skin_changed
            && pending.prepared_lane_is_current(&self.boot.profile_config, playstart)
        {
            return;
        }
        let mut options = pending.options.clone();
        let app_config = self.play_session_app_config();
        let gamepad_slots = self.play_preload_gamepad_slots(chart_id).unwrap_or_default();
        if input_changed {
            self.activate_play_start_key_mode(modes.input(), &mut options);
        }
        let refreshed = skin_changed.then(|| {
            let attempt = self.queue_play_skin_for_chart(chart_id, &options, None, Some(&prepared));
            self.wait_for_requested_skin(SkinKind::Play);
            attempt
        });
        let speed_locked = active_course_speed_locked(self.play.active_course.as_ref());
        let hashes = ChartTableHashes::from(&prepared.chart.identity);
        self.refresh_play_difficulty_tables(hashes);
        let difficulty_tables = self.play.difficulty_table_memberships.memberships.clone();
        let Some(snapshot) = &mut self.play.last_play_snapshot else {
            return;
        };
        snapshot.time = playstart;
        if let Some((attempt, best_ex_score)) = refreshed {
            snapshot.skin_attempt.chart_records = attempt.chart_records;
            snapshot.skin_attempt.best_score_options = attempt.best_score_options;
            snapshot.best_ex_score = best_ex_score;
            snapshot.projected_best_ex_score = snapshot.best_ex_score.map(|_| 0);
        }
        let initialize =
            mode_changed.then(|| play_session_options_from_start(&app_config, options.clone()));
        Self::apply_prepared_play_visuals(
            snapshot,
            &prepared,
            &self.boot.profile_config,
            initialize.as_ref(),
        );
        snapshot.difficulty_tables = difficulty_tables;
        ResolvedTarget::apply_to_loading_snapshot(
            options.resolved_target.as_ref(),
            options.target,
            snapshot,
        );

        if let Some(pending) =
            self.play.pending_play_start.as_mut().filter(|pending| pending.chart_id == chart_id)
        {
            if let Some(input) =
                pending.resolve_key_modes(modes, &self.boot.profile_config, gamepad_slots)
            {
                self.play.play_option_input = Some(input);
                if let Some(options) = &initialize {
                    let actions = pending.local_lane.take().map(|lane| lane.actions);
                    pending.initialize_player2(snapshot, &self.boot.profile_config, options);
                    if let (Some(second), Some(actions)) = (&mut pending.local_lane, actions) {
                        second.actions = actions;
                    }
                }
            }
            pending.rebase_lane_to_prepared_chart(
                &prepared.chart,
                prepared.opponent_chart.as_deref(),
                snapshot,
                &self.boot.profile_config,
                &app_config,
                speed_locked,
            );
        }
        tracing::info!(
            chart_id,
            total_notes = snapshot.total_notes,
            judge_graph_seconds = snapshot.judge_graph_density.len(),
            bpm_graph_segments = snapshot.bpm_graph_segments.len(),
            "published prepared chart to play skin before media completion"
        );
        if input_changed {
            self.sync_play_control_holds_from_pressed_controls();
        }
    }

    /// A conditional branch can change the mode while Decide is already visible.
    /// Update each snapshot once and request new skins only if their key properties changed.
    fn publish_prepared_decide_chart(&mut self, chart_id: i64, prepared: &PreparedPlayChart) {
        let Some(decide) =
            self.play.pending_decide.as_mut().filter(|d| d.chart_id == chart_id && !d.cancel)
        else {
            return;
        };
        let snapshot = &mut decide.snapshot;
        if matches!(snapshot.skin_attempt.keys, bmz_render::snapshot::SkinKeyState::Resolved(_)) {
            return;
        }
        let changed = !snapshot.skin_attempt.keys.matches_play(prepared.skin_attempt.keys);
        snapshot.skin_attempt.merge_known(prepared.skin_attempt);
        snapshot.judge_rank = prepared.render_snapshot_cache.skin_chart.judge_rank;
        snapshot.total_notes = prepared.render_snapshot_cache.player_note_count;
        snapshot.rule_mode_index =
            crate::skin_extension::rule_mode_index(prepared.score_key.rule_mode);
        snapshot.ln_score_policy_index =
            Some(crate::skin_extension::ln_score_policy_index(prepared.score_key.ln_policy));
        let input = prepared.chart.metadata.key_modes.input();
        let config = self.boot.profile_config.play_mode_config(input);
        snapshot.skin_attempt.hsfix_index =
            Some(crate::skin_extension::hsfix_index(hs_fix_option_from_profile(config.hs_fix)));
        snapshot.note_display_duration_ms = Self::configured_note_display_duration_ms(&config);
        if changed {
            let options = decide.options.clone();
            let mut updated = snapshot.clone();
            (updated.skin_attempt, updated.best_ex_score) =
                self.queue_play_skin_for_chart(chart_id, &options, None, Some(prepared));
            if let Some(player) = updated.opponent.as_mut().and_then(|o| o.local.as_deref_mut()) {
                player.bests = self.play.battle_bests.map(|b| b.ex_score);
            }
            self.reload_decide_skin_for_chart(&updated, false);
            self.request_scene_skin(SkinKind::Decide);
            if let Some(decide) = &mut self.play.pending_decide {
                decide.snapshot = updated;
            }
        }
    }

    fn abort_failed_play_preload(&mut self, chart_id: i64, generation: u64, error: &str) -> bool {
        if generation != self.play.play_preload_generation
            || !failed_preload_targets_launch(
                chart_id,
                self.play.pending_decide.as_ref().map(|decide| decide.chart_id),
                self.play.pending_play_start.as_ref().map(|start| start.chart_id),
            )
        {
            return false;
        }
        self.abort_pending_play_start();
        self.show_play_load_error(error);
        true
    }

    pub(super) fn show_play_load_error(&mut self, error: &str) {
        self.arena_load_failed();
        let text = Localizer::new(self.boot.profile_config.ui.locale());
        let mut args = FluentArgs::new();
        // The overlay has no automatic wrapping. Put error-chain contexts on
        // separate lines so the path and OS error remain readable.
        args.set("error", error.replace(": ", ":\n"));
        let message = text.format("toast-play-load-failed", &args);
        if self.viewer_mode {
            self.show_play_toast(message);
        } else {
            self.show_left_overlay_toast(message);
        }
    }

    /// Cancel the unstarted chart without discarding completed course stages.
    pub(super) fn clear_pending_play_start(&mut self) {
        self.commit_player2_lane();
        if !self.commit_active_play_lane_state_to_profile() {
            self.commit_pending_play_lane_state_to_profile();
        }
        if let Some(active_play) = &mut self.play.active_play
            && let Err(error) = active_play.running.pause_audio()
        {
            tracing::warn!(%error, "failed to pause audio while aborting play start");
        }
        self.invalidate_play_preload();
        // A preload can fail before Play is entered. Cancel the Decide timer
        // too, otherwise it will enter Play later with no worker left to finish.
        self.play.pending_decide = None;
        self.play.pending_play_start = None;
        self.play.replay_retry = None;
        self.play.pre_start_rearrange_requested = false;
        self.play.active_play = None;
        self.play.play_ending = None;
        self.play.play_ready_sound_started_at = None;
        self.play.play_ready_last_control_hold_at = None;
        self.play.play_option_input = None;
        self.clear_play_control_holds();
        self.stop_system_sound(crate::system_sound::SoundType::PlayReady);
        self.play.decide_sound_stopped_for_chart_start = true;
        if !self.viewer_mode {
            self.clear_play_meta_image_state();
            self.play.last_play_snapshot = None;
        }
        self.play.play_media_cache = None;
    }

    pub(super) fn abort_pending_play_start(&mut self) {
        if self.return_from_select_viewer() {
            return;
        }
        self.clear_pending_play_start();
        // An audio-open / audio-start failure bounces the user back to the
        // select screen.  If they were in a course at the time, the course
        // session is no longer valid — otherwise the next chart they pick
        // would be treated as the next entry of a stale course (route
        // through advance_course_after_finish with mismatched chart_id).
        self.clear_active_course_state();
        self.select.autoplay_folder = None;
        // Result から Retry した直後は、前回結果の score DB 更新を
        // SelectItem がまだ取り込んでいない。曲開始前退出でも必ず再取得する。
        if self.viewer_mode {
            self.viewer_waiting = true;
            self.stop_select_preview();
            if let Some(manager) = &self.audio.system_sound {
                manager.stop_all_bgm();
            }
            return;
        }
        self.discard_cli_play_on_select();
        self.reset_autoplay_session_mode_on_select();
        self.reload_select_items();
        self.reload_skin_for_scene_entry(SkinKind::Select);
        self.restart_select_scene_timers();
    }

    /// Clears any active course session and the cached finished-course
    /// summary.  Call from any path that returns to the select screen
    /// without completing the course naturally.
    pub(super) fn clear_active_course_state(&mut self) {
        self.clear_pending_course_metrics();
        if self.play.pending_course_stage_launch.is_some() {
            self.invalidate_play_preload();
        }
        if self.play.active_course.is_some() || self.result.finished_course.is_some() {
            tracing::info!(
                had_active = self.play.active_course.is_some(),
                had_finished = self.result.finished_course.is_some(),
                "clearing course session state (abort or cancel)"
            );
        }
        self.play.active_course = None;
        self.clear_finished_course();
    }

    pub(super) fn play_start_options(&self) -> PlayStartOptions {
        self.play_start_options_with_freq(self.boot.profile_config.play.freq_semitones)
    }

    /// Fresh play options at an explicit FREQ. Course starts pass the course-
    /// adjusted FREQ so a DAN course never inherits the save-disabling flag.
    pub(super) fn play_start_options_with_freq(&self, freq_semitones: i8) -> PlayStartOptions {
        self.play_start_options_for_mode(freq_semitones, self.effective_start_mode())
    }

    pub(super) fn effective_start_mode(&self) -> SessionMode {
        self.select.session_mode_once.unwrap_or(self.select.session_mode)
    }

    pub(super) fn play_start_options_for_mode(
        &self,
        freq_semitones: i8,
        session_mode: SessionMode,
    ) -> PlayStartOptions {
        // beatoraja assigns a 24-bit seed even to NORMAL/MIRROR. Generate both
        // sides here so preload, retry, replay and IR all observe one stable pair.
        let option_seeds = crate::random_option_seed::RandomOptionSeeds::fresh(true);
        let random_trainer_seed = self.select.random_trainer.arrange_seed(option_seeds.p1);
        let seed = self.boot.profile_config.cli_seed();
        let cli_auto_scratch = self.boot.profile_config.cli_auto_scratch();
        let mut options = PlayStartOptions {
            score_save_disabled: cli_auto_scratch,
            session_mode,
            autoplay: session_mode.primary_autoplay(),
            assist: self.boot.profile_config.play.assist,
            gauge: Some(self.select.gauge_option),
            gauge_auto_shift: self.select.gauge_auto_shift_option,
            bottom_shiftable_gauge: self.select.bottom_shiftable_gauge_option,
            arrange: self.select.arrange_option,
            arrange_2p: self.select.arrange_option_2p,
            double_option: self.select.double_option,
            hs_fix: self.select.hs_fix_option,
            target: self.select.target_option,
            arrange_seed: Some(i64::from(option_seeds.p1.value())),
            arrange_seed_2p: option_seeds.p2.map(|seed| i64::from(seed.value())),
            random_trainer_seed,
            bms_random_seed: Some(crate::random_option_seed::fresh_bms_random_seed()),
            key_mode_conversion: self.boot.profile_config.play.key_mode_conversion,
            seven_to_nine_pattern: self.boot.profile_config.play.seven_to_nine_pattern,
            seven_to_nine_type: self.boot.profile_config.play.seven_to_nine_type,
            seven_to_nine_rule_mode: self.boot.profile_config.play.seven_to_nine_rule_mode,
            s_random_scheme: crate::screens::play_session::SRandomScheme::from_correction(
                self.boot.profile_config.play.s_random_correction,
            ),
            h_random_threshold_ms: Some(
                crate::screens::play_session::DEFAULT_H_RANDOM_THRESHOLD_MS,
            ),
            lr2_placement: crate::screens::play_session::Lr2PlacementMode::Auto,
            ..Default::default()
        };
        if options.session_mode == SessionMode::LocalBattle {
            self.apply_local_battle_options(&mut options);
        }
        if let Some(seed) = seed {
            options.fix_seed(seed);
        }
        options.assist.auto_scratch |= cli_auto_scratch;
        crate::screens::play_start::apply_freq_option(&mut options, freq_semitones);
        options.freq_audio_mode = self.boot.profile_config.play.freq_audio_mode;
        options
    }

    pub(super) fn refresh_play_target_from_source(&mut self) {
        if self.viewer_mode {
            return;
        }
        if self
            .play
            .active_play
            .as_ref()
            .map(|active| {
                active
                    .running
                    .effective_target
                    .as_ref()
                    .is_some_and(ResolvedTarget::has_adopted_score)
            })
            .unwrap_or_else(|| {
                self.play
                    .preloaded_play_session
                    .as_ref()
                    .and_then(|preloaded| preloaded.session_options.resolved_target.as_ref())
                    .is_some_and(ResolvedTarget::has_adopted_score)
            })
        {
            return;
        }
        let (score_key, target, local_best_ex_score, chart, total_notes) =
            if let Some(active) = &self.play.active_play {
                let session = &active.running.gameplay.session;
                (
                    active.running.score_key,
                    active.running.target_option,
                    active.running.best_ex_score,
                    &session.chart,
                    crate::ir::ranking::play_total_notes(
                        &session.assist,
                        active.running.applied_arrange.key_mode_conversion,
                        session.scored_total_notes,
                    ),
                )
            } else if let Some(preloaded) = &self.play.preloaded_play_session {
                let session = &preloaded.preloaded;
                (
                    session.score_key,
                    preloaded.session_options.target,
                    self.boot.score_db.best_ex_score(session.score_key).ok().flatten(),
                    &session.chart,
                    crate::ir::ranking::play_total_notes(
                        &session.assist_runtime,
                        session.applied_arrange.key_mode_conversion,
                        session.render_snapshot_cache.player_note_count,
                    )
                    .filter(|_| {
                        !preloaded
                            .session_options
                            .replay_player
                            .as_ref()
                            .is_some_and(|p| p.recorded_judge_assist)
                    }),
                )
            } else {
                return;
            };
        if !target.uses_ir_ranking() {
            return;
        }
        if crate::ir::provider_key::primary_provider_config(&self.boot.profile_config.ir)
            .is_some_and(|provider| {
                crate::ir::kaleid::select_ranking_block_reason(provider, &chart.metadata.kaleid)
                    .is_some()
            })
        {
            return;
        }
        let context = select_ir_cache_context(
            self.boot.profile_config.play.ln_mode_policy,
            score_key.ln_policy,
            score_key.double_option,
            score_key.rule_mode,
        );
        self.select.select_ir.update(
            &self.boot.profile_config.ir,
            &self.boot.profile_paths.root_dir,
            &context,
            score_key.ln_policy,
            score_key.double_option,
            score_key.rule_mode,
            Some(score_key.chart_sha256),
            Some(chart.identity.file_md5),
            total_notes,
        );
        let resolved = self.select.select_ir.resolved_target_for(
            &self.boot.profile_config.ir,
            Some(score_key.chart_sha256),
            target,
            local_best_ex_score,
        );
        let Some(resolved) = resolved else {
            return;
        };
        if let Some(preloaded) = &mut self.play.preloaded_play_session
            && preloaded.preloaded.score_key == score_key
            && preloaded.session_options.target == target
        {
            preloaded.session_options.resolved_target = Some(resolved.clone());
            if let Some(decide) = &mut self.play.pending_decide
                && decide.chart_id == preloaded.chart_id
            {
                decide.options.resolved_target = Some(resolved.clone());
                decide.snapshot.effective_target_name = Some(resolved.display_name().to_string());
            }
        }
        if let Some(pending) = &mut self.play.pending_play_start
            && pending.options.target == target
        {
            pending.options.resolved_target = Some(resolved.clone());
        }
        if let Some(snapshot) = &mut self.play.last_play_snapshot {
            ResolvedTarget::apply_to_snapshot(Some(&resolved), snapshot);
        }
        if let Some(active) = &mut self.play.active_play
            && active.running.score_key == score_key
            && active.running.target_option == target
        {
            active.running.effective_target = Some(resolved);
        }
    }
}

#[cfg(test)]
mod preload_failure_tests {
    use super::*;

    #[test]
    fn missing_chart_during_decide_aborts_before_play_exists() {
        let decide = DecideTransition {
            chart_id: 37544,
            options: PlayStartOptions::default(),
            launch: DecideLaunch::Play,
            started_at: Instant::now(),
            fadeout_started_at: None,
            cancel: false,
            exit: DecideExit::Fadeout,
            snapshot: RenderSnapshot::default(),
            title_override: None,
        };
        assert!(failed_preload_targets_launch(37544, Some(decide.chart_id), None));
        assert!(!failed_preload_targets_launch(37508, Some(decide.chart_id), None));
    }

    #[test]
    fn play_entry_and_course_lookahead_have_distinct_failure_handling() {
        assert!(failed_preload_targets_launch(37508, None, Some(37508)));
        // No launch during intermediate Result: keep the course's error buffered.
        assert!(!failed_preload_targets_launch(37508, None, None));
        assert!(!failed_preload_targets_launch(37508, None, Some(37544)));
    }
}
