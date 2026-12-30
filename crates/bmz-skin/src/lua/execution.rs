pub(super) struct ExecutedLuaSkin {
    pub(super) value: JsonValue,
    pub(super) warnings: Vec<String>,
    pub(super) files: BTreeMap<String, String>,
    pub(super) dependencies: SkinLoadDependencies,
    pub(super) lua_runtime: Option<LuaSkinRuntime>,
    pub(super) runtime_callbacks: Vec<LuaRuntimeCallbackSpec>,
}

const LUA_PRACTICE_OPTION_ID: i32 = 1080;
const LUA_PRACTICE_STATE_FIELD: &str = "isPractice";

/// Only present while the document or runtime VM constructs the skin. A
/// require issued later by a callback must not reset the skin's own state.
struct LoadingPractice {
    enabled: bool,
    dependencies: Option<Arc<Mutex<SkinLoadDependencies>>>,
    scan_budget: TableBudget,
}

impl LoadingPractice {
    fn sync_module(&self, module: &Table) -> mlua::Result<()> {
        if matches!(module.raw_get::<Value>(LUA_PRACTICE_STATE_FIELD)?, Value::Boolean(_)) {
            module.raw_set(LUA_PRACTICE_STATE_FIELD, self.enabled)?;
            record_load_dependency_option(
                self.dependencies.as_ref(),
                LUA_PRACTICE_OPTION_ID,
                self.enabled,
            );
        }
        Ok(())
    }

    fn sync_loaded(&mut self, loaded: &Table) -> mlua::Result<()> {
        // package.loaded and the number of layout factories are both
        // controlled by the skin. Bound the total work across all scans.
        for entry in loaded.pairs::<Value, Value>() {
            self.scan_budget.consume(1, "package.loaded").map_err(mlua::Error::external)?;
            if let (_, Value::Table(module)) = entry? {
                self.sync_module(&module)?;
            }
        }
        Ok(())
    }
}

pub(super) fn sync_required_practice(
    lua: &Lua,
    loaded: &Table,
    module: &Table,
) -> mlua::Result<()> {
    if let Some(mut practice) = lua.app_data_mut::<LoadingPractice>() {
        // A layout can reset a shared module's default after requiring it.
        // Restore the scene value before the caller invokes layout.main().
        if matches!(module.raw_get::<Value>("main")?, Value::Function(_)) {
            practice.sync_loaded(loaded)?;
        } else {
            practice.sync_module(module)?;
        }
    }
    Ok(())
}

fn eval_skin_document(
    lua: &Lua,
    source: &str,
    name: &str,
    runtime_state: &LuaLoadRuntimeState,
    dependencies: Option<&Arc<Mutex<SkinLoadDependencies>>>,
) -> mlua::Result<Value> {
    let Some(&enabled) = runtime_state.option_values.get(&LUA_PRACTICE_OPTION_ID) else {
        return eval_skin_source(lua, source, name);
    };
    lua.set_app_data(LoadingPractice {
        enabled,
        dependencies: dependencies.cloned(),
        scan_budget: TableBudget::default(),
    });
    let result = eval_skin_source(lua, source, name);
    let mut practice = lua.remove_app_data::<LoadingPractice>().expect("installed for skin load");
    let value = result?;
    // Also cover modules initialized by main itself before inferring or
    // registering draw callbacks that read the shared field at runtime.
    let package: Table = lua.globals().get("package")?;
    let loaded: Table = package.get("loaded")?;
    practice.sync_loaded(&loaded)?;
    Ok(value)
}

pub(super) enum LuaOutput {
    Runtime,
    Json,
}

pub(super) fn execute_lua_skin(
    path_context: &SkinPathContext,
    options: &BTreeMap<String, String>,
    files: &BTreeMap<String, String>,
    runtime_state: &LuaLoadRuntimeState,
    virtual_io_files: &BTreeMap<String, String>,
    output: LuaOutput,
) -> Result<ExecutedLuaSkin> {
    let input = path_context.entry_file().to_path_buf();

    let mut warnings = Vec::new();
    let mut table_budget = TableBudget::default();
    let source = fs::read_to_string(&input)
        .with_context(|| format!("failed to read lua skin: {}", input.display()))?;

    let header_lua = Lua::new();
    let header_instruction_budget = install_instruction_limit(&header_lua)?;
    let header_dependencies = Arc::new(Mutex::new(SkinLoadDependencies::default()));
    // The header pass intentionally uses neutral main_state values, but it must
    // see the same read-only virtual filesystem as the document pass. Some
    // skins read compatibility configuration while their required modules are
    // initialized, before deciding whether to return a header or a document.
    let header_probe = install_sandbox(
        &header_lua,
        path_context,
        options,
        None,
        &SkinFileSelections::default(),
        &BTreeMap::new(),
        &LuaLoadRuntimeState {
            screen_size: runtime_state.screen_size,
            mixer: runtime_state.mixer,
            mixer_supported: runtime_state.mixer_supported,
            ..Default::default()
        },
        virtual_io_files,
        Some(header_dependencies.clone()),
    )?;
    let header = eval_skin_source(&header_lua, &source, &input.to_string_lossy())
        .with_context(|| format!("failed to execute lua skin header: {}", input.display()))?;
    // Capture header-only branches before inferring any runtime callbacks.
    let (header_screen_size, header_mixer) = {
        let dependencies = header_dependencies
            .lock()
            .map_err(|_| anyhow!("lua header dependency tracker lock poisoned"))?;
        (dependencies.screen_size, dependencies.mixer)
    };
    header_instruction_budget.begin_inference();
    let mut header_json = lua_value_to_json(
        &header_lua,
        header,
        "$",
        0,
        &mut warnings,
        &header_probe,
        &header_instruction_budget,
        &mut table_budget,
    )?;
    crate::normalize_lua_skin_numbers(&mut header_json);
    let skin_numbers = skin_config_numbers_from_header(&header_json, runtime_state)?;
    let skin_options = skin_config_options_from_header(&header_json, options, &mut warnings);
    let skin_files = skin_files_from_header(path_context, &header_json, files);
    let skin_offsets = skin_config_offsets_from_header(&header_json, runtime_state);
    let mut resolved_runtime_state = runtime_state.clone();
    // Build the same complete destination list in both VMs. Runtime callbacks
    // are resolved by their original array indices, including after this table.
    let dead_point = kaleid_result::layout(&header_json, &skin_options, runtime_state);
    if dead_point.is_some() {
        resolved_runtime_state.event_index_values.insert(40, 5);
    }
    resolved_runtime_state.offset_id_values.clear();
    for (name, id) in skin_offset_definitions_from_header(&header_json) {
        resolved_runtime_state
            .offset_id_values
            .insert(id, lua_skin_offset_value(runtime_state, &name, Some(id)));
    }
    // ヘッダ pass では skin_config / 全 option が未注入のため draw/value 推論が失敗しうる。
    // 本 pass の警告だけ残す。
    warnings.retain(|warning| {
        !warning.starts_with("skipping unsupported draw function at ")
            && !warning.starts_with("skipping unsupported value function at ")
            && !warning.starts_with("skipping unsupported custom timer function ")
            && !warning.starts_with("mixed lua table converted to object at ")
    });

    let lua = Lua::new();
    let instruction_budget = install_instruction_limit(&lua)?;
    // Header-only branches can select options/files based on output capabilities.
    let dependencies = Arc::new(Mutex::new(SkinLoadDependencies {
        screen_size: header_screen_size,
        mixer: header_mixer,
        ..Default::default()
    }));
    let main_state_probe = install_sandbox(
        &lua,
        path_context,
        options,
        Some(&skin_options),
        &skin_files,
        &skin_offsets,
        &resolved_runtime_state,
        virtual_io_files,
        Some(dependencies.clone()),
    )?;
    let skin_enabled_options = skin_config_enabled_options_from_header(&header_json, &skin_options);
    install_skin_config_enabled_options(&lua, &skin_enabled_options, Some(dependencies.clone()))?;
    install_skin_config_numbers(&lua, &skin_numbers)?;
    let value = eval_skin_document(
        &lua,
        &source,
        &input.to_string_lossy(),
        &resolved_runtime_state,
        Some(&dependencies),
    )
    .with_context(|| format!("failed to execute lua skin: {}", input.display()))?;
    let native_panel = value
        .as_table()
        .is_some_and(|t| t.raw_get::<Option<Table>>("resultPanel").ok().flatten().is_some());
    if native_panel {
        lua.set_app_data(NativeResultPanel);
    }
    // The initial panel belongs to scene load. Probes may run callbacks that
    // change it while simulating a different runtime state.
    let initial_result_panel =
        lua.globals().raw_get::<Value>("Expand_op").ok().and_then(lua_result_panel_value);
    let scene_audio_actions = {
        let mut probe =
            main_state_probe.lock().map_err(|_| anyhow!("main_state probe lock poisoned"))?;
        let actions = probe.take_audio_actions();
        probe.capture_audio_actions = false;
        // JSON has no Lua setters and can keep its ordinary panel refs. In
        // Select, live Lua readers must run at the same point as in Compat.
        probe.select_mixer_panel = matches!(output, LuaOutput::Runtime)
            && value
                .as_table()
                .and_then(|t| t.raw_get::<i32>("type").ok())
                .or_else(|| header_json.get("type").and_then(json_integer).map(|id| id as i32))
                == Some(5);
        probe.inferring = true;
        probe
            .file_overlay
            .lock()
            .map_err(|_| anyhow!("Lua skin file overlay lock poisoned"))?
            .begin_inference();
        actions
    };
    instruction_budget.begin_inference();
    record_input_callbacks(&lua, &value, &main_state_probe)?;
    let root_value = value.clone();
    let mut json = lua_value_to_json(
        &lua,
        value,
        "$",
        0,
        &mut warnings,
        &main_state_probe,
        &instruction_budget,
        &mut table_budget,
    )?;
    let local_panel_default = main_state_probe
        .lock()
        .map_err(|_| anyhow!("main_state probe lock poisoned"))?
        .result_panel_default;
    let result_panel_default = initial_result_panel.or(local_panel_default);
    record_static_skin_config_option_dependencies(&source, &skin_options, &dependencies);

    if let JsonValue::Object(ref mut root) = json {
        // A skin may return only the generated objects on its second pass.
        // Keep the same declarations for the settings UI as for the two VMs.
        for field in std::iter::once("number").chain(bmz_skin_document::SKIN_LABEL_FIELDS) {
            if let Some(value) = header_json.get_mut(field) {
                root.insert(field.to_string(), value.take());
            }
        }
        postprocess_lua_skin_json(root, &mut warnings);

        if !native_panel && let Some(panel) = result_panel_default {
            root.insert(
                "resultPanelDefault".to_string(),
                JsonValue::Number(JsonNumber::from(panel)),
            );
        }

        let timers = main_state_probe
            .lock()
            .ok()
            .map(|probe| {
                probe
                    .dynamic_timers
                    .iter()
                    .filter(|(id, _)| !probe.observed_timer_runs_only_at_runtime(*id))
                    .cloned()
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        if !timers.is_empty() {
            let entries = timers.into_iter().map(|(id, observe)| {
                JsonValue::Object(JsonMap::from_iter([
                    ("id".to_string(), JsonValue::Number(JsonNumber::from(id))),
                    ("observe".to_string(), JsonValue::String(observe)),
                ]))
            });
            root.insert("dynamicTimer".to_string(), JsonValue::Array(entries.collect()));
        }
        let fixed_delay_timers = main_state_probe
            .lock()
            .ok()
            .map(|probe| probe.fixed_delay_timers.clone())
            .unwrap_or_default();
        if !fixed_delay_timers.is_empty() {
            let entries = fixed_delay_timers.into_iter().map(|(id, source_timer, delay_ms)| {
                JsonValue::Object(JsonMap::from_iter([
                    ("id".to_string(), JsonValue::Number(JsonNumber::from(id))),
                    ("sourceTimer".to_string(), JsonValue::Number(JsonNumber::from(source_timer))),
                    ("delayMs".to_string(), JsonValue::Number(JsonNumber::from(delay_ms))),
                ]))
            });
            root.insert("fixedDelayTimer".to_string(), JsonValue::Array(entries.collect()));
        }
        let keylogger_lanes = main_state_probe
            .lock()
            .ok()
            .map(|probe| probe.keylogger_lane_keyon_timers.clone())
            .unwrap_or_default();
        if !keylogger_lanes.is_empty() {
            let entries = keylogger_lanes.into_iter().map(|(lane, keyon_timer)| {
                JsonValue::Object(JsonMap::from_iter([
                    ("lane".to_string(), JsonValue::Number(JsonNumber::from(lane))),
                    ("keyonTimer".to_string(), JsonValue::Number(JsonNumber::from(keyon_timer))),
                ]))
            });
            root.insert("keyloggerLane".to_string(), JsonValue::Array(entries.collect()));
        }
        let runtime_flags = main_state_probe
            .lock()
            .ok()
            .map(|probe| probe.runtime_flags.clone())
            .unwrap_or_default();
        if !runtime_flags.is_empty() {
            let entries = runtime_flags.into_iter().map(|flag| {
                JsonValue::Object(JsonMap::from_iter([
                    ("id".to_string(), JsonValue::Number(JsonNumber::from(flag.id))),
                    ("initial".to_string(), JsonValue::Bool(flag.initial)),
                ]))
            });
            root.insert("runtimeFlag".to_string(), JsonValue::Array(entries.collect()));
        }
        let runtime_events = main_state_probe
            .lock()
            .ok()
            .map(|probe| probe.runtime_events.clone())
            .unwrap_or_default();
        if !runtime_events.is_empty() {
            let entries = runtime_events.into_iter().map(|(id, toggle_flags)| {
                JsonValue::Object(JsonMap::from_iter([
                    ("id".to_string(), JsonValue::Number(JsonNumber::from(id))),
                    (
                        "toggleFlags".to_string(),
                        JsonValue::Array(
                            toggle_flags
                                .into_iter()
                                .map(|flag_id| JsonValue::Number(JsonNumber::from(flag_id)))
                                .collect(),
                        ),
                    ),
                ]))
            });
            root.insert("runtimeEvent".to_string(), JsonValue::Array(entries.collect()));
        }
        if !scene_audio_actions.is_empty() {
            root.insert(
                "sceneAudio".to_string(),
                JsonValue::Array(
                    scene_audio_actions.into_iter().map(lua_audio_action_to_json).collect(),
                ),
            );
        }
        normalize_lua_skin_audio_paths(path_context, root, &mut warnings);
    }

    let unsupported_dynamic_timers = main_state_probe
        .lock()
        .ok()
        .map(|probe| {
            probe
                .unsupported_dynamic_timers
                .iter()
                .copied()
                .filter(|id| !probe.observed_timer_runs_only_at_runtime(*id))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    warnings.extend(unsupported_dynamic_timers.into_iter().map(|id| {
        format!(
            "timer_util.timer_observe_boolean callback for generated timer {id} could not be inferred; timer remains inactive"
        )
    }));
    let load_time_constant_dynamic_timers = main_state_probe
        .lock()
        .ok()
        .map(|probe| probe.load_time_constant_dynamic_timers.clone())
        .unwrap_or_default();
    warnings.extend(load_time_constant_dynamic_timers.into_iter().map(|id| {
        format!(
            "timer_util.timer_observe_boolean callback for generated timer {id} was fixed to its load-time value; runtime Lua state changes are unsupported"
        )
    }));

    let runtime_callbacks = main_state_probe
        .lock()
        .map_err(|_| anyhow!("main_state probe lock poisoned"))?
        .runtime_callbacks
        .clone();
    // Events converted to declarative skin audio keep that path; the others
    // run in the runtime VM every frame.
    let declarative_custom_event_ids = declarative_custom_event_ids(&json);
    let runtime_custom_events =
        lua_root_has_runtime_custom_events(&root_value, &declarative_custom_event_ids);
    let needs_runtime = !runtime_callbacks.is_empty() || runtime_custom_events;
    let lua_runtime = if !needs_runtime {
        None
    } else {
        match build_lua_skin_runtime(LuaSkinRuntimeRequest {
            input: &input,
            path_context,
            source: &source,
            options,
            skin_config_options: &skin_options,
            skin_config_enabled_options: &skin_enabled_options,
            skin_numbers: &skin_numbers,
            skin_files: &skin_files,
            skin_offsets: &skin_offsets,
            runtime_state: if dead_point.is_some() {
                &resolved_runtime_state
            } else {
                runtime_state
            },
            virtual_io_files,
            local_panel: !native_panel && local_panel_default.is_some(),
            runtime_callbacks: &runtime_callbacks,
            declarative_custom_event_ids: &declarative_custom_event_ids,
        }) {
            Ok(runtime) => Some(runtime),
            Err(error) => {
                warnings.push(format!(
                    "ERROR: failed to build Lua callback runtime for {}: {error:#}; callbacks use safe fallback values",
                    input.display()
                ));
                None
            }
        }
    };
    let mut dependencies =
        dependencies.lock().map_err(|_| anyhow!("lua dependency tracker lock poisoned"))?.clone();
    // file_path is a regular Lua table, including pairs, next and rawget.
    // Any declared key can affect the document, even a key currently missing.
    dependencies.files = skin_files.declared;
    dependencies.uses_raw_options = header_lua.app_data_ref::<source::RawOptionAccess>().is_some()
        || lua.app_data_ref::<source::RawOptionAccess>().is_some();
    // A cached document cannot safely clone its sidecar VM. Keeping runtime
    // callback documents out of the document cache preserves registry/VM IDs.
    dependencies.opaque |= needs_runtime;
    if let Some(layout) = dead_point {
        // The synthetic HAZARD value is not a load dependency.
        dependencies.event_index_values.remove(&40);
        if kaleid_result::add_compact_layout(&mut json, layout).is_none() {
            warnings.push("unrecognized Kaleid Dead Point layout".into());
        }
    }
    // Only a completed load changes the files later loads read back.
    {
        let probe =
            main_state_probe.lock().map_err(|_| anyhow!("main_state probe lock poisoned"))?;
        let mut overlay = probe
            .file_overlay
            .lock()
            .map_err(|_| anyhow!("Lua skin file overlay lock poisoned"))?;
        overlay.commit();
        dependencies.file_store_span = overlay.store_span();
    }
    Ok(ExecutedLuaSkin {
        value: json,
        warnings,
        files: skin_files.by_name,
        dependencies,
        lua_runtime,
        runtime_callbacks,
    })
}

pub(super) struct LuaSkinRuntimeRequest<'a> {
    pub(super) input: &'a Path,
    pub(super) path_context: &'a SkinPathContext,
    pub(super) source: &'a str,
    pub(super) options: &'a BTreeMap<String, String>,
    pub(super) skin_config_options: &'a BTreeMap<String, i64>,
    pub(super) skin_config_enabled_options: &'a [i64],
    pub(super) skin_numbers: &'a BTreeMap<String, i32>,
    pub(super) skin_files: &'a SkinFileSelections,
    pub(super) skin_offsets: &'a BTreeMap<String, LuaSkinOffsetValue>,
    pub(super) runtime_state: &'a LuaLoadRuntimeState,
    pub(super) virtual_io_files: &'a BTreeMap<String, String>,
    pub(super) local_panel: bool,
    pub(super) runtime_callbacks: &'a [LuaRuntimeCallbackSpec],
    pub(super) declarative_custom_event_ids: &'a BTreeSet<i32>,
}

pub(super) fn build_lua_skin_runtime(request: LuaSkinRuntimeRequest<'_>) -> Result<LuaSkinRuntime> {
    let LuaSkinRuntimeRequest {
        input,
        path_context,
        source,
        options,
        skin_config_options,
        skin_config_enabled_options,
        skin_numbers,
        skin_files,
        skin_offsets,
        runtime_state,
        virtual_io_files,
        runtime_callbacks,
        local_panel,
        declarative_custom_event_ids,
    } = request;
    let lua = Lua::new();
    let instruction_budget = install_instruction_limit(&lua)?;
    // This is a clean runtime VM. Installing the sandbox and evaluating the
    // skin creates closures, but no draw callback is invoked here.
    let runtime_probe = install_sandbox(
        &lua,
        path_context,
        options,
        Some(skin_config_options),
        skin_files,
        skin_offsets,
        runtime_state,
        virtual_io_files,
        None,
    )?;
    runtime_probe.lock().map_err(|_| anyhow!("main_state probe lock poisoned"))?.clean_runtime =
        true;
    install_skin_config_enabled_options(&lua, skin_config_enabled_options, None)?;
    install_skin_config_numbers(&lua, skin_numbers)?;
    let main_state_dispatch = install_runtime_main_state_dispatch(&lua)?;
    if local_panel {
        lua.set_app_data(PanelObservers::default());
    }
    let value = eval_skin_document(&lua, source, &input.to_string_lossy(), runtime_state, None)
        .with_context(|| format!("failed to execute runtime Lua skin: {}", input.display()))?;
    // This `main` repeated the document load's writes; callbacks write for real.
    runtime_probe
        .lock()
        .map_err(|_| anyhow!("main_state probe lock poisoned"))?
        .file_overlay
        .lock()
        .map_err(|_| anyhow!("Lua skin file overlay lock poisoned"))?
        .go_live();

    let mut callbacks = Vec::with_capacity(runtime_callbacks.len());
    for (callback_id, spec) in runtime_callbacks.iter().enumerate() {
        let path = &spec.path;
        let callback = lua_value_at_field_path(value.clone(), path).ok().and_then(|value| {
            let field = path.rsplit('.').next().unwrap_or("");
            lua_script_field_function(&lua, value, field).ok().flatten()
        });
        if callback.is_some() {
            tracing::debug!(
                skin = %input.display(),
                callback_id,
                field_path = path,
                classification = "RUNTIME",
                kind = ?spec.kind,
                "registered Lua callback"
            );
        } else {
            tracing::warn!(
                skin = %input.display(),
                callback_id,
                field_path = path,
                classification = "ERROR",
                kind = ?spec.kind,
                "failed to register Lua callback; callback uses its safe fallback value"
            );
        }
        callbacks.push(LuaRuntimeCallback {
            path: path.clone(),
            kind: spec.kind,
            function: callback,
        });
    }
    // Keep declared order. When a runtime VM is needed, evaluate aliases in this
    // same VM too, so a preceding timer write is visible in the current frame.
    let mut timers = LuaCustomTimers::default();
    let mut custom_timer_callbacks = Vec::new();
    if let Value::Table(root) = &value
        && let Ok(definitions) = root.get::<Table>("customTimers")
    {
        for (index, definition) in definitions.sequence_values::<Table>().enumerate() {
            let definition = definition?;
            let Ok(id) = definition.get::<i32>("id") else { continue };
            if !(10_000..=19_999).contains(&id) {
                continue;
            }
            timers.values.insert(id, None);
            // The last definition for an id wins, including passive definitions.
            timers.active.remove(&id);
            custom_timer_callbacks.retain(|(existing, _)| *existing != id);
            if let Some(function) =
                lua_script_field_function(&lua, definition.get::<Value>("timer")?, "timer")?
            {
                timers.active.insert(id);
                let path = format!("$.customTimers[{}].timer", index + 1);
                let callback_id = callbacks
                    .iter()
                    .position(|callback| callback.path == path)
                    .unwrap_or_else(|| {
                        let callback_id = callbacks.len();
                        callbacks.push(LuaRuntimeCallback {
                            path,
                            kind: LuaRuntimeCallbackKind::Timer(id),
                            function: Some(function),
                        });
                        callback_id
                    });
                custom_timer_callbacks.push((id, callback_id));
            }
        }
    }
    let custom_events = lua_custom_events_from_root(&value, declarative_custom_event_ids)
        .with_context(|| format!("failed to read Lua customEvents: {}", input.display()))?;
    let result_panel_bindings = Arc::new(
        if value
            .as_table()
            .is_some_and(|t| t.raw_get::<Option<Table>>("resultPanel").ok().flatten().is_some())
        {
            LuaResultPanelBindings::default()
        } else {
            LuaResultPanelBindings::new(&lua, &callbacks, &custom_events)?
        },
    );
    let events = Arc::new(LuaRuntimeEvents::new(input, Some(path_context.clone()), custom_events));
    Ok(LuaSkinRuntime {
        lua,
        main_state_dispatch,
        callbacks,
        instruction_budget,
        skin_path: input.to_path_buf(),
        failed_callbacks: BTreeSet::new(),
        failure_log_count: 0,
        pending_frame_start: true,
        pending_timer_frame_start: true,
        custom_timers: Arc::new(Mutex::new(timers)),
        custom_timer_callbacks,
        result_panel_bindings,
        events,
        pending_event_frame_start: true,
    })
}

/// IDs handled by the app's existing Result fadeout audio trigger. Other
/// scenes and timers have no declarative trigger, so their events stay in Lua.
fn declarative_custom_event_ids(json: &JsonValue) -> BTreeSet<i32> {
    if !matches!(json.get("type").and_then(json_integer), Some(7 | 15)) {
        return BTreeSet::new();
    }
    json.get("customEvents")
        .and_then(JsonValue::as_array)
        .into_iter()
        .flatten()
        .filter(|event| {
            event.get("timer").and_then(JsonValue::as_i64) == Some(2)
                && event
                    .get("audioActions")
                    .and_then(JsonValue::as_array)
                    .is_some_and(|actions| !actions.is_empty())
        })
        .filter_map(|event| event.get("id").and_then(JsonValue::as_i64))
        .filter_map(|id| i32::try_from(id).ok())
        .collect()
}

pub(super) fn lua_value_at_field_path(mut value: Value, path: &str) -> Result<Value> {
    let bytes = path.as_bytes();
    if bytes.first() != Some(&b'$') {
        bail!("invalid Lua callback field path: {path}");
    }
    let mut cursor = 1;
    while cursor < bytes.len() {
        match bytes[cursor] {
            b'.' => {
                cursor += 1;
                let start = cursor;
                while cursor < bytes.len() && !matches!(bytes[cursor], b'.' | b'[') {
                    cursor += 1;
                }
                if start == cursor {
                    bail!("empty Lua callback field in path: {path}");
                }
                let key = &path[start..cursor];
                let Value::Table(table) = value else {
                    bail!("Lua callback path parent is not a table at {key}: {path}");
                };
                value = table.get::<Value>(key)?;
            }
            b'[' => {
                cursor += 1;
                let start = cursor;
                while cursor < bytes.len() && bytes[cursor] != b']' {
                    cursor += 1;
                }
                if cursor >= bytes.len() {
                    bail!("unterminated Lua callback array index: {path}");
                }
                let index = path[start..cursor]
                    .parse::<i64>()
                    .with_context(|| format!("invalid Lua callback array index: {path}"))?;
                cursor += 1;
                let Value::Table(table) = value else {
                    bail!("Lua callback array parent is not a table at [{index}]: {path}");
                };
                value = table.get::<Value>(index)?;
            }
            _ => bail!("invalid Lua callback field path: {path}"),
        }
    }
    Ok(value)
}
use super::*;
