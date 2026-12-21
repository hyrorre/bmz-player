#[cfg(windows)]
use super::search_input::{Edit, SearchStream};
use super::*;

#[derive(Default)]
pub(super) struct KeyboardState {
    #[cfg(windows)]
    boundary: Option<Boundary>,
    // A WindowEvent can supply text but cannot authorize a game command.
    #[cfg(windows)]
    search: SearchStream,
    #[cfg(windows)]
    pub(super) editor_owned: bool,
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

impl super::input_runtime::AppInputRuntime {
    pub(super) fn deliver_to_editor(
        &mut self,
        key: PhysicalKey,
        state: ElementState,
        allowed: bool,
    ) -> bool {
        if state == ElementState::Released {
            return self.window_egui.remove(&key);
        }
        if allowed {
            self.window_egui.insert(key);
        }
        allowed
    }
}

#[cfg(windows)]
impl KeyboardState {
    fn search_allows_edit(&mut self, key: PhysicalKey, command: bool) -> bool {
        if command {
            self.captured.insert(key);
        }
        !self.captured.contains(&key)
    }
}

#[test]
fn accepted_editor_press_gets_release_even_when_game_takes_ownership() {
    let mut state = super::input_runtime::AppInputRuntime::default();
    let key = PhysicalKey::Code(KeyCode::KeyA);
    assert!(state.deliver_to_editor(key, ElementState::Pressed, true));
    let _ = state.handle_focus_lost(); // same reset used on backend changes
    assert!(!state.deliver_to_editor(key, ElementState::Pressed, false));
    assert!(state.deliver_to_editor(key, ElementState::Released, false));
    assert!(!state.deliver_to_editor(key, ElementState::Released, true));
}

#[cfg(windows)]
#[test]
fn search_command_and_capture_own_repeats_until_break() {
    let mut state = KeyboardState::default();
    for code in [KeyCode::F12, KeyCode::CapsLock] {
        let key = PhysicalKey::Code(code);
        if code == KeyCode::CapsLock {
            state.captured.insert(key);
        }
        assert!(!state.search_allows_edit(key, code == KeyCode::F12));
        assert!(!state.search_allows_edit(key, false));
        state.captured.remove(&key);
        assert!(state.search_allows_edit(key, false));
    }
}

fn accept_game_repeat(event: &Stroke, held: bool) -> bool {
    !event.repeat || held || is_window_shift_repeat(event)
}

#[test]
fn gui_repeat_after_menu_close_is_not_a_new_game_press() {
    let mut event = Stroke {
        physical_key: PhysicalKey::Code(KeyCode::Tab),
        state: ElementState::Pressed,
        repeat: true,
        native: false,
        text: None,
        timestamp: bmz_gameplay::input::backend::DeviceTimestamp::MonotonicNs(1),
    };
    assert!(!accept_game_repeat(&event, false));
    assert!(accept_game_repeat(&event, true));
    event.physical_key = PhysicalKey::Code(KeyCode::ShiftRight);
    assert_eq!(accept_game_repeat(&event, false), cfg!(windows));
    event.native = true;
    assert!(!accept_game_repeat(&event, false));
}

pub(super) fn is_window_shift_repeat(event: &Stroke) -> bool {
    cfg!(windows)
        && !event.native
        && matches!(event.physical_key, PhysicalKey::Code(KeyCode::ShiftLeft | KeyCode::ShiftRight))
}

fn search_function_key(key: PhysicalKey) -> bool {
    use KeyCode::*;
    matches!(
        key,
        PhysicalKey::Code(
            PrintScreen
                | F1
                | F2
                | F3
                | F4
                | F5
                | F6
                | F7
                | F8
                | F9
                | F10
                | F11
                | F12
                | F13
                | F14
                | F15
                | F16
                | F17
                | F18
                | F19
                | F20
                | F21
                | F22
                | F23
                | F24
        )
    )
}

#[cfg(windows)]
fn defer_editor_ownership(blocked: bool, previous: bool, edited: bool, pending: bool) -> bool {
    (blocked && !edited) || ((blocked || previous) && pending)
}

#[cfg(windows)]
#[test]
fn raw_editor_ownership_expires_after_the_window_queue_drains() {
    assert!(defer_editor_ownership(true, false, false, false));
    assert!(defer_editor_ownership(false, true, false, true));
    assert!(!defer_editor_ownership(false, true, true, false));
    assert!(!defer_editor_ownership(true, false, true, false));
}

#[cfg(windows)]
#[test]
fn search_keeps_text_keys_out_of_screenshot_shortcuts() {
    for key in [KeyCode::KeyA, KeyCode::Digit1, KeyCode::Slash, KeyCode::Enter] {
        assert!(!search_function_key(PhysicalKey::Code(key)));
    }
    for key in [KeyCode::F12, KeyCode::PrintScreen] {
        assert!(search_function_key(PhysicalKey::Code(key)));
    }
}

#[cfg(windows)]
fn window_keys_pending() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetQueueStatus, QS_KEY};
    // The high word describes messages still queued on this window thread.
    unsafe { GetQueueStatus(QS_KEY) >> 16 != 0 }
}

impl WinitApp {
    fn global_keyboard_shortcut(&mut self, event: &Stroke) -> bool {
        if event.state != ElementState::Pressed || event.repeat {
            return false;
        }
        if event.physical_key == PhysicalKey::Code(KeyCode::F1) {
            if self.select_viewer.is_some() {
                return true;
            }
            if let Some(egui) = self.ui.egui.as_mut() {
                egui.toggle();
            }
            self.update_select_option_panel();
            return true;
        }
        // While searching, printable keys (including remapped shortcuts)
        // belong to text editing. Only function keys remain global.
        if cfg!(windows)
            && self.select.search.is_active()
            && !search_function_key(event.physical_key)
        {
            return false;
        }
        if self.select.key_config_edit.is_none()
            && self
                .resolve_control_event(ControlInputEvent::keyboard(event))
                .scene()
                .has_shortcut(InputActionConfig::Screenshot)
        {
            self.request_manual_screenshot();
            return true;
        }
        false
    }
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
            self.input.keyboard.search = Default::default();
            self.input.keyboard.editor_owned = false;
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
        let boundary_changed = self.keyboard_boundary_changed();
        let Some(capture) = self.gamepad.as_ref() else { return };
        let (overflow, events, editor_ready) = capture.keyboard_ui.take();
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
        let previous_owner = self.input.keyboard.editor_owned;
        let mut editor_blocked = self.play_lane_value_changing();
        let mut stale = false;
        // Keep text in winit order. Raw decides whether the current step is
        // a command or editing, without comparing IDs or clocks. Pending
        // ownership lasts only through the next window queue drain.
        if !window_keys_pending() {
            self.input.keyboard.search.expire_raw();
        }
        for event in events {
            let released = event.state == ElementState::Released;
            if !released && stale {
                continue;
            }
            let searching = self.select.search.is_active();
            let listening = self.select.key_config_edit.is_some()
                || self.ui.egui.as_ref().is_some_and(|ui| ui.key_config_listening());
            if !released && searching && !listening {
                // Search owns text and editing keys. Global commands still use
                // the selected backend, never the companion WindowEvent.
                let command = self.global_keyboard_shortcut(&event);
                let allow = !(event.repeat && self.keyboard_held(&event))
                    && self.input.keyboard.search_allows_edit(event.physical_key, command);
                if let Some(edit) = self.input.keyboard.search.raw(allow) {
                    self.apply_search_edit(edit);
                }
                self.flush_search_edits(false);
                stale = !self.select.search.is_active();
                continue;
            }
            if !self.prepare_keyboard(&event, false) {
                let owns = self.play_owns_stroke(&event);
                editor_blocked |= owns && !released;
                let practice = self.practice_keyboard();
                let course = self.select.course_builder.is_some();
                let consumed = self
                    .ui
                    .egui
                    .as_mut()
                    .is_some_and(|ui| ui.raw_keyboard(&event, owns, practice, course));
                self.dispatch_keyboard(&event, false, owns, consumed, None);
            }
            let opened = !searching && self.select.search.is_active();
            // Opening search happens in the ordered raw stream. Retain
            // following presses (including an immediate Escape) and the
            // preceding commands still awaiting their window notifications.
            if opened && let Some(boundary) = &mut self.input.keyboard.boundary {
                boundary.search = true;
            }
            let pending = self.input.keyboard.search.window_pending();
            stale |= self.keyboard_boundary_changed();
            if !released
                && matches!(self.view_state(), AppViewState::Select)
                && (!stale || (listening && searching && !pending))
            {
                let _ = self.input.keyboard.search.raw(false);
                self.flush_search_edits(false);
            }
        }
        if !stale {
            self.flush_search_edits(editor_ready);
        }
        if let Some(ui) = &mut self.ui.egui {
            // Keep ownership across the next window event batch, even for
            // a complete raw make/break during a blocked redraw.
            self.input.keyboard.editor_owned = ui.editing_text()
                && defer_editor_ownership(
                    editor_blocked,
                    previous_owner,
                    ui.has_deferred_editor_events(),
                    window_keys_pending(),
                );
            ui.finish_editor_events(
                editor_ready,
                boundary_changed || editor_blocked || previous_owner || stale,
            );
        }
    }

    pub(super) fn search_text_active(&self) -> bool {
        #[cfg(windows)]
        if self.input.keyboard.search.opening() {
            return true;
        }
        self.select.search.is_active()
    }

    #[cfg(windows)]
    fn apply_search_edit(&mut self, edit: Edit) {
        if self.select.search.is_active() {
            match edit {
                Edit::Key(key, paste) => self.edit_search(&key, paste),
                Edit::Ime(ime) => self.route_ime_event(&ime),
            }
        }
    }

    #[cfg(windows)]
    fn flush_search_edits(&mut self, drained: bool) {
        while let Some(edit) = self.input.keyboard.search.ready(drained) {
            self.apply_search_edit(edit);
        }
    }

    #[cfg(windows)]
    pub(super) fn window_search_edit(&mut self, edit: Option<Edit>) {
        if let Some(edit) = self.input.keyboard.search.window(edit) {
            self.apply_search_edit(edit);
        } else if self.input.keyboard.search.window_pending()
            && let Some(c) = &self.gamepad
        {
            c.keyboard_ui.defer_editor();
        }
    }

    #[cfg(all(test, windows))]
    pub(super) fn window_search_input(&mut self, event: &Stroke, paste: Option<String>) {
        self.window_search_edit(Some(Edit::Key(event.clone(), paste)));
    }

    #[cfg(windows)]
    fn edit_search(&mut self, event: &Stroke, paste: Option<String>) {
        if event.physical_key == PhysicalKey::Code(KeyCode::Escape)
            && event.state == ElementState::Pressed
            && (event.repeat
                || self.ui.egui.as_mut().is_some_and(|ui| ui.close_on_escape(false).handled()))
        {
            self.update_select_option_panel();
            return;
        }
        if let Some(text) = paste {
            self.paste_select_search(&text);
        } else {
            self.handle_search_key(event);
        }
        self.sync_keyboard_boundary();
    }

    fn keyboard_held(&self, event: &Stroke) -> bool {
        physical_key_to_control(event.physical_key)
            .is_some_and(|key| self.input.source_held(W_KEYBOARD_DEVICE_ID, &key))
    }

    pub(super) fn prepare_keyboard(&mut self, event: &Stroke, synthetic: bool) -> bool {
        if event.state == ElementState::Released {
            self.input.release_skin_key(event.physical_key);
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
                if event.physical_key == PhysicalKey::Code(KeyCode::F1) {
                    self.cancel_key_config_edit();
                    if let Some(ui) = &mut self.ui.egui {
                        ui.cancel_key_config_listening();
                    }
                    return false;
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
        let pending = self.select_navigation_blocks_buffered_input(event.timestamp);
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
        synthetic: bool,
        play_owns_keyboard_input: bool,
        egui_consumed: bool,
        search_paste: Option<String>,
    ) {
        let practice_overlay = self.practice_keyboard();
        let has_play_context = self.has_keyboard_play();
        // GUI repeats may continue without a game hold. Never promote them
        // to a game make. Windows can flag the other Shift's first make.
        if !accept_game_repeat(event, self.keyboard_held(event)) {
            return;
        }
        if event.state == ElementState::Released {
            if self.keyboard_held(event) {
                self.route_keyboard_input(event);
            }
            return;
        }
        // Only the selected backend produces Lua edges. A companion window
        // event for raw input, a restored hold or a repeat is not a new press.
        if self.ui.focused && !synthetic && !egui_consumed && !self.keyboard_held(event) {
            self.input.record_skin_key_press(
                event.physical_key,
                event.repeat && !is_window_shift_repeat(event),
                self.window.as_deref(),
            );
        }
        if event.physical_key == PhysicalKey::Code(KeyCode::F1)
            && self.global_keyboard_shortcut(event)
        {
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
            && self.select_viewer.is_none()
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
        if !self.global_keyboard_shortcut(event) {
            self.route_keyboard_input(event);
        }
    }
}
