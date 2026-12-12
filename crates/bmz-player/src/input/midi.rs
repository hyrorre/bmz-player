//! MIDI ports are owned by a worker. Native callbacks only decode the
//! current message and send it to the game and the independent UI queue.
use super::capture::InputRoute;
use super::shared::SharedInputBackend;
use crate::config::profile_config::{MidiInputConfig, MidiPortChoice};
use bmz_core::input::InputKind;
use bmz_gameplay::input::backend::{
    DeviceId, DeviceInputEvent, DeviceTimestamp, InputBackend, InputBouncePolicy, PhysicalControl,
    monotonic_timestamp_ns,
};
use midir::{Ignore, MidiInput, MidiInputConnection};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, mpsc};
use std::time::Duration;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct MidiStatus {
    pub ports: Vec<MidiPort>,
    pub error: Option<String>,
    pub pressed: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MidiPort {
    pub choice: MidiPortChoice,
    pub connected: bool,
}

impl MidiStatus {
    pub fn cycle_port(&self, port: &mut Option<MidiPortChoice>, delta: i32) -> bool {
        let current = port
            .as_ref()
            .and_then(|choice| self.ports.iter().position(|p| p.choice.id == choice.id));
        let next = (current.map_or(0, |n| n as i32 + 1) + delta.signum())
            .rem_euclid(self.ports.len() as i32 + 1);
        let choice = (next > 0).then(|| self.ports[next as usize - 1].choice.clone());
        if *port == choice {
            return false;
        }
        *port = choice;
        true
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Control {
    Note(u8),
    BendUp,
    BendDown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Key {
    device: DeviceId,
    control: Control,
}

impl Key {
    fn name(self) -> String {
        match self.control {
            Control::Note(n) => format!("Note{n}"),
            Control::BendUp => "PitchBend+".into(),
            Control::BendDown => "PitchBend-".into(),
        }
    }

    fn event(self, kind: InputKind, now: u128) -> DeviceInputEvent {
        DeviceInputEvent {
            device: self.device,
            control: PhysicalControl::Midi(self.name()),
            kind,
            timestamp: DeviceTimestamp::MonotonicNs(now),
            bounce_policy: InputBouncePolicy::Bypass,
        }
    }
}

#[derive(Default)]
struct State {
    config: MidiInputConfig,
    status: MidiStatus,
    revision: u64,
    ports: HashSet<u32>,
    focused: bool,
    boundary: u128,
    input: Option<SharedInputBackend>,
    ui: SharedInputBackend,
    held: HashSet<Key>,
    blocked: HashSet<Key>,
}

impl State {
    fn reset(&mut self) {
        self.boundary = monotonic_timestamp_ns();
        for key in self.held.drain() {
            if let Some(input) = &self.input {
                input.push_shared_event(key.event(InputKind::Release, self.boundary));
            }
            self.blocked.insert(key);
        }
        self.ui.discard_pending_and_release();
    }

    fn configure(&mut self, config: MidiInputConfig) {
        self.reset();
        self.ports.clear();
        self.blocked.clear();
        self.config = config;
        self.status = MidiStatus::default();
        self.revision = self.revision.wrapping_add(1);
    }

    fn route(&mut self, input: Option<&SharedInputBackend>, focused: bool) {
        if focused == self.focused
            && input.map(SharedInputBackend::generation)
                == self.input.as_ref().map(SharedInputBackend::generation)
        {
            return;
        }
        self.reset();
        self.focused = focused;
        self.input = input.cloned();
    }

    fn disconnect(&mut self, port: u32) {
        self.ports.remove(&port);
        let now = monotonic_timestamp_ns();
        self.held.retain(|key| {
            if key.device.0 >> 4 != port {
                return true;
            }
            let event = key.event(InputKind::Release, now);
            if let Some(input) = &self.input {
                input.push_shared_event(event.clone());
            }
            self.ui.push_shared_event(event);
            false
        });
        self.blocked.retain(|key| key.device.0 >> 4 != port);
    }

    fn receive(&mut self, port: u32, message: &[u8], now: u128) {
        let &[status, a @ 0..=127, b @ 0..=127] = message else { return };
        let channel = status & 0x0f;
        if !self.ports.contains(&port)
            || (self.config.channel != 0 && self.config.channel != channel + 1)
        {
            return;
        }
        let device = DeviceId((port << 4) | u32::from(channel));
        let mut send = |control, pressed| self.transition(Key { device, control }, pressed, now);
        match status & 0xf0 {
            0x80 => send(Control::Note(a), false),
            0x90 => send(Control::Note(a), b != 0),
            0xe0 => {
                let bend = (i32::from(b) << 7 | i32::from(a)) - 8192;
                // On a direct reversal release the old side before pressing the new one.
                if bend > 256 {
                    send(Control::BendDown, false);
                    send(Control::BendUp, true);
                } else if bend < -256 {
                    send(Control::BendUp, false);
                    send(Control::BendDown, true);
                } else {
                    send(Control::BendUp, false);
                    send(Control::BendDown, false);
                }
            }
            _ => {}
        }
    }

    fn transition(&mut self, key: Key, pressed: bool, now: u128) {
        if now < self.boundary {
            // A release queued just before a focus/route change can still
            // end a blocked hold, but must not affect a new route's presses.
            if !pressed {
                self.blocked.remove(&key);
            }
            return;
        }
        if pressed {
            if !self.focused {
                self.blocked.insert(key);
                return;
            }
            if self.blocked.contains(&key) || !self.held.insert(key) {
                return;
            }
        } else {
            self.blocked.remove(&key);
            if !self.held.remove(&key) {
                return;
            }
        }
        let event = key.event(if pressed { InputKind::Press } else { InputKind::Release }, now);
        if let Some(input) = &self.input {
            input.push_shared_event(event.clone());
        }
        self.ui.push_shared_event(event);
    }
}

type Shared = Arc<Mutex<State>>;

fn lock(shared: &Shared) -> MutexGuard<'_, State> {
    shared.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Default)]
pub(crate) struct MidiCapture {
    shared: Shared,
    worker: Option<mpsc::Sender<()>>,
    configured: MidiInputConfig,
}

impl MidiCapture {
    pub fn configure(&mut self, config: &MidiInputConfig) {
        if &self.configured == config {
            return;
        }
        self.configured.clone_from(config);
        self.reconnect();
    }

    pub fn reconnect(&mut self) {
        lock(&self.shared).configure(self.configured.clone());
        if let Some(tx) = &self.worker
            && tx.send(()).is_ok()
        {
            return;
        }
        if !self.configured.enabled {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let shared = self.shared.clone();
        match std::thread::Builder::new().name("bmz-midi".into()).spawn(move || worker(shared, rx))
        {
            Ok(_) => self.worker = Some(tx),
            Err(err) => lock(&self.shared).status.error = Some(err.to_string()),
        }
    }

    pub fn set_focused(&self, focused: bool) {
        let mut state = lock(&self.shared);
        if state.focused != focused {
            state.reset();
            state.focused = focused;
        }
    }

    pub fn set_route(&self, route: Option<&InputRoute>, focused: bool) {
        lock(&self.shared).route(route.map(|r| &r.input), focused);
    }

    pub fn poll(&self) -> Vec<DeviceInputEvent> {
        if self.worker.is_none() {
            return Vec::new();
        }
        let mut ui = lock(&self.shared).ui.clone();
        ui.drain_events()
    }

    pub fn status(&self) -> MidiStatus {
        let (mut status, held) = {
            let state = lock(&self.shared);
            (state.status.clone(), state.held.iter().copied().collect::<Vec<_>>())
        };
        status.pressed = held
            .into_iter()
            .map(|key| format!("Ch{} {}", (key.device.0 & 15) + 1, key.name()))
            .collect();
        status.pressed.sort_unstable();
        status
    }
}

impl Drop for MidiCapture {
    fn drop(&mut self) {
        if self.worker.is_some() {
            lock(&self.shared).configure(MidiInputConfig::default());
        }
    }
}

struct Connection {
    serial: u32,
    _stream: MidiInputConnection<()>,
}

fn worker(shared: Shared, rx: mpsc::Receiver<()>) {
    let mut connections = HashMap::<String, Connection>::new();
    let mut revision = 0;
    let mut serial = 0x0800_0000;
    loop {
        let (config, current) = {
            let state = lock(&shared);
            (state.config.clone(), state.revision)
        };
        if revision != current {
            // Never close a driver while holding the callback mutex.
            connections.clear();
            revision = current;
        }
        if !config.enabled {
            if rx.recv().is_err() {
                break;
            }
            continue;
        }
        let mut status = MidiStatus::default();
        let mut keep = HashSet::new();
        match MidiInput::new("BMZ MIDI inputs") {
            Err(e) => status.error = Some(e.to_string()),
            Ok(input) => {
                for port in input.ports() {
                    let id = port.id();
                    let Ok(name) = input.port_name(&port) else { continue };
                    if config.port.as_ref().is_none_or(|selected| selected.id == id) {
                        keep.insert(id.clone());
                        if !connections.contains_key(&id) {
                            serial = (serial + 1) & 0x0fff_ffff | 0x0800_0000;
                            match connect(&shared, &port, serial) {
                                Ok(connection) => {
                                    let mut state = lock(&shared);
                                    if state.revision == revision {
                                        state.ports.insert(serial);
                                        connections.insert(id.clone(), connection);
                                    }
                                }
                                Err(error) => status.error = Some(format!("{name}: {error}")),
                            }
                        }
                    }
                    let connected = connections.contains_key(&id);
                    status.ports.push(MidiPort { choice: MidiPortChoice { id, name }, connected });
                }
            }
        }
        connections.retain(|id, connection| {
            if keep.contains(id) {
                return true;
            }
            lock(&shared).disconnect(connection.serial);
            false
        });
        {
            let mut state = lock(&shared);
            if state.revision == revision {
                state.status = status;
            }
        }
        if let Err(mpsc::RecvTimeoutError::Disconnected) = rx.recv_timeout(Duration::from_secs(2)) {
            break;
        }
    }
}

fn connect(
    shared: &Shared,
    port: &midir::MidiInputPort,
    serial: u32,
) -> Result<Connection, String> {
    let mut input = MidiInput::new("BMZ").map_err(|e| e.to_string())?;
    input.ignore(Ignore::All);
    let shared = shared.clone();
    let stream = input
        .connect(
            port,
            "BMZ input",
            move |_, message, _| {
                // midir's timestamp origin is backend-specific. Capture the same clock
                // as keyboard/gamepad before contending on the route lock.
                let now = monotonic_timestamp_ns();
                lock(&shared).receive(serial, message, now);
            },
            (),
        )
        .map_err(|e| e.to_string())?;
    Ok(Connection { serial, _stream: stream })
}

#[cfg(test)]
mod tests;
