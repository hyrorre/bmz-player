use super::*;

#[test]
fn qwilight_combo_cache_tracks_reverse_frames_and_enlargement_across_cycles() {
    for (count, cycle, enlarge) in [(1, 17, 4), (3, 50, 0), (3, 50, 4), (3, 0, 4)] {
        let build = || {
            let document: SkinDocument = serde_json::from_value(serde_json::json!({
                "w":100,"h":100,
                "value":[{"id":"band","src":"digits","w":-1,"h":-1,"divx":10,
                    "divy":count,"digit":5,"ref":104,"align":2,"timer":46,"cycle":cycle,
                    "qwilightAnimation":{"mode":"reverse","count":count,"fps":60,
                        "enlarge":enlarge,"looping":100}}],
                "destination":[{"id":"band","dst":[{"x":25,"y":50,"w":10,"h":20}]}]
            }))
            .unwrap();
            SkinContext::from_manifest_and_document(
                default_skin_manifest(),
                document,
                mock_source("digits", 100.0, count as f32 * 20.0).into_values(),
            )
        };
        let context = build();
        let render = |cx: &SkinContext, judge_ms, hold_ms| {
            let mut state = SkinDrawState { combo: 1, ..Default::default() };
            state.judge_ms[0] = Some(judge_ms);
            state.hold_ms[0] = hold_ms;
            cx.begin_frame();
            let (back, front, failed) = cx.static_document_play_items_split_for_state_and_text(
                &state,
                &SkinTextState::default(),
                &[],
                &[],
                &Default::default(),
            );
            let mut items = back.iter().chain(&front).chain(&failed);
            let Some(SkinRenderItem::Image { rect, uv, .. }) = items.next() else {
                panic!("expected combo digit")
            };
            assert!(items.next().is_none());
            (*rect, *uv)
        };
        // A completed one-shot and a restarted one share the same cycle remainder.
        for (judge, hold) in [
            (0, None),
            (cycle, None),
            (100, None),
            (0, None),
            (8, None),
            (17, None),
            (200, Some(50)),
            (200, Some(100)),
            (200, Some(150)),
            (200, Some(200)),
        ] {
            assert_eq!(
                render(&context, judge, hold),
                render(&build(), judge, hold),
                "count={count} cycle={cycle} enlarge={enlarge} judge={judge} hold={hold:?}",
            );
        }
    }
}

#[test]
fn lr2_number_cache_matches_source_frame_boundaries_for_all_glyph_layouts() {
    for (divx, divy) in [(10, 1), (11, 1), (6, 4), (4, 6), (24, 1), (10, 3), (11, 2), (6, 8)] {
        let document: SkinDocument = serde_json::from_value(serde_json::json!({
            "w":100,"h":100,
            "value":[{"id":"n","src":"digits","w":120,"h":80,
                "divx":divx,"divy":divy,"digit":5,"cycle":100,"lr2Number":true}]
        }))
        .unwrap();
        let sources = HashMap::from([(
            "digits".into(),
            SkinDocumentTexture {
                source_id: "digits".into(),
                texture: SkinTextureId(1),
                source_size: SkinImageSize { width: 120.0, height: 80.0 },
            },
        )]);
        let mut cache = NumberRenderCache::default();
        let frame = ResolvedSkinFrame { x: 10, y: 20, w: 5, h: 10, ..Default::default() };
        for elapsed in [0, 1, 24, 25, 33, 34, 49, 50, 66, 67, 99, 100, -1, i32::MAX] {
            for number in [0, 123, -123, i64::from(i32::MIN), 456] {
                let actual = cache.render(
                    &document,
                    0,
                    "n",
                    number,
                    frame,
                    elapsed,
                    &sources,
                    false,
                    SignedNumberRender::Unsigned,
                );
                let expected = document.value_number_render_items(
                    "n",
                    number,
                    ResolvedSkinFrame::default(),
                    frame,
                    elapsed,
                    &sources,
                    false,
                    None,
                    SignedNumberRender::Unsigned,
                );
                assert_eq!(
                    actual, expected,
                    "grid={divx}x{divy}, elapsed={elapsed}, value={number}"
                );
            }
        }
    }
}

#[test]
fn number_cache_matches_uncached_digits_for_animation_style_sources_and_sentinels() {
    for cycle in [0, 100] {
        let document: SkinDocument = serde_json::from_value(serde_json::json!({
            "w": 1920, "h": 1080,
            "value": [{"id":"n", "src":"digits", "w":-1, "h":-1,
                "divx":12, "divy":4, "digit":6, "zeropadding":1, "cycle":cycle,
                "space":2, "align":2}]
        }))
        .unwrap();
        let mut cache = NumberRenderCache::default();
        let source = SkinDocumentTexture {
            source_id: "digits".into(),
            texture: SkinTextureId(7),
            source_size: SkinImageSize { width: 120.0, height: 40.0 },
        };
        let mut sources = HashMap::from([("digits".into(), source)]);
        let original_frame =
            ResolvedSkinFrame { x: 100, y: 200, w: 20, h: 30, ..Default::default() };
        let mut frame = original_frame;
        for step in 0..12 {
            match step {
                2 => frame.x += 5,
                3 => {
                    frame.r = 96;
                    frame.a = 128;
                }
                4 => {
                    frame.w = 24;
                    frame.h = 32;
                    frame.y = 150;
                }
                5 => sources.get_mut("digits").unwrap().texture = SkinTextureId(8),
                6 => {
                    sources.get_mut("digits").unwrap().source_size =
                        SkinImageSize { width: 240.0, height: 80.0 }
                }
                7 => frame = original_frame,
                8 => frame.angle = 90,
                10 => frame.lr2_style = Some(SkinLr2FrameStyle { blend: 2, filter: 1, center: 5 }),
                11 => frame.lr2_style.as_mut().unwrap().filter = 0,
                _ => {}
            }
            let linear_filter = step == 9 || step == 11;
            for elapsed in [0, 0, 25, 50, 99, 100, -1] {
                for number in [12, 12, 0, -123, i64::from(i32::MIN), i64::from(i32::MAX), 12] {
                    for signed in [
                        SignedNumberRender::Unsigned,
                        SignedNumberRender::Signed(SignedNumberRowOrder::PositiveFirst),
                    ] {
                        let expected = document.value_number_render_items(
                            "n",
                            number,
                            ResolvedSkinFrame::default(),
                            frame,
                            elapsed,
                            &sources,
                            linear_filter,
                            None,
                            signed,
                        );
                        // Repeated calls exercise both rebuilding and reuse.
                        for _ in 0..2 {
                            let actual = cache.render(
                                &document,
                                5,
                                "n",
                                number,
                                frame,
                                elapsed,
                                &sources,
                                linear_filter,
                                signed,
                            );
                            for item in &actual {
                                assert!(matches!(
                                    item,
                                    SkinRenderItem::Image { sampling: actual, .. }
                                        | SkinRenderItem::RotatedImage { sampling: actual, .. }
                                        if *actual == matches!(step, 9 | 10).into()
                                ));
                            }
                            assert_eq!(
                                actual, expected,
                                "cycle={cycle} step={step} elapsed={elapsed} number={number} signed={signed:?}"
                            );
                        }
                    }
                }
            }
        }
        let source = sources.remove("digits").unwrap();
        assert!(
            cache
                .render(
                    &document,
                    5,
                    "n",
                    12,
                    frame,
                    0,
                    &sources,
                    false,
                    SignedNumberRender::Unsigned
                )
                .is_empty()
        );
        sources.insert("digits".into(), source);
        assert_eq!(
            cache.render(
                &document,
                5,
                "n",
                12,
                frame,
                0,
                &sources,
                false,
                SignedNumberRender::Unsigned
            ),
            document.value_number_render_items(
                "n",
                12,
                ResolvedSkinFrame::default(),
                frame,
                0,
                &sources,
                false,
                None,
                SignedNumberRender::Unsigned
            )
        );
    }
}
