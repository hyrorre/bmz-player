use super::*;

pub(super) struct ObjectFunctionMetadata {
    object_id: Option<String>,
    gauge_lead_glow: Option<(String, bool, usize)>,
    keylogger: Option<KeyloggerMetadata>,
    keylogger_chattering_lane: Option<usize>,
    keylogger_button_lane: Option<usize>,
}

struct KeyloggerMetadata {
    graph_kind: &'static str,
    lane: usize,
    kind: Option<String>,
    slot: Option<usize>,
}

impl ObjectFunctionMetadata {
    pub(super) fn from_entries(
        entries: &[LuaTableEntry],
        path: &str,
        main_state_probe: &Arc<Mutex<MainStateProbe>>,
    ) -> Self {
        let object_id = lua_object_id(entries);
        let gauge_lead_glow = object_id
            .as_deref()
            .filter(|_| path.contains(".destination["))
            .and_then(peaceful_gauge_lead_glow_id)
            .filter(|_| is_peaceful_gauge_lead_glow_destination(entries))
            .and_then(|(group, below_border)| {
                let mut probe = main_state_probe.lock().ok()?;
                let occurrence =
                    probe.gauge_lead_glow_occurrences.entry(object_id.clone()?).or_default();
                let part = *occurrence + 1;
                *occurrence += 1;
                Some((group.to_string(), below_border, part))
            });
        let keylogger = object_id.as_deref().and_then(parse_keylogger_destination_id).map(
            |(graph_kind, lane, kind)| {
                let slot = if path.contains(".destination[") {
                    main_state_probe.lock().ok().and_then(|mut probe| {
                        let occurrence = probe
                            .keylogger_destination_occurrences
                            .entry(object_id.clone()?)
                            .or_default();
                        let slot = *occurrence % 16 + 1;
                        *occurrence += 1;
                        Some(slot)
                    })
                } else {
                    None
                };
                KeyloggerMetadata { graph_kind, lane, kind: kind.map(str::to_string), slot }
            },
        );
        let keylogger_chattering_lane =
            object_id.as_deref().and_then(parse_keylogger_chattering_destination_id);
        let keylogger_button_lane = object_id
            .as_deref()
            .filter(|_| path.contains(".destination["))
            .and_then(parse_keylogger_button_destination_id);
        Self {
            object_id,
            gauge_lead_glow,
            keylogger,
            keylogger_chattering_lane,
            keylogger_button_lane,
        }
    }
}

pub(super) fn handle_function_field(
    lua: &Lua,
    function: &Function,
    key: &str,
    path: &str,
    metadata: &ObjectFunctionMetadata,
    object: &mut JsonMap<String, JsonValue>,
    warnings: &mut Vec<String>,
    main_state_probe: &Arc<Mutex<MainStateProbe>>,
    instruction_budget: &LuaInstructionBudget,
) -> Result<bool> {
    // 推論は同じ callback を probe 値を変えて複数回呼ぶ。callback ごとに
    // 新しい上限を与えつつ、推論全体の上限は別に維持する。
    instruction_budget.begin_callback();
    let native = lua.app_data_ref::<NativeResultPanel>().is_some();
    match key {
        "value" => {
            let can_compile = MainStateProbe::track_runtime_calls(main_state_probe);
            let shape = CallbackShape::inspect(lua, function);
            let safe = shape.as_ref().is_some_and(|shape| {
                !shape.needs_runtime() || shape.tracker(metadata.object_id.as_deref())
            });
            let imageset = path.contains(".imageset[");
            let runtime_supported = imageset || runtime_value_field_supported(path);
            let compat = main_state_probe
                .lock()
                .map_err(|_| anyhow!("main_state probe lock poisoned"))?
                .runtime_mode
                == LuaSkinRuntimeMode::Compat;
            // Luxe Flat updates rank_plus/scorerate (and panel state) inside
            // its numeric callback. Matching only its return value would drop
            // those writes from the clean runtime VM used by draw callbacks.
            let shared_rank_state =
                has_shared_result_rank_state(lua, function, metadata.object_id.as_deref());
            let gauge_getter = || lua.named_registry_value::<Function>("bmz_gauge_type").ok();
            if imageset
                && (gauge_getter().as_ref() == Some(function)
                    || safe
                        && ((!native && !compat && !shared_rank_state)
                            || shape
                                .as_ref()
                                .is_some_and(|s| s.direct_gauge(gauge_getter().as_ref()))))
                && let Some(id) = infer_gauge_type_imageset_ref(function, main_state_probe)
                && can_compile()
            {
                insert_number(object, "ref", id);
                return Ok(true);
            }
            if !native
                && !compat
                && path.contains(".value[")
                && metadata.object_id.as_deref() == Some("tn_count")
                && shape.as_ref().is_some_and(CallbackShape::select_chart_ratio)
                && let Some(expr) =
                    infer_bmz_builtin_value_expr(function, Some("tn_count"), main_state_probe)
                && can_compile()
            {
                insert_expr(object, "value_expr", expr);
                return Ok(true);
            }
            // Select renders these score bands and the corresponding draws
            // together from the same score snapshot.
            if !native
                && !compat
                && path.contains(".value[")
                && matches!(
                    metadata.object_id.as_deref(),
                    Some("default_playerdata_diff_count" | "default_playerdata_mode_diff_count")
                )
                && shape.as_ref().is_some_and(CallbackShape::select_rank_update)
                && let Some(expr) = infer_nearest_rank_diff_value_expr(
                    function,
                    metadata.object_id.as_deref(),
                    main_state_probe,
                )
                && can_compile()
            {
                insert_expr(object, "value_expr", expr);
                return Ok(true);
            }
            let inferred = if imageset
                || runtime_supported && (native || compat || shared_rank_state || !safe)
            {
                false
            } else {
                let infer = |fields: &mut JsonMap<_, _>| {
                    infer_value_field(
                        lua,
                        function,
                        path,
                        metadata
                            .object_id
                            .as_deref()
                            .filter(|id| shape.as_ref().is_some_and(|s| s.value_id_matches(id))),
                        fields,
                        main_state_probe,
                    )
                };
                let mut fields = JsonMap::new();
                let matched = if native {
                    infer(&mut fields)
                } else {
                    infer_panel_independent_value(lua, &mut fields, infer)?
                };
                if matched && can_compile() {
                    object.extend(fields);
                    true
                } else {
                    false
                }
            };
            if !inferred && runtime_supported {
                if !native && lua_result_panel_value(lua.globals().raw_get("Expand_op")?).is_some()
                {
                    main_state_probe
                        .lock()
                        .map_err(|_| anyhow!("main_state probe lock poisoned"))?
                        .has_runtime_global_panel_value = true;
                }
                let field_path = format!("{path}.value");
                let callback_id = register_runtime_callback(
                    main_state_probe,
                    &field_path,
                    LuaRuntimeCallbackKind::Value,
                )?;
                insert_expr(
                    object,
                    if imageset { "value" } else { "value_expr" },
                    format!("{LUA_VALUE_CALLBACK_PREFIX}{callback_id}"),
                );
                tracing::debug!(
                    %field_path,
                    callback_id,
                    classification = "RUNTIME",
                    "classified Lua value property"
                );
            } else if !inferred {
                warnings.push(format!("skipping unsupported value function at {path}.value"));
            }
            Ok(true)
        }
        "event" if path.starts_with("$.slider[") => {
            let field_path = format!("{path}.event");
            let callback_id = register_runtime_callback(
                main_state_probe,
                &field_path,
                LuaRuntimeCallbackKind::FloatWriter,
            )?;
            if let Some(event_id) = lua_act_event_id(callback_id) {
                insert_number(object, "event", i64::from(event_id));
            } else {
                warnings.push(format!(
                    "skipping Lua slider event beyond callback limit at {field_path}"
                ));
            }
            Ok(true)
        }
        "act" => {
            if infer_act_field(lua, function, object, main_state_probe, native) {
                return Ok(true);
            }
            // Other act functions run in the runtime VM when clicked, keeping
            // their closure and module state like beatoraja's `loadEvent`.
            let field_path = format!("{path}.act");
            let callback_id = register_runtime_callback(
                main_state_probe,
                &field_path,
                LuaRuntimeCallbackKind::Act,
            )?;
            let Some(event_id) = lua_act_event_id(callback_id) else {
                warnings
                    .push(format!("skipping Lua act beyond the callback limit at {field_path}"));
                return Ok(true);
            };
            insert_number(object, "act", i64::from(event_id));
            Ok(true)
        }
        "draw" => {
            if let Some(lane) = metadata.keylogger_button_lane {
                record_keylogger_lane_keyon_timer(function, lane, main_state_probe);
            }
            infer_draw_field(lua, function, path, metadata, object, main_state_probe)?;
            Ok(true)
        }
        "timer" => {
            infer_timer_field(lua, function, path, metadata, object, warnings, main_state_probe)
        }
        _ => Ok(false),
    }
}

/// キーロガーのボタン点灯が読む key-on timer を、表示列の入力レーンとして記録する。
/// PeacefulPlay の 7 to 9 版はレーン割り当てに応じて表示列と入力レーンの対応が変わる。
fn record_keylogger_lane_keyon_timer(
    function: &Function,
    lane: usize,
    main_state_probe: &Arc<Mutex<MainStateProbe>>,
) {
    let Some(timers) = collect_timer_refs(function, main_state_probe) else {
        return;
    };
    let keyon_timers = timers
        .into_iter()
        .filter(|timer| SkinKeyProperty::KeyOn.contains(*timer))
        .collect::<Vec<_>>();
    if let [timer] = keyon_timers.as_slice()
        && let Ok(mut probe) = main_state_probe.lock()
    {
        probe.keylogger_lane_keyon_timers.insert(lane, *timer);
    }
}

/// A reference can replace a value callback only if it gives the same result
/// and preserves the active panel for every possible panel at draw time.
fn infer_panel_independent_value(
    lua: &Lua,
    object: &mut JsonMap<String, JsonValue>,
    infer: impl Fn(&mut JsonMap<String, JsonValue>) -> bool,
) -> Result<bool> {
    let globals = lua.globals();
    let original = globals.raw_get::<Value>("Expand_op")?;
    if lua_result_panel_value(original.clone()).is_none() {
        return Ok(infer(object));
    }
    let result = (|| -> Result<Option<_>> {
        let mut inferred = None;
        for panel in 0..=2 {
            globals.raw_set("Expand_op", panel)?;
            let mut fields = JsonMap::new();
            if !infer(&mut fields)
                || lua_result_panel_value(globals.raw_get("Expand_op")?) != Some(panel)
                || inferred.as_ref().is_some_and(|previous| previous != &fields)
            {
                return Ok(None);
            }
            inferred = Some(fields);
        }
        Ok(inferred)
    })();
    globals.raw_set("Expand_op", original)?;
    if let Some(fields) = result? {
        object.extend(fields);
        return Ok(true);
    }
    Ok(false)
}

fn infer_value_field(
    lua: &Lua,
    function: &Function,
    path: &str,
    object_id: Option<&str>,
    object: &mut JsonMap<String, JsonValue>,
    main_state_probe: &Arc<Mutex<MainStateProbe>>,
) -> bool {
    let is_graph = path.contains(".graph[");
    if matches!(object_id, Some("val-hits-per-sec")) {
        insert_expr(object, "value_expr", "bmz:keylogger_nps");
        return true;
    }
    if is_graph && let Some(value_expr) = object_id.and_then(keylogger_graph_value_expr_from_id) {
        insert_expr(object, "value_expr", value_expr);
        return true;
    }
    if is_graph
        && let Some(value_expr) =
            object_id.and_then(milliondollar_fast_slow_graph_value_expr_from_id)
    {
        insert_expr(object, "value_expr", value_expr);
        return true;
    }
    if !is_graph && path.contains(".text[") {
        if let Some(ref_id) = infer_ir_ranking_name_ref(function, object_id, main_state_probe) {
            insert_number(object, "ref", ref_id);
            return true;
        }
        if let Some(value_expr) = infer_text_concat_expr(function, main_state_probe) {
            insert_expr(object, "value_expr", value_expr);
            return true;
        }
        if let Some(ref_id) = infer_main_state_text_ref(function, main_state_probe) {
            insert_number(object, "ref", ref_id);
            return true;
        }
    }
    if path.contains(".slider[") {
        if let Some(expr) = infer_slider_value_expr(function, object_id, main_state_probe)
            .or_else(|| infer_value_float_expr(function, main_state_probe))
            .or_else(|| infer_constant_number_at_load(lua, function, main_state_probe))
        {
            insert_expr(object, "value_expr", expr);
            return true;
        }
        return false;
    }
    if !is_graph
        && let Some(inferred) = infer_non_graph_value_field(
            function,
            object_id,
            path.contains(".text["),
            object,
            main_state_probe,
        )
    {
        return inferred;
    }
    if is_graph
        && let Some(value_expr) =
            infer_ir_ranking_score_value_expr(function, object_id, main_state_probe)
    {
        insert_expr(object, "value_expr", value_expr);
        true
    } else if is_graph
        && let Some(graph_type) = infer_fast_slow_ratio_graph_type(function, main_state_probe)
    {
        insert_number(object, "type", graph_type);
        true
    } else if path.contains(".value[")
        && let Some(expr) = infer_main_state_number_expr(function, main_state_probe)
    {
        insert_expr(object, "expr", expr);
        true
    } else if !path.contains(".text[")
        && let Some(value_expr) = infer_value_float_expr(function, main_state_probe)
    {
        insert_expr(object, "value_expr", value_expr);
        true
    } else if path.contains(".text[")
        && let Some(ref_id) = infer_constant_text_ref_at_load(function, main_state_probe)
    {
        insert_number(object, "ref", ref_id);
        true
    } else if path.contains(".text[")
        && let Some(text) = infer_constant_text_at_load(lua, function, main_state_probe)
    {
        insert_expr(object, "constantText", text);
        true
    } else if let Some(value_expr) = infer_constant_number_at_load(lua, function, main_state_probe)
    {
        insert_expr(object, "value_expr", value_expr);
        true
    } else if matches!(object_id, Some("Number_Info_Level_Insane")) {
        // 空の難易度表レベルから nil を返す場合は、非表示 destination 用の不活性値にする。
        insert_expr(object, "value_expr", "0");
        true
    } else {
        false
    }
}

fn runtime_value_field_supported(path: &str) -> bool {
    [".value[", ".text[", ".graph[", ".slider["].into_iter().any(|segment| path.contains(segment))
}

fn has_shared_result_rank_state(lua: &Lua, function: &Function, object_id: Option<&str>) -> bool {
    // Scope this exception to the existing Result rank recognizer. Select has
    // separate score-availability/layout inference that must remain unchanged.
    object_id.is_some_and(|id| {
        id == "rank_diff_count" || luxe_flat_nearest_rank_destination(id).is_some()
    }) && lua_rank_plus_upvalue(lua, function).is_some()
}

/// `Some(true)` は推論済み、`Some(false)` はruntime callbackへ残す、`None` は後続の推論へ進む。
fn infer_non_graph_value_field(
    function: &Function,
    object_id: Option<&str>,
    is_text: bool,
    object: &mut JsonMap<String, JsonValue>,
    main_state_probe: &Arc<Mutex<MainStateProbe>>,
) -> Option<bool> {
    let value_expr = infer_nearest_rank_diff_value_expr(function, object_id, main_state_probe)
        .or_else(|| infer_ir_ranking_score_diff_value_expr(function, object_id, main_state_probe))
        .or_else(|| infer_ir_ranking_score_rate_value_expr(function, object_id, main_state_probe))
        .or_else(|| infer_bmz_builtin_value_expr(function, object_id, main_state_probe));
    if let Some(value_expr) = value_expr {
        insert_expr(object, "value_expr", value_expr);
        return Some(true);
    }
    // A text `ref` is a StringProperty, so a text returning a number keeps
    // that number through BMZ's `numberRef` instead.
    if is_text {
        if let Some(ref_id) = infer_main_state_number_ref(function, main_state_probe) {
            insert_number(object, "numberRef", ref_id);
            return Some(true);
        }
    } else if let Some(ref_id) = infer_main_state_number_ref(function, main_state_probe) {
        insert_number(object, "ref", ref_id);
        return Some(true);
    }
    None
}

fn infer_act_field(
    lua: &Lua,
    function: &Function,
    object: &mut JsonMap<String, JsonValue>,
    main_state_probe: &Arc<Mutex<MainStateProbe>>,
    native: bool,
) -> bool {
    let can_compile = MainStateProbe::track_runtime_calls(main_state_probe);
    let event_id = is_constant_act_candidate(lua, function)
        .then(|| infer_constant_integer_at_load(function, main_state_probe))
        .flatten()
        .or_else(|| {
            if native {
                return None;
            }
            infer_runtime_toggle_act(lua, function, main_state_probe)
                .or_else(|| infer_result_panel_act_at_load(lua, function, main_state_probe))
        });
    if let Some(event_id) = event_id.filter(|_| can_compile()) {
        insert_number(object, "act", event_id);
        true
    } else {
        false
    }
}

pub(super) fn infer_action_field(
    lua: &Lua,
    function: &Function,
    object: &mut JsonMap<String, JsonValue>,
    main_state_probe: &Arc<Mutex<MainStateProbe>>,
) {
    let can_compile = MainStateProbe::track_runtime_calls(main_state_probe);
    let Some(actions) =
        infer_custom_audio_event_action(lua, function, main_state_probe).filter(|_| can_compile())
    else {
        return;
    };
    object.insert(
        "audioActions".to_string(),
        JsonValue::Array(actions.into_iter().map(lua_audio_action_to_json).collect()),
    );
    object.insert("once".to_string(), JsonValue::Bool(true));
}

fn infer_draw_field(
    lua: &Lua,
    function: &Function,
    path: &str,
    metadata: &ObjectFunctionMetadata,
    object: &mut JsonMap<String, JsonValue>,
    main_state_probe: &Arc<Mutex<MainStateProbe>>,
) -> Result<()> {
    let can_compile = MainStateProbe::track_runtime_calls(main_state_probe);
    let object_id = metadata.object_id.as_deref();
    let (compat, runtime_panel_value) = {
        let probe =
            main_state_probe.lock().map_err(|_| anyhow!("main_state probe lock poisoned"))?;
        (probe.runtime_mode == LuaSkinRuntimeMode::Compat, probe.has_runtime_global_panel_value)
    };
    let native = lua.app_data_ref::<NativeResultPanel>().is_some();
    if !native
        && compat
        && let Some((_, mode)) = lua_result_mode_upvalue(lua, function)
    {
        record_local_result_panel_default(main_state_probe, mode);
    }
    // Keep readers of the same rank state in Lua too: ID-based nearest-rank
    // inference cannot preserve rank_plus on/off branches or Lua boundaries.
    let shape = CallbackShape::inspect(lua, function);
    let draw = if native
        || compat
        || has_shared_result_rank_state(lua, function, object_id)
        || shape.as_ref().is_none_or(|s| s.indirect_panel(lua))
    {
        None
    } else if shape.as_ref().is_some_and(CallbackShape::select_score_guard)
        && let Some(draw) =
            infer_select_score_available_draw_condition(lua, function, main_state_probe)
    {
        Some(draw)
    } else if shape.as_ref().is_some_and(|s| !s.writes_state() && !s.calls_function())
        && let Some(draw) =
            infer_luxe_flat_select_score_draw(lua, function, object_id, main_state_probe)
    {
        Some(draw)
    } else if shape.as_ref().is_some_and(|s| s.needs_draw_runtime() && !s.tracker(object_id)) {
        // The "after" helpers intentionally initialize a private clock.
        if shape.as_ref().is_some_and(CallbackShape::private_clock) {
            infer_os_clock_after_draw_condition(function, main_state_probe)
                .or_else(|| infer_os_clock_after_option_draw_condition(function, main_state_probe))
        } else {
            None
        }
    } else if is_closed_lua_function(lua, function) {
        infer_constant_draw_at_load(lua, function, main_state_probe)
    } else {
        infer_result_panel_draw_condition(lua, function, object_id, main_state_probe).ok().and_then(
            |draw| {
                draw.or_else(|| infer_result_score_draw(function, object_id, main_state_probe))
                    .or_else(|| {
                        metadata.gauge_lead_glow.as_ref().map(|(group, below_border, part)| {
                            format!(
                                "gauge_lead_glow({group},{part},{})",
                                if *below_border { "below" } else { "above" }
                            )
                        })
                    })
                    .or_else(|| {
                        let keylogger = metadata.keylogger.as_ref()?;
                        Some(format!(
                            "keylogger_{}({},{},{})",
                            keylogger.graph_kind,
                            keylogger.lane,
                            keylogger.slot?,
                            keylogger.kind.as_deref()?
                        ))
                    })
                    .or_else(|| {
                        infer_gauge_value_digit_draw_condition(
                            function,
                            object_id,
                            main_state_probe,
                        )
                    })
                    .or_else(|| {
                        infer_select_score_available_draw_condition(lua, function, main_state_probe)
                    })
                    .or_else(|| infer_boolean_predicate(lua, function, main_state_probe, object_id))
            },
        )
    };

    let field_path = format!("{path}.draw");
    if let Some(draw) = draw.filter(|expr| !(runtime_panel_value && expr.contains("result_panel(")))
        && can_compile()
    {
        insert_expr(object, "draw", draw);
        tracing::debug!(%field_path, classification = "COMPILED", "classified Lua draw condition");
    } else {
        let callback_id =
            register_runtime_callback(main_state_probe, &field_path, LuaRuntimeCallbackKind::Draw)?;
        insert_expr(object, "draw", format!("{LUA_DRAW_CALLBACK_PREFIX}{callback_id}"));
        tracing::debug!(%field_path, callback_id, classification = "RUNTIME", "classified Lua draw condition");
    }
    Ok(())
}

fn infer_timer_field(
    lua: &Lua,
    function: &Function,
    path: &str,
    metadata: &ObjectFunctionMetadata,
    object: &mut JsonMap<String, JsonValue>,
    warnings: &mut Vec<String>,
    main_state_probe: &Arc<Mutex<MainStateProbe>>,
) -> Result<bool> {
    let shape = CallbackShape::inspect(lua, function);
    let special = shape.as_ref().is_some_and(CallbackShape::calls_function);
    if special && let Some(lane) = metadata.keylogger_chattering_lane {
        insert_expr(object, "timer_expr", format!("bmz:keylogger_chattering:{lane}"));
        return Ok(true);
    }
    if special
        && let Some(keylogger) = &metadata.keylogger
        && let Some(slot) = keylogger.slot
    {
        insert_expr(object, "timer_expr", format!("bmz:keylogger_event:{}:{slot}", keylogger.lane));
        return Ok(true);
    }

    let can_compile = MainStateProbe::track_runtime_calls(main_state_probe);
    let custom_timer = path.contains(".customTimers[");
    let compat = main_state_probe
        .lock()
        .map_err(|_| anyhow!("main_state probe lock poisoned"))?
        .runtime_mode
        == LuaSkinRuntimeMode::Compat;
    if custom_timer
        && shape.as_ref().is_some_and(|shape| {
            !shape.needs_runtime() || shape.tracker(metadata.object_id.as_deref())
        })
        && !compat
        && let Some(id) = metadata.object_id.as_deref().and_then(|id| id.parse::<i32>().ok())
        && let Some((source_timer, delay_ms)) = infer_fixed_delay_timer(function, main_state_probe)
            .or_else(|| {
                infer_custom_timer_alias(function, main_state_probe)
                    .map(|source_timer| (source_timer, 0))
            })
        && can_compile()
    {
        if let Ok(mut probe) = main_state_probe.lock()
            && !probe.fixed_delay_timers.iter().any(|(existing, _, _)| *existing == id)
        {
            probe.fixed_delay_timers.push((id, source_timer, delay_ms));
        }
        return Ok(true);
    }

    if custom_timer {
        return register_runtime_timer(path, metadata, object, warnings, main_state_probe);
    }
    let map: Table = lua.globals().get("bmz_timer_fn_map")?;
    if let Ok(timer_id) = map.get::<i32>(function.clone()) {
        let mut probe =
            main_state_probe.lock().map_err(|_| anyhow!("main_state probe lock poisoned"))?;
        // Compiled observers run before Select clicks and events. Keep the
        // compiled timer for fields without support for a runtime callback.
        let panel = probe.select_mixer_panel && probe.panel_observers.contains(&timer_id);
        if probe.unsupported_dynamic_timers.contains(&timer_id) || panel {
            // Destination timers share the runtime VM's state, including
            // mixer changes and menu flags from earlier callbacks.
            if is_destination_object_path(path) {
                probe.runtime_observed_timers.insert(timer_id);
                drop(probe);
                return register_runtime_timer(path, metadata, object, warnings, main_state_probe);
            }
            probe.inactive_observed_timer_uses.insert(timer_id);
        }
        drop(probe);
        insert_number(object, "timer", timer_id);
        return Ok(true);
    }
    if shape
        .as_ref()
        .is_some_and(|shape| !shape.needs_runtime() || shape.tracker(metadata.object_id.as_deref()))
        && let Some(timer_id) = infer_timer_function_ref(lua, function, main_state_probe)
        && can_compile()
    {
        insert_number(object, "timer", timer_id);
        return Ok(true);
    }
    register_runtime_timer(path, metadata, object, warnings, main_state_probe)
}

pub(super) fn register_runtime_timer(
    path: &str,
    metadata: &ObjectFunctionMetadata,
    object: &mut JsonMap<String, JsonValue>,
    warnings: &mut Vec<String>,
    main_state_probe: &Arc<Mutex<MainStateProbe>>,
) -> Result<bool> {
    if path.contains(".customTimers[") {
        if let Some(id) = metadata
            .object_id
            .as_deref()
            .and_then(|id| id.parse::<i32>().ok())
            .filter(|id| (10_000..=19_999).contains(id))
        {
            register_runtime_callback(
                main_state_probe,
                &format!("{path}.timer"),
                LuaRuntimeCallbackKind::Timer(id),
            )?;
            return Ok(true);
        }
        let id = metadata.object_id.as_deref().unwrap_or("unknown");
        warnings
            .push(format!("skipping unsupported custom timer function id {id} at {path}.timer"));
        return Ok(true);
    }
    if is_destination_object_path(path) {
        let callback_id = register_runtime_callback(
            main_state_probe,
            &format!("{path}.timer"),
            LuaRuntimeCallbackKind::DestinationTimer,
        )?;
        insert_expr(object, "timer_expr", format!("bmz:lua_timer_callback:{callback_id}"));
        return Ok(true);
    }
    Ok(false)
}

/// Direct and conditional destinations, excluding nested `dst` frames.
fn is_destination_object_path(path: &str) -> bool {
    is_lua_index_path(path, "$.destination[")
        || path.split_once(".values[").is_some_and(|(group, item)| {
            is_lua_index_path(group, "$.destination[") && is_lua_index_path(item, "")
        })
}

fn insert_number(object: &mut JsonMap<String, JsonValue>, key: &str, value: impl Into<JsonNumber>) {
    object.insert(key.to_string(), JsonValue::Number(value.into()));
}

fn insert_expr(object: &mut JsonMap<String, JsonValue>, key: &str, value: impl Into<String>) {
    object.insert(key.to_string(), JsonValue::String(value.into()));
}
