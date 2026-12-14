use super::*;
use serde_json::json;

fn effect_document(kind: &str) -> SkinDocument {
    serde_json::from_value(json!({"type":0,"w":1000,"h":1000,
        "image":[{"id":"sheet","src":"fx","w":64,"h":16,"divx":4,"cycle":400,"timer":999}],
        (kind):[{"id":"fx","direction":"fast_left","width":301,"judgeWidthMillis":150,
            "windowLength":100,"drawDecay":0,"historyImage":"sheet","historyLifetime":400,
            "historyWidth":14,"historyHeight":50,"historyAnimation":"once","historyFade":"linear",
            "averageMethod":"ema","alpha":0.5,"averageLine":false,"markerImage":"sheet",
            "markerWidth":16,"markerHeight":10,"markerGap":3,"markerPosition":"top",
            "markerAnimation":"loop","markerTrigger":"average"}],
        "destination":[{"id":"fx","dst":[{"x":350,"y":450,"w":301,"h":100}]}]
    }))
    .unwrap()
}

fn sources() -> HashMap<String, SkinDocumentTexture> {
    HashMap::from([(
        "fx".to_owned(),
        SkinDocumentTexture {
            source_id: "fx".to_owned(),
            texture: SkinTextureId(42),
            source_size: SkinImageSize { width: 64., height: 16. },
        },
    )])
}

fn hit(s: &mut SkinDrawState, time: i64, delta: i64) {
    s.hit_sequence += 1;
    s.hit_error_ring_index = (s.hit_error_ring_index + 1) % 100;
    s.hit_error_ring[s.hit_error_ring_index] = delta;
    s.hit_times_ms[s.hit_error_ring_index] = time;
    s.hit_clock_ms = time;
}

#[test]
fn timing_average_clamps_only_the_draw_position_for_both_directions() {
    for (direction, sign) in [("fast_left", 1.), ("fast_right", -1.)] {
        let mut doc = effect_document("timingvisualizer");
        let v = &mut doc.timingvisualizer[0];
        v.effects.direction = Some(serde_json::from_value(json!(direction)).unwrap());
        v.judge_width_millis = 20;
        v.alpha = 1.;
        for delta in [-100, 100] {
            let mut s = state();
            hit(&mut s, 100, delta);
            DynamicTimerRuntime::default().advance(&doc, &mut s, 100);
            near(s.timing_average["fx"], delta as f32);
            let items = doc.static_image_render_items(&sources(), &s);
            let SkinRenderItem::Image { rect, .. } = items.last().unwrap() else { panic!() };
            near(
                rect.x + rect.width / 2.,
                (500.5 + sign * delta.signum() as f32 * 20. * 301. / 41.) / 1000.,
            );
        }
    }
}

#[test]
fn average_triggered_image_waits_for_first_hit_in_legacy_ema_mode() {
    let mut doc = effect_document("hiterrorvisualizer");
    let fx = &mut doc.hiterror_visualizer[0].effects;
    fx.average_method = None;
    fx.history_image = None;
    fx.marker_animation = Some(serde_json::from_value(json!("once")).unwrap());
    let mut s = state();
    let has_marker = |s: &SkinDrawState| {
        doc.static_image_render_items(&sources(), s)
            .iter()
            .any(|item| matches!(item, SkinRenderItem::Image { .. }))
    };
    assert!(!has_marker(&s));
    hit(&mut s, 0, 0);
    assert!(has_marker(&s));
    s.hit_clock_ms = 400;
    assert!(!has_marker(&s));
}

#[test]
fn timing_effects_independent_frames_lifetime_and_marker() {
    for kind in ["timingvisualizer", "hiterrorvisualizer"] {
        let doc = effect_document(kind);
        let mut s = state();
        hit(&mut s, 100, -30);
        hit(&mut s, 300, 10);
        let images = |s: &SkinDrawState| {
            doc.static_image_render_items(&sources(), s)
                .into_iter()
                .filter_map(|item| match item {
                    SkinRenderItem::Image { rect, uv, tint, .. } => Some((rect, uv.x, tint.a)),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let mut runtime = DynamicTimerRuntime::default();
        s.hit_clock_ms = 350;
        runtime.advance(&doc, &mut s, 350);
        let mut items = images(&s);
        assert_eq!(items.len(), 3);
        let (marker, uv, _) = items.pop().unwrap();
        near(marker.y, 0.437);
        near(marker.width, 0.016);
        near(marker.x + marker.width / 2., 0.498);
        near(uv, 0.);
        items.sort_by(|a, b| a.0.x.total_cmp(&b.0.x));
        near(items[0].0.width, 0.014);
        near(items[0].0.height, 0.05);
        near(items[0].1, 0.5);
        near(items[1].1, 0.);
        assert!((items[0].2 - 0.375).abs() < 0.005);
        s.hit_clock_ms = 700;
        runtime.advance(&doc, &mut s, 700);
        assert_eq!(images(&s).len(), 1);
        near(images(&s)[0].1, 0.);
    }
}

#[test]
fn timing_effects_simultaneous_hits_wrap_pause_rewind_and_fps() {
    let mut doc = effect_document("timingvisualizer");
    doc.timingvisualizer[0].effects.average_smoothing = Some(80);
    let run = |stride: u64| {
        let mut runtime = DynamicTimerRuntime::default();
        let mut s = state();
        for i in 0..204 {
            hit(&mut s, (i / 3) * 10, i % 27 - 13);
            if s.hit_sequence.is_multiple_of(stride) {
                runtime.advance(&doc, &mut s, i as i32);
            }
        }
        s.hit_clock_ms = 710;
        runtime.advance(&doc, &mut s, 710);
        let output = doc.static_image_render_items(&sources(), &s);
        runtime.advance(&doc, &mut s, 720);
        assert_eq!(output, doc.static_image_render_items(&sources(), &s));
        let value = s.timing_average["fx"];
        s = state();
        runtime.advance(&doc, &mut s, 0);
        assert!(s.timing_average.is_empty());
        hit(&mut s, 0, 10);
        s.hit_clock_ms = 40;
        runtime.advance(&doc, &mut s, 40);
        near(s.timing_average["fx"], 2.5);
        (value, output)
    };
    assert_eq!(run(1), run(100));
}

#[test]
fn timing_effects_triangle_and_bad_image_fallback() {
    let mut doc = effect_document("timingvisualizer");
    let mut s = state();
    hit(&mut s, 10, -40);
    DynamicTimerRuntime::default().advance(&doc, &mut s, 10);
    let top = stripes(&doc, &s);
    let tip = top.last().unwrap().0;
    near(tip.x + tip.width / 2., 0.4805);
    near(tip.y + tip.height, 0.447);
    let fx = &mut doc.timingvisualizer[0].effects;
    fx.direction = Some(TimingDirection::FastRight);
    fx.marker_position = Some(MarkerPosition::Bottom);
    let bottom = stripes(&doc, &s);
    let tip = bottom.last().unwrap().0;
    near(tip.x + tip.width / 2., 0.5205);
    near(tip.y, 0.553);
    assert!(top[1].0.x > 0.5 && bottom[1].0.x < 0.5);
}

#[test]
#[ignore = "manual CPU comparison for 100 timing hits"]
fn timing_effects_cost() {
    let mut s = state();
    for i in 0..100 {
        hit(&mut s, i, i - 50);
    }
    let sources = sources();
    for kind in ["timingvisualizer", "hiterrorvisualizer"] {
        for extended in [false, true] {
            let mut doc = effect_document(kind);
            if !extended {
                for v in &mut doc.timingvisualizer {
                    v.effects = Default::default();
                }
                for v in &mut doc.hiterror_visualizer {
                    v.effects = Default::default();
                }
            }
            let mut runtime = DynamicTimerRuntime::default();
            let mut samples = Vec::new();
            for _ in 0..7 {
                let start = std::time::Instant::now();
                for _ in 0..1000 {
                    runtime.advance(&doc, &mut s, 100);
                    std::hint::black_box(doc.static_image_render_items(&sources, &s));
                }
                samples.push(start.elapsed().as_micros());
            }
            samples.sort();
            eprintln!("{kind} extended={extended} median {} ns/frame", samples[3]);
        }
    }
}

#[test]
fn timing_effects_property_windows_keep_exact_hundredths() {
    let mut s = state();
    for remainder in [530, -530] {
        hit(&mut s, 0, 0);
        s.hit_details[s.hit_error_ring_index].remainder_us = remainder;
    }
    for key in ["ref", "value"] {
        for (id, window, expected) in [(19266, 1, 53), (19266, 2, 0), (19268, 2, 53)] {
            let v: SkinValueDef =
                serde_json::from_value(json!({(key):id,"windowLength":window})).unwrap();
            assert_eq!(skin_value_number(&v, &s), Some(expected));
        }
        for (id, window, expected) in
            [(19265, 1, "+0.53ms"), (19267, 1, "0.00ms"), (19267, 2, "0.53ms")]
        {
            let t: SkinTextDef =
                serde_json::from_value(json!({(key):id,"windowLength":window})).unwrap();
            assert_eq!(
                skin_state_text_with_draw_state(&t, Some(&s), &SkinTextState::default()),
                expected
            );
        }
    }
}

#[test]
fn timing_effects_recent_stats_without_visualizer() {
    let mut s = state();
    let refs =
        |state: &SkinDrawState| [19265, 19266, 19267, 19268].map(|id| skin_state_number(id, state));
    let display = |s: &SkinDrawState, id| {
        let text: SkinTextDef = serde_json::from_value(json!({"id":"stat","ref":id})).unwrap();
        skin_state_text_with_draw_state(&text, Some(s), &SkinTextState::default())
    };
    assert_eq!(refs(&s), [None; 4]);
    assert_eq!(display(&s, 19265), "");
    hit(&mut s, 0, 0);
    s.hit_details[1].remainder_us = 650;
    assert_eq!(refs(&s), [0, -65, 0, 0].map(Some));
    assert_eq!(display(&s, 19265), "-0.65ms");
    hit(&mut s, 0, -7);
    s.hit_details[2].remainder_us = -450;
    assert_eq!(refs(&s), [3, 40, 4, 5].map(Some));
    assert_eq!(lua_main_state_number(19266, &s), 40);
    assert_eq!(display(&s, 19265), "+3.40ms");
    assert_eq!(lua_main_state_text_values(&s, &SkinTextState::default())[&19267], "4.05ms");
    assert_eq!(skin_state_number(374, &s), None);
    for i in 0..100 {
        hit(&mut s, i, if i < 50 { 1 } else { 6 });
        s.hit_details[s.hit_error_ring_index] = Default::default();
    }
    assert_eq!(refs(&s), [-3, -50, 2, 50].map(Some));
    for (length, expected, label) in [
        (0, [-6, 0, 0, 0], "-6.00ms"),
        (50, [-6, 0, 0, 0], "-6.00ms"),
        (101, [-3, -50, 2, 50], "-3.50ms"),
    ] {
        let actual = [19265, 19266, 19267, 19268].map(|id| {
            let value: SkinValueDef =
                serde_json::from_value(json!({"ref":id,"windowLength":length})).unwrap();
            skin_value_number(&value, &s)
        });
        assert_eq!(actual, expected.map(Some));
        let text: SkinTextDef =
            serde_json::from_value(json!({"ref":19265,"windowLength":length})).unwrap();
        assert_eq!(
            skin_state_text_with_draw_state(&text, Some(&s), &SkinTextState::default()),
            label
        );
    }
    s.average_timing_ms = Some(-3.5);
    s.stddev_timing_ms = Some(2.5);
    assert_eq!(refs(&s), [374, 375, 376, 377].map(|id| skin_state_number(id, &s)));
}

#[test]
fn timing_effects_hit_styles_use_real_judge_side_and_latest() {
    use bmz_core::judge::Judge;
    for kind in ["timingvisualizer", "hiterrorvisualizer"] {
        let mut doc = effect_document(kind);
        let mut s = state();
        for (judge, delta) in [
            (Judge::PGreat, -1),
            (Judge::Great, -1),
            (Judge::Good, 0),
            (Judge::Bad, 1),
            (Judge::PGreat, -1),
        ] {
            hit(&mut s, 30, delta);
            s.hit_details[s.hit_error_ring_index].judge = Some(judge);
        }
        s.hit_details[3].remainder_us = 50;
        let fx = if kind == "timingvisualizer" {
            &mut doc.timingvisualizer[0].effects
        } else {
            &mut doc.hiterror_visualizer[0].effects
        };
        fx.history_image = None;
        fx.history_fast_color = Some("FF0000FF".into());
        fx.history_slow_color = Some("00FF00FF".into());
        fx.history_pgreat_color = Some("0000FFFF".into());
        fx.history_bad_color = Some("FFFF00FF".into());
        fx.latest_color = Some("FF00FFFF".into());
        fx.history_pgreat_image = Some("pg".into());
        fx.history_fast_image = Some("fast".into());
        fx.history_slow_image = Some("slow".into());
        fx.latest_image = Some("latest".into());
        let mut textures = sources();
        for (i, name) in ["pg", "fast", "slow", "latest"].iter().enumerate() {
            let mut image = doc.image[0].clone();
            image.id = name.to_string();
            image.src = name.to_string();
            doc.image.push(image);
            let mut source = textures["fx"].clone();
            source.texture = SkinTextureId(i as _);
            textures.insert(name.to_string(), source);
        }
        let mut hits = doc
            .static_image_render_items(&textures, &s)
            .into_iter()
            .filter_map(|item| match item {
                SkinRenderItem::Image { texture, tint, .. } => Some((texture, tint)),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(hits.pop(), Some((SkinTextureId(3), Color::rgb(1., 0., 1.))));
        assert_eq!(hits.len(), 4);
        for (id, color) in [
            (0, Color::rgb(0., 0., 1.)),
            (1, Color::rgb(1., 0., 0.)),
            (2, Color::rgb(0., 1., 0.)),
            (2, Color::rgb(1., 1., 0.)),
        ] {
            assert!(hits.contains(&(SkinTextureId(id), color)));
        }
        let lines = stripes(&doc, &s);
        assert!(lines.iter().any(|(_, c)| *c == Color::rgb(1., 0., 1.)));
    }
}

#[test]
fn timing_effects_invalid_utf8_color_boundaries_use_defaults() {
    let mut doc = document(0, 0);
    let mut s = state();
    hit(&mut s, 0, 50);
    doc.timingvisualizer[0].effects.tick_interval = Some(25);
    let expected = stripes(&doc, &s);
    let fx = &mut doc.timingvisualizer[0].effects;
    fx.latest_color = Some("ＦＦ".into());
    fx.tick_color = Some("ＦＦ".into());
    fx.tick_label_color = Some("ＦＦ00".into());
    assert_eq!(stripes(&doc, &s), expected);
}

#[test]
fn timing_effects_custom_labels_match_hits_when_destination_is_scaled() {
    let mut doc = document(0, 0);
    let fx = &mut doc.timingvisualizer[0].effects;
    fx.tick_interval = Some(25);
    fx.tick_labels = Some(true);
    let mut s = state();
    hit(&mut s, 0, 50);
    let items = doc.static_image_render_items(&HashMap::new(), &s);
    let label = items
        .iter()
        .find_map(|item| match item {
            SkinRenderItem::Text { text, origin, .. } if text == "+50" => Some(origin.x),
            _ => None,
        })
        .unwrap();
    let SkinRenderItem::Rect { rect, .. } = items.last().unwrap() else { panic!("missing hit") };
    near(label, 0.45);
    near(label, rect.x + rect.width / 2.);
}

#[test]
fn timing_effects_ticks_use_signed_offsets_and_skin_dimensions() {
    for kind in ["timingvisualizer", "hiterrorvisualizer"] {
        for direction in ["fast_left", "fast_right"] {
            let doc:SkinDocument=serde_json::from_value(json!({"type":0,"w":1000,"h":1000,
                (kind):[{"id":"v","direction":direction,"judgeWidthMillis":100,"emaMode":0,
                "tickInterval":50,"tickLength":6,"tickWidth":2,"tickColor":"123456FF","tickLabels":true}],
                "destination":[{"id":"v","dst":[{"x":100,"y":450,"w":201,"h":100}]}]
            })).unwrap();
            let items = doc.static_image_render_items(&HashMap::new(), &state());
            let labels = items
                .iter()
                .filter_map(|item| match item {
                    SkinRenderItem::Text { text, origin, .. } => Some((text.as_str(), origin.x)),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(labels.len(), 5);
            assert_eq!(labels[0].0, "-100");
            assert_eq!(labels[2].0, "0");
            assert_eq!(labels[4].0, "+100");
            assert_eq!(labels[0].1 < labels[4].1, direction == "fast_left");
            let ticks=items.iter().filter(|item|matches!(item,SkinRenderItem::Rect{rect,color,..} if *color==skin_hex_color("123456FF").unwrap() && approx_eq(rect.width,0.002) && approx_eq(rect.height,0.006))).count();
            assert_eq!(ticks, 5);
        }
    }
}

fn document(decay: i32, angle: i32) -> SkinDocument {
    serde_json::from_value(json!({
        "type":0, "w":1000, "h":1000,
        "timingvisualizer":[{"id":"history","width":301,"judgeWidthMillis":150,
            "lineWidth":2,"lineColor":"ABCDEF80","centerColor":"FFFFFFFF",
            "PGColor":"264d52ff","GRColor":"524a1dff","GDColor":"264626ff",
            "BDColor":"4a2040ff","PRColor":"FF0000FF","transparent":1,"drawDecay":decay}],
        "destination":[{"id":"history","dst":[{"x":199,"y":450,"w":602,"h":100,"angle":angle}]}]
    }))
    .unwrap()
}

fn state() -> SkinDrawState {
    SkinDrawState {
        play_screen: true,
        note_judge_window: Some(bmz_gameplay::judge::model::JudgeWindow::symmetric(
            20_000, 40_000, 60_000, 100_000, 150_000, 150_000,
        )),
        ..Default::default()
    }
}

fn stripes(doc: &SkinDocument, state: &SkinDrawState) -> Vec<(Rect, Color)> {
    doc.static_image_render_items(&HashMap::new(), state)
        .into_iter()
        .map(|item| {
            let SkinRenderItem::Rect { rect, color, .. } = item else { panic!("expected stripe") };
            (rect, color)
        })
        .collect()
}

fn near(a: f32, b: f32) {
    assert!((a - b).abs() < 0.000001, "{a} vs {b}");
}

#[test]
fn play_draws_bands_and_grid_before_first_hit_without_result_data() {
    let doc = document(1, 0);
    let mut s = state();
    let items = stripes(&doc, &s);
    assert_eq!(items.len(), 1 + 8 + 31);
    near(items[0].0.x, 0.499);
    near(items[0].0.width, 0.002);
    near(items[1].0.width, 0.040);
    near(items[1].1.a, 1.);
    near(items[9].1.a, 0.25);
    near(items[10].0.x - items[9].0.x, 0.020);
    s.play_screen = false;
    assert!(stripes(&doc, &s).is_empty());
}

#[test]
fn asymmetric_bands_put_the_fast_side_on_the_right() {
    let doc = document(1, 0);
    let mut s = state();
    s.note_judge_window.as_mut().unwrap().fast_bands = Some([12_000, 24_000, 48_000]);
    let items = stripes(&doc, &s);
    near(items[1].0.x, 0.459);
    near(items[1].0.width, 0.040);
    near(items[2].0.x, 0.501);
    near(items[2].0.width, 0.024);
}

#[test]
fn play_uses_beatoraja_sign_and_ring_age_across_wrap_and_skipped_samples() {
    let doc = document(1, 0);
    let mut s = state();
    let base = stripes(&doc, &s).len();
    s.hit_error_ring_index = 0;
    s.hit_error_ring[98] = 150;
    s.hit_error_ring[99] = 151;
    s.hit_error_ring[0] = -20;
    let items = stripes(&doc, &s);
    assert_eq!(items.len(), base + 2);
    let (old, faded) = items[base];
    let (new, line) = items[base + 1];
    near(old.x, 0.349);
    near(old.height, 0.097);
    near(old.y, 0.4515);
    near(new.x, 0.519);
    near(new.width, 0.002);
    near(new.height, 0.099);
    near(line.r, 171. / 255.);
    near(line.a, 128. / 255.);
    near(faded.a, line.a * 0.98);
}

#[test]
fn no_decay_keeps_full_height_and_age_alpha_on_rotated_strip() {
    let doc = document(0, 90);
    let mut s = state();
    s.hit_error_ring.fill(-20);
    let items = stripes(&doc, &s);
    let (old, color) = items[items.len() - 100];
    near(old.x, 0.45);
    near(old.width, 0.1);
    near(old.y, 0.479);
    near(old.height, 0.002);
    near(color.a, 128. / 255. * 0.01);
}
