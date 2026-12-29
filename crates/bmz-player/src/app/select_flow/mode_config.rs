use super::*;
use crate::config::profile_config::SelectInputModeConfig;
use crate::play_key_modes::PlayKeyOptions;
use bmz_core::key_mode::{InputKeyMode, SourceKeyMode};

pub(in crate::app) fn select_item_source_mode(
    item: Option<&SelectItem>,
    filter: SelectModeFilter,
) -> Option<SourceKeyMode> {
    match item {
        Some(SelectItem::Chart(row)) => {
            row.chart.as_ref().and_then(|chart| chart.source_key_mode())
        }
        Some(SelectItem::Course(row)) => row.common_key_mode.map(SourceKeyMode::new),
        _ => filter.key_mode().map(SourceKeyMode::new),
    }
}

pub(in crate::app) fn edit_mode_for_source(
    source: Option<SourceKeyMode>,
    options: PlayKeyOptions,
) -> InputKeyMode {
    // An unknown chart or an unfiltered folder has an editing slot, not a 7K chart.
    source.map_or(InputKeyMode::K7, |source| options.resolve(source).modes().input())
}

pub(in crate::app) fn select_item_play_mode(
    item: Option<&SelectItem>,
    filter: SelectModeFilter,
    options: PlayKeyOptions,
    rules: crate::config::profile_config::ScoreModes,
) -> Option<InputKeyMode> {
    let source = select_item_source_mode(item, filter);
    let dsc = matches!(item, Some(SelectItem::Chart(row)) if row.chart.as_ref().is_some_and(|c| c.lr2_dsc));
    let source = rules.select_mode(source.map(SourceKeyMode::raw), dsc).map(SourceKeyMode::new);
    if matches!(item, Some(SelectItem::Course(row)) if source.is_none() || !row.exists_all_songs())
    {
        return None;
    }
    Some(edit_mode_for_source(source, options))
}

pub(in crate::app) fn play_config_key_mode_for_runtime(
    active_play: Option<InputKeyMode>,
    pending_play: Option<InputKeyMode>,
) -> Option<InputKeyMode> {
    active_play.or(pending_play)
}

/// `lane` has already been resolved using the select input layout, while
/// `play_mode` describes the chart after conversion and battle options.
pub(in crate::app) fn select_arrange_option_lane(
    input_mode: SelectInputModeConfig,
    play_mode: Option<InputKeyMode>,
    lane: Lane,
) -> Lane {
    if input_mode == SelectInputModeConfig::Key9 {
        return lane;
    }
    if play_mode.is_some_and(|mode| !mode.is_double()) {
        match lane {
            Lane::Key8 => Lane::Key1,
            Lane::Key9 => Lane::Key2,
            _ => lane,
        }
    } else {
        lane
    }
}

impl WinitApp {
    /// Course scores have a single rule and LN policy for all stages.
    pub(super) fn course_config_mode(
        &self,
        definition: &bmz_core::course::CourseDefinition,
    ) -> SourceKeyMode {
        let ids: Vec<_> = definition.entries.iter().filter_map(|entry| entry.chart_id).collect();
        let Ok(charts) = self.boot.library_db.list_charts_by_ids(&ids) else {
            return SourceKeyMode::K7;
        };
        let chart_by_id = charts.iter().map(|chart| (chart.chart_id, chart)).collect();
        crate::screens::select_model::course_source_mode(definition, &chart_by_id)
            .unwrap_or(SourceKeyMode::K7)
    }

    /// The source chart mode, before conversion (library queries and skin attempt identity).
    pub(super) fn selected_source_key_mode(&self) -> Option<SourceKeyMode> {
        select_item_source_mode(
            self.select.select_items.get(self.select.selected_index),
            self.select.select_mode_filter,
        )
    }

    pub(super) fn selected_key_options(&self) -> PlayKeyOptions {
        PlayKeyOptions::new(
            self.select.session_mode,
            self.select.ir_battle.active,
            self.select.double_option,
            self.boot.profile_config.play.key_mode_conversion,
            self.boot.profile_config.play.seven_to_nine_rule_mode,
        )
    }

    /// The profile slot used for editing and starting the selected chart.
    pub(super) fn selected_play_config_key_mode(&self) -> Option<InputKeyMode> {
        select_item_play_mode(
            self.select.select_items.get(self.select.selected_index),
            self.select.select_mode_filter,
            self.selected_key_options(),
            self.boot.profile_config.score_modes(),
        )
    }

    /// Both controllers edit the player's arrangement in SP. Keep the physical
    /// side for DP and D-BATTLE; a battle session's ghost is not a second player.
    pub(super) fn selected_arrange_option_lane(&self, lane: Lane) -> Lane {
        if self.local_battle_selected() {
            return lane;
        }
        let mode = self.selected_play_config_key_mode();
        select_arrange_option_lane(self.boot.profile_config.input.select_input_mode, mode, lane)
    }

    pub(super) fn sync_selected_play_mode(&mut self) {
        let mode = if self.select.select_option_panel == 2 && self.detail_options_enabled() {
            Some(self.detail_options_mode())
        } else {
            self.selected_play_config_key_mode()
        };
        let key_mode = mode.unwrap_or(self.boot.profile_config.active_play_mode);
        let source = self.selected_source_key_mode().unwrap_or(SourceKeyMode::K7);
        self.activate_chart_profile(source, key_mode);
    }

    pub(super) fn activate_chart_profile(&mut self, source: SourceKeyMode, key_mode: InputKeyMode) {
        let changed_source = self.boot.profile_config.active_source_mode != source;
        if !changed_source && self.boot.profile_config.active_play_mode == key_mode {
            return;
        }
        self.boot.profile_config.activate_chart_modes(source, key_mode);
        if changed_source {
            let options = select_play_options_from_profile(&self.boot.profile_config.play);
            self.select.target_option = options.target;
            self.select.gauge_auto_shift_option = options.gauge_auto_shift;
            self.select.bottom_shiftable_gauge_option = options.bottom_shiftable_gauge;
        }
        self.select.hs_fix_option =
            hs_fix_option_from_profile(self.boot.profile_config.play.hs_fix);
        tracing::debug!(mode = key_mode.as_str(), "activated key-mode play settings");
    }

    /// Select-side lane options are undefined for a mixed/unresolved course.
    /// Every mutating entry point uses this guard so it cannot accidentally
    /// overwrite the mode that happened to be active before the course row.
    pub(super) fn begin_selected_play_mode_edit(&mut self) -> bool {
        if self.selected_play_config_key_mode().is_none() {
            return false;
        }
        self.sync_selected_play_mode();
        true
    }

    pub(super) fn finish_selected_play_mode_edit(&mut self) {
        self.boot.profile_config.sync_active_play_mode();
        self.boot.profile_config.updated_at = now_unix_seconds();
        self.invalidate_play_preload();
    }
}
