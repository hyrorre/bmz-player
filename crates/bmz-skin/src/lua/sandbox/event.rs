use super::*;

const LUA_LOAD_GRAPHICS_WIDTH: i32 = 1920;
const LUA_LOAD_GRAPHICS_HEIGHT: i32 = 1080;

#[derive(Debug)]
pub(super) struct EventObserveBoolState {
    is_on: bool,
}

#[derive(Debug)]
pub(super) struct EventObserveTimerState {
    value: i32,
}

#[derive(Debug)]
pub(super) struct EventMinIntervalState {
    last_execution_ms: Option<i32>,
}

/// beatoraja の `EventUtility` 相当。CustomEvent 用 callback 生成器を提供する。
pub(super) fn create_event_util_module(lua: &Lua) -> mlua::Result<Value> {
    let table = lua.create_table()?;

    table.set(
        "event_observe_turn_true",
        lua.create_function(|lua, (observed, action): (Function, Function)| {
            let state = Arc::new(Mutex::new(EventObserveBoolState { is_on: false }));
            lua.create_function(move |_, ()| {
                let on = observed.call::<bool>(())?;
                let mut state = state
                    .lock()
                    .map_err(|_| mlua::Error::external("event observe lock poisoned"))?;
                if state.is_on != on {
                    state.is_on = on;
                    if state.is_on {
                        action.call::<()>(())?;
                    }
                }
                Ok(true)
            })
        })?,
    )?;

    table.set(
        "event_observe_timer",
        lua.create_function(|lua, (timer, action): (Function, Function)| {
            let state = Arc::new(Mutex::new(EventObserveTimerState { value: TIMER_OFF_VALUE }));
            lua.create_function(move |_, ()| {
                let value = timer.call::<i32>(())?;
                let mut state =
                    state.lock().map_err(|_| mlua::Error::external("event timer lock poisoned"))?;
                if value != state.value && value != TIMER_OFF_VALUE {
                    state.value = value;
                    action.call::<()>(())?;
                }
                Ok(true)
            })
        })?,
    )?;

    table.set(
        "event_observe_timer_on",
        lua.create_function(|lua, (timer, action): (Function, Function)| {
            let state = Arc::new(Mutex::new(EventObserveBoolState { is_on: false }));
            lua.create_function(move |_, ()| {
                let on = timer.call::<i32>(())? != TIMER_OFF_VALUE;
                let mut state = state
                    .lock()
                    .map_err(|_| mlua::Error::external("event timer-on lock poisoned"))?;
                if state.is_on != on {
                    state.is_on = on;
                    if state.is_on {
                        action.call::<()>(())?;
                    }
                }
                Ok(true)
            })
        })?,
    )?;

    table.set(
        "event_observe_timer_off",
        lua.create_function(|lua, (timer, action): (Function, Function)| {
            let state = Arc::new(Mutex::new(EventObserveBoolState { is_on: true }));
            lua.create_function(move |_, ()| {
                let off = timer.call::<i32>(())? == TIMER_OFF_VALUE;
                let mut state = state
                    .lock()
                    .map_err(|_| mlua::Error::external("event timer-off lock poisoned"))?;
                if state.is_on != off {
                    state.is_on = off;
                    if state.is_on {
                        action.call::<()>(())?;
                    }
                }
                Ok(true)
            })
        })?,
    )?;

    table.set(
        "event_min_interval",
        lua.create_function(|lua, (min_interval_ms, action): (i32, Function)| {
            let state = Arc::new(Mutex::new(EventMinIntervalState { last_execution_ms: None }));
            lua.create_function(move |_, ()| {
                let now = lua_load_now_ms();
                let mut state = state
                    .lock()
                    .map_err(|_| mlua::Error::external("event interval lock poisoned"))?;
                let should_run = state
                    .last_execution_ms
                    .is_none_or(|last| now.saturating_sub(last) >= min_interval_ms);
                if should_run {
                    state.last_execution_ms = Some(now);
                    action.call::<()>(())?;
                }
                Ok(true)
            })
        })?,
    )?;

    Ok(Value::Table(table))
}

pub(super) fn create_luajava_stub(lua: &Lua) -> mlua::Result<Value> {
    let table = lua.create_table()?;
    table.set(
        "bindClass",
        lua.create_function(|lua, class_name: String| match class_name.as_str() {
            "com.badlogic.gdx.Gdx" => create_luajava_gdx_stub(lua),
            "com.badlogic.gdx.controllers.Controllers" => create_luajava_controllers_stub(lua),
            _ => create_luajava_object_stub(lua),
        })?,
    )?;
    table.set(
        "newInstance",
        lua.create_function(|lua, (_class_name, _args): (String, Variadic<Value>)| {
            create_luajava_object_stub(lua)
        })?,
    )?;
    // LuaJ's `luajava.new(class, ...)` takes a bound class instead of a name.
    // It returns the same inert stub; no Java object or file is created.
    table.set(
        "new",
        lua.create_function(|lua, _: Variadic<Value>| create_luajava_object_stub(lua))?,
    )?;
    table.set(
        "createProxy",
        lua.create_function(|lua, _: Variadic<Value>| create_luajava_object_stub(lua))?,
    )?;
    Ok(Value::Table(table))
}

// main_state uses operations 1..=45 in the shared runtime dispatcher.
pub(super) const RESULT_SELECT_ARROWS: u8 = 46;
pub(super) const RESULT_PANEL: u8 = 47;
pub(super) const RESULT_AVAILABLE: u8 = 48;
pub(super) const RESULT_SCOPE: u8 = 49;

pub(super) fn install_result_api(lua: &Lua, bmz: &Table) -> mlua::Result<()> {
    let result = lua.create_table()?;
    for (name, op) in [
        ("panel", RESULT_PANEL),
        ("ranking_available", RESULT_AVAILABLE),
        ("ir_scope", RESULT_SCOPE),
    ] {
        result.set(
            name,
            lua.create_function(move |lua, ()| {
                if let Some(slot) =
                    lua.named_registry_value::<Option<Table>>("bmz.result_select")?
                    && let Some(dispatch) = slot.raw_get::<Option<Function>>(1)?
                {
                    return dispatch.call::<Value>(op);
                }
                Ok(match op {
                    RESULT_AVAILABLE => Value::Boolean(false),
                    RESULT_SCOPE => Value::String(lua.create_string("global")?),
                    _ => Value::String(lua.create_string("none")?),
                })
            })?,
        )?;
    }
    bmz.set("result", result)?;
    let event = lua.create_table()?;
    event.set("RESULT_PANEL_GRAPH", bmz_skin_document::SKIN_EVENT_RESULT_PANEL_GRAPH)?;
    event.set("RESULT_PANEL_RANKING", bmz_skin_document::SKIN_EVENT_RESULT_PANEL_IR)?;
    event.set("RESULT_PANEL_TOGGLE", bmz_skin_document::SKIN_EVENT_RESULT_PANEL_TOGGLE)?;
    event.set("RESULT_IR_GLOBAL", bmz_skin_document::SKIN_EVENT_IR_SCOPE_GLOBAL)?;
    event.set("RESULT_IR_RIVAL", bmz_skin_document::SKIN_EVENT_IR_SCOPE_RIVAL)?;
    event.set("RESULT_IR_TOGGLE", bmz_skin_document::SKIN_EVENT_IR_SCOPE_TOGGLE)?;
    bmz.set("event", event)
}

pub(super) fn create_luajava_gdx_stub(lua: &Lua) -> mlua::Result<Value> {
    let gdx = lua.create_table()?;
    let input = lua.create_table()?;
    // Only virtual SELECT gets the Result shortcut. Keep logical E2 unchanged.
    input.set(
        "isKeyPressed",
        lua.create_function(|lua, (_self, key): (Value, Value)| {
            if !matches!(key, Value::Integer(900001) | Value::Number(900001.0)) {
                return Ok(false);
            }
            let Some(state) = lua.globals().raw_get::<Option<Table>>("bmz_main_state")? else {
                return Ok(false);
            };
            if state
                .raw_get::<Function>("option")?
                .call::<bool>(bmz_skin_document::SKIN_OPTION_BMZ_INPUT_BASE + 1)?
            {
                return Ok(true);
            }
            let Some(slot) = lua.named_registry_value::<Option<Table>>("bmz.result_select")? else {
                return Ok(false);
            };
            match slot.raw_get::<Option<Function>>(1)? {
                Some(dispatch) => dispatch.call(RESULT_SELECT_ARROWS),
                None => Ok(false),
            }
        })?,
    )?;
    gdx.set("input", input)?;
    let graphics = lua.create_table()?;
    graphics
        .set("getWidth", lua.create_function(|_, _self: Value| Ok(LUA_LOAD_GRAPHICS_WIDTH))?)?;
    graphics
        .set("getHeight", lua.create_function(|_, _self: Value| Ok(LUA_LOAD_GRAPHICS_HEIGHT))?)?;
    gdx.set("graphics", graphics)?;
    Ok(Value::Table(gdx))
}

pub(super) fn create_luajava_controllers_stub(lua: &Lua) -> mlua::Result<Value> {
    let controllers = lua.create_table()?;
    controllers.set(
        "getControllers",
        lua.create_function(|lua, _self: Value| {
            let list = lua.create_table()?;
            // libGDX Array exposes `size` as a numeric field. Returning an
            // empty list is the neutral load-time value and prevents skins
            // from treating the generic truthy object stub as live input.
            list.set("size", 0)?;
            list.set(
                "get",
                lua.create_function(|_, (_self, _index): (Value, Value)| Ok(Value::Nil))?,
            )?;
            list.set("first", lua.create_function(|_, _self: Value| Ok(Value::Nil))?)?;
            Ok(Value::Table(list))
        })?,
    )?;
    Ok(Value::Table(controllers))
}

pub(super) fn create_luajava_object_stub(lua: &Lua) -> mlua::Result<Value> {
    let object = lua.create_table()?;
    let metatable = lua.create_table()?;
    metatable.set(
        "__index",
        lua.create_function(|lua, (_table, _key): (Value, Value)| create_luajava_object_stub(lua))?,
    )?;
    metatable.set(
        "__call",
        lua.create_function(|lua, (_self, _args): (Value, Variadic<Value>)| {
            create_luajava_object_stub(lua)
        })?,
    )?;
    object.set_metatable(Some(metatable));
    Ok(Value::Table(object))
}

/// beatoraja の `TimerUtility` 相当。Lua スキンが `require("timer_util")` できるようにする。
pub(super) fn create_timer_util_module(
    lua: &Lua,
    probe: Arc<Mutex<MainStateProbe>>,
) -> mlua::Result<Value> {
    let table = lua.create_table()?;

    table.set(
        "now_timer",
        lua.create_function(|lua, timer_value: i64| {
            Ok(if timer_value != i64::from(TIMER_OFF_VALUE) && timer_value != i64::MIN {
                lua_timer_now_us(lua)?.saturating_sub(timer_value)
            } else {
                0
            })
        })?,
    )?;
    table.set(
        "is_timer_on",
        lua.create_function(|_, timer_value: i64| {
            Ok(timer_value != i64::from(TIMER_OFF_VALUE) && timer_value != i64::MIN)
        })?,
    )?;
    table.set(
        "is_timer_off",
        lua.create_function(|_, timer_value: i64| {
            Ok(timer_value == i64::from(TIMER_OFF_VALUE) || timer_value == i64::MIN)
        })?,
    )?;

    table.set(
        "timer_function",
        lua.create_function(move |lua, timer_id: i32| {
            lua.create_function(move |lua, _: Value| {
                let main_state: Table = lua.globals().get("bmz_main_state")?;
                main_state.get::<Function>("timer")?.call::<i64>(timer_id)
            })
        })?,
    )?;

    let probe_for_observe = probe.clone();
    table.set(
        "timer_observe_boolean",
        lua.create_function(move |lua, observed: Function| {
            if probe_for_observe
                .lock()
                .map_err(|_| mlua::Error::runtime("main_state probe lock poisoned"))?
                .clean_runtime
            {
                // The C timer wrapper hides the Lua predicate's upvalues.
                // Keep the predicates only while building local panel bindings.
                if let Some(mut observers) = lua.app_data_mut::<PanelObservers>() {
                    if observers.0.len() >= LUA_MAX_TABLE_ENTRIES {
                        return Err(mlua::Error::runtime("Lua observer limit"));
                    }
                    observers.0.push(observed.clone());
                }
                return create_observed_timer(lua, observed);
            }
            // This inference can run inside main(), before the general callback
            // pass. Never fold a live mixer or record read into a load-time constant.
            let (values, runtime_calls, panel_reads) = {
                let mut probe = probe_for_observe
                    .lock()
                    .map_err(|_| mlua::Error::runtime("main_state probe lock poisoned"))?;
                let values = probe.save_values();
                probe.inferring = true;
                (values, probe.runtime_calls, probe.panel_reads)
            };
            let specialized = infer_is_gauge_iidx_global_observe(lua, &observed);
            let observe = specialized
                .clone()
                .or_else(|| infer_runtime_boolean_field_observe(lua, &observed, &probe_for_observe))
                .or_else(|| {
                    let shape = CallbackShape::inspect(lua, &observed)?;
                    if shape.needs_runtime() {
                        return None;
                    }
                    infer_boolean_predicate(lua, &observed, &probe_for_observe, None)
                });
            // Preserve a valid panel expression for image animations. A
            // destination timer will use the live predicate instead.
            let observe = {
                let mut probe = probe_for_observe
                    .lock()
                    .map_err(|_| mlua::Error::runtime("main_state probe lock poisoned"))?;
                probe.restore_values(values);
                observe.filter(|_| probe.runtime_calls == runtime_calls)
            };
            let unsupported = observe.is_none();
            let load_time_constant = specialized.is_none()
                && observe.as_deref().is_some_and(is_constant_boolean_condition);
            let observe = observe.unwrap_or_else(|| "number(0) < 0".to_string());
            let provisional = specialized.is_none() && !observe.contains("runtime_flag(");
            let timer_id = {
                let mut probe = probe_for_observe
                    .lock()
                    .map_err(|_| mlua::Error::external("main_state probe lock poisoned"))?;
                let id = if !unsupported
                    && let Some(timer_id) =
                        probe.dynamic_timer_ids_by_observe.get(&observe).copied()
                {
                    timer_id
                } else {
                    let timer_id = probe.next_dynamic_timer_id;
                    probe.next_dynamic_timer_id += 1;
                    probe.dynamic_timers.push((timer_id, observe.clone()));
                    if !unsupported {
                        probe.dynamic_timer_ids_by_observe.insert(observe, timer_id);
                    }
                    if unsupported {
                        probe.unsupported_dynamic_timers.push(timer_id);
                    }
                    if load_time_constant {
                        probe.load_time_constant_dynamic_timers.push(timer_id);
                    }
                    timer_id
                };
                if probe.panel_reads != panel_reads {
                    probe.panel_observers.insert(id);
                }
                id
            };
            // The root and its sibling callbacks are available only after main().
            // Recheck dependencies before allowing this provisional timer to be used.
            if provisional {
                remember_observer(lua, timer_id, &observed)?;
            }
            let inner = create_observed_timer(lua, observed)?;
            let map: Table = lua.globals().get("bmz_timer_fn_map")?;
            map.set(inner.clone(), timer_id)?;
            Ok(inner)
        })?,
    )?;

    table.set(
        "new_passive_timer",
        lua.create_function(|lua, ()| {
            let state =
                Arc::new(Mutex::new(TimerObserveState { timer_value: i64::from(TIMER_OFF_VALUE) }));
            let passive = lua.create_table()?;
            let state_for_timer = state.clone();
            passive.set(
                "timer",
                lua.create_function(move |_, ()| {
                    Ok(state_for_timer
                        .lock()
                        .map_err(|_| mlua::Error::external("passive timer lock poisoned"))?
                        .timer_value)
                })?,
            )?;
            // beatoraja `TimerUtility` returns true from every control function.
            let state_for_turn_on = state.clone();
            passive.set(
                "turn_on",
                lua.create_function(move |lua, ()| {
                    let now = lua_timer_now_us(lua)?;
                    let mut state = state_for_turn_on
                        .lock()
                        .map_err(|_| mlua::Error::external("passive timer lock poisoned"))?;
                    if state.timer_value == i64::from(TIMER_OFF_VALUE) {
                        state.timer_value = now;
                    }
                    Ok(true)
                })?,
            )?;
            let state_for_turn_on_reset = state.clone();
            passive.set(
                "turn_on_reset",
                lua.create_function(move |lua, ()| {
                    let now = lua_timer_now_us(lua)?;
                    state_for_turn_on_reset
                        .lock()
                        .map_err(|_| mlua::Error::external("passive timer lock poisoned"))?
                        .timer_value = now;
                    Ok(true)
                })?,
            )?;
            passive.set(
                "turn_off",
                lua.create_function(move |_, ()| {
                    state
                        .lock()
                        .map_err(|_| mlua::Error::external("passive timer lock poisoned"))?
                        .timer_value = i64::from(TIMER_OFF_VALUE);
                    Ok(true)
                })?,
            )?;
            Ok(passive)
        })?,
    )?;

    Ok(Value::Table(table))
}

fn lua_timer_now_us(lua: &Lua) -> mlua::Result<i64> {
    let main_state: Table = lua.globals().get("bmz_main_state")?;
    main_state.get::<Function>("time")?.call(())
}

fn create_observed_timer(lua: &Lua, observed: Function) -> mlua::Result<Function> {
    let state = Arc::new(Mutex::new(TimerObserveState { timer_value: i64::from(TIMER_OFF_VALUE) }));
    lua.create_function(move |lua, ()| {
        let on = observed.call::<bool>(())?;
        let now = lua_timer_now_us(lua)?;
        let mut state =
            state.lock().map_err(|_| mlua::Error::runtime("timer observe lock poisoned"))?;
        if on && state.timer_value == i64::from(TIMER_OFF_VALUE) {
            state.timer_value = now;
        } else if !on {
            state.timer_value = i64::from(TIMER_OFF_VALUE);
        }
        Ok(state.timer_value)
    })
}
