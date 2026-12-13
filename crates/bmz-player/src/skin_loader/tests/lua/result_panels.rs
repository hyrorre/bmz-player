use super::*;
use bmz_render::skin::{
    SKIN_EVENT_RESULT_PANEL_GRAPH, SKIN_EVENT_RESULT_PANEL_IR, SkinClickTarget, SkinLuaEffect,
};

const GRAPH_BUTTON: &str = "BtnGraphData";
const IR_BUTTON: &str = "BtnIrData";

fn kaleid_renderer(file: &str) -> Renderer {
    kaleid_renderer_with(file, &BTreeMap::new(), &LuaLoadRuntimeState::default())
}

fn kaleid_renderer_with(
    file: &str,
    options: &BTreeMap<String, String>,
    state: &LuaLoadRuntimeState,
) -> Renderer {
    let path = test_app_paths().resource_dir.join("skins/Kaleid").join(file);
    let decoded = decode_beatoraja_skin_with_options_and_runtime_state_and_caches(
        &path,
        SkinKind::Result,
        options,
        &BTreeMap::new(),
        state,
        None,
        None,
        None,
        None,
        None,
    )
    .unwrap();
    let mut renderer = Renderer::default();
    install_decoded_skin(&mut renderer, decoded, bmz_render::skin::default_skin_manifest())
        .unwrap();
    renderer
}

#[test]
#[ignore = "requires the installed Kaleid Result skin"]
fn kaleid_dead_point_switches_without_reloading() {
    for (mode, hard, initial) in [
        ("In Graph", false, 2),
        ("In Graph", true, 5),
        ("Beside Graph - Top", true, 3),
        ("Beside Graph - Bottom", true, 2),
        ("Off", true, 5),
    ] {
        let mut state = LuaLoadRuntimeState::default();
        state.event_index_values.insert(40, initial);
        state.option_values.extend([(2315, true), (2313, hard)]);
        let options = BTreeMap::from([("Dead Point".to_owned(), mode.to_owned())]);
        let mut renderer = kaleid_renderer_with("result.luaskin", &options, &state);
        let AppSceneSnapshot::Result(mut result) = bmz_render::sample::sample_result_scene() else {
            unreachable!()
        };
        let deaths = &mut std::sync::Arc::make_mut(&mut result.graph).gauge_deaths;
        let point = bmz_render::snapshot::ResultGaugeDeathPoint { past_notes: 11, measure: 2 };
        deaths.points[5] = Some(point);
        deaths.points[3] = hard.then_some(point);
        result.ir.online = true;
        let mut previous: Option<f32> = None;
        for (ms, gauge, held) in [
            (0, initial, false),
            (2500, 3, false),
            (2600, 5, true),
            (2700, 0, true),
            (2800, 5, false),
        ] {
            result.elapsed_time = TimeUs(ms * 1000);
            result.result_gauge_graph_type = gauge;
            result.skin_input.keyboard = bmz_skin::lua_keyboard_state(held.then_some("ArrowLeft"));
            renderer.prepare_scene(AppSceneSnapshot::Result(result.clone()));
            if ms == 0 {
                continue;
            }
            let positions = |label: &str| {
                renderer
                    .last_plan()
                    .unwrap()
                    .commands
                    .iter()
                    .filter_map(|cmd| match cmd {
                        DrawCommand::Text { origin, text, .. } if text == label => Some(origin.y),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
            };
            let visible = mode != "Off" && (hard || gauge == 5);
            let heading = positions("DEAD POINT");
            assert_eq!(heading.len(), usize::from(visible), "{mode} {hard} {ms}");
            // One live gauge caption, plus the corresponding Dead Point row.
            assert_eq!(
                positions("HAZARD").len(),
                usize::from(gauge == 5) * (1 + usize::from(visible)),
                "{mode} {ms}"
            );
            assert_eq!(
                positions("HARD").len(),
                usize::from(gauge == 3) + usize::from(visible && hard),
                "{mode} {ms}"
            );
            assert_eq!(positions("RANK").len(), usize::from(ms >= 2600));
            if visible {
                if let Some(y) = previous {
                    let delta = if mode == "Beside Graph - Top" {
                        0.0
                    } else if gauge == 5 {
                        -20.0
                    } else {
                        20.0
                    };
                    let pixels = (heading[0] - y) * 1080.0;
                    assert!((pixels - delta).abs() < 0.001, "{mode} {ms}: {pixels}");
                }
                previous = hard.then_some(heading[0]);
            }
        }
    }
}

#[test]
#[ignore = "requires the installed Kaleid Result and Course Result skins"]
fn kaleid_result_arrows_toggle_once_per_press() {
    for file in ["result.luaskin", "course_result.luaskin"] {
        let mut renderer = kaleid_renderer(file);
        let AppSceneSnapshot::Result(mut result) = bmz_render::sample::sample_result_scene() else {
            unreachable!()
        };
        if file.starts_with("course") {
            result.course_result.stage_count = 3;
            result.course_result.definition_stage_count = 3;
        }
        for (ms, online, key, ranking) in [
            (0, false, None, false),
            (2500, false, Some("ArrowRight"), false),
            (2600, true, None, false),
            (2700, true, Some("ArrowLeft"), true),
            (2800, true, Some("ArrowLeft"), true),
            (2900, true, None, true),
            (3000, true, Some("ArrowRight"), false),
        ] {
            result.elapsed_time = TimeUs(ms * 1_000);
            result.ir.online = online;
            result.skin_input.keyboard = bmz_skin::lua_keyboard_state(key);
            renderer.prepare_scene(AppSceneSnapshot::Result(result.clone()));
            let shown =
                renderer.last_plan().unwrap().commands.iter().any(
                    |command| matches!(command, DrawCommand::Text { text, .. } if text == "RANK"),
                );
            assert_eq!(shown, ranking, "{file} at {ms}ms");
        }
    }
}

#[test]
#[ignore = "requires the installed Kaleid Result skin"]
fn kaleid_result_favorite_text_updates_without_reloading() {
    let mut renderer = kaleid_renderer("result.luaskin");
    let AppSceneSnapshot::Result(mut result) = bmz_render::sample::sample_result_scene() else {
        unreachable!()
    };
    for (ms, enabled, label) in [
        (0, false, ""),
        (2500, false, "FAVORITE : OFF"),
        (2600, true, "FAVORITE : ON"),
        (2700, false, "FAVORITE : OFF"),
    ] {
        result.elapsed_time = TimeUs(ms * 1_000);
        result.favorite_chart = enabled;
        renderer.prepare_scene(AppSceneSnapshot::Result(result.clone()));
        if ms > 0 {
            assert!(
                renderer.last_plan().unwrap().commands.iter().any(
                    |command| matches!(command, DrawCommand::Text { text, .. } if text == label)
                ),
                "{label}"
            );
        }
    }
}

/// Use the original skin's decoded draw/op predicates and live callbacks, but
/// replace the visual assets with text markers so GPU/font/image availability
/// cannot hide a bad predicate. The production renderer evaluates both paths.
fn marker_context(loaded: LoadedSkinDocumentWithDependencies, ids: &[&str]) -> SkinContext {
    let mut text = Vec::new();
    let mut images = Vec::new();
    let mut values = Vec::new();
    let mut destinations = Vec::new();
    for (index, dst) in
        loaded.document.all_destinations(&loaded.document.enabled_options()).iter().enumerate()
    {
        if dst.id == "input_handler" {
            let value = loaded.document.value.iter().find(|value| value.id == dst.id).unwrap();
            values.push(value.clone());
            destinations
                .push(serde_json::json!({"id": dst.id, "dst":[{"x":0,"y":0,"w":1,"h":1,"a":0}]}));
            continue;
        }
        if !ids.contains(&dst.id.as_str()) {
            continue;
        }
        let marker = format!("marker{index}");
        text.push(serde_json::json!({"id":marker, "size":20, "constantText":dst.id}));
        destinations.push(serde_json::json!({
            "id":marker, "draw":dst.draw, "op":dst.op,
            "dst":[{"x":0,"y":0,"w":300,"h":20}]
        }));
        if let Some(x) = match dst.id.as_str() {
            GRAPH_BUTTON => Some(320),
            IR_BUTTON => Some(640),
            _ => None,
        } {
            let image = loaded.document.image.iter().find(|image| image.id == dst.id).unwrap();
            images.push(serde_json::json!({"id":dst.id, "act":image.act}));
            destinations.push(serde_json::json!({
                "id":dst.id, "draw":dst.draw, "op":dst.op, "dst":[{"x":x,"y":0,"w":300,"h":20}]
            }));
        }
    }
    assert!(!destinations.is_empty());
    let mut document: SkinDocument = serde_json::from_value(serde_json::json!({
        "type":7, "w":1920, "h":1080, "text":text, "image":images, "destination":destinations
    }))
    .unwrap();
    document.value = values;
    document.user_selected_options = Some(loaded.document.enabled_options());
    let mut context = SkinContext::from_manifest_and_document(
        bmz_render::skin::default_skin_manifest(),
        document,
        [],
    );
    context.set_lua_draw_runtime(loaded.lua_runtime.map(|runtime| {
        Arc::new(LuaSkinDrawRuntimeAdapter::new(runtime))
            as Arc<dyn bmz_render::skin::SkinLuaDrawRuntime>
    }));
    context
}

#[test]
fn result_panels_luxe_flat_and_wmii_switch_all_parts_in_auto_and_compat() {
    let skins = [
        (
            "Luxez-Flat/result/result.luaskin",
            vec![
                "flame_right",
                "gauge",
                "notes_graph",
                "result_modeselect_graph_data_on",
                "judge_graph",
                "timing_graph",
            ],
            vec![
                "flame_right_ir",
                "result_modeselect_ir_ranking_on",
                "ir_score1",
                "ir_name1",
                "rank1",
            ],
        ),
        (
            "WMII_FHD/result/result.luaskin",
            vec!["graphDataFrame", "notesGraph", "judgeGraph", "timingGraph"],
            vec!["irDataFrame", "irName", "ir_rank1"],
        ),
    ];
    for (relative, graph_ids, ir_ids) in skins {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/skins").join(relative);
        if !path.is_file() {
            continue;
        }
        for mode in [bmz_skin::LuaSkinRuntimeMode::Auto, bmz_skin::LuaSkinRuntimeMode::Compat] {
            for layout in ["左", "右"] {
                let load_state = LuaLoadRuntimeState {
                    runtime_mode: mode,
                    option_values: BTreeMap::from([(50, false), (51, true), (160, true)]),
                    ..Default::default()
                };
                let options = BTreeMap::from([("リザルトの配置".into(), layout.into())]);
                let loaded = load_skin_document_uncached(
                    &path,
                    SkinKind::Result,
                    &options,
                    &BTreeMap::new(),
                    &load_state,
                )
                .unwrap();
                assert!(loaded.lua_runtime.is_some());
                let ids = graph_ids.iter().chain(&ir_ids).copied().collect::<Vec<_>>();
                let context = marker_context(loaded, &ids);
                let mut state = SkinDrawState { elapsed_ms: 5000, ..Default::default() };
                state.ir_ranking.online = true;
                state.ir_ranking.entries[0].rank = Some(1);
                // Reuse the same VM/context across transitions and repeated frames.
                for panel in [2, 1, 1, 2, 0, 1, 2] {
                    state.result_panel = Some(panel);
                    context.begin_frame();
                    let mut visible = context
                        .static_document_items_for_state(&state)
                        .into_iter()
                        .filter_map(|item| match item {
                            SkinRenderItem::Text { text, .. } => Some(text),
                            _ => None,
                        })
                        .collect::<Vec<_>>();
                    visible.sort();
                    let mut expected = match panel {
                        1 => ir_ids.clone(),
                        2 => graph_ids.clone(),
                        _ => vec![],
                    };
                    expected.sort();
                    assert_eq!(visible, expected, "{relative} {mode:?} {layout} panel={panel}");
                }
            }
        }
    }
}

#[test]
fn wmii_result_panel_buttons_and_ir_availability_in_auto_and_compat() {
    let root = unique_test_dir("bmz-result-panel-ir-availability");
    fs::create_dir_all(&root).unwrap();
    let fixture = root.join("result.luaskin");
    fs::write(
        &fixture,
        r#"
        local s = require('main_state')
        Expand_op = s.option(51) and 1 or 2
        local held = s.option(1921)
        local function drawCheck(panel)
            if not s.option(51) then Expand_op = 2 end
            return Expand_op == panel
        end
        return {type=7, w=1920, h=1080,
            value={{id='input_handler', value=function()
                local now = s.option(1921)
                if now and not held and s.option(51) then Expand_op = 3 - Expand_op end
                held = now
                return 0
            end}},
            image={
                {id='BtnGraphData', act=function() Expand_op=2 end},
                {id='BtnIrData', act=function() if s.option(51) then Expand_op=1 end end}
            },
            destination={
                {id='input_handler'},
                {id='graphDataFrame', draw=function() return drawCheck(2) end},
                {id='irDataFrame', draw=function() return drawCheck(1) end},
                {id='BtnGraphData', draw=function() return drawCheck(1) end},
                {id='BtnIrData', draw=function() return drawCheck(2) and s.option(51) end}
            }}
    "#,
    )
    .unwrap();
    let installed = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../data/skins/WMII_FHD/result/result.luaskin");
    for path in [&fixture, &installed] {
        if !path.is_file() {
            continue;
        }
        // Older installed WMII builds predate the runtime IR availability check.
        let checks_ir_availability = path == &fixture
            || fs::read_to_string(path.with_file_name("resultExpand.lua"))
                .is_ok_and(|source| source.contains("syncPanelState"));
        for mode in [bmz_skin::LuaSkinRuntimeMode::Auto, bmz_skin::LuaSkinRuntimeMode::Compat] {
            let load_state = LuaLoadRuntimeState {
                runtime_mode: mode,
                option_values: BTreeMap::from([(50, false), (51, true), (160, true)]),
                ..Default::default()
            };
            let loaded = load_skin_document_uncached(
                path,
                SkinKind::Result,
                &BTreeMap::from([("Expand Panel".into(), "ON - IR DEFAULT".into())]),
                &BTreeMap::new(),
                &load_state,
            )
            .unwrap();
            assert_eq!(loaded.document.result_panel_default, Some(1), "{mode:?} {path:?}");
            let mut state = SkinDrawState {
                elapsed_ms: 5_000,
                result_panel: loaded.document.result_panel_default,
                ..Default::default()
            };
            let context =
                marker_context(loaded, &["graphDataFrame", "irDataFrame", GRAPH_BUTTON, IR_BUTTON]);
            state.ir_ranking.online = true;

            let visible = |state: &SkinDrawState| {
                context.begin_frame();
                let mut names = context
                    .static_document_items_for_state(state)
                    .into_iter()
                    .filter_map(|item| {
                        if let SkinRenderItem::Text { text, .. } = item { Some(text) } else { None }
                    })
                    .collect::<Vec<_>>();
                names.sort();
                names
            };
            let hit_at = |state: &SkinDrawState, x: f32| {
                context.result_click_hit(state, x / 1920.0, 1.0 - 10.0 / 1080.0)
            };
            assert_eq!(visible(&state), [GRAPH_BUTTON, "irDataFrame"], "{mode:?} {path:?}");
            for (x, hidden_x, event, panel, expected) in [
                (330.0, 650.0, SKIN_EVENT_RESULT_PANEL_GRAPH, 2, [IR_BUTTON, "graphDataFrame"]),
                (650.0, 330.0, SKIN_EVENT_RESULT_PANEL_IR, 1, [GRAPH_BUTTON, "irDataFrame"]),
            ] {
                assert!(hit_at(&state, hidden_x).is_none(), "{mode:?} {path:?}");
                let hit = hit_at(&state, x)
                    .unwrap_or_else(|| panic!("{mode:?} {path:?}: visible panel button {x}"));
                let SkinClickTarget::Event { event_id, .. } = hit.target else { panic!("{hit:?}") };
                if context.queue_lua_act(event_id, 0, 0) {
                    visible(&state);
                    assert_eq!(
                        context.take_lua_effects(),
                        [SkinLuaEffect::Event { id: event, arg1: 0, arg2: 0 }]
                    );
                } else {
                    assert_eq!(event_id, event);
                }
                state.result_panel = Some(panel);
                assert_eq!(visible(&state), expected, "{mode:?} {path:?}");
            }
            // The skin's numeric input handler toggles the panel on every E2 press,
            // but only the app switches panels. Before the input delay ends the app
            // ignores E2, so the handler's toggle must not show for even one frame.
            assert_eq!(state.result_panel, Some(1));
            state.logical_input_held[1] = true;
            assert_eq!(
                visible(&state),
                [GRAPH_BUTTON, "irDataFrame"],
                "ignored E2 press {mode:?} {path:?}"
            );
            state.logical_input_held[1] = false;
            assert_eq!(
                visible(&state),
                [GRAPH_BUTTON, "irDataFrame"],
                "ignored E2 release {mode:?} {path:?}"
            );
            // Accepted presses: the app applies the switch before preparing the frame.
            // The handler sees each press as new, so its own press state advanced.
            for (panel, expected) in
                [(2, [IR_BUTTON, "graphDataFrame"]), (1, [GRAPH_BUTTON, "irDataFrame"])]
            {
                state.result_panel = Some(panel);
                state.logical_input_held[1] = true;
                assert_eq!(visible(&state), expected, "E2 press {mode:?} {path:?}");
                assert_eq!(visible(&state), expected, "E2 hold {mode:?} {path:?}");
                state.logical_input_held[1] = false;
                assert_eq!(visible(&state), expected, "E2 release {mode:?} {path:?}");
            }
            // The app may switch on a frame before the skin reads the press.
            state.result_panel = Some(2);
            assert_eq!(visible(&state), [IR_BUTTON, "graphDataFrame"], "{mode:?} {path:?}");
            state.logical_input_held[1] = true;
            assert_eq!(
                visible(&state),
                [IR_BUTTON, "graphDataFrame"],
                "late E2 press {mode:?} {path:?}"
            );
            state.logical_input_held[1] = false;
            state.result_panel = Some(1);
            assert_eq!(visible(&state), [GRAPH_BUTTON, "irDataFrame"], "{mode:?} {path:?}");
            if checks_ir_availability {
                state.ir_ranking.online = false;
                assert_eq!(visible(&state), ["graphDataFrame"], "{mode:?} {path:?}");
                assert!(hit_at(&state, 650.0).is_none(), "{mode:?} {path:?}");
            }
        }
    }
}
