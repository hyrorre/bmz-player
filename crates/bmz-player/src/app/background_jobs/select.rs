use super::*;
use crate::app::select_same_folder::Lr2SelectCache;
use crate::system_sound::SoundType;

/// Returns true for a saved score so the caller refreshes folder summaries even if no row matched.
fn apply_saved_score_to_rows(
    items: &mut [SelectItem],
    lr2_cache: &mut Lr2SelectCache,
    finished: &FinishedPlaySession,
    ln_policy: LnPolicySetting,
    rule_mode: impl Into<crate::config::profile_config::ScoreModes> + Copy,
) -> bool {
    if !finished.score_data_changed {
        return false;
    }
    let key = ScoreKey::with_options(
        finished.result.chart_sha256,
        finished.ln_policy,
        finished.double_option,
        finished.rule_mode,
    );
    let best = finished.saved_best_score.as_deref();
    for item in items {
        if let SelectItem::Chart(row) = item
            && row.score_sha256() == Some(key.chart_sha256)
            && row.score_key(ln_policy, rule_mode) == Some(key)
        {
            if let Some(chart) = &row.chart {
                lr2_cache.score_saved(chart, best);
            }
            if let Some(best) = best {
                row.best_score = Some(best.clone());
            }
            row.last_played_at = row.last_played_at.max(finished.summary.last_played_at);
            for (available, saved) in
                row.replay_slots.iter_mut().zip(finished.summary.saved_replay_slots)
            {
                *available |= saved;
            }
        }
    }
    true
}

impl WinitApp {
    pub(in crate::app) fn reload_select_items(&mut self) {
        self.change_select_list(SelectListAction::Refresh);
    }

    pub(in crate::app) fn apply_saved_score_to_select(&mut self, finished: &FinishedPlaySession) {
        if !apply_saved_score_to_rows(
            &mut self.select.select_items,
            self.select.lr2_select_cache.get_mut(),
            finished,
            self.boot.profile_config.play.ln_mode_policy,
            self.boot.profile_config.score_modes(),
        ) {
            return;
        }
        self.select.details.get_mut().invalidate();
        self.select.replay_slot_cache.replace(None);
        self.select.select_folder_summaries.scores_changed();
        self.invalidate_select_distributions();
        self.refresh_visible_select_folder_summaries();
    }

    pub(in crate::app) fn reload_select_items_for_difficulty_filter(&mut self) {
        if self.select.select_difficulty_filter == SelectDifficultyFilter::All {
            self.reload_select_items();
            return;
        }

        let selected_folder =
            self.select.select_items.get(self.select.selected_index).and_then(|item| match item {
                SelectItem::Chart(row) => row.chart.as_ref().map(|chart| chart.folder_path.clone()),
                _ => None,
            });
        if let Some(folder_path) = selected_folder {
            self.change_select_list(SelectListAction::RefreshSelectedChartFolder(folder_path));
        } else {
            self.reload_select_items();
        }
    }

    pub(in crate::app) fn change_select_list(&mut self, action: SelectListAction) -> bool {
        self.change_select_list_from_depth(action, self.select.folder_stack.len())
    }

    pub(in crate::app) fn change_select_list_from_depth(
        &mut self,
        action: SelectListAction,
        depth: usize,
    ) -> bool {
        let navigation = action.is_navigation();
        if navigation && self.select_navigation_pending() {
            return false;
        }
        self.cancel_select_ir_battle_hold();
        if navigation {
            if let Some(session) = &mut self.integrations.external_folders {
                session.cancel_check();
            }
            self.close_select_ir_battle();
        }
        if !self.select_list_load_allowed() {
            self.select.list_loader.defer(action);
            return true;
        }
        self.select.list_loader.request(super::super::select_list_loader::SelectListRequest {
            external_folders: self.external_folder_catalog().cloned(),
            action,
            app_config: self.boot.app_config.clone(),
            profile_config: self.boot.profile_config.clone(),
            library_path: self.boot.app_paths.library_db.clone(),
            profile_paths: self.boot.profile_paths.clone(),
            folder_stack: self.select.folder_stack.iter().take(depth).cloned().collect(),
            selected_index_stack: self
                .select
                .selected_index_stack
                .iter()
                .take(depth)
                .copied()
                .collect(),
            selected_index: self.select.selected_index,
            selected_key: self
                .select
                .select_items
                .get(self.select.selected_index)
                .map(select_item_key),
            history: self.select.search.history().iter().cloned().collect(),
            mode: self.select.select_mode_filter,
            difficulty: self.select.select_difficulty_filter,
            sort: self.select.select_sort,
        });
        if navigation {
            let last_analog_tick = self.select.select_analog_last_tick_at;
            self.input.suppress_select_navigation_holds();
            self.cancel_select_option_session();
            self.sync_select_holds_from_pressed_controls();
            self.select.select_exit_requested = false;
            self.select.select_exit_hold_started_at = None;
            if last_analog_tick.is_some() {
                self.select.select_analog_last_tick_at = last_analog_tick;
                self.select.select_analog_suppress_until_idle = true;
            }
            if let Some(egui) = &mut self.ui.egui {
                egui.cancel_select_navigation_input();
            }
        }
        true // Accepted; navigation feedback is emitted only after successful installation.
    }

    pub(in crate::app) fn select_navigation_pending(&self) -> bool {
        self.select.list_loader.navigation_pending() && self.select_list_load_allowed()
    }

    pub(in crate::app) fn route_select_navigation_control(
        &mut self,
        event: &ControlInputEvent,
        blocked: bool,
    ) -> bool {
        let bounce = input_bounce_config_from_profile(&self.boot.profile_config.input);
        let Some(fresh_press) = self.input.track_select_navigation_control(event, blocked, bounce)
        else {
            return false;
        };
        if blocked && fresh_press && !event.synthesized_analog_axis {
            let input = self.resolve_control_event(event.clone());
            if input.scene().standard() == Some(StandardKey::Escape) {
                if self.revoke_pending_selection() || self.select.list_loader.cancel_folder_entry()
                {
                    self.play_select_folder_feedback(SoundType::FolderOpen);
                    self.request_redraw();
                }
            } else if input.scene().has_shortcut(InputActionConfig::Screenshot) {
                self.request_manual_screenshot();
            }
        }
        true
    }

    pub(in crate::app) fn select_navigation_blocks_buffered_input(
        &self,
        timestamp: DeviceTimestamp,
    ) -> bool {
        self.select_navigation_pending()
            || self.select.list_loader.input_predates_current_list(timestamp)
    }

    fn play_select_folder_feedback(&mut self, sound: SoundType) {
        self.restart_select_bar_timer_without_scroll(Instant::now());
        self.play_system_sound(sound);
    }

    pub(in crate::app) fn select_list_load_allowed(&self) -> bool {
        self.view_state() == AppViewState::Select && self.jobs.profile_change.is_none()
    }

    pub(in crate::app) fn poll_select_list(&mut self) {
        if !self.select_list_load_allowed() {
            self.select.list_loader.suspend();
        } else if let Some(action) = self.select.list_loader.take_deferred() {
            self.change_select_list(action);
        }
        if let Some((action, result)) = self.select.list_loader.poll() {
            // A completed background load can race a timeout or EOF. Do not
            // move the cursor after the caller has already gone away.
            if let SelectListAction::ShowChart {
                target: target @ ChartJumpTarget::Verified { .. },
                ..
            } = action
                && !self.accept_controlled_navigation(target)
            {
                return;
            }
            self.apply_loaded_select_list(action, result);
        }
        if self.integrations.external_folders.is_some() {
            self.poll_external_folders();
        }
    }

    fn apply_loaded_select_list(
        &mut self,
        action: SelectListAction,
        result: Result<super::super::select_list_loader::LoadedSelectList>,
    ) {
        let started_at = Instant::now();
        self.arena_on_list_loaded(&action, result.is_ok());
        let loaded = match result {
            Ok(loaded) => loaded,
            Err(error) => {
                tracing::error!(%error, ?action, "failed to load select list");
                if matches!(action, SelectListAction::Refresh)
                    && let Some(session) = &mut self.integrations.external_folders
                    && session.refresh_failed(Instant::now())
                {
                    return;
                }
                self.show_left_overlay_toast(
                    Localizer::new(self.boot.profile_config.ui.locale())
                        .text("toast-select-folder-load-failed"),
                );
                return;
            }
        };
        let mut prepared = match loaded.prepared {
            Some(prepared) => prepared,
            None => {
                if let SelectListAction::Enter(path) = &action {
                    self.play_select_folder_feedback(SoundType::FolderOpen);
                    if parse_search_query(path).is_some() && self.select.search.is_active() {
                        self.select.search.set_no_results(
                            Localizer::new(self.boot.profile_config.ui.locale())
                                .text("select-search-no-results"),
                        );
                    }
                }
                return;
            }
        };
        // A menu can disappear while the worker is opening it. Never install
        // a removed branch, even for one frame after EOF or joining a room.
        if external_folders::in_tool_folder(&prepared.folder_stack)
            && external_folders::list_revision(
                self.external_folder_catalog().map(Arc::as_ref),
                &prepared.folder_stack,
            )
            .is_none()
        {
            self.reload_select_items();
            return;
        }
        let folder_changed = self.select.folder_stack != prepared.folder_stack;
        if !folder_changed
            && matches!(action, SelectListAction::Refresh | SelectListAction::RefreshDownloads)
        {
            // The cursor can move while the query runs. Preserve that newer selection.
            prepared.selected_index = self.select.selected_index;
            prepared.selected_key =
                self.select.select_items.get(self.select.selected_index).map(select_item_key);
        }
        if !matches!(action, SelectListAction::Refresh | SelectListAction::RefreshDownloads) {
            self.select.selection_generation = self.select.selection_generation.wrapping_add(1);
        }
        if matches!(&action, SelectListAction::Enter(path) if parse_search_query(path).is_some())
            && self.select.search.is_active()
        {
            self.set_search_mode(false);
        }
        if let SelectListAction::Enter(path) = &action
            && let Some(query) = parse_search_query(path)
        {
            self.select.search.record_successful_query(query.to_owned());
        }
        prepared.update_folder_titles(
            &action,
            &self.select.select_items,
            &mut self.select.entered_folder_titles,
        );
        self.select.folder_stack = prepared.folder_stack;
        if let Some(session) = &mut self.integrations.external_folders {
            session.installed(
                loaded.folder_revision,
                &self.select.folder_stack,
                &mut self.select.entered_folder_titles,
            );
            if let Some(rows) = session
                .refresh_menu(&self.select.folder_stack, &mut self.select.entered_folder_titles)
            {
                prepared.items = rows;
            }
        }
        self.select.virtual_folders = loaded.virtual_folders;
        self.select.selected_index_stack = prepared.selected_index_stack;
        self.select.selected_index = prepared.selected_index;
        // Song scans and table/course updates all converge here. Keep the editor
        // cache until an actual library refresh instead of querying it per frame.
        self.course_editor_cache.invalidate();
        self.select.select_folder_summaries.list_replaced(&self.select.folder_stack);
        // beatoraja 準拠の自動送りで mode filter が変わることがあるので、
        // 表示状態と永続化用 profile config を実際に適用したモードへ揃える。
        self.select.select_mode_filter = prepared.mode_filter;
        self.boot.profile_config.select.mode_filter = prepared.mode_filter.as_str().to_string();
        let old_items = std::mem::replace(&mut self.select.select_items, prepared.items);
        self.select.list_loader.retire(old_items);
        *self.select.lr2_select_cache.get_mut() = loaded.lr2_select_cache;
        if self.select.folder_stack.last().and_then(|path| parse_search_query(path)).is_some() {
            let count = self
                .select
                .select_items
                .iter()
                .filter(|item| matches!(item, SelectItem::Chart(_)))
                .count();
            let mut args = FluentArgs::new();
            args.set("count", count as i64);
            self.select.search.set_message(
                Localizer::new(self.boot.profile_config.ui.locale())
                    .format("select-search-results", &args),
            );
        } else if folder_changed {
            self.select.search.clear_message();
        }
        self.select.details.get_mut().invalidate();
        self.select.replay_slot_cache.replace(None);
        self.select.selected_index = restored_select_index(
            &self.select.select_items,
            prepared.selected_key.as_ref(),
            self.select.selected_index,
        );
        self.sync_selected_play_mode();
        self.normalize_selected_replay_slot();
        if folder_changed {
            self.clear_select_hold();
            self.reset_selected_replay_slot();
            if !action.is_navigation() {
                self.restart_select_bar_timer_without_scroll(Instant::now());
            }
        }
        if prepared.left_empty_folder {
            self.show_left_overlay_toast(
                Localizer::new(self.boot.profile_config.ui.locale())
                    .text("toast-select-folder-empty-returned"),
            );
        }
        match action {
            SelectListAction::Enter(_)
            | SelectListAction::EnterDifficulty { .. }
            | SelectListAction::ShowChart { .. }
            | SelectListAction::Restore(_) => {
                self.play_select_folder_feedback(SoundType::FolderOpen)
            }
            SelectListAction::CycleOwnedKeys(_) => {
                self.restart_select_bar_timer_without_scroll(Instant::now());
                self.play_system_sound(SoundType::OptionChange);
            }
            SelectListAction::Exit => self.play_select_folder_feedback(SoundType::FolderClose),
            _ => {}
        }
        tracing::debug!(target: "bmz_player::select_profile",
            elapsed_us = started_at.elapsed().as_micros(),
            items = self.select.select_items.len(), "select list loaded");
    }

    pub(in crate::app) fn invalidate_select_folder_summaries(&mut self) {
        self.select.select_folder_summaries.invalidate_data();
        self.invalidate_select_distributions();
    }

    pub(in crate::app) fn invalidate_select_distributions(&mut self) {
        self.select
            .select_distributions
            .borrow_mut()
            .invalidate(&mut self.select.select_distribution_cache.borrow_mut());
    }

    /// Synchronize every configured root. Unless `reparse_all`, unchanged charts are
    /// skipped like beatoraja's library update; the full re-parse is a separate action.
    pub(in crate::app) fn load_songs_and_reload(&mut self, reparse_all: bool) {
        let label = if reparse_all { "library re-parse" } else { "library rescan" };
        self.spawn_song_scan_with_scope(
            Vec::new(),
            reparse_all,
            label.to_string(),
            SongScanScope::Library,
        );
    }

    pub(in crate::app) fn refresh_visible_select_folder_summaries(&mut self) {
        let visible_indices = select_visible_item_indices(
            self.select.select_items.len(),
            self.select.selected_index,
            SELECT_VISIBLE_ROWS,
        );
        let (ln_policy, rule_mode) = self.boot.profile_config.score_modes_with_fallback();
        let active_song_roots = enabled_root_paths(&self.boot.app_config);
        let current_folder = self.select.folder_stack.last().filter(|_| {
            !self.select.ir_battle.active
                && self.renderer.select_skin_document().is_some_and(|document| {
                    document.graph.iter().any(|graph| graph.distribution.is_some())
                })
        });
        self.select.select_folder_summaries.refresh(
            &mut self.select.select_items,
            &visible_indices,
            ln_policy,
            rule_mode,
            &active_song_roots,
            current_folder.map(String::as_str),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::{best_score_with_replay, select_chart_row};
    use crate::ln_policy::LnScorePolicy;
    use crate::select_options::DoubleOptionScoreBucket;

    fn saved_result(key: ScoreKey) -> FinishedPlaySession {
        let mut finished = debug_boot_finished_play_session();
        let mut best = best_score_with_replay(180, "");
        best.chart_sha256 = key.chart_sha256;
        best.rule_mode = key.rule_mode;
        best.ln_policy = key.ln_policy;
        best.double_option = key.double_option;
        finished.result.chart_sha256 = best.chart_sha256;
        finished.rule_mode = best.rule_mode;
        finished.ln_policy = best.ln_policy;
        finished.double_option = best.double_option;
        finished.score_data_changed = true;
        finished.summary.last_played_at = Some(20);
        finished.summary.saved_replay_slots = [false, true, false, false];
        finished.saved_best_score = Some(Arc::new(best));
        finished
    }

    #[test]
    fn retained_rows_ignore_unsaved_results_and_other_score_keys() {
        use DoubleOptionScoreBucket::{Battle, BattleAutoScratch, Off};
        let mut row = select_chart_row(1);
        row.chart.as_mut().unwrap().mode = "14K".into();
        let original = [SelectItem::Chart(row)];
        for (saved, rule, bucket, ln) in [
            (false, RuleMode::Dx, Off, LnScorePolicy::ForceLn),
            (true, RuleMode::Beatoraja, Off, LnScorePolicy::ForceLn),
            (true, RuleMode::Dx, Battle, LnScorePolicy::ForceLn),
            (true, RuleMode::Dx, BattleAutoScratch, LnScorePolicy::ForceLn),
            (true, RuleMode::Dx, Off, LnScorePolicy::ForceCn),
        ] {
            let mut result = saved_result(ScoreKey::with_options([1; 32], ln, bucket, rule));
            result.score_data_changed = saved;
            let mut items = original.clone();
            let refresh_folders = apply_saved_score_to_rows(
                &mut items,
                &mut Lr2SelectCache::default(),
                &result,
                LnPolicySetting::AutoLn,
                RuleMode::Dx,
            );
            assert_eq!(refresh_folders, saved);
            assert_eq!(
                items, original,
                "saved={saved}, rule={rule:?}, bucket={bucket:?}, ln={ln:?}"
            );
        }
    }

    #[test]
    fn retained_rows_merge_the_saved_best_date_and_slots_for_each_copy() {
        let key = ScoreKey::new([1; 32], LnScorePolicy::ForceLn).with_rule_mode(RuleMode::Dx);
        let result = saved_result(key);
        let mut first = select_chart_row(1);
        first.last_played_at = Some(10);
        first.replay_slots[0] = true;
        let mut copy = select_chart_row(2);
        copy.chart.as_mut().unwrap().sha256 = result.result.chart_sha256;
        copy.last_played_at = Some(30);
        copy.replay_slots[2] = true;
        let unrelated = SelectItem::Chart(select_chart_row(3));
        let mut missing = select_chart_row(4);
        missing.chart = None;
        missing.entry_sha256 = Some(key.chart_sha256);
        let mut items = [
            SelectItem::Chart(first),
            unrelated.clone(),
            SelectItem::Chart(copy),
            SelectItem::Chart(missing),
        ];
        assert!(apply_saved_score_to_rows(
            &mut items,
            &mut Lr2SelectCache::default(),
            &result,
            LnPolicySetting::AutoLn,
            RuleMode::Dx,
        ));
        for (index, date, slots) in [
            (0, 20, [true, true, false, false]),
            (2, 30, [false, true, true, false]),
            (3, 20, [false, true, false, false]),
        ] {
            let SelectItem::Chart(row) = &items[index] else { unreachable!() };
            assert_eq!(row.best_score.as_ref(), result.saved_best_score.as_deref());
            assert_eq!(row.last_played_at, Some(date));
            assert_eq!(row.replay_slots, slots);
        }
        assert_eq!(items[1], unrelated);
    }
}
