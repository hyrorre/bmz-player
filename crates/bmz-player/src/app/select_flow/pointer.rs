use super::*;

fn skin_click_event(hit: SkinClickHit, button: MouseButton, x: f32, y: f32) -> Option<(i32, i32)> {
    let SkinClickTarget::Event { event_id, click } = hit.target else { return None };
    if !select_skin_click_allowed(event_id, button) {
        return None;
    }
    Some((event_id, select_click_event_arg(click, button, hit.rect, x, y)?))
}

fn display_button_id(event_id: i32) -> i32 {
    event_id
        .checked_sub(bmz_render::skin::LR2_BUTTON_BASE)
        .filter(|id| matches!(id, 80 | 82))
        .unwrap_or(event_id)
}

fn main_panel_event_allowed(event_id: i32, local_battle: bool) -> bool {
    matches!(event_id, 40 | 41 | 42 | 43 | 54 | 55 | 56 | 57 | 58 | 59 | 77 | 79 | 80 | 82 | 308 | 355 | 356 | 360 | 361 | -10023..=-10020 | -10046..=-10030)
        || (local_battle
            && (event_id == 51 || bmz_render::skin::lua_act_callback_id(event_id).is_some()))
}

#[test]
fn local_battle_main_panel_accepts_lua_controls_but_keeps_unrelated_events_blocked() {
    let callback = bmz_render::skin::lua_act_event_id(0).unwrap();
    assert!(main_panel_event_allowed(callback, true));
    assert!(!main_panel_event_allowed(callback, false));
    assert!(main_panel_event_allowed(-10035, true));
    assert!(main_panel_event_allowed(51, true));
    assert!(!main_panel_event_allowed(51, false));
    assert!(main_panel_event_allowed(-10034, true));
    assert!(!main_panel_event_allowed(13, true));
}

impl WinitApp {
    pub(super) fn route_mouse_wheel(&mut self, delta: MouseScrollDelta) {
        if self.select_navigation_pending()
            || self.ui.egui.as_ref().is_some_and(|ui| ui.blocks_game_input(false))
        {
            return;
        }
        if self.jobs.profile_change.is_some() {
            return;
        }
        if self.route_viewer_mouse_wheel(delta) {
            return;
        }
        if self.viewer_waiting {
            return;
        }
        if self.play.active_play.is_some() || self.play.pending_play_start.is_some() {
            self.apply_lane_cover_wheel(delta);
            return;
        }
        if matches!(self.view_state(), AppViewState::Result) {
            if let Some(select_move) = select_wheel_move(delta) {
                let rows = match select_move {
                    SelectMove::Previous => -1,
                    SelectMove::Next => 1,
                    _ => 0,
                };
                self.scroll_result_ir_rows(rows);
            }
            return;
        }
        if matches!(self.view_state(), AppViewState::Select) && self.arena_select_locked() {
            return;
        }
        if !matches!(self.view_state(), AppViewState::Select) {
            return;
        }
        if self.detail_options_active() {
            if let Some(movement) = select_wheel_move(delta) {
                self.move_detail_options(if movement == SelectMove::Previous { -1 } else { 1 });
            }
            return;
        }
        if self.detail_options_enabled() && self.select.select_option_panel == 1 {
            if let Some(movement) = select_wheel_move(delta) {
                self.cycle_select_target(if movement == SelectMove::Previous { -1 } else { 1 });
            }
            return;
        }
        if in_settings_stack(&self.select.folder_stack) && self.select.settings_edit.is_some() {
            let direction = settings_edit_direction_from_mouse_wheel(delta);
            if direction != 0 {
                self.adjust_settings_edit(direction);
            }
            return;
        }
        let Some(select_move) = select_wheel_move(delta) else {
            return;
        };
        // Over the embedded skin settings of an LR2 select skin the wheel scrolls
        // that list instead of the songs (a BMZ addition; LR2 always moves the songs).
        if self.lr2_select_active()
            && let Some((x, y)) = self.cursor_position_normalized()
            && self.renderer.select_skin_lr2_settings_contains(&self.select_snapshot(), x, y)
        {
            self.scroll_lr2_skin_settings(if select_move == SelectMove::Previous { -1 } else { 1 });
            return;
        }
        if !self.select.option_session.opened_by_click {
            self.move_selection(select_move);
        }
    }

    pub(super) fn route_mouse_input(&mut self, state: ElementState, button: MouseButton) {
        if button == MouseButton::Left {
            self.select.slider_drag = SkinSliderDrag::Idle;
        }
        if state == ElementState::Released || self.select_navigation_pending() {
            return;
        }
        if self.ui.egui.as_ref().is_some_and(|ui| ui.blocks_game_input(false)) {
            self.select.slider_drag = SkinSliderDrag::Idle;
            return;
        }
        if self.jobs.profile_change.is_some() || self.viewer_waiting {
            return;
        }
        if matches!(self.view_state(), AppViewState::Select) && self.arena_select_locked() {
            if button == MouseButton::Right {
                self.arena_take_back();
            } else if button == MouseButton::Left
                && let Some((x, y)) = self.cursor_position_normalized()
                && let Some(hit) =
                    self.renderer.select_skin_click_hit(&self.select_snapshot(), x, y)
                && let Some((id, arg)) = skin_click_event(hit, button, x, y)
            {
                // The event handler only accepts mixer buttons while locked.
                self.execute_select_skin_event(id, arg);
            }
            return;
        }
        let Some((x, y)) = self.cursor_position_normalized() else {
            return;
        };
        if matches!(self.view_state(), AppViewState::Result) {
            self.select.slider_drag = SkinSliderDrag::Idle;
            if self.result.result_exit.is_some() {
                return;
            }
            if button == MouseButton::Left {
                let AppSceneSnapshot::Result(snapshot) = self.scene_snapshot() else {
                    return;
                };
                if let Some(hit) = self.renderer.result_skin_slider_hit(&snapshot, x, y) {
                    self.select.slider_drag = SkinSliderDrag::Result(hit);
                    self.apply_result_slider_hit(hit);
                    return;
                }
            }
            self.handle_result_skin_click(button, x, y);
            return;
        }
        if let Some(scene) = match self.view_state() {
            AppViewState::Decide => Some(SkinRuntimeScene::Decide),
            AppViewState::Play => Some(SkinRuntimeScene::Play),
            AppViewState::Select | AppViewState::Result => None,
        } {
            self.select.slider_drag = SkinSliderDrag::Idle;
            self.handle_skin_lua_act_click(scene, button, x, y);
            return;
        }
        if !matches!(self.view_state(), AppViewState::Select) {
            self.select.slider_drag = SkinSliderDrag::Idle;
            return;
        }
        if button == MouseButton::Right
            && (self.select.option_session.opened_by_click
                || (self.owned_key_filter_active() && self.select.select_option_panel != 0))
        {
            self.close_select_option_panel();
            return;
        }
        if self.detail_options_active() {
            let mut snapshot = self.select_snapshot();
            if snapshot.detail_options.as_ref().is_some_and(|panel| panel.menu_geometry.is_some()) {
                let Some((panel, scroll, time)) = &self.select.detail_options.last_presented else {
                    return;
                };
                snapshot.detail_options = Some(Arc::clone(panel));
                snapshot.detail_options_scroll = *scroll;
                snapshot.option_panel_time = *time;
            }
            if let Some(panel) = snapshot.detail_options.as_ref()
                && let Some(hit) = self.renderer.select_skin_click_hit(&snapshot, x, y)
                && let Some((event_id, arg)) = skin_click_event(hit, button, x, y)
            {
                // Resolve slot events against the exact window used for hit testing,
                // even if the animation crosses a column boundary during this call.
                self.execute_detail_options_panel_event(event_id, arg, panel);
            }
            return;
        }
        if self.detail_options_enabled() && self.select.select_option_panel == 1 {
            let snapshot = self.select_snapshot();
            if let Some(hit) = self.renderer.select_skin_click_hit(&snapshot, x, y)
                && let SkinClickTarget::Event { event_id, .. } = hit.target
                && main_panel_event_allowed(event_id, self.local_battle_selected())
            {
                self.handle_select_skin_click(hit, button, x, y);
            }
            return;
        }
        if button == MouseButton::Left
            && !self.select.option_session.opened_by_click
            && !in_settings_stack(&self.select.folder_stack)
            && self.select_search_word_hit(x, y)
        {
            if !self.select.search.is_active() {
                self.set_search_mode(true);
                tracing::info!("entered song search mode from mouse click");
            } else {
                self.search_cursor_to_end();
            }
            return;
        }
        let snapshot = self.select_snapshot();
        if button == MouseButton::Left {
            if let Some(hit) = self.renderer.select_skin_slider_hit(&snapshot, x, y) {
                self.select.slider_drag = SkinSliderDrag::Select(Some(hit));
                self.apply_select_slider_hit(hit);
                return;
            }
            self.select.slider_drag = SkinSliderDrag::Select(None);
        }
        let Some(hit) = self.renderer.select_skin_click_hit(&snapshot, x, y) else {
            return;
        };
        // The song list may lie under the embedded skin settings; a click on the
        // settings never selects or starts a song.
        if matches!(hit.target, SkinClickTarget::SelectRow { .. })
            && self.renderer.select_skin_lr2_settings_contains(&snapshot, x, y)
        {
            return;
        }
        self.handle_select_skin_click(hit, button, x, y);
    }

    pub(super) fn handle_result_skin_click(&mut self, button: MouseButton, x: f32, y: f32) {
        let AppSceneSnapshot::Result(snapshot) = self.scene_snapshot() else {
            return;
        };
        let Some(hit) = self.renderer.result_skin_click_hit(&snapshot, x, y) else {
            return;
        };
        let SkinClickTarget::Event { event_id, click } = hit.target else {
            return;
        };
        if bmz_render::skin::lua_act_callback_id(event_id).is_some() {
            if let Some(arg) = select_click_event_arg(click, button, hit.rect, x, y) {
                self.renderer.queue_skin_lua_act(SkinRuntimeScene::Result, event_id, arg, 0);
            }
            return;
        }
        if event_id == bmz_render::skin::SKIN_EVENT_SCORING_RULE {
            if let Some(arg) = select_click_event_arg(click, button, hit.rect, x, y) {
                self.execute_result_skin_event(event_id, arg);
            }
        } else if button == MouseButton::Left {
            self.execute_result_skin_event(event_id, 0);
        }
    }

    /// Play / Decide use hit rectangles captured by the last rendered frame.
    fn handle_skin_lua_act_click(
        &mut self,
        scene: SkinRuntimeScene,
        button: MouseButton,
        x: f32,
        y: f32,
    ) {
        let Some(hit) = self.renderer.skin_lua_act_click_hit(scene, x, y) else {
            return;
        };
        if let Some((event_id, arg)) = skin_click_event(hit, button, x, y)
            && !self.try_skin_display_event(display_button_id(event_id))
        {
            self.renderer.queue_skin_lua_act(scene, event_id, arg, 0);
        }
    }

    /// A Result skin event from a click or a Lua custom event action.
    pub(super) fn execute_result_skin_event(&mut self, event_id: i32, arg: i32) {
        if self.renderer.result_skin_document().is_some_and(|doc| doc.result_panel.is_some())
            && (!self.result_input_ready() || self.result.result_exit.is_some())
        {
            return;
        }
        if self.try_skin_display_event(display_button_id(event_id)) {
            return;
        }
        match result_skin_click_action(event_id) {
            Some(ResultSkinClickAction::ChangeScoringRule) => self.change_result_rule(arg),
            Some(ResultSkinClickAction::TogglePanel) => {
                self.toggle_result_panel();
            }
            Some(ResultSkinClickAction::SetPanel(panel)) => {
                self.set_result_panel(panel);
            }
            Some(ResultSkinClickAction::SelectIrScope(tab)) => {
                self.select_result_ir_scope(tab);
            }
            Some(ResultSkinClickAction::ToggleIrScope) => {
                self.toggle_result_ir_scope();
            }
            Some(ResultSkinClickAction::ToggleFavoriteSong) => {
                self.toggle_result_favorite(ResultFavoriteKind::Song);
            }
            Some(ResultSkinClickAction::ToggleFavoriteChart) => {
                self.toggle_result_favorite(ResultFavoriteKind::Chart);
            }
            Some(ResultSkinClickAction::SaveReplay(slot)) => {
                if self.result.finished_course.is_some() {
                    self.save_finished_course_replay_slot(slot);
                } else {
                    self.save_finished_play_replay_slot(slot);
                }
            }
            Some(ResultSkinClickAction::ResetDailyStatistics) => {
                self.reset_daily_statistics();
            }
            None => {
                let _ = self.renderer.dispatch_result_skin_runtime_event(event_id);
            }
        }
    }

    pub(super) fn route_select_slider_drag(&mut self) {
        if self.select.slider_drag == SkinSliderDrag::Idle {
            return;
        }
        if self.select_navigation_pending()
            || self.viewer_waiting
            || self.jobs.profile_change.is_some()
            || self.ui.egui.as_ref().is_some_and(|ui| ui.blocks_game_input(false))
            || (matches!(self.view_state(), AppViewState::Select) && self.arena_select_locked())
        {
            self.select.slider_drag = SkinSliderDrag::Idle;
            return;
        }
        let Some((x, y)) = self.cursor_position_normalized() else {
            return;
        };
        match (self.view_state(), self.select.slider_drag) {
            (AppViewState::Result, SkinSliderDrag::Result(target)) => {
                if self.result.result_exit.is_none()
                    && let AppSceneSnapshot::Result(snapshot) = self.scene_snapshot()
                    && let Some(hit) =
                        self.renderer.result_skin_slider_drag(&snapshot, target, x, y)
                {
                    self.select.slider_drag = SkinSliderDrag::Result(hit);
                    self.apply_result_slider_hit(hit);
                }
            }
            (AppViewState::Select, SkinSliderDrag::Select(target))
                if !(self.detail_options_active()
                    || (self.detail_options_enabled() && self.select.select_option_panel == 1)) =>
            {
                let snapshot = self.select_snapshot();
                let hit = match target {
                    None => self.renderer.select_skin_slider_hit(&snapshot, x, y),
                    Some(target) => self.renderer.select_skin_slider_drag(&snapshot, target, x, y),
                };
                if let Some(hit) = hit {
                    self.select.slider_drag = SkinSliderDrag::Select(Some(hit));
                    self.apply_select_slider_hit(hit);
                }
            }
            _ => self.select.slider_drag = SkinSliderDrag::Idle,
        }
    }

    pub(super) fn cursor_position_normalized(&self) -> Option<(f32, f32)> {
        let window = self.window.as_ref()?;
        let position = self.ui.last_cursor_position?;
        let size = window.inner_size();
        if size.width == 0 || size.height == 0 {
            return None;
        }
        Some((
            (position.x as f32 / size.width as f32).clamp(0.0, 1.0),
            (position.y as f32 / size.height as f32).clamp(0.0, 1.0),
        ))
    }

    pub(super) fn select_search_word_hit(&self, x: f32, y: f32) -> bool {
        let snapshot = self.select_snapshot();
        let Some(rect) = self.renderer.select_skin_search_input_rect(&snapshot) else {
            return false;
        };
        x >= rect.x && x <= rect.x + rect.width && y >= rect.y && y <= rect.y + rect.height
    }

    pub(super) fn search_cursor_to_end(&mut self) {
        self.select.search.cursor_to_end();
        self.update_search_ime_cursor_area();
    }

    pub(super) fn apply_select_slider_hit(&mut self, hit: SkinSliderHit) {
        if bmz_render::skin::lua_act_callback_id(hit.slider_type).is_some() {
            self.renderer.queue_skin_lua_float_writer(
                SkinRuntimeScene::Select,
                hit.slider_type,
                hit.value,
            );
            return;
        }
        match hit.slider_type {
            1 if !self.select.option_session.opened_by_click => {
                self.apply_select_scroll_slider(hit.value)
            }
            7 => self.set_lr2_skin_settings_scroll(hit.value),
            8 => {
                let binding = self
                    .renderer
                    .select_skin_document()
                    .map(|document| document.select_ir_scope_binding)
                    .unwrap_or_default();
                let selected_chart = self.selected_ranking_sha256();
                let selected_course = self.selected_course_ir_target();
                self.select.select_ir.set_skin_scroll_rate(
                    selected_chart,
                    selected_course.as_ref(),
                    binding,
                    hit.value,
                );
            }
            10..=16 | 20..=25 => {
                if bmz_render::skin::mixer::drag(
                    &mut self.boot.profile_config.audio_mix.mixer,
                    hit.slider_type,
                    hit.value,
                ) {
                    self.apply_skin_mixer_change(None);
                }
            }
            17 => self.set_skin_volume(bmz_render::skin::SkinVolumeChannel::System, hit.value),
            18 => self.set_skin_volume(bmz_render::skin::SkinVolumeChannel::Key, hit.value),
            19 => self.set_skin_volume(bmz_render::skin::SkinVolumeChannel::Bgm, hit.value),
            26 => {
                self.set_freq_from_lr2_pitch_slider(hit.value);
            }
            _ => {
                tracing::debug!(slider_type = hit.slider_type, "unsupported select skin slider");
            }
        }
    }

    pub(super) fn apply_result_slider_hit(&mut self, hit: SkinSliderHit) {
        if bmz_render::skin::lua_act_callback_id(hit.slider_type).is_some() {
            self.renderer.queue_skin_lua_float_writer(
                SkinRuntimeScene::Result,
                hit.slider_type,
                hit.value,
            );
            return;
        }
        if hit.slider_type == 8 {
            if let Some(result_ir) = &mut self.result.result_ir {
                result_ir.set_skin_scroll_rate(hit.value);
            }
        } else {
            tracing::debug!(slider_type = hit.slider_type, "unsupported result skin slider");
        }
    }

    pub(super) fn apply_select_scroll_slider(&mut self, value: f32) {
        if self.select.ir_battle.active {
            if self.select.ir_battle.loading {
                return;
            }
            let len = self.select_battle_choices().len();
            let Some(next) = select_scroll_slider_index(value, len) else {
                return;
            };
            if self.select.ir_battle.cursor != next {
                self.select.ir_battle.cursor = next;
                self.restart_select_bar_timer_without_scroll(Instant::now());
                self.play_system_sound(crate::system_sound::SoundType::Scratch);
            }
            return;
        }
        let Some(next) = select_scroll_slider_index(value, self.select.select_items.len()) else {
            return;
        };
        if self.select.selected_index != next {
            self.cancel_select_ir_battle_hold();
            self.select.selection_generation = self.select.selection_generation.wrapping_add(1);
            self.select.selected_index = next;
            self.sync_selected_play_mode();
            self.reset_selected_replay_slot();
            self.restart_select_bar_timer_without_scroll(Instant::now());
            self.play_system_sound(crate::system_sound::SoundType::Scratch);
        }
    }

    pub(super) fn handle_select_skin_click(
        &mut self,
        hit: SkinClickHit,
        button: MouseButton,
        x: f32,
        y: f32,
    ) {
        match hit.target {
            SkinClickTarget::SelectRow { row_index } => {
                if !self.select.option_session.opened_by_click {
                    self.handle_select_row_click(row_index, button);
                }
            }
            SkinClickTarget::Event { .. } => {
                if let Some((event_id, arg)) = skin_click_event(hit, button, x, y) {
                    self.execute_select_skin_event(event_id, arg);
                }
            }
        }
    }

    pub(super) fn handle_select_row_click(&mut self, row_index: u32, button: MouseButton) {
        if self.arena_select_locked() {
            return;
        }
        if self.select.ir_battle.active {
            let len = self.select_battle_choices().len();
            match select_row_click_action(
                row_index,
                button,
                self.select.ir_battle.cursor,
                len,
                false,
            ) {
                Some(SelectRowClickAction::Select(next)) => {
                    let rows = select_row_scroll_rows(self.select.ir_battle.cursor, next, len);
                    self.move_selection_with_scroll(
                        SelectMove::Next,
                        rows,
                        self.select_scroll_duration_low(),
                    );
                }
                Some(SelectRowClickAction::EnterOrPlay) => {
                    self.start_selected_battle();
                }
                Some(SelectRowClickAction::ExitFolder)
                | Some(SelectRowClickAction::CancelSettingsEdit) => {
                    self.close_select_ir_battle();
                }
                None => {}
            }
            return;
        }
        if in_settings_stack(&self.select.folder_stack) && button == MouseButton::Left {
            if self.select.settings_edit.is_some() {
                self.commit_settings_edit();
                return;
            }
            let selected_setting =
                self.select.select_items.get(row_index as usize).and_then(|item| match item {
                    SelectItem::Config(row) => Some((Some(row.entry_id), None)),
                    SelectItem::AppConfig(row) => Some((None, Some(row.entry_id))),
                    _ => None,
                });
            if let Some((profile_entry, app_entry)) = selected_setting {
                // 曲・フォルダの行と同じく、未選択の行はカーソルを移すだけにし、
                // 選択中の行をクリックしたときだけ編集を始める。
                if row_index as usize != self.select.selected_index {
                    let rows = select_row_scroll_rows(
                        self.select.selected_index,
                        row_index as usize,
                        self.select.select_items.len(),
                    );
                    self.select.selected_index = row_index as usize;
                    self.reset_selected_replay_slot();
                    self.restart_select_bar_timer_with_scroll(
                        rows,
                        self.select_scroll_duration_low(),
                    );
                    return;
                }
                if let Some(entry_id) = profile_entry {
                    self.begin_settings_edit(entry_id);
                } else if let Some(entry_id) = app_entry {
                    self.begin_app_settings_edit(entry_id);
                }
                return;
            }
        }
        match select_row_click_action(
            row_index,
            button,
            self.select.selected_index,
            self.select.select_items.len(),
            self.select.settings_edit.is_some(),
        ) {
            Some(SelectRowClickAction::Select(next)) => {
                let rows = select_row_scroll_rows(
                    self.select.selected_index,
                    next,
                    self.select.select_items.len(),
                );
                self.move_selection_with_scroll(
                    SelectMove::Next,
                    rows,
                    self.select_scroll_duration_low(),
                );
            }
            Some(SelectRowClickAction::EnterOrPlay) => self.enter_or_play_selected(),
            Some(SelectRowClickAction::CancelSettingsEdit) => self.cancel_settings_edit(),
            Some(SelectRowClickAction::ExitFolder) => self.exit_folder(),
            None => {}
        }
    }
}

#[test]
fn lr2_play_and_decide_display_buttons_require_the_current_panel_and_left_click() {
    use bmz_render::skin::{
        LR2_BUTTON_BASE, SkinContext, SkinDrawState, SkinTextState, default_skin_manifest,
    };
    use bmz_skin::SkinKind;

    let root = crate::test_dir::TestDir::new("lr2-display-buttons");
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("skin.lr2skin");
    for (skin_type, kind) in [(0, SkinKind::Play), (6, SkinKind::Decide)] {
        for id in [80, 82] {
            assert_eq!(display_button_id(LR2_BUTTON_BASE + id), id);
            for (enabled, required) in [(1, 1), (1, 0), (1, -1), (0, -1)] {
                std::fs::write(
                    &path,
                    format!(
                        "#INFORMATION,{skin_type},test,test\n#RESOLUTION,1280,720\n#IMAGE,a.png\n\
                         #SRC_BUTTON,0,0,0,0,64,32,2,1,0,0,{id},{enabled},{required},1\n\
                         #DST_BUTTON,0,0,0,0,1280,720,0,255,255,255,255,1,0,0,0,0,0\n"
                    ),
                )
                .unwrap();
                let doc = bmz_skin::load_lr2_csv_skin(
                    &path,
                    kind,
                    &Default::default(),
                    &Default::default(),
                )
                .unwrap()
                .document;
                let context =
                    SkinContext::from_manifest_and_document(default_skin_manifest(), doc, []);
                for panel in [0, 1, 2] {
                    let state = SkinDrawState { select_option_panel: panel, ..Default::default() };
                    context.static_document_items_split_for_state_and_text(
                        &state,
                        &SkinTextState::default(),
                    );
                    let hit = context.last_frame_lua_act_hit(0.5, 0.5);
                    for button in [MouseButton::Left, MouseButton::Right, MouseButton::Middle] {
                        let allowed = enabled == 1
                            && button == MouseButton::Left
                            && (required < 0 || required == i32::from(panel));
                        assert_eq!(
                            hit.and_then(|hit| skin_click_event(hit, button, 0.5, 0.5)),
                            allowed.then_some((LR2_BUTTON_BASE + id, 1)),
                            "{kind:?} {id} required={required} panel={panel} button={button:?}",
                        );
                    }
                }
            }
        }
    }
}

#[cfg(all(test, target_os = "windows"))]
mod tests {
    use super::*;
    use winit::platform::windows::EventLoopBuilderExtWindows;

    #[test]
    #[ignore = "creates an isolated Winit event loop and hidden window; run alone"]
    fn select_slider_drag_starts_on_entry_and_keeps_the_same_target_outside() {
        let event_loop =
            EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
        let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
        let mut boot = data.boot();
        boot.app_config.input.gamepad_enabled = false;
        boot.profile_config.audio_mix.master_volume = 20;
        let (maintenance_tx, _) = tokio::sync::watch::channel(false);
        let mut app = WinitApp::new(
            boot,
            AppOptions { viewer_play: true, ..Default::default() },
            Instant::now(),
            None,
            None,
            Arc::new(AtomicBool::new(false)),
            event_loop.create_proxy(),
            LogBuffer::default(),
            maintenance_tx,
            None,
        )
        .unwrap();
        #[allow(deprecated)]
        let window = event_loop
            .create_window(
                Window::default_attributes()
                    .with_visible(false)
                    .with_inner_size(PhysicalSize::new(200, 200)),
            )
            .unwrap();
        let size = window.inner_size();
        app.window = Some(Arc::new(window));
        app.viewer_mode = false;
        app.viewer_waiting = false;
        crate::skin_loader::set_decoded_skin_context(
            &mut app.renderer,
            SkinKind::Select,
            bmz_render::skin::default_skin_manifest(),
            serde_json::from_value(serde_json::json!({
                "type": 5, "w": 100, "h": 100,
                "slider": [
                    {"id": "first", "angle": 2, "range": 40, "type": 17, "changeable": true},
                    {"id": "second", "angle": 2, "range": 20, "type": 17, "changeable": true},
                    {"id": "eq", "angle": 2, "range": 40, "type": 10, "changeable": true}
                ],
                "destination": [
                    {"id": "first", "dst": [{"x": 10, "y": 70, "w": 10, "h": 10}]},
                    {"id": "second", "dst": [{"x": 50, "y": 50, "w": 10, "h": 10}]},
                    {"id": "eq", "dst": [{"x": 70, "y": 70, "w": 10, "h": 10}]}
                ]
            }))
            .unwrap(),
            None,
            vec![],
            false,
        );
        let move_cursor = |app: &mut WinitApp, x, y| {
            app.ui.last_cursor_position =
                Some(PhysicalPosition::new(x * f64::from(size.width), y * f64::from(size.height)));
            app.route_select_slider_drag();
        };
        let volume = |app: &WinitApp| app.boot.profile_config.audio_mix.master_volume;

        move_cursor(&mut app, 0.15, 0.50);
        assert_eq!(volume(&app), 20, "hover alone does not operate the slider");
        move_cursor(&mut app, 0.15, 0.20);
        app.route_mouse_input(ElementState::Pressed, MouseButton::Left);
        assert_eq!(volume(&app), 20, "the button was pressed outside the track");
        move_cursor(&mut app, 0.15, 0.50);
        assert_eq!(volume(&app), 50, "entering the track starts the drag");
        move_cursor(&mut app, 0.55, 0.60);
        assert_eq!(volume(&app), 75, "the drag stays on the first slider");
        move_cursor(&mut app, 0.90, 0.80);
        assert_eq!(volume(&app), 100, "past the end the value is clamped");
        move_cursor(&mut app, 0.15, 0.40);
        assert_eq!(volume(&app), 25, "the same drag continues after re-entry");
        app.route_mouse_input(ElementState::Released, MouseButton::Left);
        move_cursor(&mut app, 0.15, 0.60);
        assert_eq!(volume(&app), 25, "release ends the drag");

        app.execute_select_skin_event(bmz_render::skin::LR2_BUTTON_BASE + 29, 1);
        assert!(app.boot.profile_config.audio_mix.mixer.eq_enabled);
        app.execute_select_skin_event(20, 1);
        assert_eq!(
            app.boot.profile_config.audio_mix.mixer.slots[0].effect,
            bmz_core::audio_mixer::Effect::Reverb
        );
        move_cursor(&mut app, 0.75, 0.40);
        app.route_mouse_input(ElementState::Pressed, MouseButton::Left);
        move_cursor(&mut app, 0.75, 0.60);
        assert_eq!(app.boot.profile_config.audio_mix.mixer.gains[0], 6);
        assert_eq!(volume(&app), 25);
        app.route_mouse_input(ElementState::Released, MouseButton::Left);
        app.flush_select_slider_saves();
        assert!(app.select.detail_options.mixer_changed_at.is_none());
    }

    #[test]
    #[ignore = "creates an isolated Winit event loop; run alone with --ignored"]
    fn row_click_animates_the_same_scroll_as_keyboard_movement() {
        let event_loop =
            EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
        let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
        let mut boot = data.boot();
        boot.app_config.input.gamepad_enabled = false;
        boot.app_config.select.scroll_duration_low_ms = 1000;
        let (maintenance_tx, _) = tokio::sync::watch::channel(false);
        let mut app = WinitApp::new(
            boot,
            AppOptions { viewer_play: true, ..Default::default() },
            Instant::now(),
            None,
            None,
            Arc::new(AtomicBool::new(false)),
            event_loop.create_proxy(),
            LogBuffer::default(),
            maintenance_tx,
            None,
        )
        .unwrap();
        app.viewer_mode = false;
        app.select.select_items = (0..5)
            .map(|index| SelectItem::Folder {
                path: format!("folder-{index}"),
                name: format!("Folder {index}"),
                kind: bmz_render::scene::SelectRowKind::Folder,
                summary: None,
            })
            .collect();
        app.select.folder_stack.clear();
        for (current, next, rows) in [(2, 3, 1), (2, 0, -2), (4, 0, 1), (0, 4, -1)] {
            app.select.selected_index = current;
            app.select.select_bar_scroll.reset();
            let generation = app.select.selection_generation;
            app.handle_select_row_click(next, MouseButton::Left);
            assert_eq!(app.select.selected_index, next as usize);
            assert_eq!(app.select.selection_generation, generation + 1);
            let start = app.select.select_bar_started_at;
            let scroll = &app.select.select_bar_scroll;
            assert_eq!(scroll.remaining_at(start), f64::from(rows));
            let midpoint = scroll.remaining_at(start + Duration::from_millis(500));
            assert_eq!(midpoint.signum(), f64::from(rows).signum());
            assert!(midpoint.abs() > 0.0 && midpoint.abs() < f64::from(rows).abs());
            assert_eq!(scroll.remaining_at(start + Duration::from_millis(1000)), 0.0);
        }
        // The battle list includes seven built-in choices even without IR rows.
        app.select.ir_battle.active = true;
        app.select.ir_battle.cursor = 0;
        app.select.select_bar_scroll.reset();
        app.handle_select_row_click(6, MouseButton::Left);
        assert_eq!(app.select.ir_battle.cursor, 6);
        assert_eq!(
            app.select.select_bar_scroll.remaining_at(app.select.select_bar_started_at),
            -1.0,
        );

        // In the settings folder an unselected row only moves the cursor; the
        // selected row starts editing.
        app.select.ir_battle.active = false;
        app.select.folder_stack =
            vec![format!("{}/display", crate::screens::settings_model::CONFIG_ROOT_PATH)];
        app.select.select_items = [
            crate::config::settings_registry::SettingsEntryId::Sudden,
            crate::config::settings_registry::SettingsEntryId::Lift,
            crate::config::settings_registry::SettingsEntryId::ConstantFadeMs,
        ]
        .into_iter()
        .map(|entry_id| {
            SelectItem::Config(crate::screens::settings_model::ConfigSelectRow { entry_id })
        })
        .collect();
        app.select.selected_index = 0;
        app.select.settings_edit = None;
        app.select.select_bar_scroll.reset();
        app.handle_select_row_click(2, MouseButton::Left);
        assert_eq!(app.select.selected_index, 2);
        assert!(app.select.settings_edit.is_none());
        assert_eq!(
            app.select.select_bar_scroll.remaining_at(app.select.select_bar_started_at),
            -1.0,
        );
        app.handle_select_row_click(2, MouseButton::Left);
        assert_eq!(app.select.selected_index, 2);
        assert!(app.select.settings_edit.is_some());
    }
}
