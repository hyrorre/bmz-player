use super::*;

#[test]
fn local_battle_only_reports_a_winner_on_equal_maximum_results() {
    use crate::snapshot::{LocalBattleSnapshot, OpponentRenderSnapshot};
    let mut state = SkinDrawState {
        lr2_opponent: Some(OpponentRenderSnapshot {
            ex_score: 101,
            total_notes: 80,
            ..OpponentRenderSnapshot::for_local_player(LocalBattleSnapshot::default())
        }),
        ex_score: 101,
        total_notes: 80,
        ..Default::default()
    };
    let flags = |s: &SkinDrawState, start: i32| {
        [0, 1, 2].map(|offset| test_skin_op(start + offset, &[], s))
    };
    assert_eq!(flags(&state, 20707), [false; 3]);
    state.play_screen = true;
    for (score, outcome) in [(102, 352), (100, 353), (101, 354)] {
        state.ex_score = score;
        assert_eq!(flags(&state, 20707), [false; 3]);
        for id in 352..=354 {
            assert_eq!(test_skin_op(LR2_OPTION_BASE + id, &[], &state), id == outcome);
        }
    }
    state.play_screen = false;
    assert!(test_skin_op(LR2_OPTION_BASE + 62, &[], &state));
    state.result_failed = Some(false);
    for (score, expected) in
        [(102, [true, false, false]), (100, [false, true, false]), (101, [false, false, true])]
    {
        state.ex_score = score;
        assert_eq!(flags(&state, 20707), expected);
        assert_eq!(flags(&state, 352), expected);
    }
    state.total_notes = 100;
    assert_eq!(flags(&state, 20707), [false; 3]);
    assert_eq!(flags(&state, 352), [false; 3]);
}

#[test]
fn play_judgegraph_density_uses_canvas_pixel_gap() {
    let mut document: SkinDocument = serde_json::from_str(
            r#"
            {
                "type": 0,
                "w": 100,
                "h": 100,
                "judgegraph": [{ "id": "density" }],
                "destination": [{ "id": "density", "dst": [{ "x": 10, "y": 10, "w": 40, "h": 10 }] }]
            }
            "#,
        )
        .unwrap();
    document.play_judge_graph_density = vec![1, 2, 3];

    let items = document.static_render_items(
        &HashMap::new(),
        &SkinDrawState::default(),
        &SkinTextState::default(),
    );
    let rects: Vec<Rect> = items
        .iter()
        .filter_map(|item| match item {
            SkinRenderItem::Rect { rect, .. } => Some(*rect),
            _ => None,
        })
        .collect();

    assert_eq!(rects.len(), 3);
    for rect in rects {
        assert!(rect.x >= 0.10);
        assert!(
            rect.x + rect.width <= 0.50 + 0.0001,
            "play judgegraph bar should stay inside the destination: {rect:?}",
        );
    }
}

fn play_graph_items(
    graph: &str,
    state: &SkinDrawState,
    graphs: &crate::snapshot::PlayNoteGraphs,
) -> Vec<SkinRenderItem> {
    let document: SkinDocument = serde_json::from_str(&format!(
        r#"{{
            "type": 0, "w": 100, "h": 100,
            "judgegraph": [{graph}],
            "destination": [{{ "id": "graph", "dst": [{{ "x": 10, "y": 10, "w": 40, "h": 20 }}] }}]
        }}"#,
    ))
    .unwrap();
    let context = SkinContext::from_manifest_and_document(default_skin_manifest(), document, []);
    let (behind, front, overlay) = context.static_document_play_items_split_for_state_and_text(
        state,
        &SkinTextState::default(),
        &[1, 2, 3, 4],
        &[],
        graphs,
    );
    behind.into_iter().chain(front).chain(overlay).collect()
}

fn graph_rects(items: &[SkinRenderItem]) -> Vec<RectCommand> {
    items
        .iter()
        .flat_map(|item| match item {
            SkinRenderItem::RectBatch { rects, .. } => rects.to_vec(),
            SkinRenderItem::Rect { rect, color, .. } => {
                vec![RectCommand { rect: *rect, color: *color }]
            }
            _ => Vec::new(),
        })
        .collect()
}

fn play_note_graphs() -> crate::snapshot::PlayNoteGraphs {
    use crate::snapshot::{
        ResultEarlyLateGraphBucket, ResultJudgeGraphBucket, ResultNoteGraphBucket,
    };
    let notes = [[0, 0, 1, 0, 0, 2, 0], [0, 3, 0, 0, 0, 0, 0], [0; 7], [0; 7]];
    let judge = [[2, 1, 0, 0, 0, 0], [0; 6], [0; 6], [0; 6]];
    let mut early_late = [[0; 10]; 4];
    early_late[0][6] = 1;
    crate::snapshot::PlayNoteGraphs {
        timing_stats: None,
        notes: notes.map(|values| ResultNoteGraphBucket { values }).into(),
        judge: judge.map(|values| ResultJudgeGraphBucket { values }).into(),
        early_late: early_late.map(|values| ResultEarlyLateGraphBucket { values }).into(),
        notes_revision: 1,
        judge_revision: 2,
    }
}

fn settled_play_state() -> SkinDrawState {
    SkinDrawState { elapsed_ms: 10_000, play_screen: true, ..SkinDrawState::default() }
}

#[test]
fn play_judgegraph_colors_follow_each_graph_type() {
    let state = settled_play_state();
    let graphs = play_note_graphs();
    let colors = |graph: &str| {
        let mut colors = Vec::new();
        for rect in graph_rects(&play_graph_items(graph, &state, &graphs)) {
            let color = [rect.color.r, rect.color.g, rect.color.b];
            if !colors.contains(&color) {
                colors.push(color);
            }
        }
        colors
    };
    // Scratch, normal notes and the scratch LN body have their own colors.
    assert_eq!(
        colors(r#"{ "id": "graph", "type": 0, "backTexOff": 1 }"#),
        [[1.0, 0.27, 0.27], [0.80, 0.80, 0.80], [0.13, 0.53, 0.13]],
    );
    // Unjudged gray, then PGREAT.
    assert_eq!(
        colors(r#"{ "id": "graph", "type": 1, "backTexOff": 1 }"#),
        [[0.33, 0.33, 0.33], [0.0, 0.53, 1.0]],
    );
    assert_eq!(colors(r#"{ "id": "graph", "type": 2, "backTexOff": 1 }"#), [[1.0, 0.53, 0.0]]);
}

#[test]
fn play_judgegraph_cursor_follows_the_play_timer_like_beatoraja() {
    let graph = r#"{ "id": "graph", "backTexOff": 1 }"#;
    let graphs = play_note_graphs();
    let white = Color::rgba(1.0, 1.0, 1.0, 1.0);
    let cursor = |play_timer_ms| {
        let state = SkinDrawState { play_timer_ms, ..settled_play_state() };
        graph_rects(&play_graph_items(graph, &state, &graphs))
            .into_iter()
            .find(|rect| rect.color == white)
    };

    assert_eq!(cursor(None), None, "TIMER_PLAY is off before the chart starts");
    let rect = cursor(Some(1_000)).unwrap().rect;
    assert!((rect.x - (0.10 + 0.40 / 4.0)).abs() < 0.0001, "{rect:?}");
    assert!((rect.width - 0.40 * 3.0 / 20.0).abs() < 0.0001, "{rect:?}");
    assert_eq!(rect.y, 0.70);
    assert_eq!(rect.height, 0.20);
    assert_eq!(cursor(Some(4_000)), None, "the end of the graph");

    let state = SkinDrawState {
        play_timer_ms: Some(1_000),
        play_screen: false,
        ..SkinDrawState::default()
    };
    let items = play_graph_items(graph, &state, &graphs);
    assert!(!graph_rects(&items).iter().any(|rect| rect.color == white), "only while playing");
}

#[test]
fn play_note_and_bpm_graphs_follow_destination_angle() {
    use crate::snapshot::{BpmGraphSegment, PlayNoteGraphs, ResultNoteGraphBucket};

    let graphs = PlayNoteGraphs {
        notes: [[0, 0, 1, 0, 0, 0, 0], [0; 7], [0; 7], [0; 7]]
            .map(|values| ResultNoteGraphBucket { values })
            .into(),
        ..Default::default()
    };
    let segments = [
        BpmGraphSegment { start_ratio: 0.0, end_ratio: 0.5, bpm: 120.0, is_stop: false },
        BpmGraphSegment { start_ratio: 0.5, end_ratio: 1.0, bpm: 240.0, is_stop: false },
    ];
    let state =
        SkinDrawState { main_bpm: 120.0, play_timer_ms: Some(1_000), ..settled_play_state() };
    let cases = [
        (0, [[30, 87, 20, 3], [50, 30, 12, 60], [30, 59, 40, 2], [69, 51, 2, 8], [70, 49, 40, 2]]),
        (90, [[97, 80, 3, 20], [40, 68, 60, 12], [69, 60, 2, 40], [61, 59, 8, 2], [59, 20, 2, 40]]),
    ];
    for (angle, expected) in cases {
        // A non-square canvas distinguishes pixel-space rotation from normalized-coordinate rotation.
        let document: SkinDocument = serde_json::from_str(&format!(
            r#"{{
                "type": 0, "w": 200, "h": 100,
                "judgegraph": [{{ "id": "density", "backTexOff": 1, "noGap": 1, "noGapX": 1 }}],
                "bpmgraph": [{{ "id": "bpm", "lineWidth": 2 }}],
                "destination": [
                    {{ "id": "density", "center": 0, "dst": [{{ "x": 30, "y": 10, "w": 80, "h": 60, "angle": {angle} }}] }},
                    {{ "id": "bpm", "center": 0, "dst": [{{ "x": 30, "y": 10, "w": 80, "h": 60, "angle": {angle} }}] }}
                ]
            }}"#,
        ))
        .unwrap();
        let context =
            SkinContext::from_manifest_and_document(default_skin_manifest(), document, []);
        let (behind, front, overlay) = context.static_document_play_items_split_for_state_and_text(
            &state,
            &SkinTextState::default(),
            &[],
            &segments,
            &graphs,
        );
        let items: Vec<_> = behind.into_iter().chain(front).chain(overlay).collect();
        let rects = graph_rects(&items);
        assert_eq!(rects.len(), expected.len(), "angle {angle}");
        let parts = ["density bar", "cursor", "BPM line", "BPM transition", "second BPM line"];
        for ((actual, expected), part) in rects.into_iter().zip(expected).zip(parts) {
            let Rect { x, y, width, height } = actual.rect;
            let pixels = [x * 200.0, y * 100.0, width * 200.0, height * 100.0];
            assert!(
                pixels
                    .into_iter()
                    .zip(expected)
                    .all(|(actual, expected)| approx_eq(actual, expected as f32)),
                "angle {angle}, {part}: expected {expected:?}, got {pixels:?}",
            );
        }
    }
}

#[test]
fn play_judgegraph_keeps_the_density_graph_without_buckets() {
    let state = SkinDrawState { play_timer_ms: Some(1_000), ..settled_play_state() };
    let items = play_graph_items(r#"{ "id": "graph" }"#, &state, &Default::default());
    // Four density bars and the cursor.
    assert_eq!(graph_rects(&items).len(), 5);
}

#[test]
fn judgegraph_reveals_over_the_beatoraja_default_delay() {
    let graph: bmz_skin_document::SkinJudgeGraphDef =
        serde_json::from_str(r#"{ "id": "graph" }"#).unwrap();
    assert_eq!(graph.delay, 500);
    let graphs = play_note_graphs();
    let mut state = settled_play_state();
    state.elapsed_ms = 250;
    let items = play_graph_items(r#"{ "id": "graph", "backTexOff": 1 }"#, &state, &graphs);
    // The first half: three chips of the first second and three of the second.
    assert_eq!(graph_rects(&items).len(), 6);
    state.elapsed_ms = 0;
    assert!(
        graph_rects(&play_graph_items(r#"{ "id": "graph", "backTexOff": 1 }"#, &state, &graphs))
            .is_empty()
    );
}

#[test]
fn skin_document_evaluates_safe_gauge_draw_conditions() {
    let document: SkinDocument = serde_json::from_str(
            r#"
            {
                "type": 0,
                "w": 100,
                "h": 100,
                "source": [{ "id": 1, "path": "system.png" }],
                "image": [{ "id": "panel", "src": 1, "x": 0, "y": 0, "w": 10, "h": 10 }],
                "destination": [
                    { "id": "panel", "draw": "gauge() >= 75", "dst": [{ "x": 0, "y": 0, "w": 10, "h": 10 }] },
                    { "id": "panel", "draw": "gauge() >= 50 and gauge() < 75", "dst": [{ "x": 10, "y": 0, "w": 10, "h": 10 }] },
                    { "id": "panel", "draw": "gauge() < 25", "dst": [{ "x": 20, "y": 0, "w": 10, "h": 10 }] },
                    { "id": "panel", "draw": "unknown() > 0", "dst": [{ "x": 30, "y": 0, "w": 10, "h": 10 }] }
                ]
            }
            "#,
        )
        .unwrap();
    let sources = HashMap::from([(
        "1".to_string(),
        SkinDocumentTexture {
            source_id: "1".to_string(),
            texture: SkinTextureId(42),
            source_size: SkinImageSize { width: 10.0, height: 10.0 },
        },
    )]);

    let high = document.static_image_render_items(
        &sources,
        &SkinDrawState { elapsed_ms: 0, gauge: 80.0, ..SkinDrawState::default() },
    );
    let middle = document.static_image_render_items(
        &sources,
        &SkinDrawState { elapsed_ms: 0, gauge: 60.0, ..SkinDrawState::default() },
    );
    let low = document.static_image_render_items(
        &sources,
        &SkinDrawState { elapsed_ms: 0, gauge: 10.0, ..SkinDrawState::default() },
    );

    assert_eq!(high.len(), 1);
    assert_eq!(middle.len(), 1);
    assert_eq!(low.len(), 1);
    assert!(
        matches!(high[0], SkinRenderItem::Image { rect: Rect { x, .. }, .. } if approx_eq(x, 0.0))
    );
    assert!(
        matches!(middle[0], SkinRenderItem::Image { rect: Rect { x, .. }, .. } if approx_eq(x, 0.1))
    );
    assert!(
        matches!(low[0], SkinRenderItem::Image { rect: Rect { x, .. }, .. } if approx_eq(x, 0.2))
    );
}

#[test]
fn skin_document_evaluates_gauge_type_draw_conditions() {
    assert!(eval_skin_draw_condition(
        "gauge_type() == 4 or gauge_type() == 5",
        &SkinDrawState { gauge_type: 4, ..Default::default() }
    ));
    assert!(eval_skin_draw_condition(
        "gauge_type() == 4 or gauge_type() == 5",
        &SkinDrawState { gauge_type: 5, ..Default::default() }
    ));
    assert!(!eval_skin_draw_condition(
        "gauge_type() == 4 or gauge_type() == 5",
        &SkinDrawState { gauge_type: 2, ..Default::default() }
    ));
}

#[test]
fn peaceful_gauge_lead_glow_uses_group_part_border_and_profile() {
    let pms = SkinDrawState { gauge: 60.0, gauge_max: 120.0, gauge_type: 2, ..Default::default() };
    assert!(eval_skin_draw_condition("gauge_lead_glow(groove,12,below)", &pms));
    assert!(!eval_skin_draw_condition("gauge_lead_glow(groove,12,above)", &pms));
    assert!(!eval_skin_draw_condition("gauge_lead_glow(easy,12,below)", &pms));

    let sevenkeys =
        SkinDrawState { gauge: 80.0, gauge_max: 100.0, gauge_type: 2, ..Default::default() };
    assert!(eval_skin_draw_condition("gauge_lead_glow(groove,19,below)", &sevenkeys));
    assert!(!eval_skin_draw_condition("gauge_lead_glow(groove,19,above)", &sevenkeys));

    let class =
        SkinDrawState { gauge: 50.0, gauge_max: 100.0, gauge_type: 6, ..Default::default() };
    assert!(eval_skin_draw_condition("gauge_lead_glow(hard,12,above)", &class));

    // An LR2 course GROOVE clears at 2, not at 80.
    let course = SkinDrawState {
        gauge: 50.0,
        gauge_max: 100.0,
        gauge_type: 2,
        gauge_border: 2.0,
        ..Default::default()
    };
    assert!(eval_skin_draw_condition("gauge_lead_glow(groove,12,above)", &course));
}

#[test]
fn skin_document_evaluates_gauge_auto_shift_draw_conditions() {
    assert!(eval_skin_draw_condition(
        "gauge_auto_shift() == 1",
        &SkinDrawState { gauge_auto_shift: true, ..Default::default() }
    ));
    assert!(!eval_skin_draw_condition(
        "gauge_auto_shift() == 1",
        &SkinDrawState { gauge_auto_shift: false, ..Default::default() }
    ));
    assert_eq!(select_gauge_auto_shift_index("BEST CLEAR"), 3);
    assert_eq!(select_bottom_shiftable_gauge_index("NORMAL"), 2);
    assert_eq!(
        skin_state_imageset_index(
            78,
            &SkinDrawState { select_gauge_auto_shift_index: 3, ..Default::default() }
        ),
        Some(3)
    );
    assert_eq!(
        skin_state_imageset_index(
            341,
            &SkinDrawState { select_bottom_shiftable_gauge_index: 2, ..Default::default() }
        ),
        Some(2)
    );
}

#[test]
fn static_render_items_resolve_exhard_gauge_additive_overlay() {
    let document: SkinDocument = serde_json::from_str(
        r#"
            {
                "type": 0,
                "w": 1920,
                "h": 1080,
                "source": [{ "id": 1, "path": "gauge.png" }],
                "image": [{ "id": "gauge-node", "src": 1, "x": 0, "y": 0, "w": 5, "h": 10 }],
                "gauge": { "id": "gauge", "nodes": ["gauge-node"], "parts": 2 },
                "destination": [
                    {
                        "id": "gauge",
                        "loop": 1200,
                        "draw": "gauge_type() == 4 or gauge_type() == 5",
                        "blend": 2,
                        "offset": 11,
                        "dst": [
                            { "time": 1200, "x": 54, "y": 151, "w": 450, "h": 28, "a": 0 },
                            { "time": 1700, "a": 80 },
                            { "time": 2000, "a": 0 }
                        ]
                    }
                ]
            }
            "#,
    )
    .unwrap();
    let sources = HashMap::from([(
        "1".to_string(),
        SkinDocumentTexture {
            source_id: "1".to_string(),
            texture: SkinTextureId(42),
            source_size: SkinImageSize { width: 100.0, height: 100.0 },
        },
    )]);
    let mut skin_offsets = SkinOffsetValues::default();
    skin_offsets
        .set(11, crate::skin_offset::SkinOffsetValue { x: 10, y: 8, w: 4, h: 6, r: 0, a: 0 });
    let (behind, front, _) = document.static_render_items_split(
        &sources,
        &SkinDrawState { gauge_type: 4, elapsed_ms: 1700, skin_offsets, ..Default::default() },
        &SkinTextState::default(),
    );
    let items = behind.into_iter().chain(front).collect::<Vec<_>>();
    assert_eq!(items.len(), 2);
    assert!(items.iter().all(|item| matches!(
        item,
        SkinRenderItem::Image {
            tint: Color { a, .. },
            blend: BlendMode::Add,
            ..
        } if (*a - 80.0 / 255.0).abs() < 0.01
    )));
    assert!(matches!(
        items[0],
        SkinRenderItem::Image {
            rect: Rect { x, y, width, height },
            ..
        } if approx_eq(x, 62.0 / 1920.0)
            && approx_eq(y, 890.0 / 1080.0)
            && approx_eq(width, 227.0 / 1920.0)
            && approx_eq(height, 34.0 / 1080.0)
    ));
}

#[test]
fn skin_document_resolves_gauge_nodes_into_parts() {
    let document: SkinDocument = serde_json::from_str(
        r#"
            {
                "type": 0,
                "w": 100,
                "h": 100,
                "source": [{ "id": 1, "path": "gauge.png" }],
                "image": [{ "id": "gauge-node", "src": 1, "x": 10, "y": 0, "w": 5, "h": 10 }],
                "gauge": { "id": "gauge", "nodes": ["gauge-node"], "parts": 4, "type": 0 },
                "destination": [
                    { "id": "gauge", "dst": [{ "x": 80, "y": 10, "w": -40, "h": 10 }] }
                ]
            }
            "#,
    )
    .unwrap();
    let sources = HashMap::from([(
        "1".to_string(),
        SkinDocumentTexture {
            source_id: "1".to_string(),
            texture: SkinTextureId(42),
            source_size: SkinImageSize { width: 100.0, height: 100.0 },
        },
    )]);

    let items = document.gauge_render_items(50.0, 0, &sources).unwrap();

    assert_eq!(items.len(), 4);
    assert!(items.iter().all(|item| matches!(item, SkinRenderItem::Image { .. })));
    assert!(matches!(items[0], SkinRenderItem::Image {
                rect: Rect { x, y, width, height },
                ..
            } if approx_eq(x, 0.7)
                && approx_eq(y, 0.8)
                && approx_eq(width, 0.1)
                && approx_eq(height, 0.1)));
}

#[test]
fn skin_gauge_expands_compact_node_layouts_like_beatoraja() {
    let compact_to_logical: &[(usize, &[&[usize]])] = &[
        (
            4,
            &[
                &[0, 4, 6, 10, 12, 16, 18, 22, 24, 28, 30, 34],
                &[1, 5, 7, 11, 13, 17, 19, 23, 25, 29, 31, 35],
                &[2, 8, 14, 20, 26, 32],
                &[3, 9, 15, 21, 27, 33],
            ],
        ),
        (
            8,
            &[
                &[12, 16, 18, 22],
                &[13, 17, 19, 23],
                &[14, 20],
                &[15, 21],
                &[0, 4, 6, 10, 24, 28, 30, 34],
                &[1, 5, 7, 11, 25, 29, 31, 35],
                &[2, 8, 26, 32],
                &[3, 9, 27, 33],
            ],
        ),
        (
            12,
            &[
                &[12, 18],
                &[13, 19],
                &[14, 20],
                &[15, 21],
                &[0, 6, 24, 30],
                &[1, 7, 25, 31],
                &[2, 8, 26, 32],
                &[3, 9, 27, 33],
                &[16, 22],
                &[17, 23],
                &[4, 10, 28, 34],
                &[5, 11, 29, 35],
            ],
        ),
    ];

    for &(node_count, groups) in compact_to_logical {
        let mut expected = [usize::MAX; 36];
        for (source_index, logical_indices) in groups.iter().enumerate() {
            for &logical_index in *logical_indices {
                expected[logical_index] = source_index;
            }
        }
        for (logical_index, expected_source) in expected.into_iter().enumerate() {
            assert_eq!(
                skin_gauge_source_node_index(logical_index, node_count),
                expected_source,
                "node_count={node_count}, logical_index={logical_index}"
            );
        }
    }

    for logical_index in 0..36 {
        assert_eq!(skin_gauge_source_node_index(logical_index, 36), logical_index);
    }
}

#[test]
fn skin_gauge_flickering_draws_normal_tip_overlay() {
    let mut document: SkinDocument = serde_json::from_str(
        r#"
            {
                "type": 0,
                "w": 100,
                "h": 100,
                "source": [{ "id": 1, "path": "gauge.png" }],
                "image": [],
                "gauge": { "id": "gauge", "nodes": [], "parts": 4, "type": 3, "cycle": 33 },
                "destination": [
                    { "id": "gauge", "dst": [{ "x": 0, "y": 0, "w": 40, "h": 10 }] }
                ]
            }
            "#,
    )
    .unwrap();
    document.gauge.as_mut().unwrap().nodes = (0..36).map(|index| format!("node-{index}")).collect();
    document.image = (0..36)
        .map(|index| SkinImageDef {
            mouse_cursor: false,
            qwilight_animation: None,
            qwilight_frame_cells: Vec::new(),
            lr2_button: false,
            lr2_panel: None,
            lr2_clip: false,
            id: format!("node-{index}"),
            src: "1".to_string(),
            x: index,
            y: 0,
            w: 1,
            h: 1,
            divx: 1,
            divy: 1,
            timer: None,
            cycle: 0,
            len: 0,
            ref_id: 0,
            click: 0,
            act: None,
            clickable: None,
        })
        .collect();
    let sources = HashMap::from([(
        "1".to_string(),
        SkinDocumentTexture {
            source_id: "1".to_string(),
            texture: SkinTextureId(42),
            source_size: SkinImageSize { width: 36.0, height: 1.0 },
        },
    )]);
    let items = document
        .static_image_render_items(
            &sources,
            &SkinDrawState {
                elapsed_ms: 8,
                gauge: 75.0,
                gauge_max: 100.0,
                gauge_border: 1.0,
                gauge_type: 2,
                ..Default::default()
            },
        )
        .into_iter()
        .filter_map(|item| match item {
            SkinRenderItem::Image { .. } => Some(item),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(items.len(), 5, "4 parts + flickering tip overlay");
    let flicker = items.iter().find(|item| {
        matches!(
            item,
            SkinRenderItem::Image {
                blend: BlendMode::Normal,
                tint: Color { a, .. },
                ..
            } if *a > 0.2
        )
    });
    assert!(flicker.is_some(), "expected normal-blend tip overlay with alpha fade");
}

#[test]
fn skin_gauge_defaults_to_random_when_type_omitted() {
    let document: SkinDocument =
        serde_json::from_str(r#"{"type":0,"w":100,"h":100,"gauge":{"id":"g","nodes":[]}}"#)
            .unwrap();
    assert_eq!(document.gauge.as_ref().unwrap().gauge_type, 0);
}

#[test]
fn skin_gauge_random_animation_uses_latched_runtime_value() {
    let gauge = SkinGaugeDef {
        player: 0,
        id: "g".to_string(),
        nodes: Vec::new(),
        parts: 4,
        gauge_type: 0,
        range: 3,
        cycle: 33,
        starttime: 0,
        endtime: 500,
    };
    let mut state = SkinDrawState::default();
    state.gauge_random_indices.insert("g".into(), 3);
    assert_eq!(skin_gauge_animation_index(&gauge, &state), 3);
    state.elapsed_ms = 100;
    assert_eq!(skin_gauge_animation_index(&gauge, &state), 3);
    state.gauge_random_indices.insert("g".into(), 1);
    assert_eq!(skin_gauge_animation_index(&gauge, &state), 1);
}

#[test]
fn skin_gauge_random_runtime_populates_draw_state_and_resets_with_scene() {
    let document: SkinDocument =
        serde_json::from_str(r#"{"gauge":{"id":"g","nodes":[],"type":0,"range":3,"cycle":33}}"#)
            .unwrap();
    let mut runtime = DynamicTimerRuntime::default();
    let mut state = SkinDrawState::default();
    runtime.advance(&document, &mut state, 0);
    let initial = state.gauge_random_indices["g"];
    assert!((0..=3).contains(&initial));
    assert_eq!(skin_gauge_animation_index(document.gauge.as_ref().unwrap(), &state), initial);
    state.gauge_random_indices.clear();
    state.elapsed_ms = 20;
    runtime.advance(&document, &mut state, 20);
    assert_eq!(state.gauge_random_indices["g"], initial);

    runtime.reset_for_document(None);
    let empty: SkinDocument = serde_json::from_str("{}").unwrap();
    runtime.advance(&empty, &mut state, 20);
    assert!(state.gauge_random_indices.is_empty());
}

#[test]
fn skin_gauge_decrease_animation_advances_forward() {
    let gauge = SkinGaugeDef {
        player: 0,
        id: "g".to_string(),
        nodes: Vec::new(),
        parts: 4,
        gauge_type: 2,
        range: 3,
        cycle: 33,
        starttime: 0,
        endtime: 500,
    };

    assert_eq!(
        skin_gauge_animation_index(&gauge, &SkinDrawState { elapsed_ms: 33, ..Default::default() }),
        1
    );
    assert_eq!(
        skin_gauge_animation_index(&gauge, &SkinDrawState { elapsed_ms: 66, ..Default::default() }),
        2
    );
}

#[test]
fn skin_gauge_notes_count_truncates_toward_zero() {
    assert_eq!(skin_gauge_notes_count(74.9, 4, 100.0), 2);
    assert_eq!(skin_gauge_notes_count(75.0, 4, 100.0), 3);
    assert_eq!(skin_gauge_notes_count(0.0, 4, 100.0), 0);
}

#[test]
fn skin_gauge_omitted_type_has_no_flickering_overlay() {
    let mut document: SkinDocument = serde_json::from_str(
        r#"
            {
                "type": 0,
                "w": 100,
                "h": 100,
                "source": [{ "id": 1, "path": "gauge.png" }],
                "image": [],
                "gauge": { "id": "gauge", "nodes": [], "parts": 4 },
                "destination": [
                    { "id": "gauge", "dst": [{ "x": 0, "y": 0, "w": 40, "h": 10 }] }
                ]
            }
            "#,
    )
    .unwrap();
    document.gauge.as_mut().unwrap().nodes = (0..36).map(|index| format!("node-{index}")).collect();
    document.image = (0..36)
        .map(|index| SkinImageDef {
            mouse_cursor: false,
            qwilight_animation: None,
            qwilight_frame_cells: Vec::new(),
            lr2_button: false,
            lr2_panel: None,
            lr2_clip: false,
            id: format!("node-{index}"),
            src: "1".to_string(),
            x: index,
            y: 0,
            w: 1,
            h: 1,
            divx: 1,
            divy: 1,
            timer: None,
            cycle: 0,
            len: 0,
            ref_id: 0,
            click: 0,
            act: None,
            clickable: None,
        })
        .collect();
    let sources = HashMap::from([(
        "1".to_string(),
        SkinDocumentTexture {
            source_id: "1".to_string(),
            texture: SkinTextureId(42),
            source_size: SkinImageSize { width: 36.0, height: 1.0 },
        },
    )]);
    let items = document
        .static_image_render_items(
            &sources,
            &SkinDrawState {
                elapsed_ms: 8,
                gauge: 75.0,
                gauge_max: 100.0,
                gauge_border: 1.0,
                gauge_type: 2,
                ..Default::default()
            },
        )
        .into_iter()
        .filter_map(|item| match item {
            SkinRenderItem::Image { .. } => Some(item),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(items.len(), 4, "type=0 should not add flickering tip overlay");
}
