use super::*;

#[derive(Clone, Copy)]
enum ResultControlKind {
    Chart,
    Course,
}

impl ResultControlKind {
    const fn exit_action(self) -> ResultExitAction {
        match self {
            Self::Chart => ResultExitAction::HeldLanes,
            Self::Course => ResultExitAction::HeldCourseLanes,
        }
    }
}

impl WinitApp {
    /// 退出直前の物理入力を参照する。複数の割り当て、focus loss、入力再同期でも
    /// 最後に届いた単一イベントの状態をリトライ判定へ持ち越さない。
    /// 同時押し時は各入力を個別に解決し、C# / D# も Key5 / Key7 と同じリトライ対象にする。
    pub(super) fn sync_result_lane_holds_from_pressed_controls(&mut self) {
        let mut key5_held = false;
        let mut key7_held = false;
        let keyboard =
            self.play.play_option_input.as_ref().filter(|input| input.key_mode.is_keyboard());
        for (device, control) in self.input.pressed_sources() {
            let action = keyboard
                .and_then(|input| {
                    ResultLaneAction::keyboard(&input.resolve_control(device, control))
                })
                .unwrap_or_else(|| {
                    ResultLaneAction::from_scene(&self.resolve_scene_source(device, control))
                });
            match action {
                ResultLaneAction::RetryDifferent => key5_held = true,
                ResultLaneAction::RetrySame => key7_held = true,
                _ => {}
            }
        }
        self.result.result_key5_held = key5_held;
        self.result.result_key7_held = key7_held;
    }

    pub(super) fn handle_result_control(&mut self, input: &ResolvedInput) -> bool {
        self.handle_result_control_for(ResultControlKind::Chart, input)
    }

    pub(super) fn handle_course_result_control(&mut self, input: &ResolvedInput) -> bool {
        self.handle_result_control_for(ResultControlKind::Course, input)
    }

    pub(super) fn change_result_rule(&mut self, direction: i32) {
        if !self.result_input_ready()
            || self.result.result_exit.is_some()
            || self.result.finished_course.is_some()
            || self.ui.egui.as_ref().is_some_and(|ui| ui.editing_text())
        {
            return;
        }
        let Some(play) = self.result.finished_play.as_mut() else { return };
        if play.cycle_displayed_rule(direction) {
            self.result.result_gauge_graph_type = play.displayed_summary().gauge_type as i32;
            self.result.result_rule_switched_at = Some(Instant::now());
            self.refresh_result_skin_load_numbers();
        }
    }

    fn handle_result_control_for(
        &mut self,
        kind: ResultControlKind,
        input: &ResolvedInput,
    ) -> bool {
        let pressed = input.pressed();
        let repeat = input.repeat();
        let control = *input.scene();
        if let Some(action) = input.play().and_then(ResultLaneAction::keyboard) {
            self.apply_result_lane_action(input, action, kind.exit_action());
            return true;
        }
        if (control.standard() == Some(StandardKey::ResultRule)
            || control.ui_lane() == Some(Lane::Key4))
            && matches!(kind, ResultControlKind::Chart)
            && self.result.finished_play.as_ref().is_some_and(|p| !p.comparisons.is_empty())
        {
            if digit_to_replay_slot(&control).is_some() {
                return false;
            }
            if pressed && !repeat {
                self.change_result_rule(1);
            }
            return true;
        }
        if self.handle_result_favorite_control(input) {
            return true;
        }
        if self.handle_result_open_ir_control(input, matches!(kind, ResultControlKind::Course)) {
            return true;
        }
        if self.handle_result_ir_scroll_control(input) {
            return true;
        }
        if matches!(kind, ResultControlKind::Chart)
            && control.e_action().is_none()
            && control.has_shortcut(InputActionConfig::SelectExportVideo)
            && digit_to_replay_slot(&control).is_none()
            && scene_result_action(input).is_none()
        {
            if pressed && !repeat && self.result_input_ready() && self.result.result_exit.is_none()
            {
                self.export_result_video();
            }
            return true;
        }
        if pressed
            && !repeat
            && self.result_input_ready()
            && self.result.result_panel == 1
            && self.result_ir_scope_toggle_is_e1()
            && control.is_start()
            && self.toggle_result_ir_scope()
        {
            return true;
        }
        if pressed
            && !repeat
            && self.result_input_ready()
            && self.handle_result_panel_control(&control)
        {
            return true;
        }
        self.apply_result_lane_action(
            input,
            ResultLaneAction::from_scene(&control),
            kind.exit_action(),
        )
    }

    fn export_result_video(&mut self) {
        let Some(play) = self.result.finished_play.as_ref() else { return };
        let course_stage = self
            .play
            .active_course
            .as_ref()
            .filter(|_| self.is_course_intermediate_result())
            .and_then(crate::video_export::queued::ExportCourseStage::last_played);
        let target = crate::ui::chart_tools::VideoExportTarget::Result {
            play,
            chart_id: self.play.last_started_chart_id,
            table: &self.play.play_table_text_secondary,
            ready: true,
            course_stage: course_stage.as_ref(),
        };
        let text = Localizer::new(self.boot.profile_config.ui.locale());
        let queued = self.ui.video_export.is_running();
        let message = if !target.available() {
            text.text("chart-tools-result-unavailable")
        } else if let Err(error) = self.ui.video_export.start(
            target,
            &self.boot.app_paths,
            &self.boot.profile_config,
            false,
        ) {
            format!("{error:#}")
        } else if queued {
            text.text("chart-tools-result-queued")
        } else {
            text.text("chart-tools-result-started")
        };
        self.show_left_overlay_toast(message);
    }

    pub(super) fn apply_result_lane_action(
        &mut self,
        input: &ResolvedInput,
        action: ResultLaneAction,
        exit: ResultExitAction,
    ) -> bool {
        if input.pressed() && !input.repeat() && self.result_input_ready() {
            if action == ResultLaneAction::Graph {
                self.cycle_result_gauge_graph_type();
            } else if action.starts_exit() {
                // フェードアウト終了時の保持状態でリトライの有無・配置を確定する。
                self.begin_result_exit(exit);
            }
        }
        action != ResultLaneAction::Ignore
    }

    pub(super) fn handle_result_open_ir_control(
        &mut self,
        input: &ResolvedInput,
        course_result: bool,
    ) -> bool {
        let control = input.scene();
        if !control.has_shortcut(InputActionConfig::SelectOpenIr) {
            return false;
        }
        if !input.pressed() || input.repeat() || !self.result_input_ready() {
            return true;
        }
        let identity = if course_result {
            let Some(course) = &self.result.finished_course else {
                return true;
            };
            if crate::ir::folder_privacy::check_course(
                &self.boot.profile_paths.root_dir,
                Some(course.course_id),
                course.course_score_id,
            )
            .is_err()
                || course.folder_ir_disabled
            {
                self.show_ir_folder_disabled();
                return true;
            }
            PrimaryIrPageIdentity::Course {
                canonical_hash: self.result.finished_course_hash.clone(),
                rian_hash_v1: self.result.finished_course_rian_hash_v1.clone(),
                bms_ir_course_key: self.result.finished_course_bms_ir_key.clone(),
                double_option: course.battle_option().score_bucket(),
            }
        } else {
            let Some(finished) = &self.result.finished_play else {
                return true;
            };
            if finished.summary.folder_ir_disabled {
                self.show_ir_folder_disabled();
                return true;
            }
            PrimaryIrPageIdentity::Chart {
                md5: None,
                sha256: Some(hash_to_hex(&finished.result.chart_sha256)),
            }
        };
        let local_score_id = (!course_result)
            .then_some(self.result.finished_play.as_ref())
            .flatten()
            .map(|play| play.stored.score_history_id);
        self.open_primary_ir_page(identity, local_score_id);
        true
    }

    pub(super) fn handle_result_ir_scroll_control(&mut self, input: &ResolvedInput) -> bool {
        let Some(rows) = result_ir_scroll_rows_for_control(input.scene()) else {
            return false;
        };
        let Some(source) = input.source() else {
            return false;
        };

        if !input.pressed() {
            self.clear_result_ir_scroll_hold_control(source);
            return self.result_ir_scroll_interactive();
        }
        if !self.result_ir_scroll_interactive() {
            self.clear_result_ir_scroll_input();
            return false;
        }

        // アナログ軸の合成 Press は tick 比例スクロールと重複させない。
        if input.synthesized_analog_axis() || input.repeat() {
            return true;
        }

        if self.scroll_result_ir_rows(rows) {
            self.start_result_ir_scroll_hold(rows, source.clone());
        }
        true
    }

    pub(super) fn result_ir_scroll_interactive(&self) -> bool {
        if self.result.result_exit.is_some() || !self.result_input_ready() {
            return false;
        }
        let Some(document) = self.renderer.result_skin_document() else {
            return false;
        };
        self.result.finished_play.as_ref().is_none_or(|p| p.comparison().is_none())
            && self.result.result_ir.is_some()
            && result_ir_scroll_supported(document, self.result.result_panel)
    }

    pub(super) fn scroll_result_ir_rows(&mut self, rows: i32) -> bool {
        if !self.result_ir_scroll_interactive() {
            return false;
        }
        let changed = self
            .result
            .result_ir
            .as_mut()
            .is_some_and(|result_ir| result_ir.scroll_skin_rows(rows));
        if changed {
            self.play_system_sound(crate::system_sound::SoundType::Scratch);
        }
        changed
    }

    pub(super) fn start_result_ir_scroll_hold(&mut self, rows: i32, control: InputSource) {
        let now = Instant::now();
        let scroll = &mut self.result.result_ir_scroll;
        scroll.hold_rows = rows;
        scroll.hold_started_at = Some(now);
        scroll.hold_last_trigger_at = Some(now);
        scroll.hold_control = Some(control);
    }

    pub(super) fn advance_result_ir_scroll_hold(&mut self) {
        if !self.ui.focused || !self.result_ir_scroll_interactive() {
            self.clear_result_ir_scroll_input();
            return;
        }
        let scroll = &self.result.result_ir_scroll;
        let (rows, Some(started_at), Some(last_trigger_at)) =
            (scroll.hold_rows, scroll.hold_started_at, scroll.hold_last_trigger_at)
        else {
            return;
        };
        let now = Instant::now();
        if now.duration_since(started_at) < self.select_scroll_duration_low()
            || now.duration_since(last_trigger_at) < self.select_scroll_duration_high()
        {
            return;
        }
        self.result.result_ir_scroll.hold_last_trigger_at = Some(now);
        self.scroll_result_ir_rows(rows);
    }

    pub(super) fn clear_result_ir_scroll_hold_control(&mut self, control: &InputSource) {
        if self.result.result_ir_scroll.hold_control.as_ref() == Some(control) {
            self.clear_result_ir_scroll_hold();
        }
    }

    pub(super) fn clear_result_ir_scroll_hold(&mut self) {
        let scroll = &mut self.result.result_ir_scroll;
        scroll.hold_rows = 0;
        scroll.hold_started_at = None;
        scroll.hold_last_trigger_at = None;
        scroll.hold_control = None;
    }

    pub(super) fn clear_result_ir_scroll_input(&mut self) {
        self.result.result_ir_scroll = ResultIrScrollRuntime::default();
    }

    pub(super) fn save_finished_play_replay_slot(&mut self, slot: u8) -> bool {
        let Some(finished) = self.result.finished_play.as_mut() else {
            return false;
        };
        let saved = match crate::storage::play_result::save_replay_to_slot(
            &mut self.boot.score_db,
            &self.boot.profile_paths,
            &finished.result,
            &mut finished.stored,
            finished.ln_policy,
            finished.double_option,
            finished.rule_mode,
            slot,
        ) {
            Ok(Some(path)) => {
                for summary in finished.summaries_mut() {
                    summary.replay_path.clone_from(&path);
                    summary.saved_replay_slots[slot as usize] = true;
                    summary.replay_slots[slot as usize] = true;
                }
                true
            }
            Ok(None) => false,
            Err(error) => {
                tracing::warn!(%error, slot, "failed to save replay slot from result");
                false
            }
        };
        if saved {
            self.select.details.get_mut().invalidate();
            self.select.replay_slot_cache.replace(None);
            self.notify_replay_slot_saved(slot);
            tracing::info!(slot, "saved result replay slot");
        } else {
            tracing::info!(slot, "result replay slot was not saved");
            self.notify_replay_slot_save_failure();
        }
        saved
    }

    fn notify_replay_slot_saved(&mut self, slot: u8) {
        let text = Localizer::new(self.boot.profile_config.ui.locale());
        let mut args = FluentArgs::new();
        args.set("slot", i64::from(slot) + 1);
        self.show_left_overlay_toast(text.format("toast-result-replay-slot-saved", &args));
        self.notify_obs_save_recording(crate::obs::ObsRecordingSaveReason::OnReplay);
        self.play_system_sound(crate::system_sound::SoundType::OptionChange);
    }

    fn notify_replay_slot_save_failure(&mut self) {
        let text = Localizer::new(self.boot.profile_config.ui.locale());
        self.show_left_overlay_toast(text.text("toast-result-replay-slot-save-failed"));
    }

    pub(super) fn save_finished_course_replay_slot(&mut self, slot: u8) -> bool {
        let Some(course) = self.result.finished_course.as_mut() else {
            return false;
        };
        let course_id = course.course_id;
        let (Some(course_hash), Some(course_score_id)) =
            (self.result.finished_course_hash.clone(), course.course_score_id)
        else {
            tracing::info!(course_id, slot, "course replay unavailable without a course score");
            self.notify_replay_slot_save_failure();
            return false;
        };
        if slot > 3 {
            return false;
        }
        let max_combo = course.course_max_combo;
        let clear_rank = course.final_clear_type as u8;
        let played_at = course.course_played_at.unwrap_or(0);
        let rule_mode = course.rule_mode;
        let record = crate::storage::score_db::CourseReplaySlotRecord {
            course_hash: course_hash.clone(),
            ln_policy: course.ln_policy,
            rule_mode,
            slot,
            rule: crate::config::profile_config::ReplaySlotRule::Always.as_str().to_string(),
            course_score_id,
            played_at,
            ex_score: course.total_ex_score,
            bp: course.bp,
            max_combo,
            clear_rank,
        };
        match crate::storage::play_result::save_course_replay_to_slot(
            &mut self.boot.score_db,
            &self.boot.profile_paths,
            &mut course.stage_replays,
            &record,
        ) {
            Ok(()) => {
                mark_course_replay_slot_saved(
                    course,
                    self.result.finished_course_skin_summary.as_deref_mut(),
                    slot as usize,
                );
                self.notify_replay_slot_saved(slot);
                tracing::info!(
                    course_id,
                    course_hash = %course_hash,
                    rule_mode = rule_mode.as_str(),
                    slot,
                    "saved course replay slot"
                );
                true
            }
            Err(error) => {
                tracing::warn!(
                    %error,
                    course_id,
                    course_hash = %course_hash,
                    slot,
                    "failed to save course replay slot from result"
                );
                self.notify_replay_slot_save_failure();
                false
            }
        }
    }

    pub(super) fn handle_result_panel_control(&mut self, control: &ResolvedControl) -> bool {
        let config = self.renderer.result_skin_document().and_then(|doc| doc.result_panel);
        match result_panel_action(control, config.unwrap_or_default()) {
            Some(ResultSkinClickAction::SetPanel(panel)) => {
                self.set_result_panel(panel) || config.is_some()
            }
            Some(ResultSkinClickAction::TogglePanel) => {
                self.toggle_result_panel() || config.is_some()
            }
            _ => false,
        }
    }

    pub(super) fn result_ranking_available(&self) -> bool {
        self.result.result_ir.is_some()
            && self.result.finished_play.as_ref().is_none_or(|play| play.comparison().is_none())
    }

    pub(super) fn toggle_result_panel(&mut self) -> bool {
        let Some(document) = self.renderer.result_skin_document() else {
            return false;
        };
        let Some(requested) = toggled_result_panel(
            self.result.result_panel,
            result_panel_supported(document),
            if document.result_panel.is_some() {
                self.result_ranking_available()
            } else {
                self.result.result_ir.is_some()
            },
        ) else {
            return false;
        };
        self.set_result_panel(requested)
    }

    pub(super) fn set_result_panel(&mut self, requested: i32) -> bool {
        let Some(document) = self.renderer.result_skin_document() else {
            return false;
        };
        let Some(panel) = selected_result_panel(
            self.result.result_panel,
            requested,
            result_panel_supported(document),
            if document.result_panel.is_some() {
                self.result_ranking_available()
            } else {
                self.result.result_ir.is_some()
            },
        ) else {
            return false;
        };
        self.record_result_panel_change(panel);
        self.play_system_sound(crate::system_sound::SoundType::OptionChange);
        true
    }

    pub(super) fn record_result_panel_change(&mut self, panel: i32) {
        self.result.result_panel_changed_at_ms =
            Some(self.result.result_scene_started_at.elapsed().as_millis().min(i32::MAX as u128)
                as i32);
        self.result.result_panel = panel;
        self.clear_result_ir_scroll_input();
        tracing::info!(panel = self.result.result_panel, "result panel changed");
    }

    /// `resultIrScopeBinding=active` を宣言したスキンだけが Result IR scope を切り替える。
    /// 既存スキンの standard IR ref は常に global のままにする。
    pub(super) fn select_result_ir_scope(
        &mut self,
        tab: crate::screens::result_ir::ResultRankingTab,
    ) -> bool {
        let Some(document) = self.renderer.result_skin_document() else {
            return false;
        };
        if (document.result_panel.is_some()
            && (self.result.result_panel != 1 || !self.result_ranking_available()))
            || document.result_ir_scope_binding != bmz_render::skin::ResultIrScopeBinding::Active
        {
            return false;
        }
        let Some(result_ir) = &mut self.result.result_ir else {
            return false;
        };
        if !result_ir.supports_tab(tab) || result_ir.active_tab == tab {
            return false;
        }
        result_ir.select_tab(tab);
        self.clear_result_ir_scroll_input();
        self.play_system_sound(crate::system_sound::SoundType::OptionChange);
        true
    }

    pub(super) fn toggle_result_ir_scope(&mut self) -> bool {
        let Some(document) = self.renderer.result_skin_document() else {
            return false;
        };
        if document.result_ir_scope_binding != bmz_render::skin::ResultIrScopeBinding::Active {
            return false;
        }
        let Some(result_ir) = &self.result.result_ir else {
            return false;
        };
        let next = match result_ir.active_tab {
            crate::screens::result_ir::ResultRankingTab::Global => {
                crate::screens::result_ir::ResultRankingTab::SelfAndRivals
            }
            crate::screens::result_ir::ResultRankingTab::SelfAndRivals => {
                crate::screens::result_ir::ResultRankingTab::Global
            }
        };
        self.select_result_ir_scope(next)
    }

    pub(super) fn result_ir_scope_toggle_is_e1(&self) -> bool {
        self.renderer.result_skin_document().is_some_and(|document| {
            document.result_ir_scope_binding == bmz_render::skin::ResultIrScopeBinding::Active
                && document.result_ir_scope_toggle == bmz_render::skin::ResultIrScopeToggle::E1Press
        })
    }

    /// `selectIrScopeBinding=active` を宣言したスキンだけが Select IR scope を切り替える。
    /// 既存スキンの standard IR ref は常に global のままにする。
    pub(super) fn select_select_ir_scope(
        &mut self,
        scope: crate::screens::select_ir::SelectIrRankingScope,
    ) -> bool {
        let Some(document) = self.renderer.select_skin_document() else {
            return false;
        };
        if document.select_ir_scope_binding != bmz_render::skin::IrScopeBinding::Active {
            return false;
        }
        if !self.select.select_ir.select_scope(
            &self.boot.profile_config.ir,
            self.selected_ranking_sha256(),
            scope,
        ) {
            return false;
        }
        self.play_system_sound(crate::system_sound::SoundType::OptionChange);
        true
    }

    pub(super) fn toggle_select_ir_scope(&mut self) -> bool {
        let Some(document) = self.renderer.select_skin_document() else {
            return false;
        };
        if document.select_ir_scope_binding != bmz_render::skin::IrScopeBinding::Active {
            return false;
        }
        if !self
            .select
            .select_ir
            .toggle_scope(&self.boot.profile_config.ir, self.selected_ranking_sha256())
        {
            return false;
        }
        self.play_system_sound(crate::system_sound::SoundType::OptionChange);
        true
    }

    pub(super) fn select_ir_scope_toggle_is_e3(&self) -> bool {
        self.renderer.select_skin_document().is_some_and(|document| {
            document.select_ir_scope_binding == bmz_render::skin::IrScopeBinding::Active
                && document.select_ir_scope_toggle == bmz_render::skin::SelectIrScopeToggle::E3Press
        })
    }

    pub(super) fn cycle_result_gauge_graph_type(&mut self) {
        self.result.result_gauge_graph_type =
            cycle_result_gauge_graph_type(self.result.result_gauge_graph_type);
        self.refresh_result_skin_load_numbers();
        tracing::info!(
            gauge_type = self.result.result_gauge_graph_type,
            "result gauge graph type changed"
        );
        self.play_system_sound(crate::system_sound::SoundType::OptionChange);
    }
}
