//! Keyboard transitions shared by registration, scene controls and gameplay.
use bmz_gameplay::input::backend::{DeviceInputEvent, DeviceTimestamp, monotonic_timestamp_ns};
use winit::{
    event::{ElementState, KeyEvent},
    keyboard::PhysicalKey,
};

#[derive(Clone, Debug)]
pub(crate) struct Stroke {
    pub physical_key: PhysicalKey,
    pub state: ElementState,
    pub repeat: bool,
    pub timestamp: DeviceTimestamp,
    pub text: Option<String>,
    pub native: bool,
}

impl Stroke {
    pub fn window(event: &KeyEvent) -> Self {
        Self {
            timestamp: DeviceTimestamp::MonotonicNs(monotonic_timestamp_ns()),
            physical_key: event.physical_key,
            state: event.state,
            repeat: event.repeat,
            text: event.text.as_ref().map(ToString::to_string),
            native: false,
        }
    }

    pub fn device(&self) -> Option<DeviceInputEvent> {
        super::winit::physical_key_to_device_input_at(
            self.physical_key,
            self.state,
            self.repeat,
            self.timestamp,
        )
    }
}

#[cfg(windows)]
mod raw {
    use super::*;
    use crate::input::shared::SharedInputBackend;
    use std::{
        collections::HashSet,
        sync::{Arc, Mutex},
    };

    const LIMIT: usize = 4096;

    #[derive(Default)]
    struct Queue {
        requested: u64,
        events: Vec<Stroke>,
        overflow: bool,
    }

    /// One consumer. Swap out the whole batch before running any UI code.
    #[derive(Default, Clone)]
    pub(crate) struct KeyboardUi(Arc<Mutex<Queue>>);

    impl KeyboardUi {
        pub fn advance(&self) {
            let mut q = self.0.lock().unwrap();
            q.requested += 1;
            // Already accepted holds still need their breaks.
            q.events.retain(|e| e.state == ElementState::Released);
        }

        pub fn take(&self) -> (bool, Vec<Stroke>) {
            let mut q = self.0.lock().unwrap();
            (std::mem::take(&mut q.overflow), std::mem::take(&mut q.events))
        }

        pub fn requested(&self) -> u64 {
            self.0.lock().unwrap().requested
        }

        fn push(&self, generation: u64, event: Stroke) {
            let mut q = self.0.lock().unwrap();
            if generation != q.requested && event.state == ElementState::Pressed {
                return;
            }
            if q.events.len() >= LIMIT {
                q.events.clear();
                q.overflow = true;
                q.requested += 1;
                return;
            }
            q.events.push(event);
        }
    }

    #[derive(Default)]
    pub(crate) struct KeyboardDelivery {
        physical: HashSet<PhysicalKey>,
        judged: HashSet<PhysicalKey>,
        input: Option<SharedInputBackend>,
        generation: u64,
    }

    impl KeyboardDelivery {
        pub fn set_route(&mut self, input: Option<&SharedInputBackend>) {
            if let Some(old) = &self.input {
                if input.is_some_and(|i| i.same_source(old)) {
                    return;
                }
                for key in self.judged.drain() {
                    if let Some(event) = crate::input::winit::physical_key_to_device_input(
                        key,
                        ElementState::Released,
                        false,
                    ) {
                        old.push_shared_event(event);
                    }
                }
            }
            self.input = input.cloned();
        }

        // Only acknowledge the request sampled BEFORE draining WM_INPUT.
        // A request racing the drain must wait for another empty OS queue.
        pub fn drained(&mut self, requested: u64) {
            self.generation = requested;
        }

        pub fn receive(
            &mut self,
            ui: &KeyboardUi,
            physical_key: PhysicalKey,
            pressed: bool,
            timestamp: DeviceTimestamp,
            foreground: bool,
        ) {
            let repeat = if pressed {
                !self.physical.insert(physical_key)
            } else {
                if !self.physical.remove(&physical_key) {
                    return;
                }
                false
            };
            let stroke = Stroke {
                physical_key,
                state: if pressed { ElementState::Pressed } else { ElementState::Released },
                repeat,
                timestamp,
                text: None,
                native: true,
            };
            if let Some(input) = &self.input
                && !repeat
                && (if pressed {
                    foreground && self.judged.insert(physical_key)
                } else {
                    self.judged.remove(&physical_key)
                })
                && let Some(event) = stroke.device()
            {
                input.push_shared_event(event);
            }
            if foreground || !pressed {
                ui.push(self.generation, stroke);
            }
        }
    }

    impl Drop for KeyboardDelivery {
        fn drop(&mut self) {
            self.set_route(None);
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use bmz_core::input::InputKind;
        use bmz_gameplay::input::backend::InputBackend;
        use winit::keyboard::KeyCode;
        const KEY: PhysicalKey = PhysicalKey::Code(KeyCode::CapsLock);
        const TIME: DeviceTimestamp = DeviceTimestamp::MonotonicNs(123);

        #[test]
        fn gameplay_is_direct_even_when_ui_stalls_and_repeats() {
            let mut delivery = KeyboardDelivery::default();
            let ui = KeyboardUi::default();
            let mut play = SharedInputBackend::default();
            delivery.set_route(Some(&play));
            delivery.receive(&ui, KEY, true, TIME, true);
            delivery.receive(&ui, KEY, true, TIME, true);
            let events = play.drain_events();
            assert_eq!(events.len(), 1);
            assert_eq!(events[0].timestamp, TIME);
            let (_, batch) = ui.take();
            assert_eq!(batch.len(), 2);
            assert!(!batch[0].repeat && batch[1].repeat);
            assert_eq!(batch[0].timestamp, TIME);
            assert_eq!(batch[0].device().unwrap().control, events[0].control);
            assert!(batch[1].device().is_none());
            ui.advance();
            assert!(play.drain_events().is_empty());
            delivery.receive(&ui, KEY, false, TIME, true);
            assert_eq!(play.drain_events()[0].kind, InputKind::Release);
            assert_eq!(ui.take().1[0].state, ElementState::Released);
        }

        #[test]
        fn queued_make_and_held_repeat_cannot_enter_next_listener() {
            let mut delivery = KeyboardDelivery::default();
            let ui = KeyboardUi::default();
            delivery.receive(&ui, KEY, true, TIME, true);
            ui.advance();
            let first = ui.requested();
            delivery.receive(&ui, PhysicalKey::Code(KeyCode::KeyA), true, TIME, true);
            ui.advance();
            delivery.drained(first);
            delivery.receive(&ui, PhysicalKey::Code(KeyCode::KeyB), true, TIME, true);
            assert!(ui.take().1.is_empty());
            delivery.drained(ui.requested());
            delivery.receive(&ui, KEY, true, TIME, true);
            delivery.receive(&ui, KEY, false, TIME, true);
            delivery.receive(&ui, KEY, true, TIME, true);
            let (_, events) = ui.take();
            assert!(events[0].repeat);
            assert_eq!(events[1].state, ElementState::Released);
            assert!(!events[2].repeat);
        }

        #[test]
        fn overflow_rejects_old_makes_and_route_change_releases_only_judged_keys() {
            let mut delivery = KeyboardDelivery::default();
            let ui = KeyboardUi::default();
            let mut play = SharedInputBackend::default();
            delivery.set_route(Some(&play));
            for _ in 0..LIMIT + 2 {
                delivery.receive(&ui, KEY, true, TIME, true);
            }
            let (overflow, events) = ui.take();
            assert!(overflow && events.is_empty());
            delivery.set_route(None);
            let events = play.drain_events();
            assert_eq!(events.len(), 2);
            assert_eq!(events[1].kind, InputKind::Release);
            delivery.set_route(Some(&play));
            delivery.receive(&ui, KEY, true, TIME, true);
            delivery.receive(&ui, KEY, false, TIME, false);
            assert!(play.drain_events().is_empty());
            delivery.receive(&ui, KEY, true, TIME, true);
            drop(delivery);
            assert_eq!(play.drain_events()[1].kind, InputKind::Release);
            assert!(KeyboardUi::default().take().1.is_empty());
        }
    }
}

#[cfg(windows)]
pub(crate) use raw::{KeyboardDelivery, KeyboardUi};
