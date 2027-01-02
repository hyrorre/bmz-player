use super::*;

impl WinitApp {
    pub(super) fn sync_realtime_profile_settings(&mut self) {
        if let Some(runtime) = &self.audio.audio_runtime {
            runtime.set_mixer(self.boot.profile_config.audio_mix.mixer);
        }
        if !self.local_battle.matches(&self.boot.profile_config) {
            if self.local_battle.save_enabled {
                self.save_local_battle_player();
                self.jobs.config_saver.flush();
            }
            self.join_local_battle_player();
            self.play.play_media_cache = None;
            self.invalidate_play_preload();
        }
        self.local_battle.save_enabled = self.boot.profile_config.local_battle.save_player2_options;
        self.sync_active_play_realtime_profile_settings();
        let mut needs_system_sound_analysis = false;
        if let Some(manager) = &self.audio.system_sound {
            let mix = self.boot.profile_config.audio_mix.clone();
            manager.set_bgm_normalization_enabled(mix.normalize_system_bgm_volume);
            needs_system_sound_analysis =
                mix.normalize_system_bgm_volume && !manager.normalization_analysis_enabled();
            let preview_factor = select_preview_fade_factor(
                self.select.select_assets.preview_fade(),
                Instant::now(),
            );
            manager.refresh_volumes(|sound_type| {
                let volume = system_sound_volume_from_mix(&mix, manager.is_bgm(sound_type));
                if sound_type == crate::system_sound::SoundType::Select {
                    volume * (1.0 - preview_factor).clamp(0.0, 1.0)
                } else {
                    volume
                }
            });
        }
        if needs_system_sound_analysis && self.audio.pending_system_sound_normalization.is_none() {
            // セット差し替えworkerと独立して解析し、現在のManagerに適用する。
            self.start_system_sound_normalization_load();
        }
        self.apply_select_preview_audio_mix();
    }

    pub(super) fn sync_active_play_lane_settings_from_profile(
        &mut self,
        before: &LaneViewConfig,
        before_lane_effect: LaneEffectConfig,
    ) {
        let speed_locked = active_course_speed_locked(self.play.active_course.as_ref());
        let profile_lane = self.boot.profile_config.lane.clone();
        let Some(active_play) = &mut self.play.active_play else {
            return;
        };
        let before = before.clone();
        let lane_effect = self.boot.profile_config.play.lane_effect;
        let practice_mode = active_play.running.practice_mode;
        if active_play.running.gameplay.edit(move |session| {
            apply_profile_lane_settings_to_session(
                session,
                &before,
                before_lane_effect,
                &profile_lane,
                lane_effect,
                speed_locked,
                practice_mode,
            );
        }) {
            update_pre_ready_play_snapshot_options_for_runtime(
                &mut self.play.last_play_snapshot,
                &active_play.running.gameplay,
                &active_play.running.applied_arrange,
            );
            tracing::info!(
                hispeed = active_play.running.session.hispeed,
                hispeed_mode = ?active_play.running.session.hispeed_mode,
                target_green_number = active_play.running.session.target_green_number,
                lane_cover = active_play.running.session.lane_cover,
                lift = active_play.running.session.lift,
                "applied egui lane settings to active play"
            );
        }
    }

    pub(super) fn sync_active_play_realtime_profile_settings(&mut self) {
        let pending_key_mode =
            self.play.pending_play_start.as_ref().map(|pending| pending.key_modes.input());
        let refresh_inputs = self
            .play
            .active_play
            .as_ref()
            .and_then(|active| active.running.gameplay.prepared_session())
            .is_some_and(|session| {
                session.replay_player.is_some()
                    && session.show_replay_inputs
                        != self.boot.profile_config.play.show_replay_inputs
            });
        let accepted = sync_play_realtime_profile_settings(
            self.play
                .active_play
                .as_mut()
                .map(|active| (&mut active.running.gameplay, &active.running.applied_arrange)),
            pending_key_mode,
            &mut self.play.last_play_snapshot,
            &self.boot.profile_config,
        );
        if accepted && let Some(active) = &self.play.active_play {
            if refresh_inputs
                && let Some(snapshot) = &mut self.play.last_play_snapshot
                && let Some(session) = active.running.gameplay.prepared_session()
            {
                crate::screens::play_snapshot::refresh_prepared_playfield(
                    snapshot,
                    session,
                    &active.running.render_snapshot_cache,
                );
            }
            active.running.audio.engine.set_chart_limiter_enabled(
                self.boot.profile_config.audio_mix.normalize_chart_volume,
            );
        }
    }

    pub(super) fn sync_profile_visual_offset_from_active_play(&mut self) {
        let Some((key_mode, visual_offset_us, auto_adjust_active)) =
            self.play.active_play.as_ref().map(|active| {
                (
                    active.running.session.key_modes().input(),
                    active.running.session.offsets.visual_offset_us,
                    active.running.session.input_offset_auto_adjust.is_some(),
                )
            })
        else {
            return;
        };
        self.boot.profile_config.activate_input_mode(key_mode);
        sync_active_play_visual_offset_to_profile(
            &mut self.boot.profile_config,
            visual_offset_us,
            auto_adjust_active,
        );
        self.boot.profile_config.sync_active_play_mode();
    }

    /// Qwilight definitions depend on the slot's options (`configure-available-*`),
    /// so they are cached per selection. See [`cached_skin_defs`].
    pub(super) fn skin_defs_for_path(
        &mut self,
        path: &str,
        play: bool,
        options: &BTreeMap<String, String>,
    ) -> SceneSkinDefs {
        cached_skin_defs(
            &mut self.skin.skin_defs_cache,
            &self.boot.app_paths,
            &self.boot.profile_config.skin,
            path,
            play,
            options,
        )
    }

    /// The lane cover list of a Qwilight definition is read from the added images.
    /// Called after they change, or when files may have been dropped in by hand.
    pub(super) fn forget_qwilight_skin_defs(&mut self) {
        forget_qwilight_skin_defs(&mut self.skin.skin_defs_cache);
    }

    pub(super) fn reset_skin_config_from_disk(&mut self) {
        self.jobs.config_saver.flush();
        match load_profile_config_with_skin_paths(
            &self.boot.profile_paths.profile_toml,
            &self.boot.app_paths,
        ) {
            Ok(profile) => {
                replace_skin_config_from_loaded_profile(&mut self.boot.profile_config, profile);
                self.apply_profile_skin_offsets_to_active_play();
                self.reload_skins(SkinReloadRequest {
                    select: true,
                    decide: true,
                    result: true,
                    course_result: true,
                    play4: true,
                    play5: true,
                    play6: true,
                    play7: true,
                    play8: true,
                    play9: true,
                    play10: true,
                    play14: true,
                    play24: true,
                    play48: true,
                    offsets: true,
                });
                tracing::info!("skin config reset from profile.toml");
            }
            Err(error) => {
                tracing::error!(
                    path = %self.boot.profile_paths.profile_toml.display(),
                    %error,
                    "failed to reset skin config from profile.toml"
                );
            }
        }
    }

    pub(super) fn apply_profile_skin_offsets_to_active_play(&mut self) {
        let Some(key_mode) = self
            .play
            .active_play
            .as_ref()
            .map(|active_play| active_play.running.session.key_modes().input())
        else {
            return;
        };
        let offsets = play_skin_selection_for_session(
            &self.boot.profile_config.skin,
            key_mode,
            self.result.last_play_session_mode,
        )
        .offsets
        .iter()
        .map(|offset| PlaySkinOffset {
            id: offset.id,
            x: offset.x,
            y: offset.y,
            w: offset.w,
            h: offset.h,
            r: offset.r,
            a: offset.a,
        })
        .collect();
        if let Some(active_play) = &mut self.play.active_play {
            active_play.running.gameplay.edit(move |session| session.skin_offsets = offsets);
        }
    }
}

pub(super) type SkinDefsCache =
    BTreeMap<(String, bool, Option<BTreeMap<String, String>>), SceneSkinDefs>;

/// Every Play slot may use the same path with its own options, so old Qwilight
/// selections are dropped only past that many entries per path.
pub(super) fn cached_skin_defs(
    cache: &mut SkinDefsCache,
    app_paths: &crate::paths::AppPaths,
    skin: &SkinConfig,
    path: &str,
    play: bool,
    options: &BTreeMap<String, String>,
) -> SceneSkinDefs {
    let path = path.trim().to_string();
    let options =
        (play && bmz_skin::is_qwilight_play_skin_path(Path::new(&path))).then(|| options.clone());
    let key = (path, play, options);
    if let Some(defs) = cache.get(&key) {
        return defs.clone();
    }
    let defs = skin_defs_from_path(app_paths, skin, &key.0, play, key.2.as_ref());
    const SELECTIONS_PER_PATH: usize = 16;
    let same_path = |cached: &(String, bool, Option<BTreeMap<String, String>>)| {
        cached.2.is_some() && cached.0 == key.0 && cached.1 == key.1
    };
    if key.2.is_some()
        && cache.keys().filter(|cached| same_path(cached)).count() >= SELECTIONS_PER_PATH
    {
        cache.retain(|cached, _| !same_path(cached));
    }
    cache.insert(key, defs.clone());
    defs
}

/// The cache key covers the options but not the lane cover images on disk, so
/// returning to an earlier selection would otherwise list stale covers.
pub(super) fn forget_qwilight_skin_defs(cache: &mut SkinDefsCache) {
    cache.retain(|(_, _, options), _| options.is_none());
}
