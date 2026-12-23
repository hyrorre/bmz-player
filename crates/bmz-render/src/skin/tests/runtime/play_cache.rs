use super::*;

#[test]
fn qwilight_static_image_cache_tracks_live_progress_and_judgment_ratios() {
    let document: SkinDocument = serde_json::from_value(serde_json::json!({
        "w":100,"h":100,
        "image":[
            {"id":"progress","src":"src","w":-1,"h":-1,
             "qwilightAnimation":{"mode":"progress","system":3}},
            {"id":"ratio","src":"src","w":-1,"h":-1,
             "qwilightAnimation":{"mode":"ratio","system":3,"index":0}}
        ],
        "destination":[
            {"id":"progress","dst":[{"x":0,"y":0,"w":100,"h":10}]},
            {"id":"ratio","dst":[{"x":0,"y":20,"w":100,"h":10}]}
        ]
    }))
    .unwrap();
    let context = SkinContext::from_manifest_and_document(
        default_skin_manifest(),
        document,
        mock_source("src", 100.0, 10.0).into_values(),
    );
    let render = |state: &SkinDrawState| {
        context.begin_frame();
        let (behind, front, failed) = context.static_document_play_items_split_for_state_and_text(
            state,
            &SkinTextState::default(),
            &[],
            &[],
            &Default::default(),
        );
        assert!(front.is_empty() && failed.is_empty());
        behind
            .iter()
            .map(|item| match item {
                SkinRenderItem::Image { rect, uv, .. } => (rect.width, uv.width),
                _ => panic!("expected image"),
            })
            .collect::<Vec<_>>()
    };
    let mut state = SkinDrawState::default();
    assert!(render(&state).is_empty());
    state.play_progress = 0.5;
    state.judge_counts.pgreat = 10;
    assert_eq!(render(&state), [(0.5, 0.5), (1.0, 1.0)]);
    state.play_progress = 0.75;
    state.judge_counts.great = 10;
    assert_eq!(render(&state), [(0.75, 0.75), (0.5, 0.5)]);
    assert!(render(&SkinDrawState::default()).is_empty());
}

#[derive(Debug, Default)]
struct OrderedRuntime(Mutex<Vec<usize>>);

#[test]
fn prepared_lr2_layout_preserves_lua_condition_calls_even_without_a_base_area() {
    for with_base_area in [true, false] {
        let mut document: SkinDocument = serde_json::from_value(serde_json::json!({
            "w":100,"h":100,
            "note":{"dst":[{"x":0,"y":0,"w":10,"h":100}],
                "lr2Dst":[{"op_expr":["bmz:lua_draw_callback:0"],
                    "dst":[{"x":0,"y":0,"w":10,"h":5}]}]}
        }))
        .unwrap();
        if !with_base_area {
            document.note.as_mut().unwrap().dst.clear();
        }
        let skin =
            SkinContext::from_manifest_and_document(default_skin_manifest(), document.clone(), []);
        let runtime = Arc::new(OrderedRuntime::default());
        let options = document.enabled_options();
        let state = SkinDrawState {
            lua_runtime: Some(SkinLuaRuntimeContext {
                runtime: runtime.clone(),
                enabled_options: Arc::from(options.clone()),
                text_values: Arc::new(BTreeMap::new()),
            }),
            ..Default::default()
        };
        for lane in Lane::ALL {
            let _ = note_lane_area_for_state(&document, lane, LayoutKeyMode::K7, &options, &state);
            let _ = lr2_note_frame(&document, lane, LayoutKeyMode::K7, &options, &state);
        }
        let expected = std::mem::take(&mut *runtime.0.lock().unwrap());
        assert!(!expected.is_empty());
        let _ = skin.prepare_note_layout(LayoutKeyMode::K7, &state);
        assert_eq!(*runtime.0.lock().unwrap(), expected, "base area={with_base_area}");
    }
}

#[derive(Debug, Default)]
struct PreparingNumberRuntime(Mutex<Vec<usize>>);

impl SkinLuaDrawRuntime for PreparingNumberRuntime {
    fn evaluate_draw(
        &self,
        id: usize,
        state: &SkinDrawState,
        _: &[i32],
        _: &BTreeMap<i32, String>,
    ) -> bool {
        let mut calls = self.0.lock().unwrap();
        assert_eq!(calls.last(), Some(&2), "value must run before its draw callback");
        calls.push(id);
        id == 0 || state.elapsed_ms % 2 == 0
    }

    fn evaluate_number(
        &self,
        id: usize,
        _: &SkinDrawState,
        _: &[i32],
        _: &BTreeMap<i32, String>,
    ) -> Option<f64> {
        self.0.lock().unwrap().push(id);
        match id {
            2 => Some(0.0),
            3 => None,
            4 => Some(f64::from(i32::MIN)),
            _ => panic!("unexpected number callback {id}"),
        }
    }
}

#[test]
fn lua_numbers_prepare_once_per_destination_before_draw_and_timer_checks() {
    let document: SkinDocument = serde_json::from_value(serde_json::json!({
        "w":100,"h":100,
        "value":[
            {"id":"n","src":"digits","w":100,"h":10,"divx":10,"digit":2,
             "value_expr":"bmz:lua_value_callback:2"},
            {"id":"failed","value_expr":"bmz:lua_value_callback:3"},
            {"id":"sentinel","value_expr":"bmz:lua_value_callback:4"}
        ],
        "destination":[
            {"id":"n","draw":"bmz:lua_draw_callback:0","dst":[{"w":10,"h":10}]},
            {"id":"n","draw":"bmz:lua_draw_callback:1","dst":[{"y":20,"w":10,"h":10}]},
            {"id":"n","timer":10000,"dst":[{"y":40,"w":10,"h":10}]},
            {"id":"failed","draw":"bmz:lua_draw_callback:0","dst":[{"w":10,"h":10}]},
            {"id":"sentinel","draw":"bmz:lua_draw_callback:0","dst":[{"w":10,"h":10}]}
        ]
    }))
    .unwrap();
    let sources = [SkinDocumentTexture {
        source_id: "digits".into(),
        texture: SkinTextureId(1),
        source_size: SkinImageSize { width: 100.0, height: 10.0 },
    }];
    for scene in ["play", "result", "select"] {
        let mut context = SkinContext::from_manifest_and_document(
            default_skin_manifest(),
            document.clone(),
            sources.clone(),
        );
        let runtime = Arc::new(PreparingNumberRuntime::default());
        context.set_lua_draw_runtime(Some(runtime.clone()));
        // Stable zero values still execute on cache hits; hidden destinations
        // execute independently and failures must never be retried by resolve.
        for elapsed in [1, 1, 2, 2] {
            context.begin_frame();
            let state = SkinDrawState { elapsed_ms: elapsed, ..Default::default() };
            let text = SkinTextState::default();
            let items = match scene {
                "play" => context.static_document_items_for_state(&state),
                "result" => context.static_document_items_for_result_state_and_text(
                    &Arc::default(),
                    &state,
                    &text,
                ),
                "select" => context.select_document_items(&SelectSnapshot {
                    time: TimeUs(i64::from(elapsed) * 1000),
                    ..Default::default()
                }),
                _ => unreachable!(),
            };
            assert_eq!(items.len(), if elapsed % 2 == 0 { 2 } else { 1 }, "{scene}");
            assert_eq!(runtime.0.lock().unwrap().as_slice(), &[2, 0, 2, 1, 2, 3, 4], "{scene}");
            runtime.0.lock().unwrap().clear();
        }
    }
}

impl SkinLuaDrawRuntime for OrderedRuntime {
    fn evaluate_draw(
        &self,
        id: usize,
        state: &SkinDrawState,
        _: &[i32],
        _: &BTreeMap<i32, String>,
    ) -> bool {
        self.0.lock().unwrap().push(id);
        id == 0 || state.elapsed_ms % 2 == 0
    }
    fn evaluate_number(
        &self,
        id: usize,
        state: &SkinDrawState,
        _: &[i32],
        _: &BTreeMap<i32, String>,
    ) -> Option<f64> {
        self.0.lock().unwrap().push(id);
        Some(state.elapsed_ms as f64)
    }
}

#[test]
fn play_cache_preserves_stateful_callback_order_and_dynamic_items() {
    let document: SkinDocument = serde_json::from_str(
        r#"{
        "w": 100, "h": 100,
        "image": [
            {"id": "fixed", "src": "src", "w": 10, "h": 10},
            {"id": "changing", "src": "src", "w": 10, "h": 10}
        ],
        "value": [{"id": "number", "src": "src", "w": 100, "h": 10, "divx": 10,
            "digit": 2, "value_expr": "bmz:lua_value_callback:2"}],
        "destination": [
            {"id": "fixed", "dst": [{"x": 0, "y": 0, "w": 10, "h": 10}]},
            {"id": "changing", "draw": "bmz:lua_draw_callback:0", "offset": 30,
                "dst": [{"x": 10, "y": 0, "w": 10, "h": 10}]},
            {"id": "notes"},
            {"id": "changing", "draw": "bmz:lua_draw_callback:1", "loop": 100,
                "dst": [{"time": 0, "x": 20, "y": 0, "w": 10, "h": 10}, {"time": 100, "x": 80}]},
            {"id": "number", "dst": [{"x": 0, "y": 20, "w": 10, "h": 10}]}
        ]
    }"#,
    )
    .unwrap();
    let sources = [SkinDocumentTexture {
        source_id: "src".into(),
        texture: SkinTextureId(1),
        source_size: SkinImageSize { width: 100.0, height: 10.0 },
    }];
    let mut skin = SkinContext::from_manifest_and_document(
        default_skin_manifest(),
        document.clone(),
        sources.clone(),
    );
    let runtime = Arc::new(OrderedRuntime::default());
    skin.set_lua_draw_runtime(Some(runtime.clone()));
    let sources = sources.into_iter().map(|source| (source.source_id.clone(), source)).collect();
    let reference_runtime = Arc::new(OrderedRuntime::default());
    for elapsed in [0, 0, 1, 1, 50, 50, 51, 100, 101] {
        let mut state = SkinDrawState { elapsed_ms: elapsed, ..Default::default() };
        state.skin_offsets.set(30, SkinOffsetValue { x: elapsed, ..Default::default() });
        let text = SkinTextState::default();
        let actual = skin.static_document_play_items_split_for_state_and_text(
            &state,
            &text,
            &[],
            &[],
            &Default::default(),
        );
        let mut reference_state = state.clone();
        reference_state.lua_runtime = Some(SkinLuaRuntimeContext {
            runtime: reference_runtime.clone(),
            enabled_options: Arc::from(document.enabled_options()),
            text_values: Arc::new(BTreeMap::new()),
        });
        let expected = document.static_render_items_split(&sources, &reference_state, &text);
        assert_eq!(actual, expected);
        assert_eq!(*runtime.0.lock().unwrap(), *reference_runtime.0.lock().unwrap());
        assert_eq!(runtime.0.lock().unwrap().as_slice(), &[0, 1, 2]);
        runtime.0.lock().unwrap().clear();
        reference_runtime.0.lock().unwrap().clear();

        let actual =
            skin.static_document_items_for_result_state_and_text(&Arc::default(), &state, &text);
        let expected = document.static_render_items(&sources, &reference_state, &text);
        assert_eq!(actual, expected);
        assert_eq!(runtime.0.lock().unwrap().as_slice(), &[0, 1, 2]);
        assert_eq!(*runtime.0.lock().unwrap(), *reference_runtime.0.lock().unwrap());
        runtime.0.lock().unwrap().clear();
        reference_runtime.0.lock().unwrap().clear();
    }
}

#[test]
fn select_cache_preserves_callback_order_and_changing_values() {
    let document: SkinDocument = serde_json::from_str(r#"{
        "type":5,"w":100,"h":100,
        "image":[{"id":"fixed","src":"src","w":10,"h":10}],
        "value":[{"id":"number","src":"src","w":100,"h":10,"divx":10,"digit":2,"value_expr":"bmz:lua_value_callback:2"}],
        "destination":[
            {"id":"fixed","dst":[{"w":10,"h":10}]},
            {"id":"fixed","draw":"bmz:lua_draw_callback:0","dst":[{"x":10,"w":10,"h":10}]},
            {"id":"fixed","draw":"bmz:lua_draw_callback:1","dst":[{"x":20,"w":10,"h":10}]},
            {"id":"number","dst":[{"y":20,"w":5,"h":10}]}
        ]
    }"#).unwrap();
    let source = SkinDocumentTexture {
        source_id: "src".into(),
        texture: SkinTextureId(1),
        source_size: SkinImageSize { width: 100.0, height: 10.0 },
    };
    let mut context = SkinContext::from_manifest_and_document(
        default_skin_manifest(),
        document.clone(),
        [source.clone()],
    );
    let runtime = Arc::new(OrderedRuntime::default());
    let reference = Arc::new(OrderedRuntime::default());
    context.set_lua_draw_runtime(Some(runtime.clone()));
    let sources = HashMap::from([("src".into(), source)]);
    for elapsed in [0, 0, 1, 1, 50, 50, 51, 100, 101] {
        let snapshot = SelectSnapshot { time: TimeUs(elapsed * 1000), ..Default::default() };
        let actual = context.select_document_items(&snapshot);
        let expected = document.select_render_items_with_dynamic_timers(
            &sources,
            &snapshot,
            None,
            &crate::select_settings_dest::SelectSettingsDestIndex::default(),
            Some(reference.clone()),
        );
        assert_eq!(actual, expected);
        assert_eq!(runtime.0.lock().unwrap().as_slice(), &[0, 1, 2]);
        assert_eq!(*runtime.0.lock().unwrap(), *reference.0.lock().unwrap());
        runtime.0.lock().unwrap().clear();
        reference.0.lock().unwrap().clear();
    }
}

#[test]
fn animation_metadata_matches_inherited_frame_evaluation() {
    for seed in 0..128 {
        let animations: Vec<_> = (0..4)
            .map(|i| SkinAnimationDef {
                acc: (seed & (1 << i) != 0).then_some(i - 1),
                r: (seed & (1 << (i + 1)) != 0).then_some(40),
                a: (seed & (1 << (i + 2)) != 0).then_some(128),
                ..serde_json::from_str("{}").unwrap()
            })
            .collect();
        let mut frame = ResolvedSkinFrame::default();
        let mut first_acc = 0;
        let mut colors = Vec::new();
        for animation in &animations {
            apply_skin_animation(&mut frame, animation, &SkinDrawState::default(), [0, 0]);
            if first_acc == 0 {
                first_acc = frame.acc;
            }
            colors.push((frame.r, frame.g, frame.b, frame.a));
        }
        assert_eq!(destination_interpolation_acc_from_frames(&animations), first_acc);
        assert_eq!(
            destination_frames_have_fixed_color(&animations),
            colors.windows(2).all(|pair| pair[0] == pair[1])
        );
    }
}

#[test]
fn result_cache_with_lua_reuses_graph_and_invalidates_new_results() {
    use crate::snapshot::{ResultGaugeGraphPoint, ResultGraphSnapshot};
    let document: SkinDocument = serde_json::from_str(
        r#"{
        "w":100,"h":100,"gaugegraph":[{"id":"graph"}],
        "destination":[{"id":"graph","dst":[{"w":100,"h":100}]}]
    }"#,
    )
    .unwrap();
    let mut context =
        SkinContext::from_manifest_and_document(default_skin_manifest(), document, []);
    context.set_lua_draw_runtime(Some(Arc::new(OrderedRuntime::default())));
    let graph = Arc::new(ResultGraphSnapshot {
        gauge_points: [20.0, 40.0, 90.0]
            .into_iter()
            .map(|value| ResultGaugeGraphPoint {
                value,
                max: 100.0,
                border: 80.0,
                gauge_type: 2,
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    });
    let state = SkinDrawState {
        elapsed_ms: 2500,
        result_failed: Some(false),
        result_gauge_graph_type: Some(2),
        ..Default::default()
    };
    let render = |graph| {
        context.static_document_items_for_result_state_and_text(
            graph,
            &state,
            &SkinTextState::default(),
        )
    };
    let first = render(&graph);
    let again = render(&graph);
    let [SkinRenderItem::RectBatch { rects: first_rects, cache: Some(_) }] = first.as_slice()
    else {
        panic!("cached graph")
    };
    let [SkinRenderItem::RectBatch { rects: again_rects, cache: Some(_) }] = again.as_slice()
    else {
        panic!("cached graph")
    };
    assert!(Arc::ptr_eq(first_rects, again_rects));
    let mut next = graph.as_ref().clone();
    next.gauge_points[1].value = 70.0;
    let changed = render(&Arc::new(next));
    let [SkinRenderItem::RectBatch { rects: changed_rects, .. }] = changed.as_slice() else {
        panic!("changed graph")
    };
    assert_ne!(first_rects, changed_rects);
}

#[test]
fn cached_object_indices_preserve_duplicate_ids_and_live_sources_and_values() {
    let document: SkinDocument = serde_json::from_value(serde_json::json!({
        "w": 100, "h": 100,
        "image": [
            {"id": "duplicate", "src": "first", "w": 10, "h": 10},
            {"id": "duplicate", "src": "last", "w": 20, "h": 10}
        ],
        "value": [
            {"id": "number", "src": "first", "w": 100, "h": 10, "divx": 10, "digit": 3, "ref": 107},
            {"id": "number", "src": "last", "w": 100, "h": 10, "divx": 10, "digit": 3, "ref": 110}
        ],
        "destination": [
            {"id": "duplicate", "offset": 30, "dst": [{"x": 0, "y": 0, "w": 10, "h": 10}]},
            {"id": "number", "dst": [{"x": 0, "y": 20, "w": 5, "h": 10}]}
        ]
    }))
    .unwrap();
    let mut cache = ResultRenderCache::default();
    let mut previous = None;
    for (texture_id, width, score) in
        [(1, 100.0, 10), (1, 100.0, 123), (3, 200.0, 123), (5, 80.0, 4)]
    {
        let sources = HashMap::from([
            (
                "first".into(),
                SkinDocumentTexture {
                    source_id: "first".into(),
                    texture: SkinTextureId(texture_id),
                    source_size: SkinImageSize { width, height: 20.0 },
                },
            ),
            (
                "last".into(),
                SkinDocumentTexture {
                    source_id: "last".into(),
                    texture: SkinTextureId(texture_id + 1),
                    source_size: SkinImageSize { width, height: 20.0 },
                },
            ),
        ]);
        let mut state = SkinDrawState { gauge: 90.0, ..Default::default() };
        state.judge_counts.pgreat = score;
        let text = SkinTextState::default();
        let actual = document.static_render_items_split_with_graphs(
            &sources,
            &state,
            &text,
            SkinRuntimeGraphs::from_document(&document),
            Some(&mut cache),
        );
        let expected = document.static_render_items_split(&sources, &state, &text);
        assert_eq!(actual, expected);
        assert!(
            matches!(actual.0.first(), Some(SkinRenderItem::Image { texture, .. }) if *texture == SkinTextureId(texture_id + 1)),
            "image maps keep the last duplicate"
        );
        assert!(
            matches!(actual.0.get(1), Some(SkinRenderItem::Image { texture, .. }) if *texture == SkinTextureId(texture_id)),
            "number sprites keep the first duplicate while value resolution uses the last"
        );
        if let Some(previous) = &previous {
            assert_ne!(&actual, previous);
        }
        previous = Some(actual);
    }
}
