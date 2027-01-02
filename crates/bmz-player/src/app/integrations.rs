use super::*;
use bmz_core::key_mode::InputKeyMode;

#[cfg(all(test, target_os = "windows"))]
thread_local! {
    /// Test-only: OBS lifecycle notices (`play_ended` / `retry_play`) in the order they were sent.
    static OBS_NOTICE_LOG: std::cell::RefCell<Vec<&'static str>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Records an OBS lifecycle notice for app-level tests. Production builds keep nothing.
#[cfg(all(test, target_os = "windows"))]
fn record_obs_notice(notice: &'static str) {
    OBS_NOTICE_LOG.with(|log| log.borrow_mut().push(notice));
}

#[cfg(not(all(test, target_os = "windows")))]
fn record_obs_notice(_notice: &'static str) {}

/// Test-only view of the notices sent on this thread since the last clear.
#[cfg(all(test, target_os = "windows"))]
pub(super) fn obs_notice_log() -> Vec<&'static str> {
    OBS_NOTICE_LOG.with(|log| log.borrow().clone())
}

#[cfg(all(test, target_os = "windows"))]
pub(super) fn clear_obs_notice_log() {
    OBS_NOTICE_LOG.with(|log| log.borrow_mut().clear());
}

/// Compare displayed plays, not requests: an import can fail or be superseded
/// before a frame is drawn. A seek or reload of the same layout is not a new play.
fn replace_obs_viewer_play(
    previous: &mut Option<(PathBuf, InputKeyMode)>,
    path: &Path,
    mode: InputKeyMode,
) -> bool {
    if previous.as_ref().is_some_and(|(old, old_mode)| old == path && *old_mode == mode) {
        return false;
    }
    previous.replace((path.to_owned(), mode)).is_some()
}

#[test]
fn obs_viewer_replacement_distinguishes_chart_and_mode_from_seek_or_install() {
    let mut last = None;
    let sp = Path::new("sp.bms");
    let dp = Path::new("dp.bms");
    assert!(!replace_obs_viewer_play(&mut last, sp, InputKeyMode::K7));
    assert!(!replace_obs_viewer_play(&mut last, sp, InputKeyMode::K7));
    assert!(replace_obs_viewer_play(&mut last, dp, InputKeyMode::K14));
    assert!(!replace_obs_viewer_play(&mut last, dp, InputKeyMode::K14));
    assert!(replace_obs_viewer_play(&mut last, sp, InputKeyMode::K14));
    assert!(replace_obs_viewer_play(&mut last, sp, InputKeyMode::K7));
}

impl WinitApp {
    pub(super) fn update_window_title_for_scene(&mut self, scene_kind: AppSceneKind) {
        // maintenance workerをscene遷移と同じframeで止める。titleが変わらないframeでも
        // deferred boot解消などでmaintenance可否が変わるため、early returnより前に同期する。
        self.sync_select_maintenance_gate();
        self.publish_helper_selection(scene_kind);
        let scene_changed = self.integrations.last_scene_kind != Some(scene_kind);
        self.notify_obs_scene(scene_kind);
        if !scene_changed {
            return;
        }

        let previous = self.integrations.last_scene_kind;
        self.integrations.last_scene_kind = Some(scene_kind);
        if previous == Some(AppSceneKind::Select) && scene_kind != AppSceneKind::Select {
            self.select.left_first_select = true;
            self.stop_select_preview();
        }
        if should_shuffle_system_sound_sets_on_scene_enter(previous, scene_kind) {
            self.shuffle_system_sound_sets();
        }
        self.audio.select_enter_pending = scene_kind == AppSceneKind::Select;
        self.audio.select_bgm_pending = scene_kind == AppSceneKind::Select;
        self.fire_scene_transition_sounds(scene_kind);
        if let Some(window) = &self.window {
            if crate::cli::latency_validation_enabled() {
                let text = Localizer::new(self.boot.profile_config.ui.locale());
                window.set_title(&format!(
                    "{} — {}",
                    window_title_for_scene(scene_kind),
                    text.text("latency-test-no-save")
                ));
            } else {
                window.set_title(window_title_for_scene(scene_kind));
            }
        }
        self.publish_discord_presence_for_scene(scene_kind);
        tracing::info!(scene = ?scene_kind, title = window_title_for_scene(scene_kind), "app scene active");
    }

    pub(super) fn sync_discord_presence_config(&mut self) {
        let desired = DiscordPresenceConfig::from_app_config(&self.boot.app_config.discord);
        if self.integrations.discord_presence_config == desired {
            return;
        }

        if let Some(handle) = self.integrations.discord_presence.take() {
            handle.shutdown();
        }
        self.integrations.discord_presence_config = desired.clone();
        if desired.is_some() {
            let handle = DiscordPresenceHandle::start();
            handle.update(self.discord_presence_for_scene(self.current_scene_kind()));
            self.integrations.discord_presence = Some(handle);
            tracing::info!("Discord Rich Presence enabled");
        } else {
            tracing::info!("Discord Rich Presence disabled");
        }
    }

    pub(super) fn publish_discord_presence_for_scene(&self, scene_kind: AppSceneKind) {
        // The timing check is a settings step, so Select stays shown.
        if self.offset_check_playing() {
            return;
        }
        if let Some(handle) = &self.integrations.discord_presence {
            handle.update(self.discord_presence_for_scene(scene_kind));
        }
    }

    pub(super) fn discord_presence_for_scene(&self, scene_kind: AppSceneKind) -> DiscordPresence {
        let started_at = now_unix_seconds();
        match scene_kind {
            AppSceneKind::Select => DiscordPresence::select(started_at),
            AppSceneKind::Decide => DiscordPresence::decide(started_at),
            AppSceneKind::Play => {
                if let Some(active_play) = &self.play.active_play {
                    let metadata = &active_play.running.session.chart.metadata;
                    let key_mode = discord_key_mode_label(&active_play.running.session);
                    let title = discord_join_metadata(&metadata.title, &metadata.subtitle, " ");
                    let artist =
                        discord_join_metadata(&metadata.artist, &metadata.subartist, " / ");
                    DiscordPresence::play(
                        started_at,
                        Some(&key_mode),
                        title.as_deref(),
                        artist.as_deref(),
                        self.discord_presence_show_song_details(),
                    )
                } else {
                    DiscordPresence::play(
                        started_at,
                        None,
                        None,
                        None,
                        self.discord_presence_show_song_details(),
                    )
                }
            }
            AppSceneKind::Result if self.result.finished_course.is_some() => {
                DiscordPresence::course_result(started_at)
            }
            AppSceneKind::Result => DiscordPresence::result(started_at),
        }
    }

    pub(super) fn discord_presence_show_song_details(&self) -> bool {
        self.integrations
            .discord_presence_config
            .as_ref()
            .map(DiscordPresenceConfig::show_song_details)
            .unwrap_or(self.boot.app_config.discord.show_song_details)
    }

    pub(super) fn sync_obs_controller(&mut self) {
        if self.integrations.applied_obs_config == self.boot.app_config.obs {
            return;
        }
        // A stopped recording can still await the user's save decision in Result.
        // Keep the existing controller (including its retention state and queued stops).
        self.integrations.obs_config_deferred |= self.current_scene_kind() != AppSceneKind::Select
            || self.play.active_play.is_some()
            || self.play.pending_play_start.is_some();
        if self.integrations.obs_config_deferred {
            return;
        }
        self.integrations.applied_obs_config = self.boot.app_config.obs.clone();
        self.integrations.obs_controller =
            crate::obs::ObsController::spawn_updated(self.integrations.applied_obs_config.clone());
        self.integrations.last_obs_event_key = None;
        self.notify_obs_scene(self.current_scene_kind());
        tracing::info!(
            enabled = self.integrations.applied_obs_config.enabled,
            "OBS WebSocket config applied"
        );
    }

    // Play can already be visible while audio is still loading.
    fn obs_play_key_mode(&self) -> Option<InputKeyMode> {
        crate::app::select_flow_mode_config::play_config_key_mode_for_runtime(
            self.play.active_play.as_ref().map(|play| play.running.session.key_modes().input()),
            self.play.pending_play_start.as_ref().map(|pending| pending.key_modes.input()),
        )
    }

    pub(super) fn notify_obs_scene(&mut self, scene_kind: AppSceneKind) {
        let key = self.obs_event_key_for_scene(scene_kind);
        if self.integrations.last_obs_event_key == Some(key) {
            return;
        }
        self.integrations.last_obs_event_key = Some(key);
        if key != crate::obs::ObsEventKey::Play || !self.viewer_mode {
            self.integrations.last_obs_viewer_play = None;
        }
        if let Some(obs) = &self.integrations.obs_controller {
            let key_mode =
                if key == crate::obs::ObsEventKey::Play { self.obs_play_key_mode() } else { None };
            if self.viewer_mode
                && key == crate::obs::ObsEventKey::Play
                && self.integrations.applied_obs_config.rules.is_some()
            {
                // A stop or failed load can leave only a frozen frame.
                if self.viewer_waiting {
                    return;
                }
                let Some(mode) = key_mode else { return };
                if let Some(path) = &self.viewer_chart_path
                    && replace_obs_viewer_play(
                        &mut self.integrations.last_obs_viewer_play,
                        path,
                        mode,
                    )
                {
                    obs.replace_play(mode);
                    return;
                }
            }
            obs.scene_with_mode(key, key_mode);
        }
    }

    pub(super) fn notify_obs_play_ended(&self) {
        record_obs_notice("play_ended");
        if let Some(obs) = &self.integrations.obs_controller {
            obs.play_ended();
        }
    }

    pub(super) fn notify_obs_retry_play(&self) {
        record_obs_notice("retry_play");
        if let Some(obs) = &self.integrations.obs_controller {
            obs.retry_play();
        }
    }

    pub(super) fn notify_obs_save_recording(&self, reason: crate::obs::ObsRecordingSaveReason) {
        if let Some(obs) = &self.integrations.obs_controller {
            obs.save_last_recording(reason);
        }
    }

    pub(super) fn obs_event_key_for_scene(
        &self,
        scene_kind: AppSceneKind,
    ) -> crate::obs::ObsEventKey {
        match scene_kind {
            AppSceneKind::Select => crate::obs::ObsEventKey::MusicSelect,
            AppSceneKind::Decide => crate::obs::ObsEventKey::Decide,
            AppSceneKind::Play => crate::obs::ObsEventKey::Play,
            AppSceneKind::Result if self.result.finished_course.is_some() => {
                crate::obs::ObsEventKey::CourseResult
            }
            AppSceneKind::Result => crate::obs::ObsEventKey::Result,
        }
    }
    /// シーン遷移時のシステム SE / BGM を発火する。
    /// Play 入口では Decide 音を曲開始まで残し、それ以外では進行中の BGM を止める。
    pub(super) fn fire_scene_transition_sounds(&mut self, scene_kind: AppSceneKind) {
        use crate::system_sound::SoundType;
        for sound_type in system_bgm_stop_targets_on_scene_enter(scene_kind) {
            self.stop_system_sound(*sound_type);
        }
        for &sound in &SoundType::RESULT_ENTERS {
            self.stop_system_sound(sound);
        }
        if scene_kind == AppSceneKind::Select {
            self.play_pending_select_enter();
        }
        match scene_kind {
            AppSceneKind::Select => self.play_pending_select_bgm(),
            AppSceneKind::Decide => self.play_system_sound(SoundType::Decide),
            AppSceneKind::Play => {}
            AppSceneKind::Result => {
                if let Some(course) = self.result.finished_course.as_ref() {
                    self.play_course_result_entry_sound(course.final_clear_type);
                    return;
                }
                let Some(finished) = self.result.finished_play.as_ref() else {
                    return;
                };
                let clear_type = result_entry_clear_type_for_sound(finished);
                for sound in result_entry_sounds(
                    clear_type,
                    finished.summary.ex_score,
                    finished.summary.total_notes,
                    |sound| self.system_sound_has(sound),
                    |sound| {
                        self.audio
                            .system_sound
                            .as_ref()
                            .is_some_and(|manager| manager.is_bgm(sound))
                    },
                ) {
                    self.play_system_sound(sound);
                }
            }
        }
    }

    pub(super) fn play_pending_select_bgm(&mut self) {
        if self.audio.select_bgm_pending
            && matches!(self.view_state(), AppViewState::Select)
            && !self.viewer_waiting
            && should_play_select_bgm_on_enter(
                self.select.select_assets.preview_playing(),
                self.audio.pending_system_sound.is_some(),
            )
        {
            self.audio.select_bgm_pending = false;
            self.play_system_sound(crate::system_sound::SoundType::Select);
        }
    }

    pub(super) fn play_pending_select_enter(&mut self) {
        let in_select = self.current_scene_kind() == AppSceneKind::Select;
        if take_select_enter(
            &mut self.audio.select_enter_pending,
            in_select,
            self.audio.pending_system_sound.is_some(),
            self.audio.system_sound.is_some(),
            self.viewer_waiting,
        ) {
            self.play_system_sound(crate::system_sound::SoundType::SelectEnter);
        }
    }

    /// beatoraja の `SystemSoundManager.shuffle()` と同様に、起動時にスキャンした候補から
    /// BGM / SE セットを再抽選する。decodeと音量解析はworkerへ送り、旧セットは
    /// 新しいセットの準備が完了するまで維持する。
    fn shuffle_system_sound_sets(&mut self) {
        if self.audio.system_audio.is_none() {
            return;
        }
        self.start_system_sound_load();
    }

    /// `profile.audio_mix.system_bgm_volume` / `system_se_volume` に
    /// `master_volume` を乗算してシステム音を鳴らす。
    /// ボリュームは AudioEngine 側で 0.0..=1.0 にクランプされる。
    pub(super) fn play_system_sound(&self, sound_type: crate::system_sound::SoundType) {
        if let Some(manager) = &self.audio.system_sound {
            manager.play_with_master_gain(
                sound_type,
                system_sound_volume_from_mix(
                    &self.boot.profile_config.audio_mix,
                    manager.is_bgm(sound_type),
                ),
                1.0,
            );
            self.start_audio_output_stream();
        }
    }

    pub(super) fn result_skin_audio_volumes(&self) -> (f32, f32) {
        let mix = &self.boot.profile_config.audio_mix;
        let master = crate::config::play::volume_unit_to_f32(mix.master_volume);
        let bgm = master * crate::config::play::volume_unit_to_f32(mix.system_bgm_volume);
        let se = master * crate::config::play::volume_unit_to_f32(mix.system_se_volume);
        (bgm.clamp(0.0, 1.0), se.clamp(0.0, 1.0))
    }

    pub(super) fn play_course_result_entry_sound(&self, clear_type: bmz_core::clear::ClearType) {
        for &sound in result_exit_system_sounds() {
            self.stop_system_sound(sound);
        }
        for sound in course_result_entry_sounds(clear_type, |sound| self.system_sound_has(sound)) {
            self.play_system_sound(sound);
        }
    }

    pub(super) fn system_sound_has(&self, sound_type: crate::system_sound::SoundType) -> bool {
        self.audio.system_sound.as_ref().is_some_and(|manager| manager.has_sound(sound_type))
    }

    pub(super) fn start_audio_output_stream(&self) {
        let Some(runtime) = &self.audio.audio_runtime else {
            return;
        };
        if let Err(error) = runtime.play() {
            tracing::warn!(%error, "failed to start shared audio output stream");
        }
    }

    pub(super) fn gameplay_sound_output(
        &self,
    ) -> Option<crate::system_sound_manager::GameplaySoundOutput> {
        self.audio.system_sound.as_ref().map(|manager| {
            manager.gameplay_output(system_sound_volume_from_mix(
                &self.boot.profile_config.audio_mix,
                manager.is_bgm(crate::system_sound::SoundType::Landmine),
            ))
        })
    }

    pub(super) fn stop_system_sound(&self, sound_type: crate::system_sound::SoundType) {
        if let Some(manager) = &self.audio.system_sound {
            manager.stop(sound_type);
        }
    }

    pub(super) fn stop_system_sound_with_fade_out(
        &self,
        sound_type: crate::system_sound::SoundType,
        fade_out_frames: u32,
    ) {
        if let Some(manager) = &self.audio.system_sound {
            manager.stop_with_fade_out(sound_type, fade_out_frames);
        }
    }
}

/// 既定地雷 SE (`play_landmine_se`) を鳴らすべきか判定する。
#[cfg(test)]
pub(in crate::app) fn landmine_se_should_play(
    mine_hits: &[bmz_gameplay::judge::model::MineHitEvent],
    audio_mix: bmz_gameplay::session::PlayAudioMix,
) -> bool {
    if audio_mix.auto_keysound && !audio_mix.auto_keysound_mine {
        return false;
    }
    mine_hits.iter().any(|hit| hit.sound.is_none())
}
