use super::*;
use bmz_gameplay::session::PlayEndRequest;

fn take_replay_retry(
    retry: &mut Option<Box<PlayStartOptions>>,
    finished: &FinishedPlaySession,
    sha256: [u8; 32],
) -> Option<Box<PlayStartOptions>> {
    // A rescan can replace a chart in place, even at the same library ID.
    if finished.result.chart_sha256 != sha256 {
        return None;
    }
    let options = retry.as_mut()?;
    let player = options.replay_player.as_mut()?;
    // Older files can inherit these settings at the first playback.
    player.recorded_rule_mode.get_or_insert(finished.rule_mode);
    options.replay_ln_setting.get_or_insert(finished.ln_policy.as_setting());
    options.chart_zero_time = TimeUs(0);
    retry.take()
}

impl PlayMediaCache {
    pub(super) fn retry_preload_source(
        &mut self,
        mode: ResultRetryMode,
        options: &PlayStartOptions,
        (setting, rule): (LnPolicySetting, RuleMode),
        library_db_path: &Path,
    ) -> PlayPreloadSource {
        let reusable = self.prepared_chart.as_ref().is_some_and(|chart| {
            options.retry_chart_sha256.is_none_or(|sha| sha == chart.chart.identity.file_sha256)
                && chart.assist_options == options.assist
                // The cached flag includes both chart restrictions and the last play's FREQ.
                // Reimport to distinguish them when this start would allow saving.
                && (!chart.score_save_disabled || options.score_save_disabled)
                && chart.score_key.rule_mode == rule
                && chart.score_key.ln_policy
                    == crate::ln_policy::course_score_ln_policy(
                        setting,
                        options.ln_mode_override,
                        chart.source_ln_profile,
                    )
        });
        if retry_preload_kind(mode, reusable) == RetryPreloadKind::CachedChartWithFreshAudio
            && let Some(chart) = &self.prepared_chart
        {
            return PlayPreloadSource::Cached {
                chart: Box::new(chart.clone()),
                normalization_gain: self.chart_normalization_gain,
            };
        }
        self.prepared_chart = None;
        PlayPreloadSource::Import {
            library_db_path: library_db_path.to_owned(),
            viewer_library: None,
            verified_chart_bytes: None,
        }
    }
}

impl WinitApp {
    pub(super) fn retry_last_chart_with_mode(&mut self, mode: ResultRetryMode) {
        if self.arena_refuses_ordinary_play() {
            return;
        }
        let Some(chart_id) = self.play.last_started_chart_id else {
            tracing::warn!("no previous chart is available to retry");
            return;
        };
        if self.result.finished_play.as_ref().is_some_and(|play| play.replay_playback) {
            // Recorded inputs are lane-specific. Neither retry key may re-roll
            // the chart or switch to a fresh session from the selection.
            let Some(resolved) = self.resolve_play_chart(chart_id) else {
                return;
            };
            let Some(options) = self.result.finished_play.as_ref().and_then(|finished| {
                take_replay_retry(&mut self.play.replay_retry, finished, resolved.sha256)
            }) else {
                tracing::warn!(chart_id, "missing or mismatched replay input on retry");
                self.show_left_overlay_toast(
                    Localizer::new(self.boot.profile_config.ui.locale())
                        .text("toast-replay-open-error"),
                );
                return;
            };
            self.start_resolved_chart_with_options_and_bytes(
                resolved.chart_id,
                *options,
                resolved.verified_bytes,
            );
            return;
        }
        // Entering practice from a local result needs a configuration phase
        // and its own preload, even when the user requested the same layout.
        if self.result.last_play_session_mode == SessionMode::LocalBattle
            && self.retry_session_mode().is_practice()
        {
            self.enter_practice(chart_id, Default::default());
            return;
        }
        let mut options = match mode {
            ResultRetryMode::SameArrange => self.result_retry_same_arrange_options(),
            ResultRetryMode::DifferentArrange => self.result_retry_different_arrange_options(),
        };
        if !self.prepare_session_mode_or_show_error(chart_id, &mut options) {
            return;
        }
        self.prepare_chart_play_options(chart_id, &mut options);
        if options.chart_zero_time == TimeUs(0) {
            options.chart_zero_time = self.play_skin_playstart_offset();
        }

        self.audio.draining_audio = None;
        if let Some(cache) = self.play.play_media_cache.take()
            && cache.chart_id == chart_id
            && self.same_battle_players()
        {
            self.start_retry_preload(chart_id, options.clone(), cache, mode);
            self.begin_preloaded_play_scene(chart_id, options);
            return;
        }
        self.start_chart_with_options(chart_id, options);
    }

    pub(super) fn retry_course_same_arrange(&mut self) {
        self.retry_course_with_mode(ResultRetryMode::SameArrange);
    }

    pub(super) fn retry_course_different_arrange(&mut self) {
        self.retry_course_with_mode(ResultRetryMode::DifferentArrange);
    }

    pub(super) fn retry_course_with_mode(&mut self, mode: ResultRetryMode) {
        if self.arena_refuses_ordinary_play() {
            return;
        }
        let Some(course) = self.result.finished_course.as_ref() else {
            tracing::warn!("no finished course is available to retry");
            return;
        };
        let course_id = course.course_id;
        let clear_type = course.final_clear_type;
        let retry = if self.result.course_replay_retry.is_some() {
            self.restart_course_replay()
        } else {
            let arrange_overrides = match mode {
                ResultRetryMode::SameArrange => course.entry_arranges.clone(),
                ResultRetryMode::DifferentArrange => Vec::new(),
            };
            tracing::info!(course_id, entries = arrange_overrides.len(), ?mode, "retrying course");
            self.with_session_mode_once(self.result.last_play_session_mode, |app| {
                app.try_start_course_with_arrange(course_id, arrange_overrides, false)
            })
        };
        if let Err(error) = retry {
            tracing::warn!(%error, course_id, "failed to retry course; restoring result");
            self.result.result_exit = None;
            self.result.result_key5_held = false;
            self.result.result_key7_held = false;
            self.result.result_scene_started_at = Instant::now();
            self.ensure_result_skin_ready_for_entry(ResultSkinSlot::Course);
            self.play_course_result_entry_sound(clear_type);
            self.show_play_load_error(&format!("{error:#}"));
        }
    }

    // An explicit switch into or out of LOCAL on Result changes the match.
    // An AUTO button start from LOCAL keeps its one-shot mode on retry.
    fn retry_session_mode(&self) -> SessionMode {
        let played = self.result.last_play_session_mode;
        let selected = self.select.session_mode;
        if played == SessionMode::LocalBattle
            || (selected == SessionMode::LocalBattle && !self.play.started_with_local_setting)
        {
            selected
        } else {
            played
        }
    }

    // A local match has an independent second SP chart. Recreate both the
    // chart and its options after changing mode or opponent in Result.
    fn same_battle_players(&self) -> bool {
        match (self.result.last_play_session_mode, self.retry_session_mode()) {
            (SessionMode::LocalBattle, SessionMode::LocalBattle) => {
                self.play.last_player2_profile.as_ref().map(|(id, created)| (id.as_str(), *created))
                    == self.local_battle.player.participant()
            }
            (SessionMode::LocalBattle, _) | (_, SessionMode::LocalBattle) => false,
            _ => true,
        }
    }

    /// Options of a retry: the current settings, in the session mode that was played. The
    /// SESSION MODE setting may differ (AUTO / PRACTICE buttons).
    fn retry_start_options(&self) -> PlayStartOptions {
        self.play_start_options_for_mode(
            self.boot.profile_config.play.freq_semitones,
            self.retry_session_mode(),
        )
    }

    pub(super) fn result_retry_same_arrange_options(&self) -> PlayStartOptions {
        let mut options = self.retry_start_options();
        if !self.same_battle_players() {
            return options;
        }
        options.battle_target = self.play.last_battle_target.clone();
        if let Some(finished) = &self.result.finished_play {
            apply_result_retry_same_arrange(&mut options, finished);
        }
        options
    }

    pub(super) fn result_retry_different_arrange_options(&self) -> PlayStartOptions {
        let mut options = self.retry_start_options();
        if !self.same_battle_players() {
            return options;
        }
        options.battle_target = self.play.last_battle_target.clone();
        if let Some(applied) =
            self.result.finished_play.as_ref().map(|finished| &finished.applied_arrange)
        {
            apply_result_retry_different_arrange(&mut options, applied);
        }
        options
    }

    pub(super) fn active_play_retry_options(&self, mode: ResultRetryMode) -> PlayStartOptions {
        let mut options = self.retry_start_options();
        if !self.same_battle_players() {
            return options;
        }
        options.battle_target = self.play.last_battle_target.clone();
        let saved = self
            .play
            .play_ending
            .as_ref()
            .and_then(|ending| ending.pre_start_abort_arrange.as_ref());
        let running = self.play.active_play.as_ref().map(|active| &active.running);
        if mode == ResultRetryMode::SameArrange {
            options.retry_chart_sha256 = running
                .map(|r| r.session.chart.identity.file_sha256)
                .or_else(|| saved.map(|(_, sha)| *sha))
                .or_else(|| self.play.pending_play_start.as_ref()?.options.retry_chart_sha256);
        }
        if let Some(applied) = retry_arrange_source(
            running.map(|r| &r.applied_arrange),
            saved.map(|(arrange, _)| arrange),
        ) {
            apply_retry_arrange(&mut options, applied, mode);
        }
        options
    }

    pub(super) fn take_play_media_cache_from_active(
        &mut self,
        chart_id: i64,
        mode: ResultRetryMode,
    ) -> Option<PlayMediaCache> {
        if self.chart_uses_archive(chart_id) {
            return None;
        }
        let active = self.play.active_play.as_mut()?;
        Some(PlayMediaCache::from_running(chart_id, &mut active.running, mode))
    }

    pub(super) fn capture_play_media_cache_from_running(
        &mut self,
        chart_id: i64,
        running: &mut crate::audio::RunningPlaySession,
    ) {
        if self.chart_uses_archive(chart_id) {
            self.play.play_media_cache = None;
            return;
        }
        self.play.play_media_cache =
            Some(PlayMediaCache::from_running(chart_id, running, ResultRetryMode::SameArrange));
    }

    pub(super) fn chart_uses_archive(&self, chart_id: i64) -> bool {
        self.boot
            .library_db
            .list_charts_by_ids(&[chart_id])
            .ok()
            .and_then(|rows| rows.into_iter().next())
            .is_some_and(|chart| {
                crate::chart_source::ChartLocator::parse(Path::new(&chart.folder_path))
                    .is_ok_and(|locator| locator.is_archive())
            })
    }

    pub(super) fn apply_reused_bga_preload(
        &mut self,
        chart_id: i64,
        bga_frames: BgaFrameCatalog,
        bga_animations: crate::animated_bga::BgaAnimationCatalog,
        bga_assets: Vec<BgaAssetRef>,
    ) {
        let bga_frame_count = bga_frames.len();
        let bga_animation_count = bga_animations.len();
        let bga_generation =
            self.play.bga_preload.apply_reused(chart_id, bga_frames, bga_animations, bga_assets);
        tracing::info!(
            chart_id,
            bga_generation,
            bga_frames = bga_frame_count,
            bga_animations = bga_animation_count,
            "reused static BGA preload"
        );
    }

    fn start_retry_preload(
        &mut self,
        chart_id: i64,
        options: PlayStartOptions,
        mut cache: PlayMediaCache,
        mode: ResultRetryMode,
    ) {
        let scoring = self.play_scoring_settings(&options, self.key_mode_for_chart(chart_id));
        let source =
            cache.retry_preload_source(mode, &options, scoring, &self.boot.app_paths.library_db);
        self.apply_reused_bga_preload(
            chart_id,
            cache.bga_frames.clone(),
            cache.bga_animations.clone(),
            cache.bga_assets.clone(),
        );
        self.play.play_media_cache = Some(cache);
        self.spawn_play_preload(chart_id, options, source);
    }

    pub(super) fn handle_quick_retry_control(&mut self, input: &ResolvedInput) -> bool {
        // No single retry in an arena room: the ending goes on as it is.
        if self.arena_blocks_ordinary_play() {
            return false;
        }
        let Some(ending) = &self.play.play_ending else {
            return false;
        };
        let Some(kind) = quick_retry_ending(QuickRetryEndingFacts {
            failed: ending.failed,
            pre_start_abort: ending.pre_start_abort,
            course: self.play.active_course.is_some(),
            practice: self.play.practice_session.is_some(),
            autoplay: self.result.last_play_session_mode.primary_autoplay(),
            viewer: self.viewer_mode,
            autoplay_folder: self.select.autoplay_folder.is_some(),
            replay: ending.pre_start_abort_replay || self.replay_playback_in_progress(),
        }) else {
            return false;
        };
        // 現在のプレイセッションの設定対象モードで解決した意味を使う。
        let control = input.play().unwrap_or(input.scene());
        let mode = if control.is_play_start() {
            Some(ResultRetryMode::DifferentArrange)
        } else if control.is_e2() {
            Some(ResultRetryMode::SameArrange)
        } else {
            None
        };
        let Some(mode) = mode else {
            return false;
        };
        // Existing quick retries show no toast, so neither does this one.
        // A pre-start abort played nothing: the helper gets no end notice, but OBS gets a retry.
        match kind {
            QuickRetryEnding::Failed => self.quick_retry_active_play(mode),
            QuickRetryEnding::PreStartAbort => {
                self.quick_retry_active_play_inner(mode, QuickRetryOrigin::PreStartAbort);
            }
        }
        true
    }

    pub(super) fn begin_play_fadeout_after_final_notes_control(
        &mut self,
        input: &ResolvedInput,
    ) -> bool {
        if !play_fadeout_after_final_notes_control(input) {
            return false;
        }
        if let Some(ending) = &mut self.play.play_ending {
            let Some(started) = ending.request_fadeout(Instant::now()) else {
                return false;
            };
            if started {
                self.update_play_ending_snapshot();
                tracing::info!(source = ?input.source(), "started pending play fadeout");
            }
            return true;
        }

        let Some(active_play) = &self.play.active_play else {
            return false;
        };
        let should_begin = should_begin_play_fadeout_after_final_notes(
            input,
            self.play.play_ready_sound_started_at.is_some(),
            self.play.play_ending.is_some(),
            active_play.running.session.state,
            active_play.running.gameplay.final_notes_processed(),
        );
        let practice_playing = self
            .play
            .practice_session
            .as_ref()
            .is_some_and(|practice| practice.phase == PracticePhase::Playing);
        match final_notes_control_action(should_begin, practice_playing) {
            Some(FinalNotesControlAction::ReturnToPractice) => {
                let now = Instant::now();
                if let Some(active_play) = &mut self.play.active_play {
                    active_play.running.gameplay.request_play_end(PlayEndRequest::Finish);
                    if let Err(error) = active_play.running.pause_audio() {
                        tracing::warn!(%error, "failed to stop practice audio on requested finish");
                    }
                }
                self.commit_active_play_lane_state_to_profile();
                self.clear_play_control_holds();
                self.notify_obs_play_ended();
                self.play.play_ending = Some(practice_requested_finish_ending(now));
                self.update_play_ending_snapshot();
                tracing::info!(source = ?input.source(), "started practice fadeout after final notes");
                return true;
            }
            Some(FinalNotesControlAction::BeginResultFadeout) => {}
            None => return false,
        }

        // The worker publishes the terminal result before the ordinary play
        // transition persists it. Never save an observation from before this command.
        // An already settled result stays as captured; only Playing may finish here.
        self.play
            .active_play
            .as_mut()
            .is_some_and(|active| active.running.gameplay.request_play_end(PlayEndRequest::Finish))
    }

    pub(super) fn quick_retry_active_play(&mut self, mode: ResultRetryMode) {
        self.quick_retry_active_play_inner(mode, QuickRetryOrigin::Played);
    }

    /// Whether the session being loaded or started is a replay playback.
    pub(super) fn replay_playback_in_progress(&self) -> bool {
        self.play
            .pending_play_start
            .as_ref()
            .is_some_and(|pending| pending.options.replay_player.is_some())
            || self
                .play
                .active_play
                .as_ref()
                .is_some_and(|active| active.running.session.replay_player.is_some())
    }

    /// Single normal play only: no course, practice, Autoplay, replay playback, Viewer
    /// or folder Autoplay.
    fn pre_start_rearrange_eligible(&self) -> bool {
        !self.arena_blocks_ordinary_play()
            && !self.control.reserved()
            && self.play.active_course.is_none()
            && self.play.practice_session.is_none()
            && !self.result.last_play_session_mode.primary_autoplay()
            && !self.replay_playback_in_progress()
            && !self.viewer_mode
            && self.select.autoplay_folder.is_none()
    }

    fn pre_start_rearrange_scene(&self) -> PreStartRearrangeScene {
        PreStartRearrangeScene {
            e3_shortcut_enabled: self.boot.profile_config.play.pre_start_e3_quick_retry,
            eligible: self.pre_start_rearrange_eligible(),
            ready_started: self.play.play_ready_sound_started_at.is_some(),
            play_ending: self.play.play_ending.is_some(),
            active_play: self.play.active_play.is_some(),
            pending_play_start: self.play.pending_play_start.is_some(),
        }
    }

    /// Handles a fresh E3 press before READY. While loading, only one request is kept.
    pub(super) fn handle_pre_start_rearrange_press(
        &mut self,
        e3_pressed_edge: bool,
        e2_held: bool,
    ) {
        match pre_start_rearrange_action(e3_pressed_edge, e2_held, self.pre_start_rearrange_scene())
        {
            PreStartRearrangeAction::Ignore => {}
            PreStartRearrangeAction::Defer => {
                self.play.pre_start_rearrange_requested = true;
            }
            PreStartRearrangeAction::RetryNow => self.rearrange_before_play_start(),
        }
    }

    /// Applies a request recorded during loading. Call right after the session is
    /// installed and before READY starts, so the media cache is reused.
    pub(super) fn apply_pending_pre_start_rearrange(&mut self) -> bool {
        if !pre_start_rearrange_request_due(
            self.play.pre_start_rearrange_requested,
            self.pre_start_rearrange_scene(),
        ) {
            self.play.pre_start_rearrange_requested = false;
            return false;
        }
        self.rearrange_before_play_start();
        true
    }

    fn rearrange_before_play_start(&mut self) {
        self.play.pre_start_rearrange_requested = false;
        if !self.quick_retry_active_play_inner(
            ResultRetryMode::DifferentArrange,
            QuickRetryOrigin::PreStartRearrange,
        ) {
            return;
        }
        let text = Localizer::new(self.boot.profile_config.ui.locale());
        self.show_play_toast(text.text("toast-play-rearrange-before-start"));
    }

    /// Returns whether the retry started.
    fn quick_retry_active_play_inner(
        &mut self,
        mode: ResultRetryMode,
        origin: QuickRetryOrigin,
    ) -> bool {
        if self.arena_blocks_ordinary_play() {
            return false;
        }
        let Some(chart_id) = self.play.last_started_chart_id else {
            tracing::warn!("quick retry ignored without previous chart id");
            return false;
        };
        self.commit_player2_lane();
        let mut options = self.active_play_retry_options(mode);
        if !self.prepare_session_mode_or_show_error(chart_id, &mut options) {
            return false;
        }
        self.prepare_chart_play_options(chart_id, &mut options);
        if options.chart_zero_time == TimeUs(0) {
            options.chart_zero_time = self.play_skin_playstart_offset();
        }
        let media = if self.same_battle_players() {
            self.take_play_media_cache_from_active(chart_id, mode)
        } else {
            None
        };
        // Helper play-end and the OBS lifecycle are decided separately (see quick_retry_notices).
        let notices = quick_retry_notices(origin);
        if notices.helper_play_end {
            self.publish_helper_play_end(true);
        }
        tracing::info!(chart_id, ?mode, ?origin, "quick retrying chart");
        if notices.obs_retry {
            self.notify_obs_retry_play();
        }
        self.save_configs_after_play(self.active_hispeed(), "quick retry");
        if let Some(active) = &mut self.play.active_play
            && let Err(error) = active.running.pause_audio()
        {
            tracing::warn!(%error, "failed to stop previous play audio for quick retry");
        }
        self.play.active_play = None;
        self.play.play_ending = None;
        self.result.finished_play = None;
        self.audio.draining_audio = None;
        self.clear_play_control_holds();
        match media {
            Some(cache) => self.start_retry_preload(chart_id, options.clone(), cache, mode),
            None => {
                self.play.play_media_cache = None;
                self.start_play_preload(chart_id, options.clone());
            }
        }
        self.prepare_play_skin_for_scene(chart_id, &options);
        self.enter_play_scene(chart_id, options, self.decide_snapshot_for_chart(chart_id));
        self.poll_play_preload();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ln_policy::{LnPolicySetting, LnScorePolicy};

    #[test]
    fn replay_retry_checks_the_original_hash_and_keeps_both_sides_and_fallback_rules() {
        let mut finished = debug_boot_finished_play_session();
        finished.replay_playback = true;
        finished.result.chart_sha256 = [1; 32];
        finished.rule_mode = RuleMode::Beatoraja;
        finished.ln_policy = LnScorePolicy::ForceCn;
        let mut retry = Some(Box::new(PlayStartOptions {
            chart_zero_time: TimeUs(123),
            replay_player: Some(Default::default()),
            arrange: ArrangeOption::Random,
            arrange_2p: ArrangeOption::Mirror,
            arrange_seed: Some(1234),
            double_option: DoubleOption::Flip,
            bms_random_choices: Some(vec![2, 1]),
            ..Default::default()
        }));
        assert!(take_replay_retry(&mut retry, &finished, [2; 32]).is_none());
        let options = take_replay_retry(&mut retry, &finished, [1; 32]).unwrap();
        assert!(retry.is_none());
        assert_eq!(options.chart_zero_time, TimeUs(0));
        assert_eq!(options.playback_rule(RuleMode::Lr2), RuleMode::Beatoraja);
        assert_eq!(options.replay_ln_setting, Some(LnPolicySetting::ForceCn));
        assert_eq!(options.arrange, ArrangeOption::Random);
        assert_eq!(options.arrange_seed, Some(1234));
        assert_eq!(options.arrange_2p, ArrangeOption::Mirror);
        assert_eq!(options.double_option, DoubleOption::Flip);
        assert_eq!(options.bms_random_choices, Some(vec![2, 1]));
    }
}
