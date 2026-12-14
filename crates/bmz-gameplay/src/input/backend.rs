use bmz_core::input::InputKind;
use std::sync::OnceLock;
use std::time::Instant;

static MONOTONIC_START: OnceLock<Instant> = OnceLock::new();

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DeviceId(pub u32);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PhysicalControl {
    KeyboardKey(String),
    GamepadButton(String),
    HidButton(u32),
    /// A MIDI note or one direction of the pitch wheel. The device ID
    /// distinguishes source ports and channels even with wildcard bindings.
    Midi(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceTimestamp {
    Unknown,
    MonotonicNs(u128),
    BackendTicks(u64),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum InputBouncePolicy {
    /// 通常の物理入力として設定済み閾値を適用する。
    #[default]
    Apply,
    /// 上位層で正規入力と確認済みのイベントを、状態追跡もせずそのまま通す。
    Bypass,
    /// Synthetic axis edge. Bypasses debounce and carries no digital rotation.
    AnalogScratch,
}

#[derive(Debug, Clone)]
pub struct DeviceInputEvent {
    pub device: DeviceId,
    pub control: PhysicalControl,
    pub kind: InputKind,
    pub timestamp: DeviceTimestamp,
    pub bounce_policy: InputBouncePolicy,
}

/// Returns a process-local monotonic timestamp in nanoseconds.
///
/// The value is only meaningful when compared with another timestamp from this
/// function; it deliberately avoids wall-clock time so input timing is not
/// affected by system clock changes.
pub fn monotonic_timestamp_ns() -> u128 {
    let start = *MONOTONIC_START.get_or_init(Instant::now);
    Instant::now().saturating_duration_since(start).as_nanos()
}

/// The Instant and input timestamp describe the very same observation, even
/// when the thread is preempted while the caller converts it to chart time.
pub fn monotonic_observation() -> (Instant, u128) {
    let start = *MONOTONIC_START.get_or_init(Instant::now);
    let now = Instant::now();
    (now, now.saturating_duration_since(start).as_nanos())
}

pub trait InputBackend: Send {
    /// A timestamped input arrival may interrupt the runtime's deadline sleep.
    fn set_waker(&mut self, _waker: Option<std::thread::Thread>) {}
    fn update(&mut self) {}
    fn drain_events(&mut self) -> Vec<DeviceInputEvent>;
}

pub trait InputEventSink {
    fn push_event(&mut self, event: DeviceInputEvent);

    fn extend_events(&mut self, events: impl IntoIterator<Item = DeviceInputEvent>) {
        for event in events {
            self.push_event(event);
        }
    }
}

#[derive(Debug, Default)]
pub struct NullInputBackend;

impl InputBackend for NullInputBackend {
    fn drain_events(&mut self) -> Vec<DeviceInputEvent> {
        Vec::new()
    }
}

#[derive(Debug, Default)]
pub struct BufferedInputBackend {
    events: Vec<DeviceInputEvent>,
}

impl BufferedInputBackend {
    pub fn push(&mut self, event: DeviceInputEvent) {
        self.push_event(event);
    }

    pub fn extend(&mut self, events: impl IntoIterator<Item = DeviceInputEvent>) {
        self.extend_events(events);
    }
}

impl InputBackend for BufferedInputBackend {
    fn drain_events(&mut self) -> Vec<DeviceInputEvent> {
        std::mem::take(&mut self.events)
    }
}

impl InputEventSink for BufferedInputBackend {
    fn push_event(&mut self, event: DeviceInputEvent) {
        self.events.push(event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buffered_backend_drains_queued_events() {
        let mut backend = BufferedInputBackend::default();
        backend.push_event(DeviceInputEvent {
            device: DeviceId(1),
            control: PhysicalControl::KeyboardKey("Z".to_string()),
            kind: InputKind::Press,
            timestamp: DeviceTimestamp::Unknown,
            bounce_policy: Default::default(),
        });

        assert_eq!(backend.drain_events().len(), 1);
        assert!(backend.drain_events().is_empty());
    }

    #[test]
    fn input_event_sink_extends_buffered_backend() {
        let mut backend = BufferedInputBackend::default();

        backend.extend_events([
            DeviceInputEvent {
                device: DeviceId(1),
                control: PhysicalControl::KeyboardKey("Z".to_string()),
                kind: InputKind::Press,
                timestamp: DeviceTimestamp::Unknown,
                bounce_policy: Default::default(),
            },
            DeviceInputEvent {
                device: DeviceId(1),
                control: PhysicalControl::KeyboardKey("Z".to_string()),
                kind: InputKind::Release,
                timestamp: DeviceTimestamp::Unknown,
                bounce_policy: Default::default(),
            },
        ]);

        assert_eq!(backend.drain_events().len(), 2);
    }
}
