#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LuaRuntimeFlagProbe {
    pub(super) id: i32,
    pub(super) table: String,
    pub(super) field: String,
    pub(super) initial: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum LuaRuntimeScalar {
    Boolean(bool),
    Integer(i64),
    Number(f64),
    String(Vec<u8>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LuaRuntimeCallbackKind {
    Draw,
    Value,
    Timer(i32),
    DestinationTimer,
    /// Clicked `act` function, called with the event arguments.
    Act,
    FloatWriter,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LuaRuntimeCallbackSpec {
    pub(super) path: String,
    pub(super) kind: LuaRuntimeCallbackKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LuaAudioActionKindProbe {
    Play,
    Loop,
    Stop,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct LuaAudioActionProbe {
    pub(super) action: LuaAudioActionKindProbe,
    pub(super) path: String,
    pub(super) volume: f64,
}

/// beatoraja fast/slow 判定カウント ref (graph 比率推論用)
pub(super) const FAST_SLOW_FAST_REFS: [i32; 6] = [410, 412, 414, 416, 418, 421];
pub(super) const FAST_SLOW_SLOW_REFS: [i32; 6] = [411, 413, 415, 417, 419, 422];

pub(super) fn main_state_judge_ref(index: i32) -> Option<i32> {
    match index {
        0 => Some(110),
        1 => Some(111),
        2 => Some(112),
        3 => Some(113),
        4 => Some(114),
        5 => Some(420),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConvertReport {
    pub warnings: Vec<String>,
}

pub(super) struct LuaRuntimeCallback {
    pub(super) path: String,
    pub(super) kind: LuaRuntimeCallbackKind,
    pub(super) function: Option<Function>,
}

/// A Lua-only sidecar that owns the runtime VM and every callback function.
///
/// The VM is intentionally not cloneable. Its callbacks are obtained by a second
/// load after inference has completed, so inference can never mutate runtime
/// closure state, module state, or the Lua random-number generator.
pub struct LuaSkinRuntime {
    pub(super) lua: Lua,
    pub(super) main_state_dispatch: Table,
    pub(super) callbacks: Vec<LuaRuntimeCallback>,
    pub(super) instruction_budget: LuaInstructionBudget,
    pub(super) skin_path: PathBuf,
    pub(super) failed_callbacks: BTreeSet<usize>,
    pub(super) failure_log_count: usize,
    pub(super) pending_frame_start: bool,
    pub(super) pending_timer_frame_start: bool,
    pub(super) custom_timers: Arc<Mutex<LuaCustomTimers>>,
    pub(super) custom_timer_callbacks: Vec<(i32, usize)>,
    pub(super) result_panel_bindings: Arc<LuaResultPanelBindings>,
    pub(super) events: Arc<LuaRuntimeEvents>,
    pub(super) pending_event_frame_start: bool,
}

/// Inputs queued by the app, applied before timers and observed events.
#[derive(Debug, Clone, Copy)]
pub enum LuaRuntimeInput {
    Act(usize, i32, i32),
    FloatWriter(usize, f32),
}

/// The same named panel state recognized by the declarative draw/action bridge.
/// Retain one rooted closure per shared upvalue; never clone or fold its state.
#[derive(Default)]
pub(super) struct LuaResultPanelBindings {
    global: bool,
    locals: Vec<(Function, i32)>,
    /// The app's panel while the current value callback read E2 as held.
    e2_panel: std::sync::atomic::AtomicI32,
}

#[derive(Default)]
pub(super) struct PanelObservers(pub(super) Vec<Function>);

impl LuaResultPanelBindings {
    pub(super) fn new(
        lua: &Lua,
        callbacks: &[LuaRuntimeCallback],
        custom_events: &BTreeMap<i32, LuaCustomEvent>,
    ) -> Result<Self> {
        let global = lua
            .globals()
            .raw_get::<Value>("Expand_op")
            .ok()
            .and_then(lua_result_panel_value)
            .is_some();
        let observers = lua.remove_app_data::<PanelObservers>();
        let follow_helpers = observers.is_some();
        let mut pending = observers.unwrap_or_default().0;
        pending.extend(callbacks.iter().filter_map(|callback| callback.function.clone()));
        for event in custom_events.values() {
            if let Some(LuaCustomEventAction::Function(action)) = &event.action {
                pending.push(action.function.clone());
            }
            if let Some(LuaCustomEventCondition::Function(condition)) = &event.condition {
                pending.push(condition.function.clone());
            }
        }
        let mut visited = BTreeSet::new();
        let mut seen = BTreeSet::new();
        let mut locals = Vec::new();
        while let Some(f) = pending.pop() {
            if !visited.insert(f.to_pointer() as usize) || f.info().what != "Lua" {
                continue;
            }
            if visited.len() > LUA_MAX_TABLE_ENTRIES {
                bail!("Lua panel callback limit");
            }
            if let Some((index, _, identity)) = lua_result_mode_binding(lua, &f)
                && seen.insert(identity)
            {
                locals.push((f.clone(), index));
            }
            if follow_helpers
                && let Some(shape) = CallbackShape::inspect(lua, &f)
                && shape.calls_function()
            {
                pending.extend(shape.helpers());
            }
        }
        Ok(Self { global, locals, ..Default::default() })
    }

    /// Records the app's panel when a callback reads E2 as held while the
    /// panel is still the one the app set for this frame.
    fn observe_e2(&self, lua: &Lua, state: &dyn LuaMainState) {
        if self.global
            && let Some(panel @ (1 | 2)) = state.result_panel()
            && lua.globals().raw_get::<Value>("Expand_op").ok().and_then(lua_result_panel_value)
                == Some(panel)
        {
            self.e2_panel.store(panel, Ordering::Relaxed);
        }
    }

    fn restore_native_toggle(&self, lua: &Lua) -> mlua::Result<()> {
        let native = self.e2_panel.load(Ordering::Relaxed);
        // WMII's numeric input handler toggles the panel on E2. The app alone
        // switches panels on E2, after its input delay, so undo the handler's
        // toggle whether or not the app accepted this press. The handler's
        // key/closure state keeps the press.
        if matches!(native, 1 | 2)
            && lua_result_panel_value(lua.globals().raw_get("Expand_op")?) == Some(3 - native)
        {
            lua.globals().raw_set("Expand_op", native)?;
        }
        Ok(())
    }

    fn bind<'a>(&'a self, lua: &'a Lua, panel: Option<i32>) -> ResultPanelGuard<'a> {
        let mut guard = ResultPanelGuard { lua, global: None, locals: Vec::new() };
        let Some(panel) = panel.filter(|panel| (0..=2).contains(panel)) else {
            return guard;
        };
        if self.global
            && let Ok(previous) = lua.globals().raw_get::<Value>("Expand_op")
        {
            guard.global = Some(previous);
            let _ = lua.globals().raw_set("Expand_op", panel);
        }
        let mode = match panel {
            1 => 1,
            2 => 0,
            _ => 2,
        };
        for (function, index) in &self.locals {
            if let Some((_, previous)) = lua_result_mode_upvalue(lua, function) {
                guard.locals.push((function, *index, previous));
                set_lua_integer_upvalue(lua, function, *index, mode);
            }
        }
        guard
    }
}

struct ResultPanelGuard<'a> {
    lua: &'a Lua,
    global: Option<Value>,
    locals: Vec<(&'a Function, i32, i32)>,
}

impl Drop for ResultPanelGuard<'_> {
    fn drop(&mut self) {
        if let Some(previous) = &self.global {
            let _ = self.lua.globals().raw_set("Expand_op", previous.clone());
        }
        for (function, index, previous) in &self.locals {
            set_lua_integer_upvalue(self.lua, function, *index, *previous);
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct LuaCustomTimers {
    pub(super) values: BTreeMap<i32, Option<i64>>,
    pub(super) active: BTreeSet<i32>,
    /// App timer starts last returned to Lua; see [`stable_app_timer_start`].
    pub(super) app_timer_starts: BTreeMap<i32, LuaAppTimerStart>,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct LuaAppTimerStart {
    reported: i64,
    raw: i64,
    elapsed_ms: i32,
}

/// Play timers run on the chart clock while `main_state.time()` is the scene
/// clock, so a start rebuilt from both whole milliseconds moves between frames.
/// beatoraja keeps one start per timer activation, and skins detect a new key
/// press or judgement by comparing it with the previous one (ModernChic's
/// detail mode and battle effects).
const LUA_APP_TIMER_START_JITTER_US: i64 = 2_000;

/// How far an elapsed time may step back within one activation.
const LUA_APP_TIMER_ELAPSED_JITTER_MS: i32 = 2;

/// Timers started by a key press, a judgement or a held note. The rebuilt start
/// says little about these: it follows the snapshot age, and it stays at the
/// current time while an input offset holds the elapsed time at 0. Others, such
/// as TIMER_PLAY and TIMER_RHYTHM, move their start with the playback speed.
fn is_event_app_timer(id: i32) -> bool {
    matches!(id, 46 | 47 | 247 | 446..=448) || SkinKeyProperty::for_timer(id).is_some()
}

/// Keeps the reported start within one activation. An event timer's elapsed
/// time only grows until it restarts. For other timers a change of the raw start
/// beyond the jitter of the previous frame's is a restart, so slow clock drift
/// does not add up into a false one.
pub(super) fn stable_app_timer_start(
    starts: &mut BTreeMap<i32, LuaAppTimerStart>,
    id: i32,
    raw: Option<i64>,
    elapsed_ms: Option<i32>,
) -> Option<i64> {
    let (Some(raw), Some(elapsed_ms)) = (raw, elapsed_ms) else {
        starts.remove(&id);
        return raw;
    };
    let start = starts.entry(id).or_insert(LuaAppTimerStart { reported: raw, raw, elapsed_ms });
    let restarted = if is_event_app_timer(id) {
        elapsed_ms.saturating_add(LUA_APP_TIMER_ELAPSED_JITTER_MS) < start.elapsed_ms
    } else {
        (raw - start.raw).abs() > LUA_APP_TIMER_START_JITTER_US
    };
    if restarted {
        start.reported = raw;
    }
    start.raw = raw;
    start.elapsed_ms = elapsed_ms;
    Some(start.reported)
}

impl fmt::Debug for LuaSkinRuntime {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LuaSkinRuntime")
            .field("skin_path", &self.skin_path)
            .field("callback_count", &self.callbacks.len())
            .field("failed_callbacks", &self.failed_callbacks)
            .finish_non_exhaustive()
    }
}

impl LuaSkinRuntime {
    /// Begin one render frame, independently of the skin's playback clock.
    /// Every callback until the next call shares the same aggregate budget.
    pub fn begin_frame(&mut self) {
        self.pending_frame_start = true;
        self.pending_timer_frame_start = true;
        self.pending_event_frame_start = true;
        // Last frame's audio changes now come from the current profile.
        self.events.clear_audio_overrides();
    }

    /// Run a clicked Lua `act` with its event arguments (beatoraja `loadEvent`).
    /// Returns false when the callback is not an `act`.
    pub fn execute_act(
        &mut self,
        callback_id: usize,
        arg1: i32,
        arg2: i32,
        state: &dyn LuaMainState,
    ) -> bool {
        self.execute_act_inner(callback_id, arg1, arg2, Some(state))
    }

    fn execute_act_inner(
        &mut self,
        callback_id: usize,
        arg1: i32,
        arg2: i32,
        state: Option<&dyn LuaMainState>,
    ) -> bool {
        let Some(callback) = self.callbacks.get(callback_id) else { return false };
        if callback.kind != LuaRuntimeCallbackKind::Act {
            return false;
        }
        let Some(function) = callback.function.clone() else {
            self.log_callback_failure_once(callback_id, "Lua act was not registered");
            return true;
        };
        let callback = LuaEventCallback { path: callback.path.clone(), function };
        self.begin_runtime_callback();
        let events = self.events.clone();
        let result = panic::catch_unwind(panic::AssertUnwindSafe(|| {
            self.with_optional_state(state, || {
                let globals = self.lua.globals();
                let panel =
                    || globals.raw_get::<Value>("Expand_op").ok().and_then(lua_result_panel_value);
                let previous_panel = self.result_panel_bindings.global.then(panel).flatten();
                let local_modes = || {
                    self.result_panel_bindings
                        .locals
                        .iter()
                        .map(|(f, _)| lua_result_mode_upvalue(&self.lua, f).map(|(_, mode)| mode))
                };
                let previous_modes = local_modes().collect::<Vec<_>>();
                if events.call(&callback, arg1, arg2)
                    && let Some(id) = previous_panel
                        .and_then(|previous| panel().filter(|&p| p != previous))
                        .or_else(|| {
                            local_modes().zip(previous_modes).find_map(|(now, before)| {
                                now.filter(|_| now != before).and_then(result_panel_from_local_mode)
                            })
                        })
                        .and_then(result_panel_event)
                {
                    // The runtime scope restores its injected panel. Send the
                    // click's change through the app's normal Result event path.
                    events.push_effect(SkinLuaEffect::Event { id, arg1, arg2 });
                }
            })
        }));
        match result {
            Ok(Ok(())) => {}
            Ok(Err(error)) => self.log_callback_failure_once(callback_id, &error.to_string()),
            Err(_) => self.log_callback_failure_once(callback_id, "panic while executing Lua act"),
        }
        true
    }

    /// A slider FloatWriter receives a floating-point position in 0..=1.
    pub fn execute_float_writer(
        &mut self,
        callback_id: usize,
        value: f32,
        state: &dyn LuaMainState,
    ) -> bool {
        self.execute_float_writer_inner(callback_id, value, Some(state))
    }

    fn execute_float_writer_inner(
        &mut self,
        callback_id: usize,
        value: f32,
        state: Option<&dyn LuaMainState>,
    ) -> bool {
        let Some(callback) = self.callbacks.get(callback_id) else { return false };
        if callback.kind != LuaRuntimeCallbackKind::FloatWriter || !value.is_finite() {
            return false;
        }
        let Some(function) = callback.function.clone() else {
            self.log_callback_failure_once(callback_id, "Lua slider event was not registered");
            return true;
        };
        self.begin_runtime_callback();
        let events = self.events.clone();
        let result = panic::catch_unwind(panic::AssertUnwindSafe(|| {
            self.with_optional_state(state, || {
                let _guard = events
                    .enter()
                    .ok_or_else(|| mlua::Error::runtime("Lua event nesting limit reached"))?;
                function.call::<()>(f64::from(value.clamp(0.0, 1.0)))
            })
        }));
        match result {
            Ok(Ok(Ok(()))) => {}
            Ok(Ok(Err(error)) | Err(error)) => {
                self.log_callback_failure_once(callback_id, &error.to_string())
            }
            Err(_) => self
                .log_callback_failure_once(callback_id, "panic while executing Lua slider event"),
        }
        true
    }

    /// Update observed `customEvents` once per frame, after the custom timers
    /// (beatoraja `Skin.updateCustomObjects`). Events run in ID order.
    pub fn advance_custom_events(&mut self, state: &dyn LuaMainState) {
        if !self.pending_event_frame_start || !self.has_custom_events() {
            return;
        }
        let scope = self.state_scope();
        let result = panic::catch_unwind(panic::AssertUnwindSafe(|| {
            scope.with_state(state, || self.advance_custom_events_in_scope(state))
        }));
        if !matches!(result, Ok(Ok(()))) {
            self.pending_event_frame_start = false;
            self.events
                .log_failure_once("$.customEvents", "failed to bind main_state for custom events");
        }
    }

    fn advance_custom_events_in_scope(&mut self, state: &dyn LuaMainState) {
        if !std::mem::take(&mut self.pending_event_frame_start) {
            return;
        }
        for id in self.events.observed_ids() {
            let now_us = state.time_us_i64();
            let Some(condition) = self.events.condition(id) else { continue };
            self.begin_runtime_callback();
            let events = self.events.clone();
            let result = panic::catch_unwind(panic::AssertUnwindSafe(|| {
                let fire = match &condition {
                    LuaCustomEventCondition::Option(id) => {
                        state.option(id.saturating_abs()) ^ (*id < 0)
                    }
                    LuaCustomEventCondition::Function(callback) => {
                        match callback.function.call::<Value>(()) {
                            Ok(value) => !matches!(value, Value::Nil | Value::Boolean(false)),
                            Err(error) => {
                                events.log_failure_once(&callback.path, &error.to_string());
                                false
                            }
                        }
                    }
                };
                if fire && events.is_due(id, now_us) {
                    events.execute(id, 0, 0, state);
                }
            }));
            if result.is_err() {
                self.events.log_failure_once(
                    &format!("$.customEvents[id={id}]"),
                    "failed to bind main_state for the custom event",
                );
            }
        }
    }

    /// Effects requested by `act` / event actions since the previous call.
    pub fn take_effects(&mut self) -> Vec<SkinLuaEffect> {
        self.events.take_effects()
    }

    /// Whether this skin has `customEvents` that are updated every frame.
    pub fn has_custom_events(&self) -> bool {
        self.events.has_observed_events()
    }

    /// Update active timers once per frame, including timers with no visible destination.
    /// Values are scene-relative start times in microseconds; None means OFF.
    pub fn advance_custom_timers(
        &mut self,
        state: &dyn LuaMainState,
    ) -> BTreeMap<i32, Option<i64>> {
        if self.pending_timer_frame_start && !self.custom_timer_callbacks.is_empty() {
            let scope = self.state_scope();
            let result = panic::catch_unwind(panic::AssertUnwindSafe(|| {
                scope.with_state(state, || self.advance_custom_timers_in_scope())
            }));
            if !matches!(result, Ok(Ok(()))) {
                self.fail_custom_timer_binding();
            }
        }
        self.custom_timer_values()
    }

    fn advance_custom_timers_in_scope(&mut self) {
        if std::mem::take(&mut self.pending_timer_frame_start) {
            for index in 0..self.custom_timer_callbacks.len() {
                let (id, callback_id) = self.custom_timer_callbacks[index];
                self.begin_runtime_callback();
                let result = panic::catch_unwind(panic::AssertUnwindSafe(|| {
                    self.evaluate_callback_inner(
                        callback_id,
                        LuaRuntimeCallbackKind::Timer(id),
                        None,
                    )
                }));
                let value = match result {
                    Ok(Ok(LuaRuntimeEvaluatedValue::Nil)) => Some(0),
                    Ok(Ok(LuaRuntimeEvaluatedValue::Integer(value))) => Some(value),
                    Ok(Ok(LuaRuntimeEvaluatedValue::Number(value)))
                        if value.is_finite()
                            && value >= i64::MIN as f64
                            && value < -(i64::MIN as f64) =>
                    {
                        Some(value as i64)
                    }
                    other => {
                        let error = match other {
                            Ok(Err(error)) => error.to_string(),
                            Err(_) => "panic while executing Lua timer".to_string(),
                            _ => "Lua timer must return a finite timestamp or nil".to_string(),
                        };
                        self.log_callback_failure_once(callback_id, &error);
                        None
                    }
                }
                .filter(|value| *value != i64::from(TIMER_OFF_VALUE) && *value != i64::MIN);
                if let Ok(mut timers) = self.custom_timers.lock() {
                    timers.values.insert(id, value);
                }
            }
        }
    }

    fn custom_timer_values(&self) -> BTreeMap<i32, Option<i64>> {
        self.custom_timers.lock().map(|timers| timers.values.clone()).unwrap_or_default()
    }

    fn fail_custom_timer_binding(&mut self) {
        self.pending_timer_frame_start = false;
        for index in 0..self.custom_timer_callbacks.len() {
            let (id, callback_id) = self.custom_timer_callbacks[index];
            self.log_callback_failure_once(
                callback_id,
                "failed to bind main_state for custom timers",
            );
            if let Ok(mut timers) = self.custom_timers.lock() {
                timers.values.insert(id, None);
            }
        }
    }

    /// Apply queued input, active timers and observed events in one borrowed
    /// main_state scope. The dispatcher allocation is independent of the number
    /// of callbacks, and no borrowed provider survives this synchronous call.
    pub fn advance_frame(
        &mut self,
        state: &dyn LuaMainState,
        inputs: &[LuaRuntimeInput],
    ) -> BTreeMap<i32, Option<i64>> {
        // Sampling continues when no custom event or graph is visible.
        key_density::update(&self.lua, state);
        let update_timers =
            self.pending_timer_frame_start && !self.custom_timer_callbacks.is_empty();
        let update_events = self.pending_event_frame_start && self.has_custom_events();
        if inputs.is_empty() && !update_timers && !update_events {
            return self.custom_timer_values();
        }
        let scope = self.state_scope();
        let result = panic::catch_unwind(panic::AssertUnwindSafe(|| {
            scope.with_state(state, || {
                for input in inputs {
                    match *input {
                        LuaRuntimeInput::Act(id, arg1, arg2) => {
                            self.execute_act_inner(id, arg1, arg2, None);
                        }
                        LuaRuntimeInput::FloatWriter(id, value) => {
                            self.execute_float_writer_inner(id, value, None);
                        }
                    }
                }
                self.advance_custom_timers_in_scope();
                self.advance_custom_events_in_scope(state);
            })
        }));
        if !matches!(result, Ok(Ok(()))) {
            self.fail_custom_timer_binding();
            self.pending_event_frame_start = false;
            self.events.log_failure_once("$.frame", "failed to bind main_state for Lua frame");
        }
        self.custom_timer_values()
    }

    pub fn callback_count(&self) -> usize {
        self.callbacks.len()
    }

    /// A destination TimerProperty returns its start time in microseconds.
    pub fn evaluate_timer(&mut self, callback_id: usize, state: &dyn LuaMainState) -> Option<i64> {
        self.evaluate_timer_inner(callback_id, Some(state))
    }

    pub fn evaluate_timer_in_scope(&mut self, callback_id: usize) -> Option<i64> {
        self.evaluate_timer_inner(callback_id, None)
    }

    fn evaluate_timer_inner(
        &mut self,
        callback_id: usize,
        state: Option<&dyn LuaMainState>,
    ) -> Option<i64> {
        self.begin_runtime_callback();
        let result = panic::catch_unwind(panic::AssertUnwindSafe(|| {
            self.evaluate_callback_inner(
                callback_id,
                LuaRuntimeCallbackKind::DestinationTimer,
                state,
            )
        }));
        let value = match result {
            Ok(Ok(LuaRuntimeEvaluatedValue::Nil)) => 0,
            Ok(Ok(LuaRuntimeEvaluatedValue::Integer(value))) => value,
            Ok(Ok(LuaRuntimeEvaluatedValue::Number(value)))
                if value.is_finite() && value >= i64::MIN as f64 && value < -(i64::MIN as f64) =>
            {
                value as i64
            }
            other => {
                let error = match other {
                    Ok(Err(error)) => error.to_string(),
                    Err(_) => "panic while executing Lua destination timer".to_string(),
                    _ => "Lua destination timer must return a number or nil".to_string(),
                };
                self.log_callback_failure_once(callback_id, &error);
                return None;
            }
        };
        (value != i64::from(TIMER_OFF_VALUE) && value != i64::MIN).then_some(value)
    }

    pub fn callback_path(&self, callback_id: usize) -> Option<&str> {
        self.callbacks.get(callback_id).map(|callback| callback.path.as_str())
    }

    /// Number of callback failures that produced a diagnostic. Repeated failures
    /// of the same callback remain log-once and do not increase this value.
    pub fn failure_log_count(&self) -> usize {
        self.failure_log_count + self.events.failure_count()
    }

    pub fn evaluate_draw(&mut self, callback_id: usize, state: &dyn LuaMainState) -> bool {
        self.evaluate_draw_inner(callback_id, Some(state))
    }

    /// Evaluate in a live `LuaRuntimeStateScope`, preserving per-call budgets.
    pub fn evaluate_draw_in_scope(&mut self, callback_id: usize) -> bool {
        self.evaluate_draw_inner(callback_id, None)
    }

    fn evaluate_draw_inner(
        &mut self,
        callback_id: usize,
        state: Option<&dyn LuaMainState>,
    ) -> bool {
        self.begin_runtime_callback();
        let result = panic::catch_unwind(panic::AssertUnwindSafe(|| {
            self.evaluate_callback_inner(callback_id, LuaRuntimeCallbackKind::Draw, state)
        }));
        match result {
            Ok(Ok(LuaRuntimeEvaluatedValue::Boolean(value))) => value,
            // LuaJ's `toboolean()` treats nil as false. This also lets a skin
            // keep a load-time-unavailable draw callback on the runtime path
            // without producing diagnostics for rows where it stays absent.
            Ok(Ok(LuaRuntimeEvaluatedValue::Nil)) => false,
            Ok(Ok(value)) => {
                self.log_callback_failure_once(
                    callback_id,
                    &format!("Lua draw callback returned {}, expected boolean", value.type_name()),
                );
                false
            }
            Ok(Err(error)) => {
                self.log_callback_failure_once(callback_id, &error.to_string());
                false
            }
            Err(_) => {
                self.log_callback_failure_once(callback_id, "panic while executing Lua callback");
                false
            }
        }
    }

    pub fn evaluate_number(&mut self, callback_id: usize, state: &dyn LuaMainState) -> Option<f64> {
        self.evaluate_number_inner(callback_id, Some(state))
    }

    pub fn evaluate_number_in_scope(&mut self, callback_id: usize) -> Option<f64> {
        self.evaluate_number_inner(callback_id, None)
    }

    fn evaluate_number_inner(
        &mut self,
        callback_id: usize,
        state: Option<&dyn LuaMainState>,
    ) -> Option<f64> {
        self.begin_runtime_callback();
        let result = panic::catch_unwind(panic::AssertUnwindSafe(|| {
            self.evaluate_callback_inner(callback_id, LuaRuntimeCallbackKind::Value, state)
        }));
        match result {
            Ok(Ok(LuaRuntimeEvaluatedValue::Integer(value))) => Some(value as f64),
            Ok(Ok(LuaRuntimeEvaluatedValue::Number(value))) if value.is_finite() => Some(value),
            Ok(Ok(LuaRuntimeEvaluatedValue::Number(value))) => {
                self.log_callback_failure_once(
                    callback_id,
                    &format!("Lua value callback returned non-finite number ({value})"),
                );
                None
            }
            Ok(Ok(value)) => {
                self.log_callback_failure_once(
                    callback_id,
                    &format!("Lua value callback returned {}, expected number", value.type_name()),
                );
                None
            }
            Ok(Err(error)) => {
                self.log_callback_failure_once(callback_id, &error.to_string());
                None
            }
            Err(_) => {
                self.log_callback_failure_once(callback_id, "panic while executing Lua callback");
                None
            }
        }
    }

    pub fn evaluate_text(
        &mut self,
        callback_id: usize,
        state: &dyn LuaMainState,
    ) -> Option<String> {
        self.evaluate_text_inner(callback_id, Some(state))
    }

    pub fn evaluate_text_in_scope(&mut self, callback_id: usize) -> Option<String> {
        self.evaluate_text_inner(callback_id, None)
    }

    fn evaluate_text_inner(
        &mut self,
        callback_id: usize,
        state: Option<&dyn LuaMainState>,
    ) -> Option<String> {
        self.begin_runtime_callback();
        let result = panic::catch_unwind(panic::AssertUnwindSafe(|| {
            self.evaluate_callback_inner(callback_id, LuaRuntimeCallbackKind::Value, state)
        }));
        match result {
            Ok(Ok(value)) => value.into_text().or_else(|| {
                self.log_callback_failure_once(
                    callback_id,
                    "Lua text callback returned unsupported value",
                );
                None
            }),
            Ok(Err(error)) => {
                self.log_callback_failure_once(callback_id, &error.to_string());
                None
            }
            Err(_) => {
                self.log_callback_failure_once(callback_id, "panic while executing Lua callback");
                None
            }
        }
    }

    fn begin_runtime_callback(&mut self) {
        let new_frame = std::mem::take(&mut self.pending_frame_start);
        self.instruction_budget.begin_runtime_callback(new_frame);
    }

    fn evaluate_callback_inner(
        &self,
        callback_id: usize,
        expected_kind: LuaRuntimeCallbackKind,
        state: Option<&dyn LuaMainState>,
    ) -> mlua::Result<LuaRuntimeEvaluatedValue> {
        let callback = self.callbacks.get(callback_id).ok_or_else(|| {
            mlua::Error::runtime(format!("unknown Lua callback ID {callback_id}"))
        })?;
        if callback.kind != expected_kind {
            return Err(mlua::Error::runtime(format!(
                "Lua callback kind mismatch at {}: expected {expected_kind:?}, registered {:?}",
                callback.path, callback.kind
            )));
        }
        let function = callback.function.as_ref().ok_or_else(|| {
            mlua::Error::runtime(format!("Lua callback was not registered at {}", callback.path))
        })?;
        self.with_optional_state(state, || {
            let panel_value =
                expected_kind == LuaRuntimeCallbackKind::Value && self.result_panel_bindings.global;
            if panel_value {
                self.result_panel_bindings.e2_panel.store(0, Ordering::Relaxed);
            }
            let result = function.call::<Value>(());
            if panel_value {
                self.result_panel_bindings.restore_native_toggle(&self.lua)?;
            }
            result.and_then(LuaRuntimeEvaluatedValue::from_lua)
        })?
    }

    fn with_optional_state<R>(
        &self,
        state: Option<&dyn LuaMainState>,
        run: impl FnOnce() -> R,
    ) -> mlua::Result<R> {
        if let Some(state) = state {
            self.state_scope().with_state(state, run)
        } else {
            // An unbound call must fail safely, never read the load-time provider.
            let _: Function = self.main_state_dispatch.raw_get(1)?;
            Ok(run())
        }
    }

    /// Independent handle so the runtime can remain behind an adapter while a
    /// borrowed provider is installed for a synchronous group of callbacks.
    pub fn state_scope(&self) -> LuaRuntimeStateScope {
        LuaRuntimeStateScope {
            lua: self.lua.clone(),
            dispatch: self.main_state_dispatch.clone(),
            custom_timers: self.custom_timers.clone(),
            result_panel_bindings: self.result_panel_bindings.clone(),
            events: self.events.clone(),
        }
    }

    fn log_callback_failure_once(&mut self, callback_id: usize, error: &str) {
        if !self.failed_callbacks.insert(callback_id) {
            return;
        }
        self.failure_log_count = self.failure_log_count.saturating_add(1);
        let path = self.callback_path(callback_id).unwrap_or("<unknown>");
        tracing::warn!(
            skin = %self.skin_path.display(),
            callback_id,
            field_path = path,
            classification = "ERROR",
            error,
            "Lua callback failed; using safe fallback value"
        );
    }
}

pub struct LuaRuntimeStateScope {
    lua: Lua,
    dispatch: Table,
    custom_timers: Arc<Mutex<LuaCustomTimers>>,
    result_panel_bindings: Arc<LuaResultPanelBindings>,
    events: Arc<LuaRuntimeEvents>,
}

impl LuaRuntimeStateScope {
    /// The provider cannot escape this call. Nested providers restore the outer
    /// dispatcher on success, error, or panic before mlua ends the borrowed scope.
    pub fn with_state<R>(
        &self,
        state: &dyn LuaMainState,
        run: impl FnOnce() -> R,
    ) -> mlua::Result<R> {
        // Covers both individual callbacks and the renderer's shared scope.
        // Restore on nesting/unwind without resetting any other closure state.
        let _panel = self.result_panel_bindings.bind(&self.lua, state.result_panel());
        let _density = key_density::bind(&self.lua, state);
        let _key_log = key_log::bind(&self.lua, state.key_log());
        let _key_press_totals = key_log::bind(&self.lua, state.key_press_totals());
        let neutral_input = Default::default();
        let input = state.skin_input().unwrap_or(&neutral_input);
        let pending_panel = || state.select_mixer_panel().then(|| self.events.mixer()).flatten();
        self.lua.scope(|scope| {
            let dispatch = scope.create_function(
                |lua, (operation, argument, second, third): (u8, Value, Value, Value)| {
                    let id = || <i32 as mlua::FromLua>::from_lua(argument.clone(), lua);
                    Ok(match operation {
                        0 => Value::Boolean(lua_boolean_property(lua, &argument)?.is_some_and(
                            |property| {
                                let active = state.option(property.id);
                                if property.id == bmz_skin_document::SKIN_OPTION_BMZ_INPUT_BASE + 1
                                    && active
                                {
                                    self.result_panel_bindings.observe_e2(lua, state);
                                }
                                active ^ property.negated
                            },
                        )),
                        1 => Value::Integer(
                            lua_property_id(lua, &argument, PropertyFamily::Integer)?.map_or(
                                0,
                                |id| {
                                    if let Some(id) = bmz_skin_document::mixer::panel_number_id(id)
                                        && let Some(mix) = pending_panel()
                                        && let Some(n) = bmz_skin_document::mixer::number(&mix, id)
                                    {
                                        return n;
                                    }
                                    state.number(id)
                                },
                            ),
                        ),
                        2 => Value::Integer(state.exscore()),
                        3 | 4 => Value::Number(
                            lua_property_id(lua, &argument, PropertyFamily::Float)?.map_or(
                                0.0,
                                |id| {
                                    if matches!(id, 10..=16 | 20..=25)
                                        && let Some(mix) = pending_panel()
                                        && let Some(v) = bmz_skin_document::mixer::slider(&mix, id)
                                    {
                                        return f64::from(v);
                                    }
                                    state.float(id)
                                },
                            ),
                        ),
                        5 => Value::String(
                            lua.create_string(
                                lua_property_id(lua, &argument, PropertyFamily::String)?
                                    .map_or_else(String::new, |id| state.text(id)),
                            )?,
                        ),
                        6 => {
                            let id = id()?;
                            let mut timers = self
                                .custom_timers
                                .lock()
                                .map_err(|_| mlua::Error::runtime("custom timer lock poisoned"))?;
                            let start = match timers.values.get(&id).copied() {
                                Some(custom) => custom,
                                None => stable_app_timer_start(
                                    &mut timers.app_timer_starts,
                                    id,
                                    state.timer_start_us(id),
                                    state.timer(id),
                                ),
                            };
                            Value::Integer(start.unwrap_or(i64::from(TIMER_OFF_VALUE)))
                        }
                        7 => {
                            let id = id()?;
                            let value = if let Some(id) =
                                bmz_skin_document::mixer::panel_button_id(id)
                                && let Some(mix) = pending_panel()
                                && let Some(v) = bmz_skin_document::mixer::button(&mix, id)
                            {
                                v
                            } else {
                                state.event_index(id)
                            };
                            Value::Integer(i64::from(value))
                        }
                        8 => Value::Integer(i64::from(state.gauge_type())),
                        9 => Value::Integer(state.time_us_i64()),
                        10 => Value::Integer(state.judge(id()?)),
                        11 => create_main_state_offset_table(lua, state.offset(id()?))?,
                        12 => Value::Integer(state.total_play_counts_in_session()),
                        13 => Value::Integer(state.total_play_notes_in_session()),
                        14 => Value::Integer(state.score_date_sec_time()),
                        16 => Value::Integer(i64::from(state.screen_size()[0])),
                        17 => Value::Integer(i64::from(state.screen_size()[1])),
                        18 => Value::Number(state.float(111)),
                        19 => Value::Number(state.float(112)),
                        20 => Value::Number(state.float(115)),
                        21 => Value::Integer(state.number(150)),
                        22 => Value::Integer(state.number(121)),
                        23 => Value::Number(state.gauge()),
                        24 => Value::Boolean(lua_key_pressed(&argument, |code| {
                            state.key_pressed(code)
                        })),
                        25 => {
                            // beatoraja runs custom events only; others are a no-op.
                            self.events.execute(
                                lua_to_int(&argument),
                                lua_to_int(&second),
                                lua_to_int(&third),
                                state,
                            );
                            Value::Boolean(true)
                        }
                        26 | 27 => {
                            // Only `act` / event actions reach the app, so a draw
                            // callback never replays a sound every frame.
                            if self.events.in_event()
                                && let Some((path, volume)) =
                                    lua_audio_path_and_volume(argument, second)
                                && let Some(path) = self.events.resolve_audio_path(&path)
                            {
                                let action = if operation == 26 {
                                    SkinAudioActionKind::Play
                                } else {
                                    SkinAudioActionKind::Loop
                                };
                                self.events.push_effect(SkinLuaEffect::Audio(SkinAudioActionDef {
                                    action,
                                    path,
                                    // beatoraja clamps the skin volume to 0..=2.
                                    volume: volume.clamp(0.0, 2.0) as f32,
                                }));
                            }
                            Value::Boolean(true)
                        }
                        28 => {
                            if self.events.in_event()
                                && let Value::String(path) = &argument
                                && let Some(path) =
                                    self.events.resolve_audio_path(&path.to_string_lossy())
                            {
                                self.events.push_effect(SkinLuaEffect::Audio(SkinAudioActionDef {
                                    action: SkinAudioActionKind::Stop,
                                    path,
                                    volume: 1.0,
                                }));
                            }
                            Value::Boolean(true)
                        }
                        29..=31 => {
                            let channel = usize::from(operation - 29);
                            let value = lua_to_float(&argument);
                            self.events.set_volume(channel, value);
                            self.events.push_effect(SkinLuaEffect::SetVolume {
                                channel: [
                                    SkinVolumeChannel::System,
                                    SkinVolumeChannel::Key,
                                    SkinVolumeChannel::Bgm,
                                ][channel],
                                value: value as f32,
                            });
                            Value::Boolean(true)
                        }
                        // beatoraja reads the live audio config, including a
                        // value set earlier in this frame.
                        32..=34 => {
                            let channel = usize::from(operation - 32);
                            Value::Number(self.events.volume(channel).unwrap_or_else(|| {
                                state.number(57 + channel as i32) as f64 / 100.0
                            }))
                        }
                        15 => {
                            let id = id()?;
                            if !(10_000..=19_999).contains(&id) {
                                return Err(mlua::Error::runtime(
                                    "only custom timers are writable",
                                ));
                            }
                            let start = <i64 as mlua::FromLua>::from_lua(second, lua)?;
                            let value = (start != i64::from(TIMER_OFF_VALUE) && start != i64::MIN)
                                .then_some(start);
                            let mut timers = self
                                .custom_timers
                                .lock()
                                .map_err(|_| mlua::Error::runtime("custom timer lock poisoned"))?;
                            // beatoraja ignores writes to active (function-backed) timers.
                            if !timers.active.contains(&id) {
                                timers.values.insert(id, value);
                            }
                            Value::Boolean(true)
                        }
                        35 => {
                            let entries = state.difficulty_tables();
                            let tables = lua.create_table_with_capacity(entries.len(), 0)?;
                            for (index, entry) in entries.into_iter().enumerate() {
                                let table = lua.create_table_with_capacity(0, 4)?;
                                table.raw_set("symbol", entry.symbol)?;
                                table.raw_set("level", entry.level)?;
                                table.raw_set("name", entry.name)?;
                                table.raw_set("source_url", entry.source_url)?;
                                tables.raw_set(index + 1, table)?;
                            }
                            Value::Table(tables)
                        }
                        36 => Value::Boolean(lua_key_pressed(&argument, |code| {
                            crate::lua_keyboard_pressed(&input.keyboard_presses, code)
                        })),
                        37 => Value::Boolean(
                            lua_input_index(&argument, 63)
                                .is_some_and(|index| input.assigned_inputs & (1 << index) != 0),
                        ),
                        38..=41 => Value::Boolean(input.e_buttons[usize::from(operation - 38)]),
                        42 | 43 => {
                            let buttons = if operation == 42 {
                                input.mouse_buttons
                            } else {
                                input.mouse_presses
                            };
                            Value::Boolean(
                                lua_input_index(&argument, 4)
                                    .is_some_and(|button| buttons & (1 << button) != 0),
                            )
                        }
                        44 | 45 => Value::Number(input.mouse_position[usize::from(operation - 44)]),
                        play_audio_api::FIRST..=play_audio_api::LAST => play_audio_api::dispatch(
                            operation,
                            state,
                            &self.events,
                            &argument,
                            &second,
                            &third,
                        )?,
                        RESULT_PANEL => {
                            Value::String(lua.create_string(match state.result_panel() {
                                Some(1) => "ranking",
                                Some(2) => "graph",
                                _ => "none",
                            })?)
                        }
                        RESULT_AVAILABLE => Value::Boolean(state.option(51)),
                        RESULT_SCOPE => {
                            Value::String(lua.create_string(
                                if state.option(
                                    bmz_skin_document::SKIN_OPTION_BMZ_RESULT_IR_SCOPE_RIVAL,
                                ) {
                                    "rival"
                                } else {
                                    "global"
                                },
                            )?)
                        }
                        RESULT_SELECT_ARROWS => Value::Boolean(
                            state.result_panel().is_some()
                                && (state.key_pressed(21) || state.key_pressed(22)),
                        ),
                        _ => return Err(mlua::Error::runtime("unknown main_state operation")),
                    })
                },
            )?;
            let previous = self.dispatch.raw_get(1)?;
            self.dispatch.raw_set(1, dispatch)?;
            let _guard = RuntimeDispatchGuard { slot: &self.dispatch, previous };
            Ok(run())
        })
    }
}

struct RuntimeDispatchGuard<'a> {
    slot: &'a Table,
    previous: Value,
}

impl Drop for RuntimeDispatchGuard<'_> {
    fn drop(&mut self) {
        let _ = self.slot.raw_set(1, self.previous.clone());
    }
}

/// Install stable accessors before the clean VM executes the skin so even
/// `local number = main_state.number` follows the current callback's state.
pub(super) fn install_runtime_main_state_dispatch(lua: &Lua) -> mlua::Result<Table> {
    let main_state: Table = lua.globals().get("bmz_main_state")?;
    // Private numeric slot avoids resolving a named registry key for every
    // main_state access. The borrowed dispatcher is cleared before its Lua
    // scope expires; access outside a callback uses the load-time provider.
    let dispatch_slot = lua.create_table_with_capacity(1, 0)?;
    lua.set_named_registry_value("bmz.result_select", dispatch_slot.clone())?;
    // Keep the stable accessor in Lua: entering Rust just to call the scoped
    // Rust dispatcher adds a second protected call for every property read.
    // Captured accessors still follow the private slot and its nesting guard.
    let accessor_factory: Function = lua
        .load(
            r#"return function(slot, operation, original)
                return function(argument)
                    local dispatch = slot[1]
                    if dispatch ~= nil then return dispatch(operation, argument) end
                    return original(argument)
                end
            end"#,
        )
        .set_name("bmz:main_state_accessor")
        .eval()?;
    for (operation, field) in [
        "option",
        "number",
        "exscore",
        "float",
        "float_number",
        "text",
        "timer",
        "event_index",
        "gauge_type",
        "time",
        "judge",
        "offset",
        "total_play_counts_in_session",
        "total_play_notes_in_session",
        "score_date_sec_time",
    ]
    .into_iter()
    .enumerate()
    .chain([
        (16, "screen_width"),
        (17, "screen_height"),
        (18, "rate"),
        (19, "rate_best"),
        (20, "rate_rival"),
        (21, "exscore_best"),
        (22, "exscore_rival"),
        (23, "gauge"),
        (24, "key_pressed"),
        (28, "audio_stop"),
        (29, "set_volume_sys"),
        (30, "set_volume_key"),
        (31, "set_volume_bg"),
        (32, "volume_sys"),
        (33, "volume_key"),
        (34, "volume_bg"),
        (35, "difficulty_tables"),
        (36, "key_just_pressed"),
        (37, "input_pressed"),
        (38, "start_pressed"),
        (39, "select_pressed"),
        (40, "e3_pressed"),
        (41, "e4_pressed"),
        (42, "mouse_pressed"),
        (43, "mouse_just_pressed"),
        (44, "mouse_x"),
        (45, "mouse_y"),
    ]) {
        let original: Function =
            main_state.get(if field == "float" { "float_number" } else { field })?;
        let accessor = accessor_factory.call::<Function>((
            dispatch_slot.clone(),
            operation as u8,
            original,
        ))?;
        main_state.set(field, accessor)?;
    }
    main_state.set("e1_pressed", main_state.get::<Function>("start_pressed")?)?;
    main_state.set("e2_pressed", main_state.get::<Function>("select_pressed")?)?;
    play_audio_api::bind(lua, &main_state, &dispatch_slot)?;
    let timer_dispatch = dispatch_slot.clone();
    main_state.set(
        "set_timer",
        lua.create_function(move |_, (id, value): (i32, Option<i64>)| {
            match timer_dispatch.raw_get::<Value>(1)? {
                // LuaJ's LuaValue.tolong() maps nil to a start at zero, not OFF.
                Value::Function(dispatch) => {
                    dispatch.call::<Value>((15_u8, id, value.unwrap_or(0)))
                }
                _ => Ok(Value::Boolean(true)),
            }
        })?,
    )?;
    for (operation, field) in [(26_u8, "audio_play"), (27, "audio_loop")] {
        let original: Function = main_state.get(field)?;
        let audio_dispatch = dispatch_slot.clone();
        main_state.set(
            field,
            lua.create_function(move |_, (path, volume): (Value, Value)| {
                match audio_dispatch.raw_get::<Value>(1)? {
                    Value::Function(dispatch) => dispatch.call::<Value>((operation, path, volume)),
                    _ => original.call::<Value>((path, volume)),
                }
            })?,
        )?;
    }
    let event_dispatch = dispatch_slot.clone();
    main_state.set(
        "event_exec",
        lua.create_function(move |_, (id, arg1, arg2): (Value, Value, Value)| {
            match event_dispatch.raw_get::<Value>(1)? {
                Value::Function(dispatch) => dispatch.call::<Value>((25_u8, id, arg1, arg2)),
                // Outside a callback no custom event can run, as during skin load.
                _ => Ok(Value::Boolean(true)),
            }
        })?,
    )?;
    install_main_state_read_helpers(lua, &main_state)?;
    Ok(dispatch_slot)
}

enum LuaRuntimeEvaluatedValue {
    Nil,
    Boolean(bool),
    Integer(i64),
    Number(f64),
    String(String),
}

impl LuaRuntimeEvaluatedValue {
    fn from_lua(value: Value) -> mlua::Result<Self> {
        match value {
            Value::Nil => Ok(Self::Nil),
            Value::Boolean(value) => Ok(Self::Boolean(value)),
            Value::Integer(value) => Ok(Self::Integer(value)),
            Value::Number(value) => Ok(Self::Number(value)),
            Value::String(value) => Ok(Self::String(value.to_string_lossy())),
            value => Err(mlua::Error::runtime(format!(
                "Lua callback returned unsupported {} value",
                value.type_name()
            ))),
        }
    }

    fn type_name(&self) -> &'static str {
        match self {
            Self::Nil => "nil",
            Self::Boolean(_) => "boolean",
            Self::Integer(_) | Self::Number(_) => "number",
            Self::String(_) => "string",
        }
    }

    fn into_text(self) -> Option<String> {
        match self {
            Self::Nil => Some("nil".to_string()),
            Self::Boolean(value) => Some(value.to_string()),
            Self::Integer(value) => Some(value.to_string()),
            Self::Number(value) if value.is_finite() => Some(value.to_string()),
            Self::String(value) => Some(value),
            Self::Number(_) => None,
        }
    }
}
use super::*;
