use super::*;
use crate::app::difficulty_table_memberships::ChartTableHashes;

pub(super) fn result_skin_counts(
    summary: &ResultSummary,
) -> (DisplayJudgeCounts, FastSlowJudgeCounts) {
    (
        DisplayJudgeCounts {
            pgreat: summary.judge_counts.pgreat,
            great: summary.judge_counts.great,
            good: summary.judge_counts.good,
            bad: summary.judge_counts.bad,
            poor: summary.judge_counts.poor,
            empty_poor: summary.judge_counts.empty_poor,
        },
        FastSlowJudgeCounts {
            fast_pgreat: summary.fast_slow_counts.fast_pgreat,
            slow_pgreat: summary.fast_slow_counts.slow_pgreat,
            fast_great: summary.fast_slow_counts.fast_great,
            slow_great: summary.fast_slow_counts.slow_great,
            fast_good: summary.fast_slow_counts.fast_good,
            slow_good: summary.fast_slow_counts.slow_good,
            fast_bad: summary.fast_slow_counts.fast_bad,
            slow_bad: summary.fast_slow_counts.slow_bad,
            fast_poor: summary.fast_slow_counts.fast_poor,
            slow_poor: summary.fast_slow_counts.slow_poor,
            fast_empty_poor: summary.fast_slow_counts.fast_empty_poor,
            slow_empty_poor: summary.fast_slow_counts.slow_empty_poor,
        },
    )
}

pub(super) fn result_snapshot(summary: &ResultSummary, profile: &ProfileConfig) -> ResultSnapshot {
    let (judge_counts, fast_slow_counts) = result_skin_counts(summary);
    ResultSnapshot {
        chart_md5: summary.chart_md5,
        chart_sha256: summary.chart_sha256,
        difficulty_tables: Default::default(),
        screen_size: [0, 0],
        last_played_at: summary.last_played_at,
        lr2_progress: Default::default(),
        operating_time_ms: 0,
        player_name: String::new(),
        effective_target_name: summary.effective_target_name.clone(),
        target: summary.target.as_string(),
        current_fps: 0,
        skin_input: Default::default(),
        skin_attempt: summary.skin_attempt,
        skin_offsets: Default::default(),
        skin_cursor_hidden: true,
        mouse_position: Default::default(),
        hispeed_auto_adjust: profile.lane.hispeed_auto_adjust,
        clear_type: summary.clear_type,
        result_failed: result_failed_for_skin_ops(summary.clear_type, None),
        autoplay: Default::default(),
        arrange: summary.arrange.as_str().to_string(),
        arrange_2p: summary.arrange_2p.as_str().to_string(),
        double_option: Default::default(),
        lane_shuffle_pattern: summary.lane_shuffle_pattern.clone(),
        ex_score: summary.ex_score,
        ex_score_rate: summary.ex_score_rate(),
        max_combo: summary.max_combo,
        bp: summary.bp,
        cb: summary.cb,
        gauge_value: summary.gauge_value,
        gauge_type: summary.gauge_type as i32,
        total_notes: summary.total_notes,
        lane_scores: [None; LANE_COUNT],
        duration_ms: summary.duration_ms,
        note_display_duration_ms: Some(WinitApp::configured_note_display_duration_ms(
            &profile.play_mode_config(profile.active_play_mode),
        )),
        initial_bpm: summary.initial_bpm,
        min_bpm: result_min_bpm(summary),
        max_bpm: result_max_bpm(summary),
        main_bpm: result_main_bpm(summary),
        total_gauge: summary.total_gauge,
        judge_rank: summary.judge_rank,
        note_judge_window: summary.note_judge_window,
        has_long_notes: summary.has_long_notes,
        ln_mode_index: result_long_note_mode_index(summary.long_note_mode),
        rule_mode_index: crate::skin_extension::rule_mode_index(profile.play.rule_mode),
        ln_score_policy_index: Default::default(),
        result_gauge_graph_type: summary.gauge_type as i32,
        result_panel: Default::default(),
        result_panel_changed_at_ms: Default::default(),
        favorite_chart: Default::default(),
        favorite_song: Default::default(),
        judge_counts,
        fast_slow_counts,
        score_save_enabled: Default::default(),
        assist_flags: profile.play.assist.flags(),
        assist_extra_note_depth: profile.play.assist.extra_note_depth,
        assist_mine_mode: profile.play.assist.mine_mode as i64,
        assist_scroll_mode: profile.play.assist.scroll_mode as i64,
        assist_long_note_mode: profile.play.assist.long_note_mode as i64,
        auto_scratch: summary
            .battle_opponent
            .as_ref()
            .and_then(|opponent| opponent.local.as_deref())
            .map_or(profile.play.assist.auto_scratch, |player| player.primary_auto_scratch),
        score_history_id: summary.score_history_id,
        replay_saved: !summary.replay_path.is_empty()
            || summary.saved_replay_slots.iter().any(|saved| *saved),
        replay_slots: summary.replay_slots,
        saved_replay_slots: summary.saved_replay_slots,
        best_ex_score: summary.best_ex_score,
        best_clear_type: summary.best_clear_type,
        target_ex_score: summary.target_ex_score,
        best_max_combo: summary.best_max_combo,
        target_max_combo: summary.target_max_combo,
        best_bp: summary.best_bp,
        target_bp: summary.target_bp,
        previous_best_ex_score: summary.previous_best_ex_score,
        previous_best_clear_type: summary.previous_best_clear_type,
        previous_best_max_combo: summary.previous_best_max_combo,
        previous_best_bp: summary.previous_best_bp,
        target_clear_type: summary.target_clear_type,
        elapsed_time: Default::default(),
        fadeout_elapsed: Default::default(),
        title: summary.title.clone(),
        subtitle: summary.subtitle.clone(),
        artist: summary.artist.clone(),
        subartist: summary.subartist.clone(),
        genre: summary.genre.clone(),
        difficulty_name: summary.difficulty_name.clone(),
        play_level: summary.play_level.clone(),
        table_text_primary: Default::default(),
        table_text_secondary: Default::default(),
        table_text_fallback: Default::default(),
        stagefile_background: Default::default(),
        stagefile_image_size: Default::default(),
        course_stage: Default::default(),
        course_titles: Default::default(),
        battle_opponent: summary.battle_opponent.clone(),
        course_levels: [None; 10],
        course_result: Default::default(),
        graph: summary.graph.clone(),
        overlay: OverlaySnapshot::default(),
        ir: Default::default(),
        player_stats: Default::default(),
    }
}

impl WinitApp {
    pub(super) fn view_state(&self) -> AppViewState {
        if self.play.pending_decide.is_some() {
            return AppViewState::Decide;
        }
        if self.play.active_play.is_some() || self.play.pending_play_start.is_some() {
            return AppViewState::Play;
        }
        if viewer_uses_play_scene(
            self.viewer_mode,
            self.viewer_waiting,
            self.shutdown_requested.load(Ordering::SeqCst),
            self.play.last_play_snapshot.is_some(),
        ) {
            return AppViewState::Play;
        }

        if self.result.finished_course.is_some() || self.result.finished_play.is_some() {
            return AppViewState::Result;
        }

        AppViewState::Select
    }

    pub(super) fn current_scene_kind(&self) -> AppSceneKind {
        if self.play.pending_decide.is_some() {
            return AppSceneKind::Decide;
        }
        if self.play.active_play.is_some() || self.play.pending_play_start.is_some() {
            return AppSceneKind::Play;
        }
        if viewer_uses_play_scene(
            self.viewer_mode,
            self.viewer_waiting,
            self.shutdown_requested.load(Ordering::SeqCst),
            self.play.last_play_snapshot.is_some(),
        ) {
            return AppSceneKind::Play;
        }
        if self.result.finished_course.is_some() || self.result.finished_play.is_some() {
            return AppSceneKind::Result;
        }
        AppSceneKind::Select
    }

    pub(super) fn current_result_summary(&self) -> Option<&ResultSummary> {
        self.result.finished_course_skin_summary.as_deref().or_else(|| {
            self.result.finished_play.as_ref().map(|finished| finished.displayed_summary())
        })
    }

    pub(super) fn result_lane_scores_for_slot(
        &self,
        slot: ResultSkinSlot,
    ) -> [Option<bmz_render::scene::ResultLaneScore>; LANE_COUNT] {
        match slot {
            ResultSkinSlot::Normal => self
                .result
                .finished_play
                .as_ref()
                .and_then(|play| play.displayed_lanes())
                .map(|details| details.skin_scores())
                .unwrap_or([None; bmz_core::lane::LANE_COUNT]),
            ResultSkinSlot::Course => [None; bmz_core::lane::LANE_COUNT],
        }
    }

    pub(super) fn install_finished_course(
        &mut self,
        course: CourseResultSummary,
        course_hash: Option<String>,
        rian_course_hash_v1: Option<String>,
        bms_ir_course_key: Option<String>,
    ) {
        self.result.finished_course_skin_summary =
            Some(Box::new(course_result_summary_for_skin(&course)));
        self.result.finished_course = Some(course);
        self.result.finished_course_hash = course_hash;
        self.result.finished_course_rian_hash_v1 = rian_course_hash_v1;
        self.result.finished_course_bms_ir_key = bms_ir_course_key;
        self.result.finished_course_ir_attempted = false;
    }

    pub(super) fn clear_finished_course(&mut self) {
        self.result.prepared_course_finish = None;
        self.result.finished_course = None;
        self.result.course_replay_retry = None;
        self.result.finished_course_skin_summary = None;
        self.result.finished_course_hash = None;
        self.result.finished_course_rian_hash_v1 = None;
        self.result.finished_course_bms_ir_key = None;
        self.result.finished_course_ir_attempted = false;
    }

    pub(super) fn scene_snapshot(&self) -> AppSceneSnapshot {
        let mut scene = match self.view_state() {
            AppViewState::Select => AppSceneSnapshot::Select(self.select_snapshot()),
            AppViewState::Decide => {
                let mut snapshot = self
                    .play
                    .pending_decide
                    .as_ref()
                    .map(|decide| self.decide_snapshot(decide))
                    .or_else(|| self.play.last_play_snapshot.clone())
                    .unwrap_or_default();
                snapshot.skin_offsets =
                    skin_offset_values_from_config(&self.boot.profile_config.skin.decide_offsets);
                AppSceneSnapshot::Decide(snapshot)
            }
            AppViewState::Play => {
                let mut snapshot = self.play.last_play_snapshot.clone().unwrap_or_default();
                if let Some(other) = snapshot.opponent.as_mut()
                    && let Some(player) = other.local.as_deref_mut()
                {
                    player.bests = self.play.battle_bests.map(|b| b.ex_score);
                    snapshot.best_ex_score = player.bests[0];
                    snapshot.target_ex_score = Some(other.ex_score);
                    snapshot.effective_target_name = Some(player.name.clone());
                }
                AppSceneSnapshot::Play(snapshot)
            }
            AppViewState::Result => {
                // `view_state` only returns Result when one of the result sources exists.
                // A finished course is always installed together with its skin summary.
                let summary =
                    self.current_result_summary().expect("result scene is missing its summary");
                let raw_clear_type = self
                    .is_course_intermediate_result()
                    .then(|| {
                        self.result
                            .finished_play
                            .as_ref()
                            .map(|finished| finished.result.clear_type)
                    })
                    .flatten();
                let result_failed = result_failed_for_skin_ops(summary.clear_type, raw_clear_type);
                let score_save_enabled = self.current_result_score_save_enabled();
                let frozen_score_policy = self
                    .result
                    .finished_course
                    .as_ref()
                    .map(|course| (course.rule_mode, course.ln_policy))
                    .or_else(|| {
                        self.result
                            .finished_play
                            .as_ref()
                            .map(|play| (play.rule_mode, play.ln_policy))
                    });
                let rule_mode = frozen_score_policy
                    .map(|(rule_mode, _)| rule_mode)
                    .unwrap_or(self.boot.profile_config.play.rule_mode);
                let ln_score_policy_index = frozen_score_policy.map(|(_, ln_score_policy)| {
                    crate::skin_extension::ln_score_policy_index(ln_score_policy)
                });
                let result_ir_scope_binding = self
                    .renderer
                    .result_skin_document()
                    .map(|document| document.result_ir_scope_binding)
                    .unwrap_or_default();
                AppSceneSnapshot::Result(ResultSnapshot {
                    difficulty_tables: self.play.difficulty_table_memberships.for_result(
                        ChartTableHashes { sha256: summary.chart_sha256, md5: summary.chart_md5 },
                        self.play.active_course.is_some() || self.result.finished_course.is_some(),
                    ),
                    lr2_progress: if self.result.lr2_result_epoch
                        == Some(self.result.result_scene_started_at)
                    {
                        self.result.lr2_result_progress
                    } else {
                        Default::default()
                    },
                    skin_attempt: match self.current_result_skin_slot() {
                        ResultSkinSlot::Normal => self
                            .result
                            .finished_play
                            .as_ref()
                            .map_or(summary.skin_attempt, |p| p.displayed_skin_attempt()),
                        ResultSkinSlot::Course => summary.skin_attempt,
                    },
                    skin_offsets: skin_offset_values_from_config(
                        match self.current_result_skin_slot() {
                            ResultSkinSlot::Normal => &self.boot.profile_config.skin.result_offsets,
                            ResultSkinSlot::Course => {
                                &self.boot.profile_config.skin.course_result_offsets
                            }
                        },
                    ),
                    skin_cursor_hidden: self.skin_cursor_hidden(),
                    mouse_position: self
                        .renderer
                        .result_skin_mouse_position(self.cursor_position_normalized()),
                    result_failed,
                    autoplay: self.current_result_autoplay(),
                    double_option: self
                        .result_double_option_for_slot(self.current_result_skin_slot())
                        .as_str()
                        .to_string(),
                    lane_scores: self.result_lane_scores_for_slot(self.current_result_skin_slot()),
                    rule_mode_index: crate::skin_extension::rule_mode_index(rule_mode),
                    ln_score_policy_index,
                    result_gauge_graph_type: self.result.result_gauge_graph_type,
                    result_panel: self.result.result_panel,
                    result_panel_changed_at_ms: self.result.result_panel_changed_at_ms,
                    favorite_chart: self.result.result_favorite_chart,
                    favorite_song: self.result.result_favorite_song,
                    score_save_enabled,
                    elapsed_time: bmz_core::time::TimeUs(
                        self.result
                            .result_scene_started_at
                            .elapsed()
                            .as_micros()
                            .min(i64::MAX as u128) as i64,
                    ),
                    fadeout_elapsed: self.result.result_exit.as_ref().map(|exit| {
                        bmz_core::time::TimeUs(
                            exit.started_at.elapsed().as_micros().min(i64::MAX as u128) as i64,
                        )
                    }),
                    table_text_primary: self.play.play_table_text_primary.clone(),
                    table_text_secondary: self.play.play_table_text_secondary.clone(),
                    table_text_fallback: self.play.play_table_text_fallback.clone(),
                    stagefile_background: self.play.play_stagefile_loaded,
                    stagefile_image_size: self.play.play_stagefile_size,
                    course_stage: self.result_course_stage_marker(),
                    course_titles: self
                        .result
                        .finished_course
                        .as_ref()
                        .map(|course| course.course_titles.clone())
                        .unwrap_or_default(),
                    course_levels: self
                        .result
                        .finished_course
                        .as_ref()
                        .map_or([None; 10], course_stage_levels),
                    course_result: self
                        .result
                        .finished_course
                        .as_ref()
                        .map(course_result_skin_snapshot)
                        .unwrap_or_default(),
                    ir: self
                        .result
                        .result_ir
                        .as_ref()
                        .filter(|_| {
                            self.result
                                .finished_play
                                .as_ref()
                                .is_none_or(|p| p.comparison().is_none())
                        })
                        .map(|state| state.skin_snapshot_for_binding(result_ir_scope_binding))
                        .unwrap_or_default(),
                    player_stats: self.select.player_stats.clone(),
                    ..result_snapshot(summary, &self.boot.profile_config)
                })
            }
        };
        let play_input = self.play_session_input();
        let controls = self.input.pressed_sources().map(|(device, control)| {
            let scene = self.resolve_scene_source(device, control);
            let assigned = play_input.map_or(scene, |play| play.resolve_control(device, control));
            (scene, assigned)
        });
        let mut skin_input =
            skin_logical_input_snapshot_from_resolved(controls, self.input.skin_keyboard());
        let practice_overlay =
            self.play.practice_session.as_ref().is_some_and(|p| p.phase == PracticePhase::Config);
        if self.ui.focused
            && !self.ui.egui.as_ref().is_some_and(|ui| ui.blocks_game_input(practice_overlay))
        {
            // A key that opened a Select folder stays physically held until its release.
            for (device, control) in self.input.navigation_held_sources() {
                let assigned = play_input.map_or_else(
                    || self.resolve_scene_source(device, control),
                    |play| play.resolve_control(device, control),
                );
                assigned.add_held_lua_input(&mut skin_input.lua_input);
            }
            skin_input.lua_input.keyboard_presses = self.input.skin_keyboard_presses;
            skin_input.lua_input.mouse_buttons = self.input.skin_mouse_buttons;
            skin_input.lua_input.mouse_presses = self.input.skin_mouse_presses;
        } else {
            skin_input.keyboard = Default::default();
            skin_input.lua_input = Default::default();
        }
        if let (Some(position), Some(window)) =
            (self.input.skin_pointer_position, self.window.as_ref())
        {
            let size = window.inner_size();
            skin_input.lua_input.mouse_position = self.renderer.skin_pointer_position(
                &scene,
                SurfaceSize { width: size.width, height: size.height },
                [position.x, position.y],
            );
        }
        let mix = &self.boot.profile_config.audio_mix;
        skin_input.mixer = mix.mixer;
        skin_input.mixer_supported = self.audio.audio_runtime.is_some();
        skin_input.audio_volumes = [mix.master_volume, mix.key_volume, mix.bgm_volume]
            .map(crate::config::play::volume_unit_to_f32);
        skin_input.freq_semitones = self.freq_for_scene(self.current_scene_kind());
        skin_input.display = skin_display_events::skin_display_options(&self.boot.app_config.video);
        apply_skin_logical_input_to_scene(&mut scene, skin_input);
        self.apply_operating_time_to_scene(&mut scene);
        self.apply_skin_runtime_info_to_scene(&mut scene);
        scene
    }

    /// Decide / Play / Result の対象セッションが実際に使うFREQ。
    /// 段位の0固定やreplayの記録値は開始optionsへ反映済みなので、それを優先する。
    pub(super) fn freq_for_scene(&self, scene: AppSceneKind) -> i8 {
        let session = match scene {
            AppSceneKind::Select => None,
            AppSceneKind::Decide => {
                self.play.pending_decide.as_ref().map(|decide| decide.options.freq_semitones)
            }
            AppSceneKind::Play => self
                .play
                .active_play
                .as_ref()
                .map(|active| active.running.applied_arrange.freq_semitones)
                .or_else(|| {
                    self.play
                        .pending_play_start
                        .as_ref()
                        .map(|pending| pending.options.freq_semitones)
                }),
            AppSceneKind::Result => {
                if let Some(course) = &self.result.finished_course {
                    return course.freq_semitones().unwrap_or(0);
                }
                self.result
                    .finished_play
                    .as_ref()
                    .map(|finished| finished.applied_arrange.freq_semitones)
            }
        };
        scene_freq_semitones(
            scene,
            self.boot.profile_config.play.freq_semitones,
            session,
            self.result.last_play_freq_semitones,
        )
    }

    pub(super) fn operating_time_ms(&self) -> i32 {
        elapsed_since_ms(self.smoke.app_started_at)
    }

    pub(super) fn apply_operating_time_to_scene(&self, scene: &mut AppSceneSnapshot) {
        apply_operating_time_ms_to_scene(scene, self.operating_time_ms());
    }

    pub(super) fn apply_skin_runtime_info_to_scene(&self, scene: &mut AppSceneSnapshot) {
        apply_skin_runtime_info_to_scene(
            scene,
            &self.boot.profile_config.display_name,
            self.frame.current_fps(),
        );
    }

    pub(super) fn build_overlay_snapshot(&self, song_scan_status: Option<&str>) -> OverlaySnapshot {
        let view = self.view_state();
        let toast = self.visible_overlay_toast();
        let mut system_message = left_overlay_text(
            &view,
            toast.map(|toast| toast.message.as_str()),
            song_scan_status,
            || self.background_task_overlay_text(),
        );
        // A replay save and a rule switch both have brief feedback. Keep the
        // rule visible even while a toast takes priority over background work.
        if view == AppViewState::Result
            && let Some(play) = &self.result.finished_play
            && self.result.result_rule_switched_at.is_some_and(|at| {
                at >= self.result.result_scene_started_at
                    && at.elapsed() < LEFT_OVERLAY_TOAST_DURATION
            })
        {
            let (rule, status) = match play.comparison() {
                Some(c) if c.interrupted => (c.rule, "result-rule-interrupted"),
                Some(c) => (c.rule, "result-rule-comparison"),
                None => (play.rule_mode, "profile-play-rule"),
            };
            let text = Localizer::new(self.boot.profile_config.ui.locale());
            let mut label = format!("{} · {}", rule.display_name(), text.text(status));
            if !system_message.is_empty() {
                label.push_str(" | ");
                label.push_str(&system_message);
            }
            system_message = label;
        }
        OverlaySnapshot {
            arena_lines: self.arena_overlay_lines(),
            system_message,
            play_notice: toast
                .filter(|toast| view == AppViewState::Play && toast.visible_during_play)
                .map(|toast| toast.message.as_str())
                .unwrap_or_default()
                .into(),
            text: self.always_overlay_text(),
            fps_text: self.skin_fps_overlay_text(),
        }
    }

    fn visible_overlay_toast(&self) -> Option<&LeftOverlayToast> {
        let toast = self.smoke.left_overlay_toast.as_ref()?;
        visible_left_overlay_toast(
            self.screenshots.pending.is_some() || self.renderer.has_pending_screenshot(),
            Some((toast.message.as_str(), toast.shown_at.elapsed(), toast.duration)),
        )
        .map(|_| toast)
    }

    fn background_task_overlay_text(&self) -> String {
        let mut tasks = Vec::new();
        let text = Localizer::new(self.boot.profile_config.ui.locale());
        if let Some(pending) = &self.jobs.pending_replay_import {
            tasks.push(format!(
                "REPLAY {} / {}",
                pending.done.load(Ordering::Relaxed),
                pending.total.load(Ordering::Relaxed)
            ));
        }
        if let Some(status) =
            self.jobs.table_fetch.status_text(text, self.select_maintenance_allowed())
        {
            tasks.push(status);
        }
        if let Some(status) = self.ui.video_export.overlay_text(text) {
            tasks.push(status);
        }
        tasks.join(" | ")
    }

    pub(super) fn active_song_scan_text(&self) -> Option<String> {
        self.jobs.song_scan.active_progress().map(|progress| {
            let text = Localizer::new(self.boot.profile_config.ui.locale());
            song_scan_progress_text(progress, text)
        })
    }

    pub(super) fn always_overlay_text(&self) -> String {
        let player_name = env!("CARGO_PKG_NAME");
        let player_version = env!("CARGO_PKG_VERSION");
        let (autoplay, replay_playback) = self.playback_flags_for_overlay();
        match playback_overlay_suffix(self.session_mode_for_overlay(), autoplay, replay_playback) {
            Some(suffix) => format!("{player_name} {player_version} {suffix}"),
            None => format!("{player_name} {player_version}"),
        }
    }

    pub(super) fn skin_fps_overlay_text(&self) -> String {
        self.frame.overlay_text(
            self.boot.profile_config.ui.show_fps,
            Localizer::new(self.boot.profile_config.ui.locale()),
        )
    }

    pub(super) fn session_mode_for_overlay(&self) -> SessionMode {
        match self.view_state() {
            AppViewState::Result => self.result.last_play_session_mode,
            AppViewState::Play => self
                .play
                .pending_play_start
                .as_ref()
                .map(|pending| pending.options.session_mode)
                .unwrap_or(self.result.last_play_session_mode),
            AppViewState::Decide => self
                .play
                .pending_decide
                .as_ref()
                .map(|pending| pending.options.session_mode)
                .unwrap_or(self.select.session_mode),
            AppViewState::Select => self.select.session_mode,
        }
    }

    pub(super) fn playback_flags_for_overlay(&self) -> (bool, bool) {
        match self.view_state() {
            AppViewState::Play => self
                .play
                .last_play_snapshot
                .as_ref()
                .map(|snapshot| (snapshot.autoplay, snapshot.replay_playback))
                .unwrap_or_default(),
            AppViewState::Decide => self
                .play
                .pending_decide
                .as_ref()
                .map(|pending| {
                    let mode = pending.options.session_mode;
                    let replay_playback = pending.options.replay_player.is_some();
                    let autoplay = !replay_playback
                        && !mode.is_practice()
                        && (mode.primary_autoplay() || pending.options.autoplay);
                    (autoplay, replay_playback)
                })
                .unwrap_or_default(),
            AppViewState::Select | AppViewState::Result => (false, false),
        }
    }

    pub(super) fn apply_overlay_to_scene(
        &self,
        scene: &mut AppSceneSnapshot,
        overlay: OverlaySnapshot,
    ) {
        match scene {
            AppSceneSnapshot::Select(snapshot) => snapshot.overlay = overlay,
            AppSceneSnapshot::Decide(snapshot) => snapshot.overlay = overlay,
            AppSceneSnapshot::Play(snapshot) => {
                snapshot.overlay = overlay;
                // The renderer adds the chart text when the play skin does not show it.
                snapshot.chart_text_overlay = true;
            }
            AppSceneSnapshot::Result(snapshot) => snapshot.overlay = overlay,
        }
    }

    pub(super) fn fallback_table_breadcrumb(source_url: &str) -> TableBreadcrumb {
        TableBreadcrumb {
            name: crate::screens::select_model::fallback_table_name(source_url),
            symbol: String::new(),
        }
    }

    pub(super) fn table_breadcrumb(&self, source_url: &str) -> TableBreadcrumb {
        if let Some(cached) = self.select.table_breadcrumb_cache.borrow().get(source_url) {
            return cached.clone();
        }

        let breadcrumb = self
            .select
            .difficulty_tables
            .iter()
            .find(|table| table.source_url == source_url)
            .map(table_breadcrumb_from_record)
            .unwrap_or_else(|| Self::fallback_table_breadcrumb(source_url));
        self.select
            .table_breadcrumb_cache
            .borrow_mut()
            .insert(source_url.to_string(), breadcrumb.clone());
        breadcrumb
    }

    /// 難易度表のパンくず表示名。テーブルが既知なら表名、
    /// 不明なら URL のファイル名部分にフォールバックする。
    pub(super) fn table_breadcrumb_name(&self, source_url: &str) -> String {
        self.table_breadcrumb(source_url).name
    }

    pub(super) fn table_text_context_for_chart(&self, chart_id: i64) -> DifficultyTableText {
        self.table_text_context_for_chart_with_metadata(chart_id, None)
    }

    pub(super) fn table_text_context_for_chart_with_metadata(
        &self,
        chart_id: i64,
        chart_hint: Option<&ChartListItem>,
    ) -> DifficultyTableText {
        if !self.viewer_mode
            && let Some(table_text) = self.select.select_items.iter().find_map(|item| match item {
                SelectItem::Chart(row)
                    if row.chart.as_ref().is_some_and(|chart| chart.chart_id == chart_id) =>
                {
                    row.table_text.is_table_song().then(|| row.table_text.clone())
                }
                _ => None,
            })
        {
            return table_text;
        }
        let selected = self.select.select_items.get(self.select.selected_index);
        let source_hint = if self.viewer_mode {
            None
        } else {
            table_source_url_from_context(&self.select.folder_stack, selected)
        };
        let source_order = table_source_order(&self.boot.app_config);

        let chart = chart_hint.cloned().or_else(|| self.skin_attempt_chart(chart_id));
        let Some(chart) = chart else {
            return DifficultyTableText::default();
        };

        self.boot
            .with_primary_library(|db| {
                difficulty_table_text_for_chart_with_active_sources(
                    db,
                    &chart,
                    &source_order,
                    source_hint.as_deref(),
                    Some(&source_order),
                )
            })
            .map_err(|error| {
                tracing::warn!(%error, chart_id, "failed to resolve difficulty table skin text");
                error
            })
            .unwrap_or_default()
    }

    pub(super) fn capture_play_table_text_for_chart(&mut self, chart_id: i64) {
        let (primary, secondary, fallback) = self.table_text_context_for_chart(chart_id).as_tuple();
        self.play.play_table_text_primary = primary;
        self.play.play_table_text_secondary = secondary;
        self.play.play_table_text_fallback = fallback;
    }

    pub(super) fn apply_play_table_text(&self, snapshot: &mut RenderSnapshot) {
        snapshot.difficulty_tables = self.play.difficulty_table_memberships.memberships.clone();
        snapshot.table_text_primary = self.play.play_table_text_primary.clone();
        snapshot.table_text_secondary = self.play.play_table_text_secondary.clone();
        snapshot.table_text_fallback = self.play.play_table_text_fallback.clone();
    }
}

pub(super) fn left_overlay_text(
    view: &AppViewState,
    toast: Option<&str>,
    song_scan_status: Option<&str>,
    background_tasks: impl FnOnce() -> String,
) -> String {
    if *view == AppViewState::Play {
        return String::new();
    }
    if let Some(toast) = toast {
        return toast.into();
    }
    let mut left_text = background_tasks();
    if *view == AppViewState::Select
        && let Some(status) = song_scan_status.filter(|status| !status.is_empty())
    {
        if !left_text.is_empty() {
            left_text.push_str(" | ");
        }
        left_text.push_str(status);
    }
    left_text
}

pub(super) const fn viewer_uses_play_scene(
    viewer_mode: bool,
    viewer_waiting: bool,
    shutdown_requested: bool,
    has_play_snapshot: bool,
) -> bool {
    viewer_mode && (viewer_waiting || shutdown_requested) && has_play_snapshot
}

/// skinへ渡すFREQ (LR2 number 66)。Selectは次に使うprofile値を示し、
/// それ以外はセッションの値、無ければ直近に開始したプレイの値を使う。
pub(super) const fn scene_freq_semitones(
    scene: AppSceneKind,
    profile_semitones: i8,
    session_semitones: Option<i8>,
    last_play_semitones: i8,
) -> i8 {
    match (scene, session_semitones) {
        (AppSceneKind::Select, _) => profile_semitones,
        (_, Some(semitones)) => semitones,
        (_, None) => last_play_semitones,
    }
}

pub(super) const fn playback_overlay_suffix(
    mode: SessionMode,
    autoplay: bool,
    replay_playback: bool,
) -> Option<&'static str> {
    if replay_playback {
        return Some("REPLAY");
    }
    match mode {
        SessionMode::Normal if autoplay => Some("AUTOPLAY"),
        SessionMode::Normal => None,
        SessionMode::Practice => Some("PRACTICE"),
        SessionMode::Autoplay => Some("AUTOPLAY"),
        SessionMode::AutoplayBattle => Some("AUTO BATTLE"),
        SessionMode::GBattle => Some("G-BATTLE"),
        SessionMode::LocalBattle => Some("LOCAL BATTLE"),
    }
}
