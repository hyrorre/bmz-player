use super::*;

#[derive(Default)]
pub(super) struct KeyboardState {
    #[cfg(windows)]
    boundary: Option<Boundary>,
    // A capture make (including cancel/clear) owns its repeats and break.
    pub(super) captured: std::collections::HashSet<PhysicalKey>,
}

#[cfg(windows)]
#[derive(PartialEq)]
struct Boundary {
    focused: bool,
    scene: AppSceneKind,
    raw: bool,
    search: bool,
    egui: Option<(KeyMode, KeyBindingTarget)>,
    folder: Option<(KeyMode, KeyBindingTarget)>,
}

// Never infer GUI ownership by comparing a WM_KEYDOWN with a raw scancode.
pub(super) fn window_text_allowed(
    search: bool,
    editing: bool,
    held: bool,
    listening: bool,
) -> bool {
    !listening && !held && (search || editing)
}

impl WinitApp {
    pub(super) fn keyboard_backend_status(&self) -> &'static str {
        if configured_keyboard(&self.boot.app_config) == KeyboardInputBackend::Window {
            "winit"
        } else if !self.uses_raw_keyboard() {
            "Raw Input unavailable → winit"
        } else if self.gamepad.as_ref().is_some_and(|c| c.native_keyboard_enabled()) {
            "Raw Input"
        } else {
            "Raw Input …"
        }
    }

    pub(super) fn effective_keyboard(&self) -> KeyboardInputBackend {
        let configured = configured_keyboard(&self.boot.app_config);
        #[cfg(windows)]
        let failed = self.gamepad.as_ref().is_none_or(|capture| capture.keyboard_failed());
        #[cfg(not(windows))]
        let failed = false;
        configured.effective(failed)
    }

    pub(super) fn uses_raw_keyboard(&self) -> bool {
        self.effective_keyboard() == KeyboardInputBackend::RawInput
    }

    pub(super) fn sync_keyboard_boundary(&mut self) {
        #[cfg(windows)]
        self.keyboard_boundary_changed();
    }

    #[cfg(windows)]
    fn keyboard_boundary_changed(&mut self) -> bool {
        let next = Boundary {
            focused: self.ui.focused,
            scene: self.current_scene_kind(),
            raw: self.uses_raw_keyboard(),
            search: self.select.search.is_active(),
            egui: self.ui.egui.as_ref().and_then(|e| e.keyboard_target()),
            folder: self.select.key_config_edit.as_ref().map(|s| (s.key_mode, s.target)),
        };
        if self.input.keyboard.boundary.as_ref() != Some(&next) {
            self.input.keyboard.boundary = Some(next);
            if let Some(capture) = &self.gamepad {
                capture.keyboard_ui.advance();
            }
            return true;
        }
        false
    }

    #[cfg(windows)]
    pub(super) fn poll_keyboard(&mut self) {
        self.sync_keyboard_boundary();
        let Some(capture) = self.gamepad.as_ref() else { return };
        let (overflow, events) = capture.keyboard_ui.take();
        if !self.effective_keyboard().accepts(true) || !self.ui.focused {
            return;
        }
        if overflow {
            if let Some(ui) = &mut self.ui.egui {
                ui.reset_raw_keys();
            }
            self.input.reset_keyboard_holds();
            self.sync_result_lane_holds_from_pressed_controls();
            self.reconcile_select_ir_battle_hold();
            self.reconcile_select_option_session();
            self.sync_autoplay_replay_playback_rate();
            self.sync_select_holds_from_pressed_controls();
            self.sync_play_control_holds_from_pressed_controls();
            self.sync_viewer_wait_exit_holds();
            self.select.select_exit_hold_started_at = None;
            self.clear_select_hold();
            self.reset_detail_options_input();
            self.clear_result_ir_scroll_input();
            tracing::warn!("keyboard UI queue overflow; cleared holds");
        }
        let mut stale = false;
        for event in events {
            let released = event.state == ElementState::Released;
            if !released && (stale || self.select.search.is_active()) {
                continue;
            }
            if !self.prepare_keyboard(&event, false) {
                let owns = self.play_owns_stroke(&event);
                let practice = self.practice_keyboard();
                let course = self.select.course_builder.is_some();
                let consumed = self
                    .ui
                    .egui
                    .as_mut()
                    .is_some_and(|ui| ui.raw_keyboard(&event, owns, practice, course));
                self.dispatch_keyboard(&event, owns, consumed, None);
            }
            stale |= self.keyboard_boundary_changed();
        }
    }

    fn keyboard_held(&self, event: &Stroke) -> bool {
        physical_key_to_control(event.physical_key)
            .is_some_and(|key| self.input.source_held(W_KEYBOARD_DEVICE_ID, &key))
    }

    pub(super) fn prepare_keyboard(&mut self, event: &Stroke, synthetic: bool) -> bool {
        if event.state == ElementState::Released {
            if self.input.keyboard.captured.remove(&event.physical_key) {
                return true;
            }
            if !self.keyboard_held(event) {
                return false;
            }
        } else {
            if synthetic && cfg!(windows) {
                return true;
            }
            if self.input.keyboard.captured.contains(&event.physical_key) {
                return true;
            }
            let listening = self.ui.egui.as_ref().is_some_and(|ui| ui.key_config_listening())
                || self.select.key_config_edit.is_some();
            if listening {
                if synthetic || event.repeat || self.keyboard_held(event) {
                    return true;
                }
                if self.capture_egui_key_config_keyboard(event) {
                    self.input.keyboard.captured.insert(event.physical_key);
                    return true;
                }
                if self.select.key_config_edit.is_some() {
                    match event.physical_key {
                        PhysicalKey::Code(KeyCode::Escape) => self.cancel_key_config_edit(),
                        PhysicalKey::Code(KeyCode::Delete | KeyCode::Backspace) => {
                            self.clear_key_config_binding()
                        }
                        _ => {
                            if let Some(name) = physical_key_name(event.physical_key) {
                                self.apply_key_config_control(&name)
                            }
                        }
                    }
                    self.input.keyboard.captured.insert(event.physical_key);
                    return true;
                }
            }
        }
        let pending = self.select_navigation_pending();
        if pending || self.input.has_select_navigation_holds() {
            let mut control = ControlInputEvent::keyboard(event);
            control.repeat |= synthetic;
            return self.route_select_navigation_control(&control, pending);
        }
        false
    }

    fn practice_keyboard(&self) -> bool {
        self.play.practice_session.as_ref().is_some_and(|p| p.phase == PracticePhase::Config)
    }

    fn has_keyboard_play(&self) -> bool {
        self.play.active_play.is_some()
            || self.play.pending_play_start.is_some()
            || self.viewer_waiting
    }

    pub(super) fn play_owns_stroke(&self, event: &Stroke) -> bool {
        let practice_overlay = self.practice_keyboard();
        let has_play_context = self.has_keyboard_play();
        let control = physical_key_to_control(event.physical_key);
        let app_key_held = event.state == ElementState::Released
            && control.as_ref().is_some_and(|control| {
                self.input.pressed_play_inputs.contains(&(W_KEYBOARD_DEVICE_ID, control.clone()))
            });
        let practice_key = practice_overlay
            && control.as_ref().is_some_and(|key| {
                self.play.play_option_input.as_ref().is_some_and(|play| {
                    play.key_mode.is_keyboard() && play.resolves_lane(W_KEYBOARD_DEVICE_ID, key)
                })
            });
        practice_key
            || keyboard_input_bypasses_egui(
                has_play_context,
                self.play.play_e1_held,
                self.play.play_e2_held,
                app_key_held,
                control.as_ref(),
                self.play.play_option_input.as_ref(),
            )
    }

    pub(super) fn dispatch_keyboard(
        &mut self,
        event: &Stroke,
        play_owns_keyboard_input: bool,
        egui_consumed: bool,
        search_paste: Option<String>,
    ) {
        let practice_overlay = self.practice_keyboard();
        let has_play_context = self.has_keyboard_play();
        // GUI repeats may continue without a game hold. Never promote them
        // to a game make. Windows can flag the other Shift's first make.
        if event.repeat
            && cfg!(windows)
            && !self.keyboard_held(event)
            && (event.native
                || !matches!(
                    event.physical_key,
                    PhysicalKey::Code(KeyCode::ShiftLeft | KeyCode::ShiftRight)
                ))
        {
            return;
        }
        if event.state == ElementState::Released && !self.keyboard_held(event) {
            return;
        }
        // F1 で egui メニューを開閉する。
        if event.physical_key == PhysicalKey::Code(KeyCode::F1)
            && event.state == ElementState::Pressed
            && !event.repeat
        {
            if let Some(egui) = self.ui.egui.as_mut() {
                egui.toggle();
            }
            self.update_select_option_panel();
            return;
        }
        // ESC は BMZ メニュー (とメニュー内ポップアップ) を閉じる操作を、
        // フォルダを閉じる・長押し終了より優先する。
        // プレイ中は ESC がプレイ中断なので、メニュー表示中もプレイ側へ渡す。
        if event.physical_key == PhysicalKey::Code(KeyCode::Escape)
            && event.state == ElementState::Pressed
            && !event.repeat
            && !has_play_context
            && !practice_overlay
            && self
                .ui
                .egui
                .as_mut()
                .is_some_and(|egui| egui.close_on_escape(egui_consumed).handled())
        {
            self.update_select_option_panel();
            return;
        }
        // Practice 設定画面だけは keyboard を UI 専用にする。通常プレイ中の
        // F1メニュー等はeguiへ供給しつつ、プレイ側にも同じ入力を通す。
        if egui_blocks_window_keyboard_route(
            has_play_context,
            practice_overlay,
            play_owns_keyboard_input,
            egui_consumed,
        ) {
            // A consumed make must never become a game hold.
            self.reset_detail_options_input();
            return;
        }
        if let Some(text) = search_paste {
            self.paste_select_search(&text);
            return;
        }
        if !egui_consumed
            && self.select.key_config_edit.is_none()
            && event.state == ElementState::Pressed
            && !event.repeat
            && self
                .resolve_control_event(ControlInputEvent::keyboard(event))
                .scene()
                .has_shortcut(InputActionConfig::OpenRandomTrainer)
        {
            if let Some(egui) = self.ui.egui.as_mut() {
                egui.open_random_trainer();
            }
            self.select.select_exit_hold_started_at = None;
            self.update_select_option_panel();
            return;
        }
        if self.select.key_config_edit.is_none()
            && event.state == ElementState::Pressed
            && !event.repeat
            && self
                .resolve_control_event(ControlInputEvent::keyboard(event))
                .scene()
                .has_shortcut(InputActionConfig::Screenshot)
        {
            self.request_manual_screenshot();
            return;
        }
        self.route_keyboard_input(event);
    }
}
