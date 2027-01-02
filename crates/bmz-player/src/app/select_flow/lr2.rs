use super::*;

impl WinitApp {
    pub(super) fn lr2_select_active(&self) -> bool {
        self.renderer.select_skin_document().is_some_and(|d| d.lr2)
    }

    /// Executes an LR2 select button. LR2 options cycle the BMZ value in LR2 order;
    /// options without a BMZ counterpart are ignored and never open a BMZ window.
    pub(super) fn execute_lr2_select_button(&mut self, button: i32, direction: i32) {
        if self.arena_select_locked() {
            return;
        }
        let direction = lr2_select_button_direction(button, direction);
        if self.local_battle_selected() && matches!(button, 41 | 43 | 45 | 51 | 58) {
            if self.change_player2_option(button, direction) {
                self.play_system_sound(crate::system_sound::SoundType::OptionChange);
            }
            return;
        }
        match lr2_select_button_action(button) {
            Lr2SelectButtonAction::TogglePanel(panel) => {
                self.select.option_session.toggle_lr2_panel(
                    panel,
                    self.select.select_option_panel,
                    self.input.start_held,
                    self.input.select_held,
                );
                self.update_select_option_panel();
                return;
            }
            Lr2SelectButtonAction::DifficultyTab(index) => {
                self.select.selection_generation = self.select.selection_generation.wrapping_add(1);
                self.select.select_difficulty_filter = SelectDifficultyFilter::ORDER[index];
                self.boot.profile_config.select.difficulty_filter =
                    self.select.select_difficulty_filter.as_str().to_string();
                self.reload_select_items_for_difficulty_filter();
            }
            Lr2SelectButtonAction::SkinEvent(event_id) => {
                self.execute_select_skin_event(event_id, direction);
                return;
            }
            Lr2SelectButtonAction::KeyFilter => {
                self.select.selection_generation = self.select.selection_generation.wrapping_add(1);
                self.select.select_mode_filter =
                    cycle_lr2_value(LR2_KEY_FILTERS, self.select.select_mode_filter, direction);
                self.reload_select_items();
            }
            Lr2SelectButtonAction::Sort => {
                self.select.select_sort =
                    cycle_lr2_value(LR2_SORTS, self.select.select_sort, direction);
                self.boot.profile_config.select.sort = self.select.select_sort.as_str().to_string();
                self.reload_select_items();
            }
            Lr2SelectButtonAction::Gauge => {
                self.select.gauge_option =
                    cycle_lr2_value(LR2_GAUGES, self.select.gauge_option, direction);
            }
            Lr2SelectButtonAction::Arrange1P => {
                self.select.arrange_option =
                    cycle_lr2_value(LR2_ARRANGES, self.select.arrange_option, direction);
            }
            Lr2SelectButtonAction::Arrange2P => {
                self.select.arrange_option_2p =
                    cycle_lr2_value(LR2_ARRANGES, self.select.arrange_option_2p, direction);
            }
            Lr2SelectButtonAction::LaneEffect => {
                if !self.begin_selected_play_mode_edit() {
                    return;
                }
                self.boot.profile_config.play.lane_effect = cycle_lr2_value(
                    LR2_LANE_EFFECTS,
                    self.boot.profile_config.play.lane_effect,
                    direction,
                );
                self.finish_selected_play_mode_edit();
            }
            Lr2SelectButtonAction::LaneCover => {
                if !self.begin_selected_play_mode_edit() {
                    return;
                }
                let effect = self.boot.profile_config.play.lane_effect;
                self.boot.profile_config.play.lane_effect =
                    effect.with_sudden_enabled(!effect.sudden_enabled());
                self.finish_selected_play_mode_edit();
            }
            Lr2SelectButtonAction::DpFlip => {
                self.select.double_option =
                    cycle_lr2_value(LR2_DP_OPTIONS, self.select.double_option, direction);
            }
            Lr2SelectButtonAction::HsFix => {
                if !self.begin_selected_play_mode_edit() {
                    return;
                }
                self.select.hs_fix_option =
                    cycle_lr2_value(LR2_HS_FIXES, self.select.hs_fix_option, direction);
                self.boot.profile_config.play.hs_fix =
                    hs_fix_config_from_option(self.select.hs_fix_option);
                self.finish_selected_play_mode_edit();
            }
            Lr2SelectButtonAction::AutoScratch => {
                let enabled = !self.boot.profile_config.play.assist.auto_scratch;
                self.boot.profile_config.play.set_auto_scratch(enabled);
                self.select.double_option = self.select.double_option.with_auto_scratch(enabled);
                self.boot.profile_config.updated_at = now_unix_seconds();
            }
            Lr2SelectButtonAction::Battle => {
                let current = self.lr2_battle_settings();
                let next = current.cycle_battle(
                    direction,
                    self.boot.profile_config.play.assist.auto_scratch,
                    self.owned_key_filter_active(),
                );
                self.select.double_option = next.double_option;
                if next.session_mode != current.session_mode {
                    self.set_session_mode(next.session_mode);
                }
                if next.key_mode_conversion != current.key_mode_conversion {
                    self.boot.profile_config.play.key_mode_conversion = next.key_mode_conversion;
                    self.boot.profile_config.updated_at = now_unix_seconds();
                    self.play.play_media_cache = None;
                }
            }
            Lr2SelectButtonAction::JudgeAutoAdjust => self.toggle_visual_offset_auto_adjust(),
            Lr2SelectButtonAction::Target => {
                if self.local_battle_selected() {
                    return;
                }
                self.select.target_option =
                    cycle_lr2_value(LR2_TARGETS, self.select.target_option, direction);
                self.boot.profile_config.play.target =
                    target_config_from_option(self.select.target_option);
                self.finish_selected_play_mode_edit();
                tracing::info!(
                    target = self.select.target_option.as_str(),
                    "target option changed"
                );
            }
            Lr2SelectButtonAction::SkinTarget(button) => {
                if self.select_lr2_skin_target(button) {
                    self.play_system_sound(crate::system_sound::SoundType::OptionChange);
                }
                return;
            }
            Lr2SelectButtonAction::SkinChange => {
                if self.cycle_lr2_skin(direction) {
                    self.play_system_sound(crate::system_sound::SoundType::OptionChange);
                }
                return;
            }
            Lr2SelectButtonAction::SkinItem(row) => {
                if self.cycle_lr2_skin_item(row, direction) {
                    self.play_system_sound(crate::system_sound::SoundType::OptionChange);
                }
                return;
            }
            Lr2SelectButtonAction::Unsupported => {
                tracing::debug!(button, "LR2 select button has no BMZ equivalent");
                return;
            }
        }
        self.invalidate_play_preload();
        self.play_system_sound(crate::system_sound::SoundType::OptionChange);
    }

    pub(super) fn lr2_battle_settings(&self) -> Lr2BattleSettings {
        Lr2BattleSettings {
            session_mode: self.select.session_mode,
            double_option: self.select.double_option,
            key_mode_conversion: self.boot.profile_config.play.key_mode_conversion,
        }
    }

    pub(super) fn apply_lr2_option_lane(&mut self, lane: Lane) -> bool {
        let lane = self.selected_arrange_option_lane(lane);
        // LR2 key 3 changes FLIP under a DP key filter and BATTLE otherwise.
        let dp_filter = self.select.select_mode_filter.key_mode().is_some_and(KeyMode::is_double);
        let (button, direction) = match lane {
            Lane::Key1 | Lane::Key8 => (10, 1),
            Lane::Key2 => (42, 1),
            Lane::Key9 => (43, 1),
            Lane::Key3 | Lane::Key10 if dp_filter => (54, 1),
            Lane::Key3 | Lane::Key10 => (56, 1),
            Lane::Key11 if self.local_battle_selected() => (41, 1),
            Lane::Key12 if self.local_battle_selected() => (58, -1),
            Lane::Key13 if self.local_battle_selected() => (45, 1),
            Lane::Key14 if self.local_battle_selected() => (58, 1),
            Lane::Key4 | Lane::Key11 => (40, 1),
            Lane::Key5 | Lane::Key12 => (57, -1),
            Lane::Key6 | Lane::Key13 => (44, 1),
            Lane::Key7 | Lane::Key14 => (57, 1),
            _ => return false,
        };
        self.execute_lr2_select_button(button, direction);
        true
    }
}
