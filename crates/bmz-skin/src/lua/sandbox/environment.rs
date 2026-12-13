use super::*;

pub(super) fn install_sandbox(
    lua: &Lua,
    path_context: &SkinPathContext,
    options: &BTreeMap<String, String>,
    skin_config_options: Option<&BTreeMap<String, i64>>,
    skin_files: &BTreeMap<String, String>,
    skin_file_dependency_names: &BTreeMap<String, String>,
    skin_offsets: &BTreeMap<String, LuaSkinOffsetValue>,
    runtime_state: &LuaLoadRuntimeState,
    virtual_io_files: &BTreeMap<String, String>,
    load_dependencies: Option<Arc<Mutex<SkinLoadDependencies>>>,
) -> Result<Arc<Mutex<MainStateProbe>>> {
    lua.set_memory_limit(LUA_MEMORY_LIMIT_BYTES).context("failed to set Lua skin memory limit")?;
    let main_state_probe = Arc::new(Mutex::new(MainStateProbe::default()));
    let file_overlay = Arc::new(Mutex::new(LuaFileOverlay::new(runtime_state.file_store.clone())));
    {
        let mut probe =
            main_state_probe.lock().map_err(|_| anyhow!("main_state probe lock poisoned"))?;
        probe.runtime_mode = runtime_state.runtime_mode;
        probe.screen_size = runtime_state.screen_size;
        probe.file_overlay = file_overlay.clone();
    }
    if let Some(load_dependencies) = load_dependencies.clone() {
        let mut probe =
            main_state_probe.lock().map_err(|_| anyhow!("main_state probe lock poisoned"))?;
        probe.load_dependencies = Some(load_dependencies);
    }
    if !runtime_state.number_values.is_empty() {
        let mut probe =
            main_state_probe.lock().map_err(|_| anyhow!("main_state probe lock poisoned"))?;
        probe.number_values = runtime_state.number_values.clone();
    }
    if !runtime_state.text_values.is_empty() {
        let mut probe =
            main_state_probe.lock().map_err(|_| anyhow!("main_state probe lock poisoned"))?;
        probe.text_values = runtime_state.text_values.clone();
    }
    if !runtime_state.option_values.is_empty() {
        let mut probe =
            main_state_probe.lock().map_err(|_| anyhow!("main_state probe lock poisoned"))?;
        probe.option_values = runtime_state.option_values.clone();
    }
    if !runtime_state.event_index_values.is_empty() {
        let mut probe =
            main_state_probe.lock().map_err(|_| anyhow!("main_state probe lock poisoned"))?;
        probe.event_index_values = runtime_state.event_index_values.clone();
    }
    if !runtime_state.offset_id_values.is_empty() {
        let mut probe =
            main_state_probe.lock().map_err(|_| anyhow!("main_state probe lock poisoned"))?;
        probe.offset_values = runtime_state.offset_id_values.clone();
    }
    let globals = lua.globals();
    if let Some(skin_config_options) = skin_config_options {
        let skin_config = lua.create_table()?;
        let option =
            create_skin_config_option_table(lua, skin_config_options, load_dependencies.clone())?;
        skin_config.set("option", option)?;
        let offset = lua.create_table()?;
        for (name, value) in skin_offsets {
            let offset_value = lua.create_table()?;
            offset_value.set("x", value.x)?;
            offset_value.set("y", value.y)?;
            offset_value.set("w", value.w)?;
            offset_value.set("h", value.h)?;
            offset_value.set("r", value.r)?;
            offset_value.set("a", value.a)?;
            offset.set(name.as_str(), offset_value)?;
        }
        if let Some(load_dependencies) = &load_dependencies
            && let Ok(mut dependencies) = load_dependencies.lock()
        {
            dependencies.offset_values.extend(skin_offsets.clone());
        }
        skin_config.set("offset", offset)?;
        let file_path = lua.create_table()?;
        for (pattern, name) in skin_file_dependency_names {
            if let Some(selected) = skin_files.get(pattern) {
                file_path.set(name.as_str(), selected.as_str())?;
            }
        }
        skin_config.set("file_path", file_path)?;
        let context_for_get_path = path_context.clone();
        let skin_files_for_get_path = skin_files.clone();
        let skin_file_dependency_names_for_get_path = skin_file_dependency_names.clone();
        let dependencies_for_get_path = load_dependencies.clone();
        let mut pinned_random_paths = runtime_state
            .pinned_random_file_paths
            .iter()
            .map(|(pattern, paths)| {
                (pattern.clone(), std::collections::VecDeque::from(paths.clone()))
            })
            .collect::<BTreeMap<_, _>>();
        let get_path = lua.create_function_mut(move |_, requested: String| {
            record_skin_config_file_dependency(
                &requested,
                &skin_file_dependency_names_for_get_path,
                dependencies_for_get_path.as_ref(),
            );
            let random =
                skin_config_path_uses_random_selection(&requested, &skin_files_for_get_path);
            if random {
                // Random は同じ設定値でもロードごとに結果が変わるため、具体パスを
                // 埋め込んだ document を次回ロードへ再利用できない。
                mark_load_dependency_opaque(dependencies_for_get_path.as_ref());
            }
            let pattern = requested.replace('\\', "/");
            let pinned = random
                .then(|| pinned_random_paths.get_mut(&pattern).and_then(|paths| paths.pop_front()))
                .flatten();
            let resolved = if let Some(pinned) = pinned {
                // The app's previous selection is still subject to the same sandbox checks.
                context_for_get_path.resolve_path(&pinned)
            } else {
                skin_config_get_path(&context_for_get_path, &requested, &skin_files_for_get_path)
            };
            let path = match resolved {
                Ok(path) => path,
                Err(error) => {
                    mark_load_dependency_opaque(dependencies_for_get_path.as_ref());
                    return Err(mlua::Error::external(error));
                }
            };
            if random
                && let Some(dependencies) = &dependencies_for_get_path
                && let Ok(mut dependencies) = dependencies.lock()
            {
                dependencies
                    .random_file_paths
                    .entry(pattern)
                    .or_default()
                    .push(path.to_string_lossy().into_owned());
            }
            record_lua_loaded_file_dependency(&path, dependencies_for_get_path.as_ref());
            Ok(path.to_string_lossy().to_string())
        })?;
        skin_config.set("get_path", get_path)?;
        globals.set("skin_config", skin_config)?;
    }
    install_luaj_random(lua, load_dependencies.clone())?;
    let os = create_os_stub(lua, main_state_probe.clone())?;
    let io = create_io_stub(
        lua,
        path_context,
        virtual_io_files,
        load_dependencies.clone(),
        file_overlay.clone(),
    )?;
    globals.set("os", os.clone())?;
    globals.set("io", io.clone())?;
    globals.set("debug", Value::Nil)?;
    install_bit32_library(lua)?;
    // LuaJ's standard globals expose luajava directly. Some beatoraja skins use
    // that global without calling require("luajava"), so keep both access paths
    // pointed at the same sandboxed compatibility table.
    let luajava = create_luajava_stub(lua)?;
    if let Value::Table(luajava) = &luajava {
        install_luajava_file_facade(
            lua,
            luajava,
            path_context,
            file_overlay.clone(),
            load_dependencies.clone(),
            JAVA_FILE_NATIVE_MAX_BYTES,
        )?;
    }
    globals.set("luajava", luajava)?;
    let package: Table = globals.get("package")?;
    package.set("path", path_context.initial_package_path())?;
    package.set("cpath", "")?;
    package.set("loadlib", Value::Nil)?;
    harden_standard_library(lua, &package, os, io)?;

    let print_skin_path = path_context.entry_file().to_path_buf();
    let print = lua.create_function(move |_, args: Variadic<Value>| {
        let parts =
            args.into_iter().map(|value| lua_value_to_log_string(&value)).collect::<Vec<_>>();
        tracing::info!(
            target: "bmz_skin::lua::print",
            skin = %print_skin_path.display(),
            "{}",
            parts.join("\t")
        );
        Ok(())
    })?;
    globals.set("print", print)?;

    let option_table = lua.create_table()?;
    for (key, value) in options {
        option_table.set(key.as_str(), value.as_str())?;
    }
    let bmz = lua.create_table()?;
    bmz.set("option", option_table.clone())?;
    let options_for_getter = options.clone();
    let get_option = lua.create_function(move |_, (name, default): (String, Option<String>)| {
        Ok(options_for_getter.get(&name).cloned().or(default).unwrap_or_default())
    })?;
    bmz.set("get_option", get_option)?;
    install_result_api(lua, &bmz)?;
    globals.set("bmz", bmz)?;

    let context_for_dofile = path_context.clone();
    let dependencies_for_dofile = load_dependencies.clone();
    let dofile = lua.create_function(move |lua, path: String| {
        let path = match context_for_dofile.resolve_file(&path) {
            Ok(path) => path,
            Err(error) => {
                mark_load_dependency_opaque(dependencies_for_dofile.as_ref());
                return Err(mlua::Error::external(error));
            }
        };
        record_lua_loaded_file_dependency(&path, dependencies_for_dofile.as_ref());
        let source = fs::read_to_string(&path).map_err(mlua::Error::external)?;
        lua.load(&source)
            .set_name(path.to_string_lossy().as_ref())
            .set_mode(ChunkMode::Text)
            .eval::<Value>()
    })?;
    globals.set("dofile", dofile)?;

    let context_for_loadfile = path_context.clone();
    let dependencies_for_loadfile = load_dependencies.clone();
    let loadfile = lua.create_function(move |lua, path: String| {
        let path = match context_for_loadfile.resolve_file(&path) {
            Ok(path) => path,
            Err(error) => {
                mark_load_dependency_opaque(dependencies_for_loadfile.as_ref());
                return Err(mlua::Error::external(error));
            }
        };
        record_lua_loaded_file_dependency(&path, dependencies_for_loadfile.as_ref());
        let source = fs::read_to_string(&path).map_err(mlua::Error::external)?;
        lua.load(&source)
            .set_name(path.to_string_lossy().as_ref())
            .set_mode(ChunkMode::Text)
            .into_function()
    })?;
    globals.set("loadfile", loadfile)?;

    let main_state = create_main_state_stub(lua, main_state_probe.clone())?;
    if let Value::Table(main_state) = &main_state {
        install_main_state_file_api(
            lua,
            main_state,
            path_context,
            file_overlay,
            load_dependencies.clone(),
        )?;
    }
    lua.globals().set("bmz_main_state", main_state)?;

    let context_for_require = path_context.clone();
    let probe_for_require = main_state_probe.clone();
    let dependencies_for_require = load_dependencies.clone();
    let require = lua.create_function(move |lua, module: String| {
        let globals = lua.globals();
        let package: Table = globals.get("package")?;
        let loaded: Table = package.get("loaded")?;
        if let Ok(cached) = loaded.get::<Value>(module.as_str())
            && !matches!(cached, Value::Nil)
        {
            return Ok(cached);
        }

        let builtin = match module.as_str() {
            "bmz" => Some(globals.get("bmz")?),
            "main_state" => Some(globals.get("bmz_main_state")?),
            "timer_util" => Some(create_timer_util_module(lua, probe_for_require.clone())?),
            "event_util" => Some(create_event_util_module(lua)?),
            "luajava" => Some(globals.get("luajava")?),
            _ => None,
        };
        if let Some(value) = builtin {
            loaded.set(module, value.clone())?;
            return Ok(value);
        }

        // Lua's preload searcher comes before the file search. A preload
        // loader is skin code, so it cannot read anything the skin cannot.
        if let Value::Table(preload) = package.get::<Value>("preload")?
            && let Value::Function(loader) = preload.get::<Value>(module.as_str())?
        {
            let value = loader.call::<Value>((module.clone(), ":preload:"))?;
            return finish_require(&loaded, &module, value);
        }

        let package_path = package.get::<String>("path")?;
        let mut attempted = Vec::new();
        let mut resolved = None;
        for template in package_path.split(';').filter(|template| !template.is_empty()) {
            let module_path = module.replace(['.', '\\'], "/");
            attempted.push(template.replace('\\', "/").replace('?', &module_path));
            if let Ok(Some(path)) = context_for_require.resolve_package_candidate(template, &module)
            {
                resolved = Some(path);
                break;
            }
        }
        let Some(path) = resolved else {
            mark_load_dependency_opaque(dependencies_for_require.as_ref());
            return Err(mlua::Error::runtime(format!(
                "module `{module}` not found in sandboxed package.path; tried: {}",
                attempted.join(", ")
            )));
        };
        record_lua_loaded_file_dependency(&path, dependencies_for_require.as_ref());
        let source = fs::read_to_string(&path).map_err(mlua::Error::external)?;
        let loader = lua
            .load(&source)
            .set_name(path.to_string_lossy().as_ref())
            .set_mode(ChunkMode::Text)
            .into_function()?;
        let value = loader.call::<Value>((module.clone(), path.to_string_lossy().to_string()))?;
        finish_require(&loaded, &module, value)
    })?;
    globals.set("require", require)?;

    let timer_fn_map = lua.create_table()?;
    let timer_fn_metatable = lua.create_table()?;
    timer_fn_metatable.set("__mode", "k")?;
    timer_fn_map.set_metatable(Some(timer_fn_metatable));
    globals.set("bmz_timer_fn_map", timer_fn_map)?;

    Ok(main_state_probe)
}

/// Lua 5.4 `require` bookkeeping after a loader ran: a non-nil result is
/// cached, a loader may set `package.loaded[name]` itself, and otherwise the
/// module is recorded as `true`.
fn finish_require(loaded: &Table, module: &str, value: Value) -> mlua::Result<Value> {
    if !matches!(value, Value::Nil) {
        loaded.set(module, value)?;
    }
    let cached = loaded.get::<Value>(module)?;
    if !matches!(cached, Value::Nil) {
        return Ok(cached);
    }
    loaded.set(module, true)?;
    Ok(Value::Boolean(true))
}

/// Lua::new() registers the real standard libraries in `package.loaded`, and
/// the stock searchers and `string.dump` stay reachable after the globals are
/// replaced. Close those paths so every access route sees the sandboxed APIs.
fn harden_standard_library(lua: &Lua, package: &Table, os: Value, io: Value) -> Result<()> {
    // `require` consults package.loaded first, so `require('os')` and
    // `package.loaded.io` must yield the same restricted tables as the globals.
    let loaded: Table = package.get("loaded")?;
    loaded.set("os", os)?;
    loaded.set("io", io)?;
    loaded.set("debug", Value::Nil)?;

    // The stock Lua searcher reads any file named by package.path (which the
    // skin can rewrite), and searchpath probes arbitrary paths. The sandboxed
    // `require` resolves files itself, so only the preload searcher remains.
    let searchers: Table = package.get("searchers")?;
    let preload_searcher: Value = searchers.raw_get(1)?;
    let restricted_searchers = lua.create_table()?;
    restricted_searchers.raw_set(1, preload_searcher)?;
    package.set("searchers", restricted_searchers)?;
    package.set("searchpath", Value::Nil)?;

    // Binary chunks bypass the bytecode verifier Lua 5.4 no longer has and can
    // corrupt the VM. Remove the dumper and accept only text chunks in `load`.
    let string: Table = lua.globals().get("string")?;
    string.set("dump", Value::Nil)?;
    let original_load: Function = lua.globals().get("load")?;
    let original_load = lua.create_registry_value(original_load)?;
    let text_load = lua.create_function(move |lua, mut args: Variadic<Value>| {
        // Only the mode slot is overwritten. A 4th argument is forwarded only
        // when the skin passed one, because an explicit nil `env` differs from
        // an omitted one.
        while args.len() < 3 {
            args.push(Value::Nil);
        }
        args[2] = Value::String(lua.create_string("t")?);
        let original_load: Function = lua.registry_value(&original_load)?;
        original_load.call::<mlua::MultiValue>(args)
    })?;
    lua.globals().set("load", text_load)?;
    Ok(())
}

/// LuaJ MathLib accepts fractional bounds via checkint() and ignores arguments
/// after the second. Use Lua's own PRNG, with LuaJ's integer/range conversion.
fn install_luaj_random(
    lua: &Lua,
    dependencies: Option<Arc<Mutex<SkinLoadDependencies>>>,
) -> mlua::Result<()> {
    let math: Table = lua.globals().get("math")?;
    let original: Function = math.get("random")?;
    let original = lua.create_registry_value(original)?;
    math.set(
        "random",
        lua.create_function(move |lua, args: Variadic<Value>| {
            // Random values embedded while loading cannot be replayed from the
            // ordinary cache key. Keep the existing dependency tracking.
            mark_load_dependency_opaque(dependencies.as_ref());
            let original: Function = lua.registry_value(&original)?;
            if args.is_empty() {
                return original.call::<Value>(());
            }
            let bound = |index: usize| -> mlua::Result<i32> {
                lua.coerce_number(args[index].clone())?.map(|number| number as i32).ok_or_else(
                    || {
                        mlua::Error::runtime(format!(
                            "bad argument #{} to 'random' (number expected)",
                            index + 1
                        ))
                    },
                )
            };
            let (lower, upper) =
                if args.len() == 1 { (1, bound(0)?) } else { (bound(0)?, bound(1)?) };
            // Java Random.nextInt receives this 32-bit expression in MathLib.
            let width = upper.wrapping_sub(lower).wrapping_add(1);
            if width <= 0 {
                return Err(mlua::Error::runtime("bad argument to 'random' (interval is empty)"));
            }
            let offset = original.call::<i32>((0, width - 1))?;
            Ok(Value::Integer(i64::from(lower.wrapping_add(offset))))
        })?,
    )
}
