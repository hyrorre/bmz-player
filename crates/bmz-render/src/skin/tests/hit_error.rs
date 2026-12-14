use super::*;
use bmz_gameplay::hit_error::HIT_ERROR_EMPTY;
use bmz_gameplay::judge::model::JudgeWindow;
use serde_json::json;

fn document(definition: serde_json::Value) -> SkinDocument {
    serde_json::from_value(json!({
        "type": 0, "w": 1920, "h": 1080,
        "hiterrorvisualizer": [definition],
        "destination": [{"id": "hev", "dst": [{"x": 126, "y": 180, "w": 472, "h": 12}]}]
    }))
    .unwrap()
}

fn state() -> SkinDrawState {
    SkinDrawState {
        note_judge_window: Some(JudgeWindow::symmetric(
            20_000, 40_000, 60_000, 100_000, 150_000, 150_000,
        )),
        ..Default::default()
    }
}

fn sample(state: &mut SkinDrawState, delta_ms: i64) {
    state.hit_error_ring_index = (state.hit_error_ring_index + 1) % state.hit_error_ring.len();
    state.hit_error_ring[state.hit_error_ring_index] = delta_ms;
    state.elapsed_ms += 1;
}

fn rects(document: &SkinDocument, state: &SkinDrawState) -> Vec<(Rect, Color)> {
    document
        .static_image_render_items(&HashMap::new(), state)
        .into_iter()
        .map(|item| match item {
            SkinRenderItem::Rect { rect, color, .. } => (rect, color),
            other => panic!("unexpected hit-error item {other:?}"),
        })
        .collect()
}

#[test]
fn hit_error_ema_shares_raster_zero_and_keeps_fractional_motion() {
    for (direction, sign) in [("fast_left", 1.), ("fast_right", -1.)] {
        for angle in [0, 90, 180, 270] {
            let doc: SkinDocument = serde_json::from_value(json!({
                "type":0,"w":1000,"h":1000,
                "hiterrorvisualizer":[{"id":"hev","width":100,"judgeWidthMillis":150,
                    "lineWidth":1,"direction":direction,"averageMethod":"ema","emaMode":1}],
                "destination":[{"id":"hev","dst":[{"x":0,"y":450,"w":1000,"h":100,"angle":angle}]}]
            }))
            .unwrap();
            let mut s = state();
            for ms in [0., -0.5, 0.5] {
                s.timing_average.insert("hev".into(), ms);
                let items = rects(&doc, &s);
                let [(center, _), (ema, _)] = items.as_slice() else {
                    panic!("expected center and EMA")
                };
                if ms == 0. {
                    assert_eq!(ema, center);
                }
                // Internal pixel 49 spans 490..500 px. A half-ms shift is only 1.66 px.
                let offset = -5. + sign * ms * 1000. / 301.;
                let (dx, dy) = match angle {
                    0 => (offset, 0.),
                    90 => (0., -offset),
                    180 => (-offset, 0.),
                    _ => (0., offset),
                };
                assert!(approx_eq(ema.x + ema.width / 2., (500. + dx) / 1000.));
                assert!(approx_eq(ema.y + ema.height / 2., (500. + dy) / 1000.));
            }
        }
    }
}

#[test]
fn hit_error_ticks_follow_quantized_hits_and_center_at_large_scale() {
    for (direction, expected) in [("fast_left", 575.), ("fast_right", 415.)] {
        let doc: SkinDocument = serde_json::from_value(json!({
            "type":0,"w":1000,"h":200,
            "hiterrorvisualizer":[{"id":"hev","width":100,"judgeWidthMillis":150,
                "lineWidth":1,"direction":direction,"emaMode":0,"drawDecay":0,
                "tickInterval":25,"tickLabels":true}],
            "destination":[{"id":"hev","dst":[{"x":0,"y":50,"w":1000,"h":100}]}]
        }))
        .unwrap();
        let mut s = state();
        sample(&mut s, 25);
        let items = doc.static_image_render_items(&HashMap::new(), &s);
        for (label, px, line) in [("+25", expected, items.len() - 2), ("0", 495., items.len() - 1)]
        {
            let i = items
                .iter()
                .position(|item| matches!(item, SkinRenderItem::Text{text,..} if text == label))
                .unwrap();
            let SkinRenderItem::Text { origin, .. } = &items[i] else { unreachable!() };
            assert!(approx_eq(origin.x, px / 1000.));
            for j in [i - 1, line] {
                let SkinRenderItem::Rect { rect, .. } = &items[j] else { panic!() };
                assert!(approx_eq(rect.x + rect.width * 0.5, origin.x));
            }
        }
    }
}

#[test]
fn hit_error_rotated_history_image_matches_line_and_tick() {
    let mut doc =
        document(json!({"id":"hev","width":100,"tickInterval":25,"emaMode":0,"drawDecay":0}));
    let DestinationListEntry::Single(dst) = &mut doc.destination[0] else { panic!() };
    let SkinDstEntry::Frame(frame) = &mut dst.dst[0] else { panic!() };
    frame.angle = Some(90);
    let mut s = state();
    sample(&mut s, 25);
    let lines = rects(&doc, &s);
    let line = lines[lines.len() - 2].0;
    let tick = lines[7].0; // -150..+150 at 25 ms intervals
    assert!(approx_eq(line.y + line.height * 0.5, tick.y + tick.height * 0.5));
    doc.image.push(serde_json::from_value(json!({"id":"hit","src":"src","w":16,"h":10})).unwrap());
    doc.hiterror_visualizer[0].effects.history_image = Some("hit".into());
    let sources = HashMap::from([(
        "src".into(),
        SkinDocumentTexture {
            source_id: "src".into(),
            texture: SkinTextureId(1),
            source_size: SkinImageSize { width: 16., height: 10. },
        },
    )]);
    let items = doc.static_image_render_items(&sources, &s);
    let SkinRenderItem::RotatedImage { rect, angle_deg, .. } = &items[items.len() - 2] else {
        panic!()
    };
    assert!(approx_eq(*angle_deg, -90.));
    assert!(approx_eq(line.x + line.width * 0.5, rect.x + rect.width * 0.5));
    assert!(approx_eq(line.y + line.height * 0.5, rect.y + rect.height * 0.5));
}

#[test]
fn hit_error_rotates_history_center_ema_and_triangle_with_ticks() {
    let mut doc = document(json!({"id":"hev","emaMode":3,"tickInterval":50,"drawDecay":0}));
    let mut s = state();
    sample(&mut s, 50);
    s.hit_error_ema.insert("hev".into(), -25);
    let original = rects(&doc, &s);
    assert!(original.len() > 10);
    for angle in [90, 180, 270] {
        let DestinationListEntry::Single(dst) = &mut doc.destination[0] else { panic!() };
        let SkinDstEntry::Frame(frame) = &mut dst.dst[0] else { panic!() };
        frame.angle = Some(angle);
        let rotated = rects(&doc, &s);
        assert_eq!(rotated.len(), original.len());
        for ((r, _), (after, _)) in original.iter().zip(&rotated) {
            let x = (r.x + r.width / 2.) * 1920. - 362.;
            let y = (r.y + r.height / 2.) * 1080. - 894.;
            let (w, h) = (r.width * 1920., r.height * 1080.);
            let (dx, dy, rw, rh) = match angle {
                90 => (y, -x, h, w),
                180 => (-x, -y, w, h),
                _ => (-y, x, h, w),
            };
            assert!(approx_eq(after.x + after.width / 2., (362. + dx) / 1920.));
            assert!(approx_eq(after.y + after.height / 2., (894. + dy) / 1080.));
            assert!(approx_eq(after.width, rw / 1920.));
            assert!(approx_eq(after.height, rh / 1080.));
        }
    }
}

#[test]
fn hit_error_default_lines_scale_inside_simple_play_destination() {
    let document = document(json!({"id": "hev"}));
    let mut state = state();
    sample(&mut state, -20);
    DynamicTimerRuntime::default().advance(&document, &mut state, 0);
    let items = rects(&document, &state);
    assert_eq!(items.len(), 3, "hit, centre and default EMA");
    let (hit, _) = items[0];
    let (center, _) = items[1];
    let (ema, _) = items[2];
    assert!(approx_eq(hit.x, (126.0 + 130.0 * 472.0 / 301.0) / 1920.0));
    assert!(approx_eq(hit.width, 472.0 / 301.0 / 1920.0));
    assert!(hit.x < ema.x && ema.x < center.x);
    for (rect, _) in items {
        assert!(rect.x >= 126.0 / 1920.0 && rect.x + rect.width <= 598.0 / 1920.0);
        assert!(approx_eq(rect.y, 888.0 / 1080.0));
        assert!(approx_eq(rect.height, 12.0 / 1080.0));
    }
}

#[test]
fn hit_error_ema_only_and_center_only_modes_remain_visible() {
    let mut document = document(json!({"id": "hev", "hiterrorMode": 0, "emaMode": 1}));
    let mut state = state();
    sample(&mut state, 40);
    DynamicTimerRuntime::default().advance(&document, &mut state, 0);
    let items = rects(&document, &state);
    assert_eq!(items.len(), 2, "ModernChic's EMA-only mode must not disappear");
    assert!(items[1].0.x > items[0].0.x);
    document.hiterror_visualizer[0].ema_mode = 0;
    assert_eq!(rects(&document, &state).len(), 1, "centre is independent of both modes");
}

#[test]
fn hit_error_history_wraps_decays_symmetrically_and_keeps_line_alpha() {
    let document = document(json!({"id": "hev", "windowLength": 4, "emaMode": 0,
        "lineColor": "12345680"}));
    let mut state = state();
    state.hit_error_ring_index = 0;
    state.hit_error_ring[0] = -20;
    state.hit_error_ring[97] = 20;
    let items = rects(&document, &state);
    assert_eq!(items.len(), 3);
    assert!(items[0].0.x < items[2].0.x && items[2].0.x < items[1].0.x);
    assert!(approx_eq(items[1].0.height, 3.0 / 1080.0));
    assert!(approx_eq(items[1].0.y, 892.5 / 1080.0));
    assert!(approx_eq(items[1].1.a, 128.0 / 255.0 / 2.0));
}

#[test]
fn hit_error_judge_colors_use_effective_windows_and_poor_transparency() {
    let mut document = document(json!({"id": "hev", "colorMode": 1, "emaMode": 0,
        "PGColor": "FF000080", "GRColor": "00FF0080", "GDColor": "0000FF80",
        "BDColor": "FFFF0080", "PRColor": "FF00FF80"}));
    for (delta, expected) in [
        (0, (1.0, 0.0, 0.0)),
        (20, (0.0, 1.0, 0.0)),
        (40, (0.0, 0.0, 1.0)),
        (60, (1.0, 1.0, 0.0)),
        (100, (1.0, 0.0, 1.0)),
    ] {
        let mut state = state();
        sample(&mut state, delta);
        let color = rects(&document, &state)[0].1;
        assert_eq!((color.r, color.g, color.b), expected, "delta={delta}");
        assert!(approx_eq(color.a, 128.0 / 255.0));
    }
    document.hiterror_visualizer[0].transparent = 1;
    let mut state = state();
    sample(&mut state, 100);
    assert_eq!(rects(&document, &state).len(), 1);
}

#[test]
fn hit_error_ema_updates_once_per_index_and_resets_per_scene_and_rewind() {
    let mut document = document(json!({"id": "hev", "alpha": 0.5}));
    let mut second = document.hiterror_visualizer[0].clone();
    second.id = "second".into();
    second.alpha = 0.25;
    document.hiterror_visualizer.push(second);
    let mut state = state();
    let mut runtime = DynamicTimerRuntime::default();
    sample(&mut state, 40);
    for _ in 0..3 {
        runtime.advance(&document, &mut state, 0);
        assert_eq!(state.hit_error_ema["hev"], 20);
        assert_eq!(state.hit_error_ema["second"], 10);
    }
    sample(&mut state, 40);
    runtime.advance(&document, &mut state, 0);
    assert_eq!(state.hit_error_ema["hev"], 30);
    sample(&mut state, 100);
    runtime.advance(&document, &mut state, 0);
    assert_eq!(state.hit_error_ema["hev"], 30, "ignore BAD boundary and misses");
    sample(&mut state, HIT_ERROR_EMPTY);
    runtime.advance(&document, &mut state, 0);
    assert_eq!(state.hit_error_ema["hev"], 30);
    state.hit_error_ring_index = 99;
    state.hit_error_ring[99] = -40;
    runtime.advance(&document, &mut state, 0);
    assert_eq!(state.hit_error_ema["hev"], -5);
    sample(&mut state, 40);
    runtime.advance(&document, &mut state, 0);
    assert_eq!(state.hit_error_ema["hev"], 17, "wrap from slot 99 to 0");
    runtime.reset_for_document(Some(&document));
    runtime.advance(&document, &mut state, 0);
    assert_eq!(state.hit_error_ema["hev"], 20);
    state.elapsed_ms = 0;
    state.hit_error_ring[0] = -40;
    runtime.advance(&document, &mut state, 0);
    assert_eq!(state.hit_error_ema["hev"], -20);
}

#[test]
fn latest_hit_at_zero_covers_center_without_recoloring_previous_hits() {
    let doc = document(
        json!({"id":"hev","emaMode":0,"latestColor":"FF0000FF","historyGreatColor":"00FF00FF","lineColor":"0000FFFF","historyFade":"none"}),
    );
    let mut s = state();
    sample(&mut s, 0);
    s.hit_details[1].judge = Some(bmz_core::judge::Judge::Great);
    let first = rects(&doc, &s);
    assert_eq!(first.last().unwrap().1, Color::rgb(1., 0., 0.));
    sample(&mut s, 10);
    let next = rects(&doc, &s);
    assert_eq!(next[0].1, Color::rgb(0., 1., 0.));
    assert_eq!(next.last().unwrap().1, Color::rgb(1., 0., 0.));
}

#[test]
fn hit_error_partial_marker_overrides_preserve_legacy_geometry_and_ema() {
    for mode in [2, 3] {
        let draw = |overrides: serde_json::Value| {
            let mut def = json!({"id":"hev","hiterrorMode":0,"emaMode":mode,"alpha":0.5,"emaColor":"00FF00FF"});
            def.as_object_mut().unwrap().extend(overrides.as_object().unwrap().clone());
            let doc = document(def);
            let mut s = state();
            sample(&mut s, -20);
            sample(&mut s, 40);
            DynamicTimerRuntime::default().advance(&doc, &mut s, 0);
            assert_eq!(s.hit_error_ema["hev"], 20);
            assert!(s.timing_average.is_empty());
            rects(&doc, &s)
        };
        let base = draw(json!({}));
        let start = if mode == 3 { 2 } else { 1 };
        assert_eq!(base.len(), start + 20);
        let color = draw(json!({"markerColor":"FF000080"}));
        let width = draw(json!({"markerWidth":24}));
        let height = draw(json!({"markerHeight":8}));
        let position = draw(json!({"markerPosition":"bottom"}));
        let gap = draw(json!({"markerGap":2}));
        for items in [&color, &width, &height, &position, &gap] {
            assert_eq!(items[..start], base[..start]);
        }
        assert_eq!(draw(json!({"markerShape":"triangle"})), base);
        assert_eq!(draw(json!({"markerShape":"none"})), base[..start]);
        assert_eq!(draw(json!({"markerImage":"missing"})), base);
        assert_eq!(height.len(), start + 8);
        assert!(approx_eq(height[start].0.width, base[start].0.width));
        assert!(approx_eq(height[start].0.y, base[start].0.y));
        assert!(approx_eq(height[start].0.height, 1. / 1080.));
        assert!(approx_eq(width[start].0.width, 24. / 1920.));
        for i in start..base.len() {
            let (rect, tint) = base[i];
            assert_eq!(color[i].0, rect);
            assert_eq!(color[i].1, Color::rgba(1., 0., 0., 128. / 255.));
            assert_eq!(width[i].1, tint);
            assert_eq!(width[i].0.y, rect.y);
            assert_eq!(width[i].0.height, rect.height);
            assert!(approx_eq(width[i].0.x + width[i].0.width * 0.5, rect.x + rect.width * 0.5));
            assert_eq!(position[i].0.width, rect.width);
            assert_eq!(position[i].0.x, rect.x);
            assert!(approx_eq(position[i].0.y + position[i].0.height + rect.y, 1792. / 1080.));
            assert_eq!(gap[i].0.width, rect.width);
            assert!(approx_eq(gap[i].0.y, rect.y + 2. / 1080.));
        }
    }
}

#[test]
fn hit_error_marker_image_inherits_legacy_size_and_position() {
    let mut doc = document(json!({"id":"hev","hiterrorMode":0,"emaMode":2}));
    let s = state();
    let base = rects(&doc, &s);
    doc.image
        .push(serde_json::from_value(json!({"id":"arrow","src":"src","w":16,"h":10})).unwrap());
    doc.hiterror_visualizer[0].effects.marker_image = Some("arrow".into());
    let sources = HashMap::from([(
        "src".into(),
        SkinDocumentTexture {
            source_id: "src".into(),
            texture: SkinTextureId(1),
            source_size: SkinImageSize { width: 16., height: 10. },
        },
    )]);
    let items = doc.static_image_render_items(&sources, &s);
    assert_eq!(items.len(), 2);
    let SkinRenderItem::Image { rect, .. } = &items[1] else { panic!() };
    assert!(approx_eq(rect.x, base[1].0.x));
    assert!(approx_eq(rect.y, base[1].0.y));
    assert!(approx_eq(rect.width, base[1].0.width));
    assert!(approx_eq(rect.height, 4. / 1080.));
    doc.hiterror_visualizer[0].ema_mode = 1;
    let items = doc.static_image_render_items(&sources, &s);
    let SkinRenderItem::Image { rect, .. } = &items[2] else { panic!() };
    assert!(approx_eq(rect.width, 16. / 1920.));
    assert!(approx_eq(rect.height, 10. / 1080.));
    assert!(approx_eq(rect.y, 878. / 1080.));
}

#[test]
fn hit_error_triangle_modes_tint_clip_and_mirror_only_their_destination() {
    let mut document = document(json!({"id": "hev", "hiterrorMode": 0, "emaMode": 2}));
    let mut state = state();
    state.hit_error_ema.insert("hev".into(), -150);
    let normal = rects(&document, &state);
    assert!(normal.len() > 2);
    for (rect, _) in &normal {
        assert!(
            rect.x >= 126.0 / 1920.0 - 0.000001 && rect.x + rect.width <= 598.0 / 1920.0 + 0.000001
        );
        assert!(
            rect.y >= 888.0 / 1080.0 - 0.000001
                && rect.y + rect.height <= 900.0 / 1080.0 + 0.000001
        );
    }
    let DestinationListEntry::Single(destination) = &mut document.destination[0] else { panic!() };
    let SkinDstEntry::Frame(frame) = &mut destination.dst[0] else { panic!() };
    frame.x = Some(598);
    frame.w = Some(-472);
    frame.y = Some(192);
    frame.h = Some(-12);
    frame.r = Some(128);
    frame.a = Some(128);
    let mirrored = rects(&document, &state);
    assert_eq!(normal.len(), mirrored.len());
    for ((before, color), (after, tinted)) in normal.iter().zip(&mirrored) {
        assert!(approx_eq(after.x, 724.0 / 1920.0 - before.x - before.width));
        assert!(approx_eq(after.y, 1788.0 / 1080.0 - before.y - before.height));
        assert!(approx_eq(tinted.r, color.r * 128.0 / 255.0));
        assert!(approx_eq(tinted.a, color.a * 128.0 / 255.0));
    }
    document.hiterror_visualizer[0].ema_mode = 3;
    assert_eq!(rects(&document, &state).len(), mirrored.len() + 1);
}

#[test]
fn hit_error_sanitizes_geometry_and_clips_extreme_samples() {
    let mut document = document(json!({"id": "hev", "width": 0, "judgeWidthMillis": 0,
        "windowLength": 0, "lineWidth": 9, "emaMode": 0, "drawDecay": 0}));
    let mut state = state();
    sample(&mut state, i64::MAX);
    for (rect, _) in rects(&document, &state) {
        assert!(rect.x.is_finite() && rect.width > 0.0);
        assert!(
            rect.x >= 126.0 / 1920.0 - 0.000001 && rect.x + rect.width <= 598.0 / 1920.0 + 0.000001
        );
    }
    let DestinationListEntry::Single(destination) = &mut document.destination[0] else { panic!() };
    let SkinDstEntry::Frame(frame) = &mut destination.dst[0] else { panic!() };
    frame.w = Some(0);
    assert!(rects(&document, &state).is_empty());
}

#[test]
fn hit_error_does_not_change_neighboring_images_values_judges_or_graphs() {
    let mut document: SkinDocument = serde_json::from_value(json!({
        "w": 1920, "h": 1080,
        "image": [{"id": "panel", "src": "src", "w": 100, "h": 100}],
        "value": [{"id": "combo", "src": "src", "w": 100, "h": 10, "divx": 10, "digit": 4, "ref": 75}],
        "judge": [{"id": "judge", "shift": false,
            "images": [{"id": "panel", "dst": [{"time": 0, "x": 500, "y": 300, "w": 180, "h": 50}, {"time": 500}]}],
            "numbers": [{"id": "combo", "dst": [{"time": 0, "x": 90, "y": -90, "w": 36, "h": 50}, {"time": 500}]}]}],
        "graph": [{"id": "graph", "src": "src", "w": 100, "h": 100, "type": 110}],
        "destination": [
            {"id": "panel", "dst": [{"x": 0, "y": 0, "w": 100, "h": 100}]},
            {"id": "combo", "dst": [{"x": 0, "y": 100, "w": 10, "h": 10}]},
            {"id": "judge"},
            {"id": "graph", "dst": [{"x": 1000, "y": 100, "w": 500, "h": 200}]}
        ]
    }))
    .unwrap();
    let mut state = state();
    state.judge_ms[0] = Some(100);
    state.judge_index[0] = Some(0);
    state.judge_combo[0] = 123;
    state.total_notes = 100;
    state.ex_score = 100;
    sample(&mut state, 20);
    let sources = mock_source("src", 100.0, 100.0);
    let baseline = document.static_image_render_items(&sources, &state);
    assert!(baseline.len() >= 6, "include the two-row judge, combo digits and score graph");
    document.hiterror_visualizer = self::document(json!({"id": "hev"})).hiterror_visualizer;
    let extra = self::document(json!({"id": "hev"})).destination;
    document.destination.extend(extra);
    DynamicTimerRuntime::default().advance(&document, &mut state, 0);
    let with_hit_error = document.static_image_render_items(&sources, &state);
    assert_eq!(&with_hit_error[..baseline.len()], &baseline);
    assert_eq!(with_hit_error.len(), baseline.len() + 3);
}
