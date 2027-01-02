use super::*;
use crate::config::profile_config::{AdditionalRules, PLAY_MODE_CONFIG_MODES, SongPreviewMode};

/// Captured before editing or restoring a profile, independently of the UI.
pub(super) struct ProfileSettingsSnapshot {
    locale: crate::i18n::AppLocale,
    random_select: [bool; 8],
    play: PlayDefaultsConfig,
    scoring: SelectScoreContext,
    additional_rules: [AdditionalRules; PLAY_MODE_CONFIG_MODES.len()],
    lane: LaneViewConfig,
    input: ProfileInputConfig,
    ir_primary: Option<(String, String, String)>,
    show_fps: bool,
    song_preview_mode: SongPreviewMode,
    rival: crate::config::profile_config::RivalConfig,
}

impl ProfileSettingsSnapshot {
    pub(super) fn capture(profile: &ProfileConfig) -> Self {
        Self {
            locale: profile.ui.locale(),
            random_select: profile.select.random_select_flags(),
            play: profile.play.clone(),
            scoring: SelectScoreContext::from_profile(profile),
            additional_rules: profile.additional_rules_by_mode(),
            lane: profile.lane.clone(),
            input: profile.input.clone(),
            ir_primary: ir_primary_identity(profile),
            show_fps: profile.ui.show_fps,
            song_preview_mode: profile.audio_mix.song_preview_mode,
            rival: profile.rival.clone(),
        }
    }

    pub(super) fn freq_semitones(&self) -> i8 {
        self.play.freq_semitones
    }

    fn select_play_options(
        &self,
        current: CurrentPlayOptions,
        after: &PlayDefaultsConfig,
        select_entry: Option<SettingsEntryId>,
    ) -> CurrentPlayOptions {
        match select_entry {
            Some(entry) if entry.is_play_setting() => select_play_options_from_profile(after),
            Some(_) => current,
            None => merge_changed_select_play_options_from_profile(current, &self.play, after),
        }
    }
}

impl WinitApp {
    pub(super) fn sync_primary_ir_change(&mut self, before: Option<(String, String, String)>) {
        if before != ir_primary_identity(&self.boot.profile_config) {
            self.select.select_ir.clear();
            self.jobs.startup_rival_sync =
                RianRivalSyncRequest::from_profile(&self.boot.profile_config);
        }
    }

    pub(super) fn apply_profile_settings_changes(
        &mut self,
        before: &ProfileSettingsSnapshot,
        select_entry: Option<SettingsEntryId>,
    ) {
        let locale = self.boot.profile_config.ui.locale();
        self.sync_primary_ir_change(before.ir_primary.clone());
        if before.rival != self.boot.profile_config.rival {
            let target = crate::screens::select_ir::SelectRivalFetchTarget::from_profile(
                &self.boot.profile_config,
            );
            self.select.select_ir.update_rival(target, &self.boot.profile_paths.root_dir);
            self.update_local_rival();
        }
        self.renderer.set_default_font_coverage(locale.font_coverage());
        let locale_changed = locale != before.locale;
        if locale_changed {
            self.select.search.clear_message();
        }
        if locale_changed
            || before.random_select != self.boot.profile_config.select.random_select_flags()
        {
            if self.current_scene_kind() == AppSceneKind::Select {
                self.reload_select_items();
            } else {
                self.jobs.pending_locale_refresh = true;
            }
        }
        // A SESSION MODE that the user changes after an AUTOPLAY start stays on the select
        // screen. Only profile edits come here; the app's own mode changes do not.
        if before.play.session_mode != self.boot.profile_config.play.session_mode
            || before.play.auto_play != self.boot.profile_config.play.auto_play
        {
            self.select.reset_autoplay_on_return = false;
        }
        // Select entry editing commits the profile's full play option set; egui only
        // merges changed fields so unrelated temporary panel choices survive.
        let next = before.select_play_options(
            self.current_select_play_options(),
            &self.boot.profile_config.play,
            select_entry,
        );
        self.set_select_play_options(next);
        if select_entry.is_some_and(|entry| {
            entry.is_play_setting()
                && !matches!(entry, SettingsEntryId::RuleMode | SettingsEntryId::LnModePolicy)
        }) {
            self.invalidate_play_preload();
            self.play.play_media_cache = None;
        }
        self.sync_changed_select_score_context(before.scoring);
        if self.select.session_mode == SessionMode::LocalBattle
            && before.play.assist != self.boot.profile_config.play.assist
        {
            // The cached charts already include assists and the split BGM.
            // Replay the saved seeds against the source, keeping static BGA.
            self.invalidate_play_preload();
            if let Some(cache) = self.play.play_media_cache.as_mut() {
                cache.prepared_chart = None;
            }
        }
        if select_entry.is_none()
            && (before.play.key_mode_conversion
                != self.boot.profile_config.play.key_mode_conversion
                || before.play.seven_to_nine_pattern
                    != self.boot.profile_config.play.seven_to_nine_pattern
                || before.play.seven_to_nine_type
                    != self.boot.profile_config.play.seven_to_nine_type
                || before.play.seven_to_nine_rule_mode
                    != self.boot.profile_config.play.seven_to_nine_rule_mode
                || before.play.s_random_correction
                    != self.boot.profile_config.play.s_random_correction
                || before.play.freq_semitones != self.boot.profile_config.play.freq_semitones
                || before.play.freq_audio_mode != self.boot.profile_config.play.freq_audio_mode
                || before.play.assist_easy_equal_damage
                    != self.boot.profile_config.play.assist_easy_equal_damage)
        {
            self.invalidate_play_preload();
            self.play.play_media_cache = None;
        } else if select_entry.is_none()
            && before.play.rule_mode == self.boot.profile_config.play.rule_mode
            && before.additional_rules != self.boot.profile_config.additional_rules_by_mode()
        {
            self.invalidate_play_preload();
        }
        self.sync_changed_gamepad_analog_config_from_profile(&before.input);
        self.sync_changed_select_input_mode_from_profile(&before.input);
        let lane_settings_changed =
            profile_lane_settings_changed(&before.lane, &self.boot.profile_config.lane)
                || before.play.lane_effect != self.boot.profile_config.play.lane_effect;
        if lane_settings_changed {
            self.sync_active_play_lane_settings_from_profile(&before.lane, before.play.lane_effect);
        }
        if (lane_settings_changed
            || before.play.show_hidden_notes != self.boot.profile_config.play.show_hidden_notes)
            && let Some(practice) = self.play.practice_session.as_mut()
            && practice.phase == PracticePhase::Config
        {
            practice.preview_time_ms = None;
        }
        if select_entry == Some(SettingsEntryId::HispeedMode) {
            self.reload_select_items();
        }
        if before.show_fps != self.boot.profile_config.ui.show_fps
            && let Some(egui) = self.ui.egui.as_mut()
        {
            egui.set_show_fps(self.boot.profile_config.ui.show_fps);
        }
        if before.song_preview_mode != self.boot.profile_config.audio_mix.song_preview_mode {
            self.stop_select_preview();
            self.play_pending_select_bgm();
        }
        self.sync_realtime_profile_settings();
        self.sync_discord_presence_config();
    }
}

pub(super) fn ir_primary_identity(profile: &ProfileConfig) -> Option<(String, String, String)> {
    let primary = crate::ir::provider_key::primary_provider_config(&profile.ir)?;
    Some((primary.provider_key.clone(), primary.base_url.clone(), primary.account_id.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edit_and_restore_update_gauge_with_each_uis_temporary_option_policy() {
        for entry in [None, Some(SettingsEntryId::Gauge)] {
            let mut profile = ProfileConfig::new_default("test", "Test", 0);
            profile.play.gauge = GaugeTypeConfig::Normal;
            let mut current = select_play_options_from_profile(&profile.play);
            current.arrange = ArrangeOption::Random;
            let undo = SettingsEditSession::capture(&profile, SettingsEntryId::Gauge);
            let before = ProfileSettingsSnapshot::capture(&profile);
            profile.play.gauge = GaugeTypeConfig::Hard;
            let changed = before.select_play_options(current, &profile.play, entry);
            assert_eq!(changed.gauge, GaugeTypeConfig::Hard);
            let expected_arrange = if entry.is_some() {
                select_play_options_from_profile(&profile.play).arrange
            } else {
                current.arrange
            };
            assert_eq!(changed.arrange, expected_arrange);
            let before_restore = ProfileSettingsSnapshot::capture(&profile);
            undo.restore(&mut profile);
            let restored = before_restore.select_play_options(changed, &profile.play, entry);
            assert_eq!(restored.gauge, GaugeTypeConfig::Normal);
            assert_eq!(restored.arrange, expected_arrange);
        }
    }

    #[test]
    fn unrelated_ui_edits_preserve_temporary_play_options() {
        let mut profile = ProfileConfig::new_default("test", "Test", 0);
        let mut current = select_play_options_from_profile(&profile.play);
        current.arrange = ArrangeOption::Random;
        let before = ProfileSettingsSnapshot::capture(&profile);
        profile.ui.show_fps = !profile.ui.show_fps;
        for entry in [None, Some(SettingsEntryId::ShowFps)] {
            assert_eq!(before.select_play_options(current, &profile.play, entry), current);
        }
    }
}
