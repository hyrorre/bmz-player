use super::*;
use crate::skin::{SKIN_OPTION_BMZ_CHART_TEXT_VISIBLE, test_skin_ops};

fn chart_text_skin() -> SkinContext {
    let document: SkinDocument = serde_json::from_str(
        r#"
            {
                "type": 0,
                "w": 100,
                "h": 100,
                "text": [
                    { "id": "by_value_id", "size": 12, "value": 20100 },
                    { "id": "by_value_name", "size": 12, "value": "bmz_chart_text" },
                    { "id": "by_ref", "size": 12, "ref": 20100 },
                    { "id": "marker", "size": 12, "constantText": "VISIBLE" }
                ],
                "destination": [
                    { "id": "by_value_id", "dst": [{ "x": 0, "y": 0, "w": 60, "h": 12 }] },
                    { "id": "by_value_name", "dst": [{ "x": 0, "y": 20, "w": 60, "h": 12 }] },
                    { "id": "by_ref", "dst": [{ "x": 0, "y": 40, "w": 60, "h": 12 }] },
                    { "id": "marker", "op": [20101], "dst": [{ "x": 0, "y": 60, "w": 60, "h": 12 }] }
                ]
            }
        "#,
    )
    .unwrap();
    SkinContext::from_manifest_and_document(SkinManifest::default(), document, [])
}

fn plan_texts(skin: &SkinContext, snapshot: RenderSnapshot) -> Vec<String> {
    let plan = DrawPlan::from_scene_with_skin(
        &AppSceneSnapshot::Play(snapshot),
        skin,
        &mut crate::skin::DynamicTimerRuntime::default(),
    );
    plan.commands
        .iter()
        .filter_map(|command| match command {
            DrawCommand::Text { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn json_text_reads_chart_text_by_id_name_and_ref() {
    let skin = chart_text_skin();
    let texts = plan_texts(
        &skin,
        RenderSnapshot { chart_text: "Hello World".into(), ..Default::default() },
    );
    assert_eq!(texts, ["Hello World", "Hello World", "Hello World", "VISIBLE"]);

    // The next frame follows the current chart text; nothing is cached from load time.
    let texts = plan_texts(&skin, RenderSnapshot { chart_text: "次".into(), ..Default::default() });
    assert_eq!(texts, ["次", "次", "次", "VISIBLE"]);
}

#[test]
fn play_and_result_draw_the_freq_title_and_effective_bpms() {
    use serde_json::json;

    let fields = [10, 11, 12, 160, 91, 90, 92];
    for skin_type in [0, 7] {
        let document = serde_json::from_value(json!({
            "type": skin_type, "w": 100, "h": 100,
            "text": fields.map(|id| if id < 90 {
                json!({"id": id.to_string(), "ref": id, "size": 12})
            } else {
                json!({"id": id.to_string(), "numberRef": id, "size": 12})
            }),
            "destination": fields.map(|id| json!({
                "id": id.to_string(), "dst": [{"x": 0, "y": 0, "w": 100, "h": 12}]
            }))
        }))
        .unwrap();
        let skin = SkinContext::from_manifest_and_document(SkinManifest::default(), document, []);
        for (freq, rate, title, bpms) in [
            (0, 100, "曲名", ["120", "80", "1000", "150"]),
            (3, 119, "[1.19x] 曲名", ["142", "95", "1190", "178"]),
            (-12, 50, "[0.50x] 曲名", ["60", "40", "500", "75"]),
            (12, 200, "[2.00x] 曲名", ["240", "160", "2000", "300"]),
        ] {
            let input = crate::snapshot::SkinLogicalInputSnapshot {
                freq_semitones: freq,
                ..Default::default()
            };
            let scene = if skin_type == 0 {
                AppSceneSnapshot::Play(RenderSnapshot {
                    title: "曲名".into(),
                    subtitle: "Sub".into(),
                    skin_input: input,
                    now_bpm: 120.0,
                    min_bpm: 80.0,
                    max_bpm: 1000.0,
                    main_bpm: 150.0,
                    playback_rate_percent: Some(rate),
                    ..Default::default()
                })
            } else {
                let AppSceneSnapshot::Result(mut result) = crate::sample::sample_result_scene()
                else {
                    unreachable!()
                };
                result.title = "曲名".into();
                result.subtitle = "Sub".into();
                result.skin_input = input;
                result.initial_bpm = 120.0;
                result.min_bpm = 80.0;
                result.max_bpm = 1000.0;
                result.main_bpm = 150.0;
                AppSceneSnapshot::Result(result)
            };
            let plan = DrawPlan::from_scene_with_skin(&scene, &skin, &mut Default::default());
            let texts: Vec<_> = plan
                .commands
                .iter()
                .filter_map(|cmd| match cmd {
                    DrawCommand::Text { text, .. } => Some(text.as_str()),
                    _ => None,
                })
                .collect();
            assert_eq!(&texts[..3], [title, "Sub", &format!("{title} Sub")]);
            assert_eq!(&texts[3..7], bpms);
        }
    }
}

#[test]
fn chart_text_visible_option_is_false_before_the_first_event_and_for_empty_text() {
    let skin = chart_text_skin();
    assert!(plan_texts(&skin, RenderSnapshot::default()).is_empty());

    let empty = build_play_skin_state(&RenderSnapshot::default(), &skin, 0);
    assert!(!test_skin_ops(&[SKIN_OPTION_BMZ_CHART_TEXT_VISIBLE], &[], &empty));
    let shown = build_play_skin_state(
        &RenderSnapshot { chart_text: " ".into(), ..Default::default() },
        &skin,
        0,
    );
    assert!(test_skin_ops(&[SKIN_OPTION_BMZ_CHART_TEXT_VISIBLE], &[], &shown));
    assert!(!test_skin_ops(&[-SKIN_OPTION_BMZ_CHART_TEXT_VISIBLE], &[], &shown));
}

fn fade_skin() -> SkinContext {
    let document: SkinDocument = serde_json::from_str(
        r#"
            {
                "type": 0,
                "w": 100,
                "h": 100,
                "text": [{ "id": "message", "size": 12, "value": "bmz_chart_text" }],
                "destination": [
                    { "id": "message", "timer": 20102, "loop": 1000, "dst": [
                        { "time": 0, "x": 0, "y": 0, "w": 60, "h": 12, "a": 0 },
                        { "time": 1000, "x": 0, "y": 0, "w": 60, "h": 12, "a": 255 }
                    ] }
                ]
            }
        "#,
    )
    .unwrap();
    SkinContext::from_manifest_and_document(SkinManifest::default(), document, [])
}

fn message_alpha(skin: &SkinContext, elapsed: Option<i32>) -> Option<f32> {
    let plan = DrawPlan::from_scene_with_skin(
        &AppSceneSnapshot::Play(RenderSnapshot {
            chart_text: "FADE".into(),
            chart_text_event_elapsed_ms: elapsed,
            ..Default::default()
        }),
        skin,
        &mut crate::skin::DynamicTimerRuntime::default(),
    );
    plan.commands.iter().find_map(|command| match command {
        DrawCommand::Text { text, style, .. } if text == "FADE" => Some(style.color.a),
        _ => None,
    })
}

#[test]
fn chart_text_event_timer_drives_destination_animation() {
    let skin = fade_skin();
    // OFF before the first event: the timer destination is hidden.
    assert_eq!(message_alpha(&skin, None), None);
    let start = message_alpha(&skin, Some(0)).unwrap();
    let middle = message_alpha(&skin, Some(500)).unwrap();
    let end = message_alpha(&skin, Some(1_000)).unwrap();
    assert!(start < 0.01, "{start}");
    assert!((middle - 0.5).abs() < 0.02, "{middle}");
    assert!(end > 0.99, "{end}");
    assert!(message_alpha(&skin, Some(60_000)).unwrap() > 0.99);

    let state = build_play_skin_state(
        &RenderSnapshot { chart_text_event_elapsed_ms: Some(250), ..Default::default() },
        &skin,
        0,
    );
    assert_eq!(
        crate::skin::lua_main_state_timer(crate::skin::SKIN_TIMER_BMZ_CHART_TEXT_EVENT, &state),
        Some(250)
    );
    let off = build_play_skin_state(&RenderSnapshot::default(), &skin, 0);
    assert_eq!(
        crate::skin::lua_main_state_timer(crate::skin::SKIN_TIMER_BMZ_CHART_TEXT_EVENT, &off),
        None
    );
}

#[test]
fn miss_text_refs_option_and_timer_are_exposed() {
    let document: SkinDocument = serde_json::from_str(
        r#"
            {
                "type": 0, "w": 100, "h": 100,
                "text": [
                    { "id": "shown", "size": 12, "value": "bmz_chart_text" },
                    { "id": "definition", "size": 12, "ref": 20103 },
                    { "id": "flash", "size": 12, "constantText": "FLASH" }
                ],
                "destination": [
                    { "id": "shown", "dst": [{ "x": 0, "y": 0, "w": 60, "h": 12 }] },
                    { "id": "definition", "op": [-20104],
                      "dst": [{ "x": 0, "y": 20, "w": 60, "h": 12 }] },
                    { "id": "flash", "timer": 20105, "op": ["bmz_chart_miss_text_active"],
                      "dst": [{ "x": 0, "y": 40, "w": 60, "h": 12 }] }
                ]
            }
        "#,
    )
    .unwrap();
    let skin = SkinContext::from_manifest_and_document(SkinManifest::default(), document, []);
    let normal = RenderSnapshot {
        chart_text: "Normal".into(),
        chart_miss_text: "MISS!!".into(),
        ..Default::default()
    };
    assert_eq!(plan_texts(&skin, normal.clone()), ["Normal", "MISS!!"]);
    let missed = RenderSnapshot {
        chart_text: "MISS!!".into(),
        chart_miss_text_elapsed_ms: Some(10),
        ..normal
    };
    assert_eq!(plan_texts(&skin, missed.clone()), ["MISS!!", "FLASH"]);
    let state = build_play_skin_state(&missed, &skin, 0);
    assert!(test_skin_ops(&[crate::skin::SKIN_OPTION_BMZ_CHART_MISS_TEXT_ACTIVE], &[], &state));
    assert_eq!(
        crate::skin::lua_main_state_timer(crate::skin::SKIN_TIMER_BMZ_CHART_MISS_TEXT, &state),
        Some(10)
    );
    // Without #TEXT00 nothing extra is drawn.
    assert_eq!(
        plan_texts(&skin, RenderSnapshot { chart_text: "Only".into(), ..Default::default() }),
        ["Only"]
    );
}

fn overlay_texts(skin: &SkinContext, system_message: &str, chart_text: &str) -> Vec<String> {
    plan_texts(
        skin,
        RenderSnapshot {
            chart_text: chart_text.into(),
            chart_text_overlay: true,
            overlay: crate::snapshot::OverlaySnapshot {
                system_message: system_message.to_string(),
                ..Default::default()
            },
            ..Default::default()
        },
    )
}

#[derive(Debug)]
struct ReadFlagRuntime(bool);

impl crate::skin::SkinLuaDrawRuntime for ReadFlagRuntime {
    fn chart_text_read(&self) -> bool {
        self.0
    }

    fn evaluate_draw(
        &self,
        _callback_id: usize,
        _state: &crate::skin::SkinDrawState,
        _enabled_options: &[i32],
        _text_values: &std::collections::BTreeMap<i32, String>,
    ) -> bool {
        true
    }
}

#[test]
fn chart_text_overlay_is_used_only_when_the_skin_does_not_show_chart_text() {
    // The built-in skin draws its own HUD text first; the overlay is the last command.
    let fallback = SkinContext::from_manifest(SkinManifest::default());
    let last = |left: &str, chart: &str| overlay_texts(&fallback, left, chart).pop();
    assert_eq!(last("", "Hello").as_deref(), Some("Hello"));
    assert_eq!(last("SCAN 1 / 2", "Hello").as_deref(), Some("Hello"));
    // Without the app's request the plan never adds chart text by itself.
    assert!(
        !plan_texts(&fallback, RenderSnapshot { chart_text: "Hello".into(), ..Default::default() })
            .contains(&"Hello".to_string())
    );

    let empty: SkinDocument = serde_json::from_str(r#"{ "type": 0 }"#).unwrap();
    let mut lua_skin = SkinContext::from_manifest_and_document(SkinManifest::default(), empty, []);
    assert_eq!(overlay_texts(&lua_skin, "", "Hello"), ["Hello"]);
    // A Lua callback that read 20100 / 20103 makes the skin responsible for the text.
    lua_skin.set_lua_draw_runtime(Some(Arc::new(ReadFlagRuntime(false))));
    assert_eq!(overlay_texts(&lua_skin, "", "Hello"), ["Hello"]);
    lua_skin.set_lua_draw_runtime(Some(Arc::new(ReadFlagRuntime(true))));
    assert!(overlay_texts(&lua_skin, "", "Hello").is_empty());

    // Static ref / value references are enough without running anything.
    assert_eq!(overlay_texts(&chart_text_skin(), "", "Hello")[..3], ["Hello"; 3]);
    assert_eq!(overlay_texts(&chart_text_skin(), "", "Hello").len(), 4);
}

#[test]
fn play_plan_shows_play_notices_and_chart_text_without_other_system_messages() {
    for (message, chart, notice, expected) in [
        ("TABLE 0 / 1", "", "", ""),
        ("TABLE 0 / 1", "Chart text", "", "Chart text"),
        ("", "", "Screenshot saved", "Screenshot saved"),
        ("TABLE 0 / 1", "", "Practice audio error", "Practice audio error"),
        ("", "Chart text", "Measure 5", "Chart text\nMeasure 5"),
    ] {
        let plan = DrawPlan::from_scene(&AppSceneSnapshot::Play(RenderSnapshot {
            chart_text: chart.into(),
            chart_text_overlay: true,
            overlay: crate::snapshot::OverlaySnapshot {
                system_message: message.into(),
                play_notice: notice.into(),
                fps_text: "FPS 144".into(),
                text: "bmz-player".into(),
                ..Default::default()
            },
            ..Default::default()
        }));
        let mut messages = plan.commands.iter().filter_map(|command| match command {
            DrawCommand::Text { origin, text, style, .. }
                if style.layer == TextLayer::OverlayPanel =>
            {
                Some((origin, text, style))
            }
            _ => None,
        });
        if !expected.is_empty() {
            let (origin, text, style) = messages.next().expect("play overlay panel");
            assert_eq!(text, expected);
            assert_eq!(*origin, Point { x: 0.015, y: 0.015 });
            assert_eq!(*style, SYSTEM_MESSAGE_TEXT);
        }
        assert!(messages.next().is_none());
        for label in ["FPS 144", "bmz-player"] {
            assert!(plan.commands.iter().any(|command| matches!(command,
                DrawCommand::Text { text, style, .. }
                    if text == label && style.layer == TextLayer::Overlay)));
        }
    }
}

#[test]
fn room_lines_stay_above_the_messages_on_the_play_screen() {
    let plan = DrawPlan::from_scene(&AppSceneSnapshot::Play(RenderSnapshot {
        overlay: crate::snapshot::OverlaySnapshot {
            play_notice: "notice".into(),
            arena_lines: vec!["first".into(), "second".into()],
            ..Default::default()
        },
        ..Default::default()
    }));
    let tops = ["first", "second", "notice"].map(|expected| {
        plan.commands
            .iter()
            .find_map(|command| match command {
                DrawCommand::Text { origin, text, .. } if text == expected => Some(origin.y),
                _ => None,
            })
            .unwrap_or_else(|| panic!("{expected} is not drawn"))
    });
    assert!(tops[0] < tops[1] && tops[1] < tops[2], "{tops:?}");
}
