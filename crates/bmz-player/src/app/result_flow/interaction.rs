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
    /// 押下中の入力元をそれぞれ現在の設定で解決し、どれか1つが Key5 / Key7 なら保持中とする。
    pub(super) fn sync_result_lane_holds_from_pressed_controls(&mut self) {
        let mut key5_held = false;
        let mut key7_held = false;
        for control in self.pressed_scene_controls() {
            match control.ui_lane() {
                Some(Lane::Key5) => key5_held = true,
                Some(Lane::Key7) => key7_held = true,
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

    fn handle_result_control_for(
        &mut self,
        kind: ResultControlKind,
        input: &ResolvedInput,
    ) -> bool {
        let pressed = input.pressed();
        let repeat = input.repeat();
        let control = *input.scene();
        if (control.standard() == Some(StandardKey::ResultRule)
            || control.ui_lane() == Some(Lane::Key4))
            && matches!(kind, ResultControlKind::Chart)
            && self.result.finished_play.as_ref().is_some_and(|p| !p.comparisons.is_empty())
        {
            if digit_to_replay_slot(&control).is_some() {
                return false;
            }
            if pressed && !repeat && self.result_input_ready() {
                let play = self.result.finished_play.as_mut().unwrap();
                play.display_index = (play.display_index + 1) % (1 + play.comparisons.len());
                self.result.result_gauge_graph_type = play.displayed_summary().gauge_type as i32;
                self.result.result_rule_switched_at = Some(Instant::now());
                self.refresh_result_skin_load_numbers();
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
            && result_panel_for_control(&control).is_some_and(|panel| self.set_result_panel(panel))
        {
            return true;
        }
        if pressed
            && !repeat
            && self.result_input_ready()
            && control.is_e2()
            && self.toggle_result_panel()
        {
            return true;
        }
        let Some(lane) = control.ui_lane() else {
            return false;
        };
        match lane {
            // ゲージグラフ種別の切り替え。
            Lane::Key6 => {
                if pressed && !repeat && self.result_input_ready() {
                    self.cycle_result_gauge_graph_type();
                }
                true
            }
            // Key1-4 / Key5 / Key7 の押下で終了アニメーションを開始する。
            // フェードアウト終了時の Key5/Key7 押下状態で retry か選曲へ戻るかを決める。
            lane if lane_starts_result_exit(lane) => {
                if pressed && !repeat && self.result_input_ready() {
                    self.begin_result_exit(kind.exit_action());
                }
                true
            }
            _ => false,
        }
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
            PrimaryIrPageIdentity::Course {
                canonical_hash: self.result.finished_course_hash.clone(),
                rian_hash_v1: self.result.finished_course_rian_hash_v1.clone(),
                bms_ir_course_key: self.result.finished_course_bms_ir_key.clone(),
            }
        } else {
            let Some(finished) = &self.result.finished_play else {
                return true;
            };
            PrimaryIrPageIdentity::Chart {
                md5: None,
                sha256: Some(hash_to_hex(&finished.result.chart_sha256)),
            }
        };
        self.open_primary_ir_page(identity);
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
        let saved = match crate::storage::play_result::save_existing_replay_to_slot(
            &mut self.boot.score_db,
            &self.boot.profile_paths,
            &finished.result,
            &finished.stored,
            finished.ln_policy,
            finished.double_option,
            finished.rule_mode,
            slot,
        ) {
            Ok(Some(path)) => {
                finished.stored.slot_paths[slot as usize] = Some(path);
                for summary in finished.summaries_mut() {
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
            self.select.replay_slot_cache.replace(None);
            self.notify_obs_save_recording(crate::obs::ObsRecordingSaveReason::OnReplay);
            self.play_system_sound(crate::system_sound::SoundType::OptionChange);
            tracing::info!(slot, "saved result replay slot");
        } else {
            tracing::info!(slot, "result replay slot was not saved");
        }
        saved
    }

    pub(super) fn save_finished_course_replay_slot(&mut self, slot: u8) -> bool {
        let Some(course_id) = self.result.finished_course.as_ref().map(|course| course.course_id)
        else {
            return false;
        };
        let Some(course_hash) = self.result.finished_course_hash.clone() else {
            tracing::warn!(course_id, slot, "course identity unavailable for replay slot save");
            return false;
        };
        let Some(course_score_id) =
            self.result.finished_course.as_ref().and_then(|course| course.course_score_id)
        else {
            tracing::info!(slot, "course replay slot unavailable without persisted course score");
            return false;
        };
        if slot > 3 {
            return false;
        }
        match self.boot.score_db.course_replay_attempt_is_complete(course_score_id) {
            Ok(true) => {}
            Ok(false) => {
                tracing::warn!(
                    course_id,
                    course_score_id,
                    slot,
                    "course replay slot unavailable because the saved replay is incomplete"
                );
                return false;
            }
            Err(error) => {
                tracing::warn!(
                    %error,
                    course_id,
                    course_score_id,
                    slot,
                    "failed to validate course replay before slot save"
                );
                return false;
            }
        }
        let Some(course) = self.result.finished_course.as_mut() else {
            return false;
        };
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
        match self.boot.score_db.upsert_course_replay_slot(&record) {
            Ok(()) => {
                mark_course_replay_slot_saved(
                    course,
                    self.result.finished_course_skin_summary.as_deref_mut(),
                    slot as usize,
                );
                self.notify_obs_save_recording(crate::obs::ObsRecordingSaveReason::OnReplay);
                self.play_system_sound(crate::system_sound::SoundType::OptionChange);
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
                false
            }
        }
    }

    pub(super) fn toggle_result_panel(&mut self) -> bool {
        let Some(document) = self.renderer.result_skin_document() else {
            return false;
        };
        let Some(requested) = toggled_result_panel(
            self.result.result_panel,
            result_panel_supported(document),
            self.result.result_ir.is_some(),
        ) else {
            return false;
        };
        let changed = self.set_result_panel(requested);
        self.result.result_panel_toggled_by_e2 |= changed;
        changed
    }

    pub(super) fn set_result_panel(&mut self, requested: i32) -> bool {
        let Some(document) = self.renderer.result_skin_document() else {
            return false;
        };
        let Some(panel) = selected_result_panel(
            self.result.result_panel,
            requested,
            result_panel_supported(document),
            self.result.result_ir.is_some(),
        ) else {
            return false;
        };
        self.result.result_panel = panel;
        self.result.result_panel_toggled_by_e2 = false;
        self.clear_result_ir_scroll_input();
        tracing::info!(panel = self.result.result_panel, "result panel changed");
        self.play_system_sound(crate::system_sound::SoundType::OptionChange);
        true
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
        if document.result_ir_scope_binding != bmz_render::skin::ResultIrScopeBinding::Active {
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
            self.selected_chart_sha256(),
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
            .toggle_scope(&self.boot.profile_config.ir, self.selected_chart_sha256())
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
