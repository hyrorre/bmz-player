//! OS input is acquired here, before any window/render work. The UI consumes a
//! bounded copy for menus; gameplay receives timestamped events directly.
use super::{gamepad::*, rawinput::RawInputBridge, shared::SharedInputBackend};
use crate::config::app_config::GamepadBackendKind;
use bmz_gameplay::input::{backend::InputBouncePolicy, binding::LaneBinding};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

#[derive(Clone)]
pub struct InputRoute {
    pub input: SharedInputBackend,
    pub binding: LaneBinding,
    pub focused: bool,
    pub keyboard_enabled: bool,
}

struct State {
    #[cfg(windows)]
    pending_pad: Option<Option<GamepadBackendKind>>,
    #[cfg(windows)]
    pad_name: &'static str,
    #[cfg(windows)]
    capture_window: Option<usize>,
    #[cfg(windows)]
    hid: bool,
    #[cfg(any(windows, target_os = "linux"))]
    route_changed_at: u128,
    #[cfg(all(windows, feature = "experimental-gameinput"))]
    gameinput_diagnostics: Option<super::gameinput::GameInputPollDiagnostics>,
    configs: [GamepadScratchConfig; 2],
    slots: GamepadSlotMap,
    route: Option<Arc<InputRoute>>,
    owner_window: usize,
    output: GamepadPollOutput,
    connected: Vec<ConnectedGamepad>,
}

pub struct InputCapture {
    #[cfg(all(target_os = "linux", feature = "linux-evdev"))]
    linux_keyboard: Mutex<(Option<Vec<String>>, Option<super::linux_evdev::Keyboard>)>,
    #[cfg(target_os = "macos")]
    gc_pads: Option<super::gamecontroller::Pads>,
    #[cfg(target_os = "macos")]
    mac_keyboard: Mutex<(Option<crate::config::app_config::InputBackendKind>, Option<MacKeyboard>)>,
    state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    #[cfg(not(windows))]
    name: &'static str,
    #[cfg(not(target_os = "macos"))]
    native_keyboard: Arc<AtomicBool>,
    #[cfg(windows)]
    keyboard_failed: Arc<AtomicBool>,
    #[cfg(windows)]
    pump: Option<JoinHandle<()>>,
    #[cfg(windows)]
    pub(crate) keyboard_ui: super::keyboard::KeyboardUi,
}

impl InputCapture {
    #[cfg(windows)]
    const CHANGING: &'static str = "gamepad initializing";
    pub const KEYBOARD_ONLY: &'static str = "keyboard only";

    pub fn new(
        kind: Option<GamepadBackendKind>,
        configs: [GamepadScratchConfig; 2],
        bridge: Option<RawInputBridge>,
    ) -> anyhow::Result<Self> {
        let requested = kind;
        let kind = kind
            .map(|kind| super::availability::BackendAvailability::current().resolve_gamepad(kind));
        #[cfg(target_os = "macos")]
        let gc_pads = (kind == Some(GamepadBackendKind::GameController))
            .then(|| super::gamecontroller::Pads::start(configs))
            .flatten();
        #[cfg(target_os = "macos")]
        let kind = if gc_pads.is_some() { None } else { kind };
        let state = Arc::new(Mutex::new(State {
            #[cfg(windows)]
            pending_pad: None,
            #[cfg(windows)]
            pad_name: Self::KEYBOARD_ONLY,
            #[cfg(windows)]
            capture_window: None,
            #[cfg(windows)]
            hid: false,
            #[cfg(any(windows, target_os = "linux"))]
            route_changed_at: 0,
            #[cfg(all(windows, feature = "experimental-gameinput"))]
            gameinput_diagnostics: None,
            configs,
            slots: GamepadSlotMap::default(),
            route: None,
            owner_window: 0,
            output: GamepadPollOutput::default(),
            connected: Vec::new(),
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let native_keyboard = Arc::new(AtomicBool::new(false));
        #[cfg(windows)]
        let keyboard_ui = super::keyboard::KeyboardUi::default();
        #[cfg(windows)]
        let keyboard_failed = Arc::new(AtomicBool::new(false));
        #[cfg(windows)]
        let (ui, failed) = (keyboard_ui.clone(), keyboard_failed.clone());
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let (worker_state, worker_stop, native_status) =
            (state.clone(), stop.clone(), native_keyboard.clone());
        #[cfg(windows)]
        let pump_bridge = bridge.clone();
        let thread = thread::Builder::new().name("bmz-input-capture".into()).spawn(move || {
            // Construct and destroy GameInput on its owner thread, including its COM pointers.
            let mut backend = create_backend(kind, configs, bridge.clone());
            let name = backend.as_ref().map_or(Self::KEYBOARD_ONLY, GamepadBackend::name);
            #[cfg(windows)]
            {
                worker_state.lock().unwrap().pad_name =
                    if matches!(backend, Some(GamepadBackend::RawInput(_))) {
                        Self::CHANGING
                    } else {
                        name
                    };
            }
            let _ = ready_tx.send(name);
            #[cfg(not(windows))]
            let _ = (bridge, native_status);
            #[cfg(windows)]
            let mut hid_pending = matches!(backend, Some(GamepadBackend::RawInput(_)));
            let mut last_devices = Instant::now() - Duration::from_secs(1);
            let mut delivery = ButtonDelivery::default();
            while !worker_stop.load(Ordering::Acquire) {
                #[cfg(windows)]
                let replacement =
                    worker_state.lock().unwrap_or_else(|e| e.into_inner()).pending_pad.take();
                #[cfg(windows)]
                if let Some(kind) = replacement {
                    delivery.set_route(None);
                    drop(backend.take());
                    let configs = worker_state.lock().unwrap_or_else(|e| e.into_inner()).configs;
                    backend = create_backend(kind, configs, bridge.clone());
                    hid_pending = matches!(backend, Some(GamepadBackend::RawInput(_)));
                    last_devices = Instant::now() - Duration::from_millis(250);
                }
                #[cfg(target_os = "linux")]
                let route_changed_at;
                #[cfg(windows)]
                let capture_window;
                let (configs, slots, route, owner) = {
                    let state = worker_state.lock().unwrap_or_else(|e| e.into_inner());
                    #[cfg(target_os = "linux")]
                    {
                        route_changed_at = state.route_changed_at;
                    }
                    #[cfg(windows)]
                    {
                        capture_window = state.capture_window;
                    }
                    (state.configs, state.slots, state.route.clone(), state.owner_window)
                };
                #[cfg(windows)]
                if hid_pending
                    && !worker_stop.load(Ordering::Acquire)
                    && owner != 0
                    && let Some(hwnd) = capture_window
                {
                    let result = bridge
                        .as_ref()
                        .filter(|_| hwnd != 0)
                        .ok_or_else(|| anyhow::anyhow!("missing capture window"))
                        .and_then(|b| b.register_capture_window(hwnd as _));
                    if let Err(error) = result {
                        tracing::error!(%error, "gamepad capture registration failed");
                        backend = None;
                    }
                    last_devices = Instant::now() - Duration::from_millis(250);
                    hid_pending = false;
                }
                #[cfg(windows)]
                if worker_stop.load(Ordering::Acquire)
                    || worker_state.lock().unwrap_or_else(|e| e.into_inner()).pending_pad.is_some()
                {
                    continue;
                }
                let mut output = if let Some(backend) = &mut backend {
                    backend.set_analog_config(configs, slots);
                    backend.poll()
                } else {
                    GamepadPollOutput::default()
                };
                // A focus round trip can complete during poll. Read the HID
                // boundary and destination together after draining reports.
                #[cfg(windows)]
                let (route, owner) = if matches!(backend, Some(GamepadBackend::RawInput(_))) {
                    let state = worker_state.lock().unwrap_or_else(|e| e.into_inner());
                    delivery.set_hid_boundary(Some(state.route_changed_at));
                    (state.route.clone(), state.owner_window)
                } else {
                    delivery.set_hid_boundary(None);
                    (route, owner)
                };
                let active_route =
                    route.as_deref().filter(|route| route.focused && foreground_matches(owner));
                delivery.set_route(active_route);
                if let Some(route) = active_route {
                    for button in &output.buttons {
                        #[cfg(target_os = "linux")]
                        if !event_after_route(button.timestamp, route_changed_at) {
                            continue;
                        }
                        let mut event = to_device_input_event(button);
                        if button.synthesized_analog_axis
                            && route
                                .binding
                                .resolve_entry(event.device, &event.control)
                                .is_some_and(|entry| {
                                    matches!(
                                        entry.lane,
                                        bmz_core::lane::Lane::Scratch
                                            | bmz_core::lane::Lane::Scratch2
                                    )
                                })
                        {
                            event.bounce_policy = InputBouncePolicy::AnalogScratch;
                        }
                        delivery.push(event);
                    }
                }
                let connected = if last_devices.elapsed() >= Duration::from_millis(250) {
                    last_devices = Instant::now();
                    Some(backend.as_ref().map_or_else(Vec::new, GamepadBackend::connected_gamepads))
                } else {
                    None
                };
                {
                    let mut state = worker_state.lock().unwrap_or_else(|e| e.into_inner());
                    #[cfg(all(windows, feature = "experimental-gameinput"))]
                    {
                        state.gameinput_diagnostics =
                            backend.as_ref().and_then(GamepadBackend::gameinput_diagnostics);
                    }
                    #[cfg(windows)]
                    {
                        if state.pending_pad.is_some() {
                            continue;
                        }
                        state.hid =
                            !hid_pending && matches!(backend, Some(GamepadBackend::RawInput(_)));
                        if !hid_pending {
                            state.pad_name =
                                backend.as_ref().map_or(Self::KEYBOARD_ONLY, GamepadBackend::name);
                        }
                    }
                    // This queue is UI-only. Gameplay has already consumed its
                    // independent copy, so UI stalls cannot lose judged inputs.
                    const LIMIT: usize = 4096;
                    append_bounded(&mut state.output.buttons, &mut output.buttons, LIMIT);
                    append_bounded(&mut state.output.axis_ticks, &mut output.axis_ticks, LIMIT);
                    append_bounded(&mut state.output.raw_events, &mut output.raw_events, LIMIT);
                    if output.pressed_buttons.is_some() {
                        state.output.pressed_buttons = output.pressed_buttons;
                    }
                    if let Some(connected) = connected {
                        state.connected = connected;
                    }
                }
                #[cfg(windows)]
                thread::park_timeout(Duration::from_millis(1));
                #[cfg(target_os = "macos")]
                thread::park_timeout(if backend.is_some() {
                    Duration::from_millis(1)
                } else {
                    Duration::from_millis(250)
                });
                #[cfg(target_os = "linux")]
                match &mut backend {
                    Some(GamepadBackend::Gilrs(backend)) => backend.wait_for_input(),
                    None => thread::park_timeout(Duration::from_millis(250)),
                }
                #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
                thread::park_timeout(Duration::from_millis(1));
            }
        })?;
        let name = ready_rx
            .recv_timeout(Duration::from_secs(5))
            .inspect_err(|_| stop.store(true, Ordering::Release))?;
        // Keep the single Raw Input window responsive while a pad driver opens.
        // Only the pump owns the HWND. The pad thread registers HID usages on it.
        #[cfg(windows)]
        let pump = {
            let state = state.clone();
            let stopping = stop.clone();
            let pad_worker = thread.thread().clone();
            thread::Builder::new()
                .name("bmz-raw-input".into())
                .spawn(move || {
                    let mut native = match super::native_capture::NativeCapture::new(pump_bridge) {
                        Ok(native) => native,
                        Err(error) => {
                            tracing::error!(%error, "independent keyboard capture unavailable");
                            failed.store(true, Ordering::Release);
                            state.lock().unwrap().capture_window = Some(0);
                            return;
                        }
                    };
                    state.lock().unwrap().capture_window = Some(native.window_handle());
                    while !stopping.load(Ordering::Acquire) {
                        let (owner, route, changed, hid) = {
                            let s = state.lock().unwrap_or_else(|e| e.into_inner());
                            (s.owner_window, s.route.clone(), s.route_changed_at, s.hid)
                        };
                        if owner != 0 && !failed.load(Ordering::Acquire) {
                            match native.attach(owner) {
                                Ok(()) => native_status.store(true, Ordering::Release),
                                Err(error) => {
                                    tracing::error!(%error,"Raw Input unavailable; using winit");
                                    failed.store(true, Ordering::Release);
                                }
                            }
                        }
                        native.poll(
                            hid,
                            &pad_worker,
                            route.as_deref().filter(|_| !failed.load(Ordering::Acquire)),
                            changed,
                            &ui,
                        );
                        super::native_capture::wait_for_input();
                    }
                })
                .inspect_err(|_| stop.store(true, Ordering::Release))?
        };
        #[cfg(target_os = "macos")]
        let name = if gc_pads.is_some() { "GameController" } else { name };
        tracing::info!(?requested, backend = name, "input backend: dedicated capture thread");
        Ok(Self {
            #[cfg(all(target_os = "linux", feature = "linux-evdev"))]
            linux_keyboard: Mutex::new((None, None)),
            #[cfg(target_os = "macos")]
            gc_pads,
            #[cfg(target_os = "macos")]
            mac_keyboard: Mutex::new((None, None)),
            state,
            stop,
            thread: Some(thread),
            #[cfg(not(windows))]
            name,
            #[cfg(not(target_os = "macos"))]
            native_keyboard,
            #[cfg(windows)]
            keyboard_ui,
            #[cfg(windows)]
            keyboard_failed,
            #[cfg(windows)]
            pump: Some(pump),
        })
    }

    #[cfg(windows)]
    pub(crate) fn replace_gamepad(
        &mut self,
        kind: Option<GamepadBackendKind>,
        configs: [GamepadScratchConfig; 2],
    ) -> anyhow::Result<()> {
        let kind =
            kind.map(|k| super::availability::BackendAvailability::current().resolve_gamepad(k));
        // Coalesce changes without waiting on the owner thread or a driver.
        let mut state = self.state.lock().map_err(|_| anyhow::anyhow!("capture state poisoned"))?;
        state.pending_pad = Some(kind);
        state.pad_name = Self::CHANGING;
        state.hid = false;
        state.configs = configs;
        state.connected.clear();
        state.output = Default::default();
        Ok(())
    }

    /// Poll once per preload update. Keep processing window events while
    /// driver initialization and chart preparation run in parallel.
    #[cfg(windows)]
    pub(crate) fn gamepad_ready(&self, deadline: Instant) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.pad_name != Self::CHANGING || state.owner_window == 0 {
            return true;
        }
        if Instant::now() < deadline {
            return false;
        }
        state.pending_pad = Some(None);
        state.pad_name = Self::KEYBOARD_ONLY;
        state.connected.clear();
        tracing::warn!("gamepad initialization timed out before play");
        true
    }

    /// Publish window focus even when the compositor is withholding redraws.
    /// Route/configuration changes remain on the window thread as before.
    pub fn set_focused(&self, focused: bool) {
        let route = self.state.lock().unwrap_or_else(|e| e.into_inner()).route.clone();
        if let Some(route) = route {
            self.set_route(Some(InputRoute { focused, ..(*route).clone() }));
        }
    }

    pub fn set_route(&self, route: Option<InputRoute>) {
        #[cfg(all(target_os = "linux", feature = "linux-evdev"))]
        if let Some(keyboard) = &self.linux_keyboard.lock().unwrap_or_else(|e| e.into_inner()).1 {
            keyboard.set_route(route.clone());
        }
        #[cfg(target_os = "macos")]
        if let Some(pads) = &self.gc_pads {
            pads.set_route(route.clone());
        }
        #[cfg(target_os = "macos")]
        if let Some(keyboard) = &self.mac_keyboard.lock().unwrap_or_else(|e| e.into_inner()).1 {
            keyboard.set_route(route.clone());
        }
        let route = route.map(Arc::new);
        let (old, wake) = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            #[cfg(any(windows, target_os = "linux"))]
            let wake = match (&state.route, &route) {
                (Some(a), Some(b)) => {
                    !a.input.same_source(&b.input)
                        || a.focused != b.focused
                        || a.keyboard_enabled != b.keyboard_enabled
                }
                (None, None) => false,
                _ => true,
            };
            #[cfg(not(any(windows, target_os = "linux")))]
            let wake = true;
            #[cfg(any(windows, target_os = "linux"))]
            if wake {
                state.route_changed_at = bmz_gameplay::input::backend::monotonic_timestamp_ns();
            }
            (std::mem::replace(&mut state.route, route), wake)
        };
        drop(old);
        if wake && let Some(thread) = &self.thread {
            thread.thread().unpark();
        }
    }
    #[cfg(windows)]
    pub(crate) fn keyboard_failed(&self) -> bool {
        self.keyboard_failed.load(Ordering::Acquire)
    }
    pub fn native_keyboard_enabled(&self) -> bool {
        #[cfg(all(target_os = "linux", feature = "linux-evdev"))]
        if let Some(keyboard) = &self.linux_keyboard.lock().unwrap_or_else(|e| e.into_inner()).1 {
            return keyboard.active();
        }
        #[cfg(target_os = "macos")]
        return self
            .mac_keyboard
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .1
            .as_ref()
            .is_some_and(MacKeyboard::active);
        #[cfg(not(target_os = "macos"))]
        self.native_keyboard.load(Ordering::Acquire)
    }
    #[cfg(all(target_os = "linux", feature = "linux-evdev"))]
    pub fn configure_linux_keyboard(&self, paths: Option<Vec<String>>) {
        let mut keyboard = self.linux_keyboard.lock().unwrap_or_else(|e| e.into_inner());
        if keyboard.0 == paths {
            return;
        }
        keyboard.1 = None;
        keyboard.0 = paths.clone();
        if let Some(paths) = paths {
            let owner = self.state.lock().unwrap_or_else(|e| e.into_inner()).owner_window;
            keyboard.1 =
                super::linux_evdev::Keyboard::start(paths, (owner != 0).then_some(owner as u32))
                    .map_err(
                        |error| tracing::warn!(%error, "evdev worker unavailable; using winit"),
                    )
                    .ok();
        }
    }
    #[cfg(all(target_os = "linux", feature = "linux-evdev"))]
    pub fn route_linux_window_event(
        &self,
        event: &bmz_gameplay::input::backend::DeviceInputEvent,
        input: &SharedInputBackend,
    ) -> Option<bool> {
        if event.device != super::winit::W_KEYBOARD_DEVICE_ID {
            return None;
        }
        self.linux_keyboard
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .1
            .as_ref()
            .map(|keyboard| keyboard.window_event(event.clone(), input))
    }
    #[cfg(target_os = "macos")]
    pub fn route_gc_window_event(
        &self,
        event: &bmz_gameplay::input::backend::DeviceInputEvent,
        input: &SharedInputBackend,
    ) -> Option<bool> {
        if event.device != super::winit::W_KEYBOARD_DEVICE_ID {
            return None;
        }
        let keyboard = self.mac_keyboard.lock().unwrap_or_else(|e| e.into_inner());
        match &keyboard.1 {
            Some(MacKeyboard::GameController(keyboard)) => {
                Some(keyboard.window_event(event.clone(), input))
            }
            _ => None,
        }
    }
    #[cfg(target_os = "macos")]
    pub fn configure_mac_keyboard(
        &self,
        requested: Option<crate::config::app_config::InputBackendKind>,
    ) {
        let mut keyboard = self.mac_keyboard.lock().unwrap_or_else(|e| e.into_inner());
        if keyboard.0 == requested {
            return;
        }
        keyboard.0 = requested.clone();
        keyboard.1 = None;
        keyboard.1 = match requested {
            #[cfg(feature = "macos-iohid")]
            Some(crate::config::app_config::InputBackendKind::MacOsHid) => {
                super::macos::MacKeyboard::start().map(MacKeyboard::Hid)
            }
            Some(crate::config::app_config::InputBackendKind::MacOsGameController) => {
                super::gamecontroller::Keyboard::start().map(MacKeyboard::GameController)
            }
            _ => None,
        };
    }
    pub fn set_analog_config(&mut self, configs: [GamepadScratchConfig; 2], slots: GamepadSlotMap) {
        #[cfg(target_os = "macos")]
        if let Some(pads) = &self.gc_pads {
            pads.set_analog_config(configs, slots);
        }
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.configs = configs;
        state.slots = slots;
    }
    pub fn poll(&mut self) -> GamepadPollOutput {
        #[cfg(target_os = "macos")]
        if let Some(pads) = &self.gc_pads {
            return pads.poll();
        }
        self.state.try_lock().map(|mut state| std::mem::take(&mut state.output)).unwrap_or_default()
    }
    pub fn connected_gamepads(&self) -> Vec<ConnectedGamepad> {
        #[cfg(target_os = "macos")]
        if let Some(pads) = &self.gc_pads {
            return pads.connected_gamepads();
        }
        self.state.lock().unwrap_or_else(|e| e.into_inner()).connected.clone()
    }
    pub fn name(&self) -> &'static str {
        #[cfg(windows)]
        {
            self.state.lock().unwrap_or_else(|e| e.into_inner()).pad_name
        }
        #[cfg(not(windows))]
        {
            self.name
        }
    }
    #[cfg(all(test, windows))]
    pub(crate) fn pad_request_pending(&self) -> bool {
        self.state.lock().unwrap().pending_pad.is_some()
    }
    pub fn has_gamepad_backend(&self) -> bool {
        let name = self.name();
        #[cfg(windows)]
        if name == Self::CHANGING {
            return false;
        }
        name != Self::KEYBOARD_ONLY
    }
    pub fn is_gilrs(&self) -> bool {
        self.name() == "gilrs"
    }
    pub fn attach_window(&mut self, window: &winit::window::Window) -> anyhow::Result<()> {
        #[cfg(all(target_os = "linux", feature = "linux-evdev"))]
        {
            use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
            let owner = match window.window_handle()?.as_raw() {
                RawWindowHandle::Xlib(handle) => handle.window as usize,
                RawWindowHandle::Xcb(handle) => handle.window.get() as usize,
                _ => 0,
            };
            self.state.lock().unwrap_or_else(|e| e.into_inner()).owner_window = owner;
        }
        #[cfg(windows)]
        {
            use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
            match window.window_handle().map(|handle| handle.as_raw()) {
                Ok(RawWindowHandle::Win32(handle)) => {
                    self.state.lock().unwrap_or_else(|e| e.into_inner()).owner_window =
                        handle.hwnd.get() as usize;
                }
                _ => {
                    self.keyboard_failed.store(true, Ordering::Release);
                    anyhow::bail!("missing Win32 window handle");
                }
            }
        }
        #[cfg(not(windows))]
        let _ = window;
        Ok(())
    }
    #[cfg(all(windows, feature = "experimental-gameinput"))]
    pub fn gameinput_diagnostics(&self) -> Option<super::gameinput::GameInputPollDiagnostics> {
        self.state.try_lock().ok().and_then(|state| state.gameinput_diagnostics)
    }
}

#[cfg(target_os = "macos")]
enum MacKeyboard {
    #[cfg(feature = "macos-iohid")]
    Hid(super::macos::MacKeyboard),
    GameController(super::gamecontroller::Keyboard),
}

#[cfg(target_os = "macos")]
impl MacKeyboard {
    fn active(&self) -> bool {
        match self {
            #[cfg(feature = "macos-iohid")]
            Self::Hid(keyboard) => keyboard.active(),
            Self::GameController(keyboard) => keyboard.active(),
        }
    }
    fn set_route(&self, route: Option<InputRoute>) {
        match self {
            #[cfg(feature = "macos-iohid")]
            Self::Hid(keyboard) => keyboard.set_route(route),
            Self::GameController(keyboard) => keyboard.set_route(route),
        }
    }
}

#[derive(Default)]
pub(super) struct ButtonDelivery {
    #[cfg(windows)]
    hid_boundary: Option<u128>,
    input: Option<SharedInputBackend>,
    pressed: std::collections::HashMap<
        (bmz_gameplay::input::backend::DeviceId, bmz_gameplay::input::backend::PhysicalControl),
        bmz_gameplay::input::backend::DeviceInputEvent,
    >,
}

impl ButtonDelivery {
    #[cfg(windows)]
    fn set_hid_boundary(&mut self, boundary: Option<u128>) {
        if self.hid_boundary != boundary {
            self.set_route(None);
            self.hid_boundary = boundary;
        }
    }
    #[cfg(target_os = "macos")]
    pub(super) fn active(&self) -> bool {
        self.input.is_some()
    }
    pub(super) fn set_route(&mut self, route: Option<&InputRoute>) {
        let same = match (&self.input, route) {
            (Some(input), Some(route)) => input.same_source(&route.input),
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        if let Some(input) = &self.input {
            for (_, mut event) in self.pressed.drain() {
                event.kind = bmz_core::input::InputKind::Release;
                event.timestamp = bmz_gameplay::input::backend::DeviceTimestamp::MonotonicNs(
                    bmz_gameplay::input::backend::monotonic_timestamp_ns(),
                );
                input.push_shared_event(event);
            }
        }
        self.input = route.map(|route| route.input.clone());
    }
    pub(super) fn push(&mut self, event: bmz_gameplay::input::backend::DeviceInputEvent) {
        #[cfg(windows)]
        if self.hid_boundary.is_some_and(|at| !event_after_route(event.timestamp, at)) {
            return;
        }
        let key = (event.device, event.control.clone());
        match event.kind {
            bmz_core::input::InputKind::Press => {
                self.pressed.insert(key, event.clone());
            }
            bmz_core::input::InputKind::Release => {
                self.pressed.remove(&key);
            }
        }
        if let Some(input) = &self.input {
            input.push_shared_event(event);
        }
    }
}

impl Drop for InputCapture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            thread.thread().unpark();
            // An unresponsive Windows driver must not hold application exit
            // indefinitely. Normally the owner unregisters before we return.
            #[cfg(windows)]
            {
                let deadline = Instant::now() + Duration::from_secs(5);
                while !thread.is_finished() && Instant::now() < deadline {
                    thread::sleep(Duration::from_millis(1));
                }
                if !thread.is_finished() {
                    tracing::warn!("gamepad driver did not stop during shutdown");
                } else {
                    let _ = thread.join();
                }
            }
            #[cfg(not(windows))]
            let _ = thread.join();
        }
        #[cfg(windows)]
        if let Some(pump) = self.pump.take() {
            let _ = pump.join();
        }
    }
}

fn append_bounded<T>(destination: &mut Vec<T>, source: &mut Vec<T>, capacity: usize) {
    let accepted = source.len().min(capacity.saturating_sub(destination.len()));
    destination.extend(source.drain(..accepted));
}

#[cfg(any(windows, target_os = "linux"))]
fn event_after_route(
    timestamp: bmz_gameplay::input::backend::DeviceTimestamp,
    route_at: u128,
) -> bool {
    matches!(timestamp, bmz_gameplay::input::backend::DeviceTimestamp::MonotonicNs(ns) if ns >= route_at)
}

#[cfg(all(test, any(windows, target_os = "linux")))]
#[test]
fn buffered_controller_event_cannot_enter_a_new_route() {
    use bmz_gameplay::input::backend::DeviceTimestamp::MonotonicNs;
    assert!(!event_after_route(MonotonicNs(99), 100));
    assert!(event_after_route(MonotonicNs(100), 100));
    assert!(event_after_route(MonotonicNs(101), 100));
}

pub(super) fn foreground_matches(owner: usize) -> bool {
    #[cfg(windows)]
    {
        owner != 0
            && unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() as usize == owner
            }
    }
    #[cfg(not(windows))]
    {
        let _ = owner;
        true
    }
}

fn create_backend(
    kind: Option<GamepadBackendKind>,
    configs: [GamepadScratchConfig; 2],
    bridge: Option<RawInputBridge>,
) -> Option<GamepadBackend> {
    let kind = kind?;
    #[cfg(windows)]
    if kind == GamepadBackendKind::RawInput {
        return bridge.map(|bridge| {
            GamepadBackend::RawInput(Box::new(super::rawinput::RawInputBackend::new(
                bridge, configs,
            )))
        });
    }
    #[cfg(not(windows))]
    let _ = (kind, bridge);
    #[cfg(all(windows, feature = "experimental-gameinput"))]
    if kind == GamepadBackendKind::GameInput
        && let Ok(backend) = super::gameinput::GameInputBackend::new(configs)
    {
        return Some(GamepadBackend::GameInput(Box::new(backend)));
    }
    match super::gilrs::GilrsBackend::new(configs) {
        Ok(backend) => Some(GamepadBackend::Gilrs(Box::new(backend))),
        Err(error) => {
            tracing::warn!(%error, "gamepad capture initialization failed");
            #[cfg(windows)]
            {
                tracing::warn!("falling back to Raw Input after gilrs initialization failure");
                bridge.map(|bridge| {
                    GamepadBackend::RawInput(Box::new(super::rawinput::RawInputBackend::new(
                        bridge, configs,
                    )))
                })
            }
            #[cfg(not(windows))]
            {
                None
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use bmz_gameplay::input::backend::*;

    #[cfg(windows)]
    #[test]
    fn explicit_raw_input_requires_bridge_and_does_not_fall_back_to_gilrs() {
        let configs = [GamepadScratchConfig::default(); 2];
        assert!(create_backend(Some(GamepadBackendKind::RawInput), configs, None).is_none());
        let backend = create_backend(
            Some(GamepadBackendKind::RawInput),
            configs,
            Some(RawInputBridge::new()),
        )
        .unwrap();
        assert!(matches!(backend, GamepadBackend::RawInput(_)));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn focus_changes_reach_capture_without_a_redraw_or_new_route() {
        let capture = InputCapture::new(None, [GamepadScratchConfig::default(); 2], None).unwrap();
        // A focus event before Play must not manufacture a gameplay route.
        capture.set_focused(false);
        assert!(capture.state.lock().unwrap().route.is_none());

        let mut input = SharedInputBackend::default();
        capture.set_route(Some(InputRoute {
            input: input.clone(),
            binding: LaneBinding { entries: Vec::new() },
            focused: true,
            keyboard_enabled: false,
        }));
        let mut delivery = ButtonDelivery::default();
        let event = DeviceInputEvent {
            device: DeviceId(16),
            control: PhysicalControl::GamepadButton("Button1".into()),
            kind: bmz_core::input::InputKind::Press,
            timestamp: DeviceTimestamp::MonotonicNs(123),
            bounce_policy: Default::default(),
        };
        for focused in [true, false, false, true] {
            // No renderer tick or set_route call between focus events.
            capture.set_focused(focused);
            let route = capture.state.lock().unwrap().route.clone().unwrap();
            assert_eq!(route.focused, focused);
            assert!(!route.keyboard_enabled);
            assert!(route.input.same_source(&input));
            delivery.set_route(route.focused.then_some(route.as_ref()));
            if focused {
                delivery.push(event.clone());
            }
        }
        assert_eq!(
            input.drain_events().iter().map(|event| event.kind).collect::<Vec<_>>(),
            [
                bmz_core::input::InputKind::Press,
                bmz_core::input::InputKind::Release,
                bmz_core::input::InputKind::Press,
            ]
        );
    }

    #[cfg(windows)]
    #[test]
    fn hid_reports_queued_across_focus_and_retry_do_not_enter_the_next_route() {
        use bmz_core::input::InputKind::{Press, Release};
        let mut delivery = ButtonDelivery::default();
        let mut route = InputRoute {
            input: SharedInputBackend::default(),
            binding: LaneBinding { entries: Vec::new() },
            focused: true,
            keyboard_enabled: true,
        };
        let report = |ns| DeviceInputEvent {
            device: DeviceId(1),
            control: PhysicalControl::HidButton(1),
            kind: Press,
            timestamp: DeviceTimestamp::MonotonicNs(ns),
            bounce_policy: Default::default(),
        };
        delivery.set_hid_boundary(Some(10));
        delivery.set_route(Some(&route));
        delivery.push(report(11));
        delivery.set_hid_boundary(Some(20));
        delivery.set_route(Some(&route));
        delivery.push(report(19));
        assert_eq!(
            route.input.drain_events().iter().map(|e| e.kind).collect::<Vec<_>>(),
            [Press, Release]
        );
        route.input = SharedInputBackend::default();
        delivery.set_hid_boundary(Some(30));
        delivery.set_route(Some(&route));
        delivery.push(report(29));
        delivery.push(report(31));
        let events = route.input.drain_events();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].timestamp, report(31).timestamp);
    }

    #[test]
    fn changing_capture_route_releases_old_sink_without_leaking_into_retry() {
        let mut delivery = ButtonDelivery::default();
        let mut old = SharedInputBackend::default();
        let mut new = SharedInputBackend::default();
        let route = |input| InputRoute {
            input,
            binding: LaneBinding { entries: Vec::new() },
            focused: true,
            keyboard_enabled: true,
        };
        delivery.set_route(Some(&route(old.clone())));
        delivery.push(DeviceInputEvent {
            device: DeviceId(1),
            control: PhysicalControl::HidButton(1),
            kind: bmz_core::input::InputKind::Press,
            timestamp: DeviceTimestamp::MonotonicNs(123),
            bounce_policy: Default::default(),
        });
        delivery.set_route(Some(&route(new.clone())));
        let events = old.drain_events();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].timestamp, DeviceTimestamp::MonotonicNs(123));
        assert_eq!(events[1].kind, bmz_core::input::InputKind::Release);
        assert!(new.drain_events().is_empty());
    }
}
