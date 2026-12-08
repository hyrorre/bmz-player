use std::collections::HashSet;

use bmz_core::input::InputKind;
use bmz_gameplay::input::backend::{
    DeviceId, DeviceInputEvent, DeviceTimestamp, PhysicalControl, monotonic_timestamp_ns,
};
use bmz_gameplay::input::bounce::{InputBounceConfig, InputBounceFilter};
use winit::event::{ElementState, KeyEvent};
use winit::keyboard::PhysicalKey;

use crate::config::profile_config::InputActionConfig;
use crate::input::gamepad::GamepadPressedButton;
use crate::input::winit::{
    W_KEYBOARD_DEVICE_ID, physical_key_to_control, physical_key_to_device_input,
};

/// keyboard/gamepadに依存しないapp controlの押下・解放イベント。
#[derive(Debug, Clone)]
pub(super) struct ControlInputEvent {
    pub(super) device: DeviceId,
    pub(super) physical: Option<PhysicalControl>,
    pub(super) pressed: bool,
    pub(super) repeat: bool,
    pub(super) timestamp: DeviceTimestamp,
    pub(super) synthesized_analog_axis: bool,
}

impl ControlInputEvent {
    pub(super) fn keyboard(event: &KeyEvent) -> Self {
        Self::keyboard_parts(event.physical_key, event.state, event.repeat)
    }

    pub(super) fn keyboard_parts(
        physical_key: PhysicalKey,
        state: ElementState,
        repeat: bool,
    ) -> Self {
        Self {
            device: W_KEYBOARD_DEVICE_ID,
            physical: physical_key_to_control(physical_key),
            pressed: state == ElementState::Pressed,
            repeat,
            timestamp: DeviceTimestamp::MonotonicNs(monotonic_timestamp_ns()),
            synthesized_analog_axis: false,
        }
    }

    pub(super) fn gamepad(device: DeviceId, name: &str, pressed: bool) -> Self {
        Self {
            device,
            physical: Some(PhysicalControl::GamepadButton(name.to_string())),
            pressed,
            repeat: false,
            timestamp: DeviceTimestamp::MonotonicNs(monotonic_timestamp_ns()),
            synthesized_analog_axis: false,
        }
    }

    pub(super) fn gamepad_button(event: &crate::input::gamepad::GamepadButtonEvent) -> Self {
        Self {
            synthesized_analog_axis: event.synthesized_analog_axis,
            timestamp: event.timestamp,
            ..Self::gamepad(event.device_id, &event.name, event.pressed)
        }
    }

    fn device_input(&self) -> Option<DeviceInputEvent> {
        if self.repeat {
            return None;
        }
        Some(DeviceInputEvent {
            device: self.device,
            control: self.physical.clone()?,
            kind: if self.pressed { InputKind::Press } else { InputKind::Release },
            timestamp: self.timestamp,
            bounce_policy: Default::default(),
        })
    }
}

/// app全体で共有する押下集合とkeyboard bounce状態。
#[derive(Default)]
pub(super) struct AppInputRuntime {
    pub(super) skin_keyboard_presses: [u64; 4],
    pub(super) skin_mouse_buttons: u8,
    pub(super) skin_mouse_presses: u8,
    /// Last reported position also remains available outside hit-testable skin content.
    pub(super) skin_pointer_position: Option<winit::dpi::PhysicalPosition<f64>>,
    pub(super) start_held: bool,
    pub(super) select_held: bool,
    pub(super) select_e_action_holds: HashSet<InputActionConfig>,
    /// 押下中の物理入力 (入力元ごと)。同名ボタンでもデバイスが違えば別の入力として扱う。
    pub(super) pressed_play_inputs: HashSet<(DeviceId, PhysicalControl)>,
    select_navigation_holds: HashSet<(DeviceId, PhysicalControl)>,
    /// 最新の論理スロット割り当て。gamepad poll ごとに更新し、入力の解決に使う。
    pub(super) gamepad_slots: crate::input::gamepad::GamepadSlotMap,
    raw_input_pressed_keys: HashSet<PhysicalKey>,
    window_input_pressed_keys: HashSet<PhysicalKey>,
    app_bounce_filter: InputBounceFilter,
    raw_bounce_filter: InputBounceFilter,
    discard_gamepad_output_until_resynced: bool,
}

pub(super) struct InputReleaseBatch {
    pub(super) raw_keyboard: Vec<DeviceInputEvent>,
    pub(super) window_keyboard: Vec<DeviceInputEvent>,
}

impl AppInputRuntime {
    /// libGDX marks a key just pressed only on the OS press, never on its auto-repeat.
    /// The OS flag is used because keys held across Select navigation leave the press set.
    pub(super) fn record_skin_key_press(&mut self, key: PhysicalKey, repeat: bool) {
        if !repeat
            && let Some(PhysicalControl::KeyboardKey(name)) = physical_key_to_control(key)
            && let Some(code) = bmz_skin::gdx_keycode_for_bmz_key(&name)
        {
            self.skin_keyboard_presses[code as usize / 64] |= 1 << (code % 64);
        }
    }

    pub(super) fn record_skin_mouse(&mut self, button: winit::event::MouseButton, pressed: bool) {
        use winit::event::MouseButton;
        let bit = match button {
            MouseButton::Left => 1,
            MouseButton::Right => 2,
            MouseButton::Middle => 4,
            MouseButton::Back => 8,
            MouseButton::Forward => 16,
            MouseButton::Other(_) => return,
        };
        if pressed {
            self.skin_mouse_presses |= bit & !self.skin_mouse_buttons;
            self.skin_mouse_buttons |= bit;
        } else {
            self.skin_mouse_buttons &= !bit;
        }
    }

    pub(super) fn clear_skin_press_edges(&mut self) {
        self.skin_keyboard_presses = [0; 4];
        self.skin_mouse_presses = 0;
    }
    /// 押下中の物理入力 (入力元ごと)。
    pub(super) fn pressed_sources(&self) -> impl Iterator<Item = (DeviceId, &PhysicalControl)> {
        self.pressed_play_inputs.iter().map(|(device, control)| (*device, control))
    }

    /// キーボードのキーを押しているか。コントローラーの同名ボタンは含めない。
    /// 起動時の 1P / 2P 割り当てで初期化する。最初の入力から割り当てどおりに解決する。
    pub(super) fn with_gamepad_slots(gamepad_slots: crate::input::gamepad::GamepadSlotMap) -> Self {
        Self { gamepad_slots, ..Self::default() }
    }

    pub(super) fn keyboard_key_held(&self, name: &str) -> bool {
        self.pressed_play_inputs
            .iter()
            .any(|(_, control)| matches!(control, PhysicalControl::KeyboardKey(key) if key == name))
    }

    /// 押下中のキーボードのキー名。スキンの libGDX キー状態に使う。
    pub(super) fn pressed_keyboard_keys(&self) -> impl Iterator<Item = &str> {
        self.pressed_play_inputs.iter().filter_map(|(_, control)| match control {
            PhysicalControl::KeyboardKey(key) => Some(key.as_str()),
            _ => None,
        })
    }

    /// この入力元が押下中か。
    pub(super) fn source_held(&self, device: DeviceId, control: &PhysicalControl) -> bool {
        let source = (device, control.clone());
        self.pressed_play_inputs.contains(&source) || self.select_navigation_holds.contains(&source)
    }
    /// Windows may mark the other Shift's first Press as a repeat because
    /// both keys share VK_SHIFT. Only an already held physical key can repeat.
    pub(super) fn keyboard_repeat(&self, key: PhysicalKey, repeat: bool) -> bool {
        repeat
            && physical_key_to_control(key).is_some_and(|control| {
                self.pressed_play_inputs.contains(&(W_KEYBOARD_DEVICE_ID, control))
            })
    }

    pub(super) fn reconcile_keyboard_releases(
        &mut self,
        released_keys: &[PhysicalKey],
    ) -> InputReleaseBatch {
        let mut releases =
            InputReleaseBatch { raw_keyboard: Vec::new(), window_keyboard: Vec::new() };
        for &key in released_keys {
            self.track_control(&ControlInputEvent::keyboard_parts(
                key,
                ElementState::Released,
                false,
            ));
            if self.raw_input_pressed_keys.remove(&key)
                && let Some(event) =
                    physical_key_to_device_input(key, ElementState::Released, false)
            {
                releases.raw_keyboard.push(event);
            }
            if self.window_input_pressed_keys.remove(&key)
                && let Some(event) =
                    physical_key_to_device_input(key, ElementState::Released, false)
            {
                releases.window_keyboard.push(event);
            }
        }
        releases
    }

    pub(super) fn track_control(&mut self, event: &ControlInputEvent) {
        if let Some(physical) = event.physical.as_ref() {
            let input = (event.device, physical.clone());
            if event.pressed {
                self.pressed_play_inputs.insert(input);
            } else {
                self.pressed_play_inputs.remove(&input);
                self.select_navigation_holds.remove(&input);
            }
        }
    }

    pub(super) fn suppress_select_navigation_holds(&mut self) {
        self.select_navigation_holds.extend(self.pressed_play_inputs.drain());
    }

    pub(super) fn has_select_navigation_holds(&self) -> bool {
        !self.select_navigation_holds.is_empty()
    }

    pub(super) fn navigation_held_sources(
        &self,
    ) -> impl Iterator<Item = (DeviceId, &PhysicalControl)> {
        self.select_navigation_holds.iter().map(|(device, control)| (*device, control))
    }

    /// Some consumes the event and reports whether it was a fresh press.
    pub(super) fn track_select_navigation_control(
        &mut self,
        event: &ControlInputEvent,
        blocked: bool,
        bounce_config: InputBounceConfig,
    ) -> Option<bool> {
        let Some(physical) = &event.physical else { return blocked.then_some(false) };
        let source = (event.device, physical.clone());
        if !blocked && !self.select_navigation_holds.contains(&source) {
            return None;
        }
        let fresh_press = if event.pressed {
            self.select_navigation_holds.insert(source) && !event.repeat
        } else {
            self.track_control(event);
            false
        };
        // The normal input route still needs to see these state transitions on the next press.
        let accepted = event
            .device_input()
            .is_some_and(|event| self.accept_app_event(bounce_config, event).is_some());
        Some(fresh_press && accepted)
    }

    pub(super) fn replace_gamepad_pressed_controls(
        &mut self,
        pressed_buttons: &[GamepadPressedButton],
    ) {
        self.pressed_play_inputs
            .retain(|(_, control)| matches!(control, PhysicalControl::KeyboardKey(_)));
        for button in pressed_buttons {
            self.pressed_play_inputs
                .insert((button.device_id, PhysicalControl::GamepadButton(button.name.clone())));
        }
        self.select_navigation_holds.retain(|source| {
            matches!(source.1, PhysicalControl::KeyboardKey(_))
                || self.pressed_play_inputs.remove(source)
        });
    }

    pub(super) fn select_e_action_held(&self) -> bool {
        !self.select_e_action_holds.is_empty()
    }

    pub(super) fn accept_app_event(
        &mut self,
        config: InputBounceConfig,
        event: DeviceInputEvent,
    ) -> Option<DeviceInputEvent> {
        self.app_bounce_filter.set_config(config);
        self.app_bounce_filter.accept(event)
    }

    /// UI がゲーム入力をブロックしていても、受理済みキーのReleaseは通す。
    /// バウンスとして抑制したPressは押下集合へ追加しない。
    pub(super) fn raw_keyboard_transition(
        &mut self,
        config: InputBounceConfig,
        physical_key: PhysicalKey,
        state: ElementState,
        gameplay_blocked: bool,
    ) -> Option<DeviceInputEvent> {
        let tracked = self.raw_input_pressed_keys.contains(&physical_key);
        if matches!(state, ElementState::Pressed) && (gameplay_blocked || tracked) {
            return None;
        }
        if matches!(state, ElementState::Released) && !tracked {
            return None;
        }
        let event = physical_key_to_device_input(physical_key, state, false)?;
        self.raw_bounce_filter.set_config(config);
        let event = self.raw_bounce_filter.accept(event)?;
        match state {
            ElementState::Pressed => {
                self.raw_input_pressed_keys.insert(physical_key);
            }
            ElementState::Released => {
                self.raw_input_pressed_keys.remove(&physical_key);
            }
        }
        Some(event)
    }

    pub(super) fn discard_raw_keyboard_transition(
        &mut self,
        physical_key: PhysicalKey,
        state: ElementState,
    ) {
        if state == ElementState::Released {
            self.raw_input_pressed_keys.remove(&physical_key);
        }
        self.raw_bounce_filter.clear();
    }

    pub(super) fn track_window_keyboard(
        &mut self,
        physical_key: PhysicalKey,
        state: ElementState,
        repeat: bool,
        gameplay_enabled: bool,
        has_play_context: bool,
    ) {
        if !gameplay_enabled || repeat {
            return;
        }
        match state {
            ElementState::Pressed if has_play_context => {
                self.window_input_pressed_keys.insert(physical_key);
            }
            ElementState::Released => {
                self.window_input_pressed_keys.remove(&physical_key);
            }
            ElementState::Pressed => {}
        }
    }

    pub(super) fn handle_focus_lost(&mut self) -> InputReleaseBatch {
        self.clear_skin_press_edges();
        self.skin_mouse_buttons = 0;
        self.discard_gamepad_output_until_resynced = true;
        self.pressed_play_inputs.clear();
        self.select_navigation_holds.clear();
        self.release_keyboard_inputs()
    }

    pub(super) fn release_keyboard_inputs(&mut self) -> InputReleaseBatch {
        InputReleaseBatch {
            raw_keyboard: self.take_raw_keyboard_releases(),
            window_keyboard: self.take_window_keyboard_releases(),
        }
    }

    pub(super) fn should_discard_gamepad_output(&mut self, focused: bool) -> bool {
        if !focused {
            return true;
        }
        std::mem::take(&mut self.discard_gamepad_output_until_resynced)
    }

    fn take_raw_keyboard_releases(&mut self) -> Vec<DeviceInputEvent> {
        let releases = release_events(&mut self.raw_input_pressed_keys);
        self.raw_bounce_filter.clear();
        releases
    }

    fn take_window_keyboard_releases(&mut self) -> Vec<DeviceInputEvent> {
        let releases = release_events(&mut self.window_input_pressed_keys);
        self.app_bounce_filter.clear();
        releases
    }
}

pub(super) fn should_route_gamepad_event_while_discarding(pressed: bool) -> bool {
    !pressed
}

fn release_events(pressed_keys: &mut HashSet<PhysicalKey>) -> Vec<DeviceInputEvent> {
    std::mem::take(pressed_keys)
        .into_iter()
        .filter_map(|physical_key| {
            physical_key_to_device_input(physical_key, ElementState::Released, false)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use bmz_core::input::InputKind;
    use bmz_gameplay::input::backend::DeviceTimestamp;
    use winit::keyboard::KeyCode;

    use super::*;

    #[test]
    fn skin_edges_survive_release_until_frame_end_and_clear_on_focus_loss() {
        use winit::event::MouseButton;
        let mut input = AppInputRuntime::default();
        input.record_skin_key_press(PhysicalKey::Code(KeyCode::ArrowLeft), false);
        for button in
            [MouseButton::Left, MouseButton::Middle, MouseButton::Back, MouseButton::Forward]
        {
            input.record_skin_mouse(button, true);
            input.record_skin_mouse(button, false);
        }
        input.record_skin_mouse(MouseButton::Right, true);
        assert_eq!(input.skin_mouse_presses, 31);
        assert_eq!(input.skin_mouse_buttons, 2);
        assert!(bmz_skin::lua_keyboard_pressed(&input.skin_keyboard_presses, 21));
        input.clear_skin_press_edges();
        input.record_skin_mouse(MouseButton::Right, true);
        assert_eq!(input.skin_mouse_presses, 0);
        assert_eq!(input.skin_mouse_buttons, 2);
        assert_eq!(input.skin_keyboard_presses, [0; 4]);
        input.record_skin_mouse(MouseButton::Left, true);
        input.handle_focus_lost();
        assert_eq!((input.skin_mouse_buttons, input.skin_mouse_presses), (0, 0));
    }

    #[test]
    fn skin_key_edges_ignore_auto_repeat_while_a_select_navigation_key_is_held() {
        let key = PhysicalKey::Code(KeyCode::Enter);
        let enter = bmz_skin::gdx_keycode_for_bmz_key("Enter").unwrap();
        let mut input = AppInputRuntime::default();
        input.track_control(&ControlInputEvent::keyboard_parts(key, ElementState::Pressed, false));
        input.record_skin_key_press(key, false);
        assert!(bmz_skin::lua_keyboard_pressed(&input.skin_keyboard_presses, enter));
        input.clear_skin_press_edges();
        // Opening a folder moves the held key out of the play press set.
        input.suppress_select_navigation_holds();
        for _ in 0..3 {
            input.record_skin_key_press(key, true);
            assert_eq!(input.skin_keyboard_presses, [0; 4]);
            input.clear_skin_press_edges();
        }
        input.track_control(&ControlInputEvent::keyboard_parts(key, ElementState::Released, false));
        input.record_skin_key_press(key, false);
        assert!(bmz_skin::lua_keyboard_pressed(&input.skin_keyboard_presses, enter));
    }

    fn gamepad_button(
        device_id: DeviceId,
        name: &str,
        pressed: bool,
        timestamp_ns: u128,
    ) -> crate::input::gamepad::GamepadButtonEvent {
        crate::input::gamepad::GamepadButtonEvent {
            name: name.to_string(),
            device_id,
            pressed,
            timestamp: DeviceTimestamp::MonotonicNs(timestamp_ns),
            synthesized_analog_axis: false,
        }
    }

    fn held_named(runtime: &AppInputRuntime, name: &str) -> bool {
        runtime.pressed_play_inputs.iter().any(|(_, control)| match control {
            PhysicalControl::KeyboardKey(key) | PhysicalControl::GamepadButton(key) => key == name,
            _ => false,
        })
    }

    fn track_and_filter_gamepad(
        runtime: &mut AppInputRuntime,
        config: InputBounceConfig,
        event: &crate::input::gamepad::GamepadButtonEvent,
    ) -> Option<DeviceInputEvent> {
        runtime.track_control(&ControlInputEvent::gamepad(
            event.device_id,
            &event.name,
            event.pressed,
        ));
        runtime.accept_app_event(config, crate::input::gamepad::to_device_input_event(event))
    }

    #[test]
    fn both_shifts_survive_repeat_marked_press_and_other_key_input() {
        for (first, second) in
            [(KeyCode::ShiftLeft, KeyCode::ShiftRight), (KeyCode::ShiftRight, KeyCode::ShiftLeft)]
        {
            let mut runtime = AppInputRuntime::default();
            let first = PhysicalKey::Code(first);
            let second = PhysicalKey::Code(second);
            runtime.track_control(&ControlInputEvent::keyboard_parts(
                first,
                ElementState::Pressed,
                false,
            ));
            assert!(!runtime.keyboard_repeat(second, true));
            runtime.track_control(&ControlInputEvent::keyboard_parts(
                second,
                ElementState::Pressed,
                true,
            ));
            runtime.track_control(&ControlInputEvent::keyboard_parts(
                PhysicalKey::Code(KeyCode::KeyD),
                ElementState::Pressed,
                false,
            ));
            assert!(held_named(&runtime, "LShift"));
            assert!(held_named(&runtime, "RShift"));
            assert!(runtime.keyboard_repeat(first, true));
            assert!(runtime.keyboard_repeat(second, true));
        }
    }

    #[test]
    fn missing_shift_release_is_repaired_once_without_releasing_other_inputs() {
        for key in [KeyCode::ShiftLeft, KeyCode::ShiftRight] {
            let mut runtime = AppInputRuntime::default();
            let key = PhysicalKey::Code(key);
            let other = PhysicalKey::Code(KeyCode::KeyZ);
            for held in [key, other] {
                runtime.track_control(&ControlInputEvent::keyboard_parts(
                    held,
                    ElementState::Pressed,
                    false,
                ));
                runtime.track_window_keyboard(held, ElementState::Pressed, false, true, true);
            }
            runtime.track_control(&ControlInputEvent::gamepad(DeviceId(2), "Button9", true));
            let release = runtime.reconcile_keyboard_releases(&[key]);
            assert_eq!(release.window_keyboard.len(), 1);
            assert_eq!(release.window_keyboard[0].kind, InputKind::Release);
            assert!(runtime.reconcile_keyboard_releases(&[key]).window_keyboard.is_empty());
            assert!(held_named(&runtime, "Z"));
            assert!(held_named(&runtime, "Button9"));
            assert_eq!(runtime.pressed_play_inputs.len(), 2);
            assert_eq!(runtime.release_keyboard_inputs().window_keyboard.len(), 1);
        }
    }

    #[test]
    fn tracks_control_press_and_release_in_shared_state() {
        let mut runtime = AppInputRuntime::default();
        let gamepad = ControlInputEvent::gamepad(DeviceId(2), "ButtonSouth", true);
        runtime.track_control(&gamepad);
        assert!(held_named(&runtime, "ButtonSouth"));
        assert!(
            runtime.pressed_play_inputs.contains(&(
                DeviceId(2),
                PhysicalControl::GamepadButton("ButtonSouth".to_string())
            ))
        );

        let released = ControlInputEvent::gamepad(DeviceId(2), "ButtonSouth", false);
        runtime.track_control(&released);
        assert!(!held_named(&runtime, "ButtonSouth"));
        assert!(runtime.pressed_play_inputs.is_empty());
    }

    #[test]
    fn navigation_discards_held_keys_and_gamepad_buttons_until_released() {
        let mut runtime = AppInputRuntime::default();
        let track = |runtime: &mut AppInputRuntime, event: &ControlInputEvent, blocked| {
            runtime.track_select_navigation_control(event, blocked, InputBounceConfig::default())
        };
        let keyboard = |key, state, repeat| {
            ControlInputEvent::keyboard_parts(PhysicalKey::Code(key), state, repeat)
        };
        let escape = keyboard(KeyCode::Escape, ElementState::Pressed, false);
        let escape_up = keyboard(KeyCode::Escape, ElementState::Released, false);
        runtime.track_control(&escape);
        runtime.suppress_select_navigation_holds();
        assert_eq!(track(&mut runtime, &escape, true), Some(false));
        assert!(!runtime.keyboard_key_held("Escape"));
        assert_eq!(track(&mut runtime, &escape_up, true), Some(false));
        assert_eq!(track(&mut runtime, &escape, true), Some(true));

        let down = keyboard(KeyCode::ArrowDown, ElementState::Pressed, false);
        let down_repeat = keyboard(KeyCode::ArrowDown, ElementState::Pressed, true);
        assert_eq!(track(&mut runtime, &down, true), Some(true));
        assert_eq!(track(&mut runtime, &down_repeat, false), Some(false));
        assert_eq!(track(&mut runtime, &escape, false), Some(false));
        assert_eq!(runtime.pressed_keyboard_keys().count(), 0);
        let down_up = keyboard(KeyCode::ArrowDown, ElementState::Released, false);
        assert_eq!(track(&mut runtime, &down_up, false), Some(false));
        assert_eq!(track(&mut runtime, &down, false), None);

        let device_id = DeviceId(16);
        let press = ControlInputEvent::gamepad(device_id, "Button1", true);
        assert_eq!(track(&mut runtime, &press, true), Some(true));
        runtime.replace_gamepad_pressed_controls(&[GamepadPressedButton {
            device_id,
            name: "Button1".into(),
        }]);
        assert_eq!(runtime.pressed_sources().count(), 0);
        assert_eq!(track(&mut runtime, &press, false), Some(false));
        runtime.replace_gamepad_pressed_controls(&[]);
        assert_eq!(track(&mut runtime, &press, false), None);
    }

    #[test]
    fn navigation_release_rearms_the_bounce_filter_for_the_next_press() {
        let bounce =
            InputBounceConfig { keyboard_threshold_us: 5_000, controller_threshold_us: 5_000 };
        let enter = ControlInputEvent::keyboard_parts(
            PhysicalKey::Code(KeyCode::Enter),
            ElementState::Pressed,
            false,
        );
        let button = ControlInputEvent::gamepad(DeviceId(16), "Button1", true);
        for (mut press, navigating) in [(enter, false), (button, true)] {
            let mut runtime = AppInputRuntime::default();
            press.timestamp = DeviceTimestamp::MonotonicNs(1_000_000);
            runtime.track_control(&press);
            assert!(runtime.accept_app_event(bounce, press.device_input().unwrap()).is_some());
            runtime.suppress_select_navigation_holds();

            let release = ControlInputEvent {
                pressed: false,
                timestamp: DeviceTimestamp::MonotonicNs(20_000_000),
                ..press.clone()
            };
            assert_eq!(
                runtime.track_select_navigation_control(&release, navigating, bounce),
                Some(false)
            );
            press.timestamp = DeviceTimestamp::MonotonicNs(21_000_000);
            assert!(runtime.accept_app_event(bounce, press.device_input().unwrap()).is_none());
            press.timestamp = DeviceTimestamp::MonotonicNs(30_000_000);
            assert!(runtime.accept_app_event(bounce, press.device_input().unwrap()).is_some());
        }
    }

    #[test]
    fn physical_gamepad_hold_survives_suppressed_bounce_press() {
        let config =
            InputBounceConfig { keyboard_threshold_us: 0, controller_threshold_us: 17_000 };
        for control in ["Button9", "Button10"] {
            let mut runtime = AppInputRuntime::default();
            let device = DeviceId(2);
            let sequence = [
                gamepad_button(device, control, true, 0),
                gamepad_button(device, control, false, 1_000_000),
                gamepad_button(device, control, true, 2_000_000),
            ];
            let accepted_press_count = sequence
                .iter()
                .filter_map(|event| track_and_filter_gamepad(&mut runtime, config, event))
                .filter(|event| event.kind == InputKind::Press)
                .count();

            assert_eq!(accepted_press_count, 1, "{control}の再Pressは単発操作へ渡さない");
            assert!(held_named(&runtime, control));
            assert!(
                runtime
                    .pressed_play_inputs
                    .contains(&(device, PhysicalControl::GamepadButton(control.to_string())))
            );
        }
    }

    #[test]
    fn releasing_one_gamepad_keeps_same_named_button_held_by_another() {
        let mut runtime = AppInputRuntime::default();
        runtime.track_control(&ControlInputEvent::gamepad(DeviceId(2), "Button9", true));
        runtime.track_control(&ControlInputEvent::gamepad(DeviceId(3), "Button9", true));

        runtime.track_control(&ControlInputEvent::gamepad(DeviceId(2), "Button9", false));

        assert!(held_named(&runtime, "Button9"));
        assert!(
            runtime
                .pressed_play_inputs
                .contains(&(DeviceId(3), PhysicalControl::GamepadButton("Button9".to_string())))
        );
    }

    #[test]
    fn gamepad_snapshot_resync_preserves_keyboard_and_replaces_gamepad_state() {
        let mut runtime = AppInputRuntime::default();
        runtime.track_control(&ControlInputEvent::keyboard_parts(
            PhysicalKey::Code(KeyCode::KeyQ),
            ElementState::Pressed,
            false,
        ));
        runtime.track_control(&ControlInputEvent::gamepad(DeviceId(2), "Button9", true));

        runtime.replace_gamepad_pressed_controls(&[GamepadPressedButton {
            name: "Button10".to_string(),
            device_id: DeviceId(3),
        }]);

        assert!(held_named(&runtime, "Q"));
        assert!(!held_named(&runtime, "Button9"));
        assert!(held_named(&runtime, "Button10"));
        assert!(
            runtime
                .pressed_play_inputs
                .contains(&(DeviceId(3), PhysicalControl::GamepadButton("Button10".to_string())))
        );
    }

    #[test]
    fn raw_input_blocking_drops_new_presses_but_keeps_tracked_release() {
        let key = PhysicalKey::Code(KeyCode::KeyZ);
        let mut runtime = AppInputRuntime::default();

        let press = runtime
            .raw_keyboard_transition(
                InputBounceConfig::default(),
                key,
                ElementState::Pressed,
                false,
            )
            .unwrap();
        assert_eq!(press.kind, InputKind::Press);
        assert!(
            runtime
                .raw_keyboard_transition(
                    InputBounceConfig::default(),
                    key,
                    ElementState::Pressed,
                    true,
                )
                .is_none()
        );
        let release = runtime
            .raw_keyboard_transition(
                InputBounceConfig::default(),
                key,
                ElementState::Released,
                true,
            )
            .unwrap();
        assert_eq!(release.kind, InputKind::Release);
        assert!(runtime.raw_input_pressed_keys.is_empty());
    }

    #[test]
    fn bounced_raw_press_does_not_restore_pressed_state() {
        let key = PhysicalKey::Code(KeyCode::KeyZ);
        let config =
            InputBounceConfig { keyboard_threshold_us: 1_000_000, controller_threshold_us: 0 };
        let mut runtime = AppInputRuntime::default();

        assert!(
            runtime.raw_keyboard_transition(config, key, ElementState::Pressed, false).is_some()
        );
        assert!(
            runtime.raw_keyboard_transition(config, key, ElementState::Released, false).is_some()
        );
        assert!(
            runtime.raw_keyboard_transition(config, key, ElementState::Pressed, false).is_none()
        );
        assert!(runtime.raw_input_pressed_keys.is_empty());
        assert!(
            runtime.raw_keyboard_transition(config, key, ElementState::Released, false).is_none()
        );
    }

    #[test]
    fn focus_loss_releases_keyboard_state_and_resyncs_gamepad_once() {
        let raw_key = PhysicalKey::Code(KeyCode::KeyZ);
        let window_key = PhysicalKey::Code(KeyCode::KeyX);
        let mut runtime = AppInputRuntime::default();
        runtime
            .raw_keyboard_transition(
                InputBounceConfig::default(),
                raw_key,
                ElementState::Pressed,
                false,
            )
            .unwrap();
        runtime.track_window_keyboard(window_key, ElementState::Pressed, false, true, true);
        runtime.track_control(&ControlInputEvent::gamepad(DeviceId(2), "Button9", true));

        let releases = runtime.handle_focus_lost();

        assert_eq!(releases.raw_keyboard.len(), 1);
        assert_eq!(releases.raw_keyboard[0].kind, InputKind::Release);
        assert_eq!(releases.window_keyboard.len(), 1);
        assert_eq!(releases.window_keyboard[0].kind, InputKind::Release);
        assert!(runtime.should_discard_gamepad_output(false));
        assert!(runtime.should_discard_gamepad_output(true));
        assert!(!runtime.should_discard_gamepad_output(true));
        assert!(!should_route_gamepad_event_while_discarding(true));
        assert!(should_route_gamepad_event_while_discarding(false));

        runtime.replace_gamepad_pressed_controls(&[GamepadPressedButton {
            name: "Button9".to_string(),
            device_id: DeviceId(2),
        }]);
        assert!(held_named(&runtime, "Button9"));
        assert!(
            runtime
                .pressed_play_inputs
                .contains(&(DeviceId(2), PhysicalControl::GamepadButton("Button9".to_string())))
        );
    }
}
