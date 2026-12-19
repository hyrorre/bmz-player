use super::*;
use mlua::{LuaOptions, StdLib};

pub(in crate::lua) fn infer_constant_number_at_load(
    lua: &Lua,
    function: &Function,
    main_state_probe: &Arc<Mutex<MainStateProbe>>,
) -> Option<String> {
    // A numeric result at load time does not prove that a callback is constant.
    // Captured helpers, mutable locals and _ENV can all supply runtime state,
    // including dependencies hidden behind a branch not visited by the probes.
    // Only fold Lua functions with no upvalues; leave the rest to runtime.
    if !is_closed_lua_function(lua, function) {
        return None;
    }
    main_state_probe.lock().ok()?.end_recording();
    match function.call::<Value>(()).ok()? {
        Value::Integer(value) => Some(value.to_string()),
        Value::Number(value) if value.is_finite() => Some(value.to_string()),
        _ => None,
    }
}

pub(in crate::lua) fn is_closed_lua_function(lua: &Lua, function: &Function) -> bool {
    closed_function(lua, function, false)
}

pub(in crate::lua) fn is_constant_act_candidate(lua: &Lua, function: &Function) -> bool {
    closed_function(lua, function, true)
}

fn closed_function(lua: &Lua, function: &Function, require_no_args: bool) -> bool {
    if function.info().what != "Lua" {
        return false;
    }
    // SAFETY: the helper only inspects its argument and balances the Lua stack.
    unsafe { lua.create_c_function(function_inputs) }
        .and_then(|helper| helper.call::<(bool, bool)>(function.clone()))
        .is_ok_and(|(captures, args)| !captures && (!require_no_args || !args))
}

unsafe extern "C-unwind" fn function_inputs(state: *mut mlua::lua_State) -> std::ffi::c_int {
    // SAFETY: slot 1 is the supplied function. >u consumes its copy and
    // initializes nups, nparams and isvararg. No other debug fields are read.
    unsafe {
        let mut info = std::mem::MaybeUninit::<mlua::ffi::lua_Debug>::uninit();
        mlua::ffi::lua_pushvalue(state, 1);
        if mlua::ffi::lua_getinfo(state, c">u".as_ptr(), info.as_mut_ptr()) == 0 {
            mlua::ffi::lua_pushboolean(state, 1);
            return 1;
        }
        let p = info.as_ptr();
        mlua::ffi::lua_pushboolean(state, i32::from((*p).nups != 0));
        mlua::ffi::lua_pushboolean(state, i32::from((*p).nparams != 0 || (*p).isvararg != 0));
        2
    }
}

/// Evaluate a copy against only immutable config, or the panel currently being
/// probed. Any other global/upvalue access must fail rather than read a stub.
pub(in crate::lua) fn infer_config_or_panel_constant_draw(
    lua: &Lua,
    function: &Function,
    panel: bool,
) -> Option<String> {
    if function.info().what != "Lua" {
        return None;
    }
    let values = lua.create_table().ok()?;
    if let Ok(config) = lua.globals().get::<Table>("skin_config") {
        let options = config.raw_get::<Table>("option").ok()?;
        let index = lua.named_registry_value::<Function>("bmz_config_option_index").ok()?;
        if options.metatable()?.raw_get::<Function>("__index").ok()? != index {
            return None;
        }
        let config = lua.create_table().ok()?;
        config.raw_set("option", readonly_probe_table(lua, options, false)?).ok()?;
        values.raw_set("skin_config", readonly_probe_table(lua, config, true)?).ok()?;
    }
    if panel {
        values.raw_set("Expand_op", lua.globals().raw_get::<Value>("Expand_op").ok()?).ok()?;
    }
    let copied = clone_constant_probe_function(
        lua,
        function,
        &readonly_probe_table(lua, values, true)?,
        panel,
        0,
    )?;
    match copied.call::<Value>(()).ok()? {
        Value::Boolean(true) => Some("number(0) >= 0".into()),
        Value::Boolean(false) => Some("number(0) < 0".into()),
        _ => None,
    }
}

fn readonly_probe_table(lua: &Lua, values: Table, reject_missing: bool) -> Option<Table> {
    let table = lua.create_table().ok()?;
    let meta = lua.create_table().ok()?;
    meta.set(
        "__index",
        lua.create_function(move |_, (_, key): (Value, Value)| {
            // Only the option proxy permits missing keys. A skin can override
            // individual entries, so reject reads of those mutable values
            // without disabling inference for unrelated configuration.
            if !reject_missing && !matches!(values.raw_get::<Value>(key.clone())?, Value::Nil) {
                return Err(mlua::Error::runtime("overridden option in constant probe"));
            }
            let value = values.get::<Value>(key)?;
            if reject_missing && matches!(value, Value::Nil) {
                Err(mlua::Error::runtime("dynamic state in constant probe"))
            } else {
                Ok(value)
            }
        })
        .ok()?,
    )
    .ok()?;
    meta.set(
        "__newindex",
        lua.create_function(|_, _: mlua::MultiValue| -> mlua::Result<()> {
            Err(mlua::Error::runtime("state mutation in constant probe"))
        })
        .ok()?,
    )
    .ok()?;
    table.set_metatable(Some(meta));
    Some(table)
}

fn clone_constant_probe_function(
    lua: &Lua,
    function: &Function,
    environment: &Table,
    panel: bool,
    depth: usize,
) -> Option<Function> {
    if depth >= 8 || function.info().what != "Lua" {
        return None;
    }
    let copied = lua.load(function.dump(false)).set_mode(ChunkMode::Binary).into_function().ok()?;
    // SAFETY: helpers only read/set the specified upvalue in their call frame.
    let get = unsafe { lua.create_c_function(get_probe_upvalue).ok()? };
    let set = unsafe { lua.create_c_function(set_probe_upvalue).ok()? };
    for index in 1..=255 {
        let (name, value) = get.call::<(Option<String>, Value)>((function.clone(), index)).ok()?;
        let Some(name) = name else {
            break;
        };
        let value = match (name.as_str(), value) {
            ("_ENV", _) => Value::Table(environment.clone()),
            ("result_mode" | "pattern_mode", Value::Integer(value)) if panel => {
                Value::Integer(value)
            }
            (_, Value::Function(helper)) => Value::Function(clone_constant_probe_function(
                lua,
                &helper,
                environment,
                panel,
                depth + 1,
            )?),
            _ => return None,
        };
        if !set.call::<bool>((copied.clone(), index, value)).ok()? {
            return None;
        }
    }
    Some(copied)
}

pub(in crate::lua) unsafe extern "C-unwind" fn get_probe_upvalue(
    state: *mut mlua::lua_State,
) -> std::ffi::c_int {
    // SAFETY: caller supplies (Function, bounded integer). Return (name, value, shared cell identity).
    unsafe {
        let index = mlua::ffi::lua_tointeger(state, 2) as std::ffi::c_int;
        let name = mlua::ffi::lua_getupvalue(state, 1, index);
        if name.is_null() {
            mlua::ffi::lua_pushnil(state);
            mlua::ffi::lua_pushnil(state);
        } else {
            mlua::ffi::lua_pushstring(state, name);
            mlua::ffi::lua_insert(state, -2);
            let cell = mlua::ffi::lua_upvalueid(state, 1, index);
            mlua::ffi::lua_pushlightuserdata(state, cell);
            return 3;
        }
        2
    }
}

unsafe extern "C-unwind" fn set_probe_upvalue(state: *mut mlua::lua_State) -> std::ffi::c_int {
    // SAFETY: caller supplies (Function, bounded integer, Value).
    unsafe {
        let index = mlua::ffi::lua_tointeger(state, 2) as std::ffi::c_int;
        mlua::ffi::lua_pushvalue(state, 3);
        let name = mlua::ffi::lua_setupvalue(state, 1, index);
        mlua::ffi::lua_pushboolean(state, i32::from(!name.is_null()));
        1
    }
}

/// A VM for running a copy of a skin callback away from the skin's own state.
///
/// The copied bytecode binds its `_ENV` to this VM's globals, so it must not
/// expose anything the skin sandbox withholds: only pure libraries are loaded
/// (no `os`, `io`, `package`/`require` or `debug`), the base library's file
/// and chunk loaders are removed, and the usual memory and instruction ceilings
/// apply. Anything else makes inference fail and leaves the callback to runtime.
pub(in crate::lua) fn isolated_probe_lua() -> Option<Lua> {
    let lua = Lua::new_with(
        StdLib::MATH | StdLib::STRING | StdLib::TABLE | StdLib::UTF8,
        LuaOptions::new(),
    )
    .ok()?;
    lua.set_memory_limit(LUA_MEMORY_LIMIT_BYTES).ok()?;
    install_instruction_limit_with_ceilings(&lua, LUA_INSTRUCTION_LIMIT, LUA_INSTRUCTION_LIMIT)
        .ok()?;
    let globals = lua.globals();
    for name in ["dofile", "loadfile", "load", "require", "collectgarbage"] {
        globals.raw_set(name, Value::Nil).ok()?;
    }
    let string: Table = globals.raw_get("string").ok()?;
    string.raw_set("dump", Value::Nil).ok()?;
    Some(lua)
}

pub(in crate::lua) fn infer_constant_integer_at_load(
    function: &Function,
    _main_state_probe: &Arc<Mutex<MainStateProbe>>,
) -> Option<i64> {
    // `act` is an input callback. Calling it in the skin's live Lua environment
    // can mutate globals used by later draw conversion (WMII switches Expand_op
    // from GRAPH to IR this way). Evaluate serializable constant callbacks in an
    // isolated Lua state so conversion has no observable side effects.
    let isolated = isolated_probe_lua()?;
    let dumped = function.dump(true);
    let isolated_function =
        isolated.load(&dumped).set_mode(ChunkMode::Binary).into_function().ok()?;
    match isolated_function.call::<Value>(()).ok()? {
        Value::Integer(value) => Some(value),
        Value::Number(value) if value.is_finite() && value.fract() == 0.0 => Some(value as i64),
        _ => None,
    }
}

pub(in crate::lua) fn infer_result_panel_act_at_load(
    lua: &Lua,
    function: &Function,
    main_state_probe: &Arc<Mutex<MainStateProbe>>,
) -> Option<i64> {
    let shape = CallbackShape::inspect(lua, function)?;
    if lua.globals().raw_get::<Value>("Expand_op").ok().and_then(lua_result_panel_value).is_some() {
        if !shape.panel_assignment(true) {
            return None;
        }
        // WMII の tab callback は `Expand_op = 1/2` だけを行う。元の Lua state を
        // 実行時まで保持せず、隔離 state で代入先を観測して BMZ 内部 event に変換する。
        let isolated = isolated_probe_lua()?;
        // Leave Expand_op unset: a write to any other global is not a panel action.
        let dumped = function.dump(true);
        let isolated_function =
            isolated.load(&dumped).set_mode(ChunkMode::Binary).into_function().ok()?;
        if !matches!(isolated_function.call::<Value>(()).ok()?, Value::Nil) {
            return None;
        }
        let panel = isolated.globals().raw_get::<Value>("Expand_op").ok()?;
        return result_panel_event(lua_result_panel_value(panel)?).map(i64::from);
    }

    // Luxe Flat keeps the active tab in a local closure upvalue instead of the
    // global used by WMII. Preserve upvalue names in the dumped callback, seed
    // its isolated copy, and observe only the resulting `result_mode` value.
    if !shape.panel_assignment(false) {
        return None;
    }
    let (upvalue_index, current_mode) = lua_result_mode_upvalue(lua, function)?;
    record_local_result_panel_default(main_state_probe, current_mode)?;
    let isolated = isolated_probe_lua()?;
    let dumped = function.dump(false);
    let isolated_function =
        isolated.load(&dumped).set_mode(ChunkMode::Binary).into_function().ok()?;
    if !set_lua_integer_upvalue(&isolated, &isolated_function, upvalue_index, current_mode)
        || !matches!(isolated_function.call::<Value>(()).ok()?, Value::Nil)
    {
        return None;
    }
    let (_, mode) = lua_result_mode_upvalue(&isolated, &isolated_function)?;
    result_panel_event(result_panel_from_local_mode(mode)?).map(i64::from)
}

pub(in crate::lua) fn collect_number_refs(
    function: &Function,
    main_state_probe: &Arc<Mutex<MainStateProbe>>,
) -> Option<Vec<i32>> {
    let mut calls = Vec::new();
    // Lua の `or` / `and` 短絡評価で片方の number() だけ呼ばれることがあるため、
    // 複数の probe 値で実行して ref を集める。
    for default_value in [5, 0, -1] {
        {
            main_state_probe.lock().ok()?.begin_number_call_recording(default_value);
        }
        let _ = function.call::<Value>(()).ok();
        {
            let mut probe = main_state_probe.lock().ok()?;
            calls.extend(probe.number_calls.iter().copied());
            probe.end_recording();
        }
    }
    calls.sort_unstable();
    calls.dedup();
    Some(calls)
}

pub(in crate::lua) fn collect_number_refs_with_option(
    function: &Function,
    main_state_probe: &Arc<Mutex<MainStateProbe>>,
    option_id: i32,
) -> Option<Vec<i32>> {
    collect_number_refs_with_option_value(function, main_state_probe, option_id, true)
}

pub(in crate::lua) fn collect_number_refs_with_option_value(
    function: &Function,
    main_state_probe: &Arc<Mutex<MainStateProbe>>,
    option_id: i32,
    option_value: bool,
) -> Option<Vec<i32>> {
    let mut calls = Vec::new();
    for default_value in [5, 0, -1] {
        {
            main_state_probe.lock().ok()?.begin_number_call_recording_with_option_value(
                default_value,
                option_id,
                option_value,
            );
        }
        let _ = function.call::<Value>(()).ok();
        {
            let mut probe = main_state_probe.lock().ok()?;
            calls.extend(probe.number_calls.iter().copied());
            probe.end_recording();
        }
    }
    calls.sort_unstable();
    calls.dedup();
    Some(calls)
}

/// Samples a draw that is expected to depend on numbers only.
///
/// Returns `None` when the draw reads `main_state.option`, because a number-only
/// predicate cannot represent a branch selected by a runtime option. This applies
/// to every caller (draw, result, IR, ranking and repair inference): that inference
/// fails, and the draw falls through to later inference or stays a runtime Lua
/// callback. Use `call_draw_with_numbers_and_options` when the inferred expression
/// includes options.
pub(in crate::lua) fn call_draw_with_numbers(
    function: &Function,
    main_state_probe: &Arc<Mutex<MainStateProbe>>,
    values: BTreeMap<i32, i32>,
) -> Option<bool> {
    {
        main_state_probe.lock().ok()?.begin_number_recording_with_values(values);
    }
    let result = function.call::<Value>(()).ok();
    main_state_probe.lock().ok()?.finish_sample()?;
    match result? {
        Value::Boolean(value) => Some(value),
        _ => None,
    }
}

pub(in crate::lua) fn call_draw_with_numbers_and_timers(
    function: &Function,
    main_state_probe: &Arc<Mutex<MainStateProbe>>,
    values: BTreeMap<i32, i32>,
    timers: BTreeMap<i32, i32>,
) -> Option<bool> {
    {
        main_state_probe.lock().ok()?.begin_number_timer_recording_with_values(values, timers);
    }
    let result = function.call::<Value>(()).ok();
    main_state_probe.lock().ok()?.finish_sample()?;
    match result? {
        Value::Boolean(value) => Some(value),
        Value::Nil => Some(false),
        _ => None,
    }
}

pub(in crate::lua) fn call_draw_with_number_option(
    function: &Function,
    main_state_probe: &Arc<Mutex<MainStateProbe>>,
    number_ref: i32,
    number_value: i32,
    option_id: i32,
    option_value: bool,
) -> Option<bool> {
    {
        main_state_probe.lock().ok()?.begin_number_recording_with_values_and_options(
            BTreeMap::from([(number_ref, number_value)]),
            BTreeMap::from([(option_id, option_value)]),
        );
    }
    let result = function.call::<Value>(()).ok();
    main_state_probe.lock().ok()?.finish_sample()?;
    match result? {
        Value::Boolean(value) => Some(value),
        _ => None,
    }
}

pub(in crate::lua) fn call_number_float_with_values(
    function: &Function,
    main_state_probe: &Arc<Mutex<MainStateProbe>>,
    values: BTreeMap<i32, i32>,
) -> Option<f64> {
    call_number_float_raw_with_values(function, main_state_probe, values)
        .filter(|value| value.is_finite())
}

pub(in crate::lua) fn call_number_float_raw_with_values(
    function: &Function,
    main_state_probe: &Arc<Mutex<MainStateProbe>>,
    values: BTreeMap<i32, i32>,
) -> Option<f64> {
    {
        main_state_probe.lock().ok()?.begin_number_recording_with_values(values);
    }
    let result = function.call::<Value>(()).ok();
    main_state_probe.lock().ok()?.finish_sample()?;
    match result? {
        Value::Integer(value) => Some(value as f64),
        Value::Number(value) => Some(value),
        _ => None,
    }
}

pub(in crate::lua) fn call_number_float_with_values_and_options(
    function: &Function,
    main_state_probe: &Arc<Mutex<MainStateProbe>>,
    values: BTreeMap<i32, i32>,
    options: BTreeMap<i32, bool>,
) -> Option<Option<f64>> {
    {
        main_state_probe
            .lock()
            .ok()?
            .begin_number_recording_with_values_and_options(values, options);
    }
    let result = function.call::<Value>(()).ok();
    main_state_probe.lock().ok()?.finish_sample()?;
    match result {
        Some(Value::Integer(value)) => Some(Some(value as f64)),
        Some(Value::Number(value)) if value.is_finite() => Some(Some(value)),
        None | Some(Value::Nil) => Some(None),
        _ => None,
    }
}

pub(in crate::lua) fn call_draw_with_numbers_and_options(
    function: &Function,
    main_state_probe: &Arc<Mutex<MainStateProbe>>,
    values: BTreeMap<i32, i32>,
    options: BTreeMap<i32, bool>,
) -> Option<bool> {
    main_state_probe.lock().ok()?.begin_number_recording_with_values_and_options(values, options);
    let result = function.call::<Value>(()).ok();
    main_state_probe.lock().ok()?.finish_sample()?;
    match result? {
        Value::Boolean(value) => Some(value),
        Value::Nil => Some(false),
        _ => None,
    }
}

pub(in crate::lua) fn verify_draw_condition(
    function: &Function,
    main_state_probe: &Arc<Mutex<MainStateProbe>>,
    refs: &[i32],
    expected: impl Fn(&BTreeMap<i32, i32>) -> bool,
) -> bool {
    let [first, second, rest @ ..] = refs else {
        return false;
    };
    // Keep consecutive values through one past the largest threshold inferred
    // by `infer_two_number_compare_and`. Without 4/6, an always-false draw can
    // spuriously match `left > right and right >= 4/5` because the verifier has
    // no sampled pair that can satisfy those predicates.
    if refs.len() > 16 {
        return false;
    }
    for id in refs {
        for base in [0, 1] {
            let mut values = refs.iter().map(|&r| (r, base)).collect::<BTreeMap<_, _>>();
            for sample in [-8, -1, 0, 1, 5, 9, 11, 99] {
                values.insert(*id, sample);
                if call_draw_with_numbers(function, main_state_probe, values.clone())
                    != Some(expected(&values))
                {
                    return false;
                }
            }
        }
    }
    let samples = [-1, 0, 1, 2, 3, 4, 5, 6];
    for &left in &samples {
        for &right in &samples {
            let mut values = BTreeMap::from([(*first, left), (*second, right)]);
            values.extend(rest.iter().map(|id| (*id, 0)));
            let Some(got) = call_draw_with_numbers(function, main_state_probe, values.clone())
            else {
                return false;
            };
            if got != expected(&values) {
                return false;
            }
        }
    }
    true
}
