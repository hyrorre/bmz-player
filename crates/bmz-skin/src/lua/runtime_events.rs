//! Runtime execution of Lua `act` functions and `customEvents`.
//!
//! beatoraja runs a Lua `act` through `SkinLuaAccessor.loadEvent` when clicked,
//! updates `customEvents` once per frame after the custom timers
//! (`Skin.updateCustomObjects`), and `main_state.event_exec(id)` runs only the
//! custom events `1000..=1999` (`MainState.executeEvent`). Effects that leave
//! the VM are queued as [`SkinLuaEffect`] for the app.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize};

use super::*;
use bmz_skin_document::mixer::{MixerEdit, MixerSettings, panel_button_id};

/// Effects kept until the app drains them after a frame.
pub(super) const LUA_RUNTIME_EFFECT_LIMIT: usize = 256;
/// beatoraja has no limit and overflows its stack on recursive `event_exec`.
pub(super) const LUA_EVENT_NESTING_LIMIT: u32 = 16;
/// `SkinProperty.EVENT_CUSTOM_BEGIN..=EVENT_CUSTOM_END`.
pub(super) const LUA_CUSTOM_EVENT_IDS: std::ops::RangeInclusive<i32> = 1000..=1999;

#[derive(Debug, Clone)]
pub(super) struct LuaEventCallback {
    pub(super) path: String,
    pub(super) function: Function,
}

#[derive(Debug, Clone)]
pub(super) enum LuaCustomEventAction {
    Function(LuaEventCallback),
    /// An event ID: custom events stay in the VM, built-ins go to the app.
    Builtin(i32),
}

#[derive(Debug, Clone)]
pub(super) enum LuaCustomEventCondition {
    Function(LuaEventCallback),
    /// A boolean property ID; negative IDs are negated like beatoraja's factory.
    Option(i32),
}

#[derive(Debug, Clone)]
pub(super) struct LuaCustomEvent {
    pub(super) action: Option<LuaCustomEventAction>,
    pub(super) condition: Option<LuaCustomEventCondition>,
    pub(super) min_interval_ms: i64,
    /// False for events already converted to declarative skin audio. They are
    /// not updated here, but `event_exec` still runs their action.
    pub(super) observed: bool,
    pub(super) last_execute_us: Option<i64>,
}

#[derive(Debug, Default)]
struct PendingMixer {
    value: Option<MixerSettings>,
    /// Select can reject a click after Lua has predicted its result. Keep one
    /// bit per button until an absolute edit has superseded that prediction.
    predicted_buttons: u32,
}

#[derive(Debug)]
pub(super) struct LuaRuntimeEvents {
    skin_path: PathBuf,
    path_context: Option<SkinPathContext>,
    events: Mutex<BTreeMap<i32, LuaCustomEvent>>,
    effects: Mutex<Vec<SkinLuaEffect>>,
    effects_overflowed: AtomicBool,
    depth: AtomicU32,
    /// System / key / BGM volumes set this frame, until the app applies them.
    volumes: Mutex<[Option<f64>; 3]>,
    mixer: Mutex<PendingMixer>,
    failed: Mutex<BTreeSet<String>>,
    failure_count: AtomicUsize,
}

pub(super) struct LuaEventGuard<'a> {
    depth: &'a AtomicU32,
}

impl Drop for LuaEventGuard<'_> {
    fn drop(&mut self) {
        self.depth.fetch_sub(1, Ordering::Relaxed);
    }
}

impl LuaRuntimeEvents {
    pub(super) fn new(
        skin_path: &Path,
        path_context: Option<SkinPathContext>,
        events: BTreeMap<i32, LuaCustomEvent>,
    ) -> Self {
        Self {
            skin_path: skin_path.to_path_buf(),
            path_context,
            events: Mutex::new(events),
            effects: Mutex::new(Vec::new()),
            effects_overflowed: AtomicBool::new(false),
            depth: AtomicU32::new(0),
            volumes: Mutex::new([None; 3]),
            mixer: Mutex::default(),
            failed: Mutex::new(BTreeSet::new()),
            failure_count: AtomicUsize::new(0),
        }
    }

    pub(super) fn has_observed_events(&self) -> bool {
        self.events.lock().is_ok_and(|events| events.values().any(|event| event.observed))
    }

    /// Observed custom events in ID order, like beatoraja's update loop.
    pub(super) fn observed_ids(&self) -> Vec<i32> {
        self.events
            .lock()
            .map(|events| {
                events.iter().filter(|(_, event)| event.observed).map(|(id, _)| *id).collect()
            })
            .unwrap_or_default()
    }

    /// Conditions run every frame, including while the minimum interval waits.
    pub(super) fn condition(&self, id: i32) -> Option<LuaCustomEventCondition> {
        self.events.lock().ok()?.get(&id)?.condition.clone()
    }

    /// Check after the condition: it may have executed this event itself.
    pub(super) fn is_due(&self, id: i32, now_us: i64) -> bool {
        let Ok(events) = self.events.lock() else { return false };
        let Some(event) = events.get(&id) else { return false };
        event
            .last_execute_us
            .is_none_or(|last| now_us.saturating_sub(last) / 1_000 >= event.min_interval_ms)
    }

    /// Marks one level of `act` / event execution. None at the nesting limit.
    pub(super) fn enter(&self) -> Option<LuaEventGuard<'_>> {
        let depth = self.depth.fetch_add(1, Ordering::Relaxed);
        let guard = LuaEventGuard { depth: &self.depth };
        (depth < LUA_EVENT_NESTING_LIMIT).then_some(guard)
    }

    /// Whether an `act` or event action is running (effects are accepted only then).
    pub(super) fn in_event(&self) -> bool {
        self.depth.load(Ordering::Relaxed) > 0
    }

    pub(super) fn push_effect(&self, effect: SkinLuaEffect) -> bool {
        let Ok(mut effects) = self.effects.lock() else { return false };
        if effects.len() < LUA_RUNTIME_EFFECT_LIMIT {
            effects.push(effect);
            return true;
        } else if !self.effects_overflowed.swap(true, Ordering::Relaxed) {
            tracing::warn!(
                skin = %self.skin_path.display(),
                limit = LUA_RUNTIME_EFFECT_LIMIT,
                "Lua skin requested too many effects in one frame; dropping the rest"
            );
        }
        false
    }

    pub(super) fn mixer(&self) -> Option<MixerSettings> {
        self.mixer.lock().ok()?.value
    }

    pub(super) fn edit_mixer(&self, mut mix: MixerSettings, edit: MixerEdit) -> bool {
        let Ok(mut pending) = self.mixer.lock() else { return false };
        let button = match edit {
            MixerEdit::Type(i, _) => 1 << (20 + i),
            MixerEdit::Enabled(i, _) => 1 << (23 + i),
            MixerEdit::Target(i, _) => 1 << (26 + i),
            MixerEdit::Equalizer(_) => 1 << 29,
            MixerEdit::Gain(..) | MixerEdit::ResetGains | MixerEdit::Param(..) => 0,
        };
        let before = mix;
        edit.apply(&mut mix);
        if before == mix && pending.predicted_buttons & button == 0 {
            return true;
        }
        if !self.push_effect(SkinLuaEffect::Mixer(edit)) {
            return false;
        }
        pending.value = Some(mix);
        pending.predicted_buttons &= !button;
        true
    }

    pub(super) fn set_volume(&self, channel: usize, value: f64) {
        if let Ok(mut volumes) = self.volumes.lock() {
            volumes[channel] = Some(value);
        }
    }

    pub(super) fn volume(&self, channel: usize) -> Option<f64> {
        self.volumes.lock().ok().and_then(|volumes| volumes[channel])
    }

    pub(super) fn clear_audio_overrides(&self) {
        if let Ok(mut mixer) = self.mixer.lock() {
            *mixer = PendingMixer::default();
        }
        if let Ok(mut volumes) = self.volumes.lock() {
            *volumes = [None; 3];
        }
    }

    pub(super) fn take_effects(&self) -> Vec<SkinLuaEffect> {
        self.effects.lock().map(|mut effects| std::mem::take(&mut *effects)).unwrap_or_default()
    }

    /// The existing file inside the skin's allowed roots, as an absolute path
    /// the app can decode without the path context. None when missing.
    pub(super) fn resolve_audio_path(&self, requested: &str) -> Option<String> {
        let Some(path_context) = &self.path_context else {
            return Some(requested.to_string());
        };
        match path_context.resolve_file(requested) {
            Ok(path) => Some(path.to_string_lossy().into_owned()),
            Err(_) => {
                self.log_failure_once(
                    &format!("audio:{requested}"),
                    "skin audio file not found; the sound is skipped",
                );
                None
            }
        }
    }

    pub(super) fn failure_count(&self) -> usize {
        self.failure_count.load(Ordering::Relaxed)
    }

    pub(super) fn log_failure_once(&self, path: &str, error: &str) {
        if !self.failed.lock().is_ok_and(|mut failed| failed.insert(path.to_string())) {
            return;
        }
        self.failure_count.fetch_add(1, Ordering::Relaxed);
        tracing::warn!(
            skin = %self.skin_path.display(),
            field_path = path,
            classification = "ERROR",
            error,
            "Lua event failed; continuing like beatoraja"
        );
    }

    /// Calls an `act` / event function. Errors are logged once and swallowed,
    /// like beatoraja's `loadEvent` wrapper.
    pub(super) fn call(&self, callback: &LuaEventCallback, arg1: i32, arg2: i32) -> bool {
        let Some(_guard) = self.enter() else {
            self.log_failure_once(&callback.path, "Lua event nesting limit reached");
            return false;
        };
        if let Err(error) = callback.function.call::<()>((arg1, arg2)) {
            self.log_failure_once(&callback.path, &error.to_string());
            return false;
        }
        true
    }

    /// beatoraja `MainState.executeEvent(id, arg1, arg2)`: only custom events
    /// run. Must be called with a bound `main_state` dispatcher.
    pub(super) fn execute(&self, id: i32, arg1: i32, arg2: i32, state: &dyn LuaMainState) {
        if !LUA_CUSTOM_EVENT_IDS.contains(&id) {
            return;
        }
        let Some(action) = self
            .events
            .lock()
            .ok()
            .and_then(|events| events.get(&id).map(|event| event.action.clone()))
        else {
            return;
        };
        match action {
            Some(LuaCustomEventAction::Function(callback)) => {
                self.call(&callback, arg1, arg2);
            }
            Some(LuaCustomEventAction::Builtin(event)) if LUA_CUSTOM_EVENT_IDS.contains(&event) => {
                // EventFactory routes numeric custom IDs through MainState too.
                // Count numeric actions as a level so all-numeric cycles are bounded.
                let Some(_guard) = self.enter() else {
                    self.log_failure_once(
                        &format!("$.customEvents[id={id}].action"),
                        "Lua event nesting limit reached",
                    );
                    return;
                };
                self.execute(event, arg1, arg2, state);
            }
            Some(LuaCustomEventAction::Builtin(event)) => {
                // Select button events and Lua setters share one ordered mixer.
                // The app still handles the click, including its input guards.
                if self.push_effect(SkinLuaEffect::Event { id: event, arg1, arg2 })
                    && let Some(button) = panel_button_id(event)
                    && state.select_mixer_panel()
                    && let Ok(mut pending) = self.mixer.lock()
                {
                    let mix = pending.value.get_or_insert_with(|| state.mixer());
                    bmz_skin_document::mixer::click(mix, button, arg1);
                    pending.predicted_buttons |= 1 << button;
                }
            }
            None => {}
        }
        if let Ok(mut events) = self.events.lock()
            && let Some(event) = events.get_mut(&id)
        {
            event.last_execute_us = Some(state.time_us_i64());
        }
    }
}

/// LuaJ `toint()`: numbers truncate, numeric strings parse, anything else is 0.
pub(super) fn lua_to_int(value: &Value) -> i32 {
    fn truncate(value: f64) -> i32 {
        if value.is_finite() {
            value.trunc().clamp(i32::MIN as f64, i32::MAX as f64) as i32
        } else {
            0
        }
    }
    match value {
        Value::Integer(value) => *value as i32,
        Value::Number(value) => truncate(*value),
        Value::String(text) => text.to_string_lossy().trim().parse::<f64>().map_or(0, truncate),
        _ => 0,
    }
}

/// LuaJ `tofloat()`: numbers and numeric strings, anything else is 0.
pub(super) fn lua_to_float(value: &Value) -> f64 {
    let value = match value {
        Value::Integer(value) => *value as f64,
        Value::Number(value) => *value,
        Value::String(text) => text.to_string_lossy().trim().parse::<f64>().unwrap_or(0.0),
        _ => 0.0,
    };
    if value.is_finite() { value } else { 0.0 }
}

/// Reads `customEvents` from the clean runtime VM. Later definitions of an ID
/// replace earlier ones, like beatoraja's `IntMap.put`.
pub(super) fn lua_custom_events_from_root(
    root: &Value,
    declarative_ids: &BTreeSet<i32>,
) -> mlua::Result<BTreeMap<i32, LuaCustomEvent>> {
    let mut events = BTreeMap::new();
    let Value::Table(root) = root else { return Ok(events) };
    let Ok(definitions) = root.get::<Table>("customEvents") else { return Ok(events) };
    for (index, definition) in definitions.sequence_values::<Value>().enumerate() {
        let Value::Table(definition) = definition? else { continue };
        let id = match definition.get::<Value>("id")? {
            value @ (Value::Integer(_) | Value::Number(_) | Value::String(_)) => lua_to_int(&value),
            _ => continue,
        };
        let path = format!("$.customEvents[{}]", index + 1);
        let callback = |field: &str, function: Function| LuaEventCallback {
            path: format!("{path}.{field}"),
            function,
        };
        let action = match definition.get::<Value>("action")? {
            Value::Function(function) => {
                Some(LuaCustomEventAction::Function(callback("action", function)))
            }
            value @ (Value::Integer(_) | Value::Number(_)) => {
                Some(LuaCustomEventAction::Builtin(lua_to_int(&value)))
            }
            Value::String(name) => {
                bmz_skin_document::result_destination_id("act", &name.to_string_lossy())
                    .map(LuaCustomEventAction::Builtin)
            }
            _ => None,
        };
        let condition = match definition.get::<Value>("condition")? {
            Value::Function(function) => {
                Some(LuaCustomEventCondition::Function(callback("condition", function)))
            }
            value @ (Value::Integer(_) | Value::Number(_)) => {
                Some(LuaCustomEventCondition::Option(lua_to_int(&value)))
            }
            _ => None,
        };
        let min_interval_ms = i64::from(lua_to_int(&definition.get::<Value>("minInterval")?));
        events.insert(
            id,
            LuaCustomEvent {
                action,
                condition,
                min_interval_ms,
                observed: !declarative_ids.contains(&id),
                last_execute_us: None,
            },
        );
    }
    Ok(events)
}

/// Whether the skin root has `customEvents` that need the runtime VM.
pub(super) fn lua_root_has_runtime_custom_events(
    root: &Value,
    declarative_ids: &BTreeSet<i32>,
) -> bool {
    lua_custom_events_from_root(root, declarative_ids).is_ok_and(|events| {
        events
            .values()
            .any(|event| event.observed && (event.action.is_some() || event.condition.is_some()))
    })
}
