use super::detail_options::cursor_of;
use super::*;

use crate::i18n::AppLocale;
use crate::select_detail_options::CATALOG;
use bmz_render::skin::SkinClickTarget;

// First choice of the panel2-style card: 50 px cells stacked from y = 245.
const CHOICE_Y: f32 = 270.0;
const CHOICE_PITCH: f32 = 50.0;

fn skin_path() -> PathBuf {
    let path = test_app_paths().resource_dir.join("skins/mz-select/music_select.luaskin");
    assert!(path.exists(), "initialize the bundled mz-select submodule to run these tests");
    path
}

#[test]
fn mz_folder_distribution_options_draw_lamp_and_score_labels() {
    use bmz_render::plan::{TextOverflow, TextSegmentEnd};
    use bmz_render::skin::SkinGraphDistribution;

    for (mode, expected) in [
        (None, None),
        (Some("OFF"), None),
        (Some("LAMP"), Some(SkinGraphDistribution::CurrentFolderLamp)),
        (Some("SCORE"), Some(SkinGraphDistribution::CurrentFolderScoreRank)),
    ] {
        let options = mode.into_iter().map(|mode| ("フォルダ分布".into(), mode.into())).collect();
        let decoded = decode_beatoraja_skin_with_options(
            &skin_path(),
            SkinKind::Select,
            &options,
            &BTreeMap::new(),
        )
        .unwrap();
        let graphs: Vec<_> = decoded.document.graph.iter().filter_map(|g| g.distribution).collect();
        assert_eq!(graphs, expected.into_iter().collect::<Vec<_>>(), "{mode:?}");

        if !matches!(mode, Some("LAMP" | "SCORE")) {
            continue;
        }
        let score_texture = if mode == Some("SCORE") {
            let source = decoded
                .sources
                .iter()
                .find(|source| source.source_id == "src-default-songlist2-score-rank-colors")
                .unwrap();
            let colors = image::open(&source.path).unwrap().to_rgba8();
            assert_eq!(colors.dimensions(), (9, 1));
            assert_eq!(colors.get_pixel(0, 0).0, [0, 0, 0, 255]);
            assert_ne!(colors.get_pixel(0, 0), colors.get_pixel(1, 0));
            Some(bmz_render::plan::TextureId(source.texture.0))
        } else {
            None
        };
        let version_font = decoded
            .document
            .text
            .iter()
            .find(|text| text.id == "default_version")
            .unwrap()
            .font
            .clone();
        assert!(decoded.fonts.iter().any(|font| {
            font.stored_id == version_font && font.path.ends_with("m_select_system.fnt")
        }));

        let mut renderer = Renderer::default();
        install_decoded_skin(&mut renderer, decoded, bmz_render::skin::default_skin_manifest())
            .unwrap();
        renderer.prepare_scene(AppSceneSnapshot::Select(SelectSnapshot {
            time: TimeUs(3_000_000),
            current_folder_lamp_counts: Some([1, 1, 0, 0, 1, 0, 0, 1, 1, 1, 0]),
            current_folder_score_rank_counts: Some([1, 2, 0, 0, 0, 0, 0, 0, 1]),
            ..Default::default()
        }));
        let commands = &renderer.last_plan().unwrap().commands;
        if let Some(score_texture) = score_texture {
            let segments: Vec<_> = commands
                .iter()
                .filter_map(|command| match command {
                    DrawCommand::Image { texture, uv, .. } if *texture == score_texture => {
                        Some((uv.x * 9.0).round() as u32)
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(segments, [8, 1, 0]);
        }
        let labels: Vec<_> = commands
            .iter()
            .filter_map(|command| match command {
                DrawCommand::Text { text, style, .. } => {
                    let TextOverflow::FitSegment(end) = style.overflow else { return None };
                    assert_eq!(end, TextSegmentEnd::Bottom);
                    assert_eq!(style.font_id.as_deref(), Some(version_font.as_str()));
                    assert_eq!(style.color, bmz_render::plan::Color::rgb(1.0, 1.0, 1.0));
                    Some(text.as_str())
                }
                _ => None,
            })
            .collect();
        if mode == Some("SCORE") {
            assert_eq!(labels, ["AAA", "F"]);
        } else {
            assert_eq!(labels, ["PFC", "FC", "EXH", "EASY", "FAILED", "NO PLAY"]);
        }
    }
}

fn snapshot(locale: AppLocale, cursor: usize) -> SelectSnapshot {
    detail_options::menu_snapshot(locale, cursor)
}

fn renderer() -> Renderer {
    let decoded = detail_options::decode_experimental(&skin_path(), SkinKind::Select).unwrap();
    assert_eq!(decoded.document.bmz_detail_options, 1);
    assert!(decoded.document.bmz_detail_options_close);
    assert!(!decoded.document.destination.iter().any(|entry| matches!(entry,
        DestinationListEntry::Single(d) if d.id == "default_optionpanel_option_panel2"
    )));
    for timer in [21, 23, 31, 33] {
        assert!(
            decoded.document.destination.iter().any(|entry| matches!(entry,
                DestinationListEntry::Single(d) if d.timer == Some(timer)
            )),
            "legacy panel timer {timer} was lost"
        );
    }
    assert!(
        decoded
            .document
            .text
            .iter()
            .filter(|t| t.id.starts_with("mz_detail_"))
            .all(|t| { !t.constant_text.contains(['▼', '●']) && t.value_expr.is_empty() })
    );
    let mut renderer = Renderer::default();
    install_decoded_skin(&mut renderer, decoded, bmz_render::skin::default_skin_manifest())
        .unwrap();
    renderer
}

fn event_at(renderer: &Renderer, s: &SelectSnapshot, x: f32, y: f32) -> Option<i32> {
    renderer.select_skin_click_hit(s, x / 1920.0, y / 1080.0).and_then(|hit| match hit.target {
        SkinClickTarget::Event { event_id, .. } => {
            Some(detail_options::legacy_equivalent_event(event_id))
        }
        _ => None,
    })
}

fn close_panel(s: &mut SelectSnapshot, elapsed_ms: i64) {
    s.detail_options_closing =
        Some(bmz_render::scene::detail_options::DetailOptionsClosingSnapshot {
            panel: s.detail_options.take().unwrap(),
            scroll: s.detail_options_scroll,
        });
    s.detail_options_scroll = 0.0;
    s.option_panel = 0;
    s.option_panel_time = TimeUs(0);
    s.option_panel_off_times[1] = Some(TimeUs(elapsed_ms * 1000));
}

fn switching_panel(from: u8, to: u8, elapsed: i64) -> SelectSnapshot {
    let mut s = snapshot(AppLocale::Ja, cursor_of(104));
    if from == 2 {
        close_panel(&mut s, elapsed);
    } else if to != 2 {
        s.detail_options = None;
    }
    s.option_panel = to;
    s.option_panel_time = TimeUs(elapsed * 1000);
    s.option_panel_off_times[usize::from(from - 1)] = Some(TimeUs(elapsed * 1000));
    s
}

#[test]
fn mz_detail_options_switch_plays_both_exit_and_entrance_and_routes_current_panel_clicks() {
    let mut decoded = detail_options::decode_experimental(&skin_path(), SkinKind::Select).unwrap();
    let panel_texture = |id: &str| {
        let src = &decoded.document.image.iter().find(|image| image.id == id).unwrap().src;
        bmz_render::plan::TextureId(
            decoded.sources.iter().find(|s| &s.source_id == src).unwrap().texture.0,
        )
    };
    let panel1 = panel_texture("default_optionpanel_option_panel1");
    let panel3 = panel_texture("default_optionpanel_option_panel3");
    // A current-panel control must remain clickable while E2 is exiting.
    decoded.document.image.push(
        serde_json::from_value(serde_json::json!({
            "id":"test-current-panel-control","src":-1,"w":1,"h":1,"act":78,"clickable":true
        }))
        .unwrap(),
    );
    decoded.document.destination.push(
        serde_json::from_value(serde_json::json!({
            "id":"test-current-panel-control","op":[23],"dst":[{"x":1200,"y":180,"w":100,"h":60}]
        }))
        .unwrap(),
    );
    let mut renderer = Renderer::default();
    install_decoded_skin(&mut renderer, decoded, bmz_render::skin::default_skin_manifest())
        .unwrap();
    for (from, to) in [(1, 3), (3, 1), (2, 3), (3, 2), (2, 1), (1, 2)] {
        for elapsed in [0, 75, 150, 225, 299, 300] {
            let s = switching_panel(from, to, elapsed);
            renderer.prepare_scene(AppSceneSnapshot::Select(s.clone()));
            let commands = &renderer.last_plan().unwrap().commands;
            let rate = elapsed as f32 / 300.0;
            let ease = 1.0 - (1.0 - rate).powi(2);
            for (panel, entering) in [(from, false), (to, true)] {
                let (actual, expected) = if panel == 2 {
                    let x = commands.iter().find_map(|cmd| match cmd {
                        DrawCommand::Text { text, origin, .. } if text == "LANE COVER" => {
                            Some(origin.x * 1920.0)
                        }
                        _ => None,
                    });
                    if !entering && elapsed == 300 {
                        assert!(x.is_none());
                        continue;
                    }
                    (
                        x,
                        841.0
                            + if entering {
                                (-1920.0 * (1.0 - ease)).round()
                            } else {
                                (-1920.0 * ease).round()
                            },
                    )
                } else {
                    let texture_id = if panel == 1 { panel1 } else { panel3 };
                    let x = commands.iter().find_map(|cmd| match cmd {
                        DrawCommand::Image { texture, rect, .. } if *texture == texture_id => {
                            Some(rect.x * 1920.0)
                        }
                        _ => None,
                    });
                    (
                        x,
                        if entering {
                            -1024.0 * (1.0 - ease)
                        } else {
                            -(if panel == 1 { 1315.0 } else { 1024.0 }) * ease
                        }
                        .round(),
                    )
                };
                assert!(
                    (actual.expect("both panels must be drawn") - expected).abs() < 1.1,
                    "{from}->{to}, panel={panel}, elapsed={elapsed}: {actual:?} vs {expected}"
                );
            }
            if to == 3 {
                assert_eq!(event_at(&renderer, &s, 1250.0, 870.0), Some(78));
            }
            if to != 2 {
                for x in [100.0, 960.0, 1800.0] {
                    assert!(
                        !event_at(&renderer, &s, x, CHOICE_Y)
                            .is_some_and(bmz_render::skin::is_detail_options_event)
                    );
                }
            }
        }
    }
}

#[test]
fn mz_detail_options_exit_keeps_labels_and_scroll_but_blocks_all_clicks() {
    let mut renderer = renderer();
    for locale in [AppLocale::Ja, AppLocale::En] {
        for scroll in [-0.5, 0.0, 0.5] {
            let mut s = snapshot(locale, cursor_of(104));
            s.detail_options_scroll = scroll;
            close_panel(&mut s, 0);
            for elapsed in [0, 75, 150, 225, 299, 300, 500] {
                s.option_panel_off_times[1] = Some(TimeUs(elapsed * 1000));
                renderer.prepare_scene(AppSceneSnapshot::Select(s.clone()));
                let commands = &renderer.last_plan().unwrap().commands;
                let x = commands.iter().find_map(|cmd| match cmd {
                    DrawCommand::Text { text, origin, .. } if text == "LANE COVER" => {
                        Some(origin.x * 1920.0)
                    }
                    _ => None,
                });
                if elapsed < 300 {
                    let rate = elapsed as f32 / 300.0;
                    let offset = (-1920.0 * (1.0 - (1.0 - rate).powi(2))).round();
                    assert!((x.unwrap() - 841.0 - offset - scroll * 274.0).abs() < 1.0);
                } else {
                    assert!(x.is_none(), "expired close snapshot still drawn");
                }
                if elapsed < 300 {
                    let points: Vec<_> = [80.0, 450.0, 960.0, 1840.0]
                        .into_iter()
                        .flat_map(|x| {
                            [60.0, CHOICE_Y, 700.0, 960.0].map(|y| (x / 1920.0, y / 1080.0))
                        })
                        .collect();
                    let hits =
                        detail_options::assert_exit_passes_pointer_input(&renderer, &s, &points);
                    assert!(hits.iter().any(Option::is_some), "select screen under the exit");
                }
            }
            // Switching to another panel preserves the E2 exit alongside its entrance.
            s.option_panel_off_times[1] = Some(TimeUs(100_000));
            for panel in [1, 3] {
                s.option_panel = panel;
                renderer.prepare_scene(AppSceneSnapshot::Select(s.clone()));
                assert!(renderer.last_plan().unwrap().commands.iter().any(|cmd| matches!(cmd,
                    DrawCommand::Text { text, .. } if text == "LANE COVER")));
            }
        }
    }
}

#[test]
fn mz_detail_options_closing_data_requires_explicit_opt_in() {
    let mut s = snapshot(AppLocale::Ja, cursor_of(104));
    close_panel(&mut s, 100);
    let mut decoded = detail_options::decode_experimental(&skin_path(), SkinKind::Select).unwrap();
    decoded.document.bmz_detail_options_close = false;
    let mut renderer = Renderer::default();
    install_decoded_skin(&mut renderer, decoded, bmz_render::skin::default_skin_manifest())
        .unwrap();
    renderer.prepare_scene(AppSceneSnapshot::Select(s));
    assert!(!renderer.last_plan().unwrap().commands.iter().any(|cmd| matches!(cmd,
        DrawCommand::Text { text, .. } if text == "LANE COVER")));
}

#[test]
fn mz_detail_options_reuses_option_artwork_and_version_font() {
    let path = skin_path();
    let root = path.parent().unwrap();
    let original = bmz_render::bitmap_font::load_bitmap_font(
        &root.join("customize/advanced/default_commonparts/font/m_select_system.fnt"),
    )
    .unwrap();
    let choices = bmz_render::bitmap_font::load_bitmap_font(
        &root.join("customize/advanced/default_detailoptions/choices.fnt"),
    )
    .unwrap();
    for (character, glyph) in original.glyphs.iter() {
        assert_eq!(choices.glyphs.get(character), Some(glyph));
    }
    assert_eq!(
        choices.pages[&0].path.canonicalize().unwrap(),
        original.pages[&0].path.canonicalize().unwrap()
    );
    // Keep the exact snapshot strings, including LN MODE parentheses that the
    // version atlas lacks. Only these two glyphs use the existing profile atlas.
    for locale in [AppLocale::Ja, AppLocale::En] {
        let s = snapshot(locale, cursor_of(104));
        for row in s.detail_options.unwrap().items.iter() {
            for choice in row.choices.iter() {
                for c in choice.label.chars() {
                    assert!(choices.glyphs.contains_key(&c), "missing {c} in {}", choice.label);
                }
            }
        }
    }
    // LANE COVER's "&" has no glyph in the version font; mz-select draws it as "/".
    let (amp, slash) = (&choices.glyphs[&'&'], &choices.glyphs[&'/']);
    assert_eq!(
        (amp.x, amp.y, amp.width, amp.height, amp.xoffset, amp.yoffset, amp.xadvance, amp.page),
        (
            slash.x,
            slash.y,
            slash.width,
            slash.height,
            slash.xoffset,
            slash.yoffset,
            slash.xadvance,
            slash.page
        )
    );
    let decoded = detail_options::decode_experimental(&path, SkinKind::Select).unwrap();
    for (id, width, height) in [("mz_detail_button", 246, 50), ("mz_detail_cursor", 246, 50)] {
        assert!(
            decoded
                .document
                .image
                .iter()
                .any(|i| i.id == id && i.src == "mz_detail_art" && (i.w, i.h) == (width, height)),
            "{id}"
        );
    }
    assert!(
        decoded
            .document
            .text
            .iter()
            .any(|text| text.id == "mz_detail_choice" && text.font == "select:mz_detail_choices")
    );
    assert!(
        !decoded
            .document
            .text
            .iter()
            .any(|t| t.id.starts_with("mz_detail_") && (19306..=19309).contains(&t.ref_id))
    );
}

#[test]
fn mz_detail_options_entrance_uses_legacy_easing_and_moving_hit_regions() {
    let mut renderer = renderer();
    let mut s = snapshot(AppLocale::Ja, cursor_of(104));
    for elapsed in [0, 75, 150, 225, 300, 500] {
        s.option_panel_time = TimeUs(elapsed * 1000);
        renderer.prepare_scene(AppSceneSnapshot::Select(s.clone()));
        let rate = (elapsed as f32 / 300.0).min(1.0);
        let offset = (-1920.0 * (1.0 - rate).powi(2)).round();
        let commands = &renderer.last_plan().unwrap().commands;
        let x = commands
            .iter()
            .find_map(|cmd| match cmd {
                DrawCommand::Text { text, origin, .. } if text == "LANE COVER" => {
                    Some(origin.x * 1920.0)
                }
                _ => None,
            })
            .unwrap();
        // Center alignment stores the left edge of the 238 px text box.
        assert!((x - 841.0 - offset).abs() < 1.0, "elapsed={elapsed}, x={x}, offset={offset}");
        for slot in 0..7 {
            let x = 138.0 + slot as f32 * 274.0 + offset;
            if (0.0..1920.0).contains(&x) {
                // Number rows have no choice cell; their value box selects the column.
                let number = matches!(
                    s.detail_options.as_ref().unwrap().row(slot as usize).unwrap().kind,
                    bmz_render::scene::detail_options::DetailValueKind::Number { .. }
                );
                let expected = if number { 19310 + slot } else { 19500 + slot * 64 };
                assert_eq!(event_at(&renderer, &s, x, CHOICE_Y), Some(expected));
            }
        }
        // No right overscan column flashes into view while the panel enters.
        if elapsed < 300 {
            assert_eq!(event_at(&renderer, &s, 1900.0, CHOICE_Y), None);
        }
        assert_eq!(event_at(&renderer, &s, 960.0, 60.0), None);
        assert_eq!(event_at(&renderer, &s, 960.0, 960.0), None);
        if elapsed >= 300 {
            assert!(commands.iter().any(|cmd| matches!(cmd, DrawCommand::Rect { rect, color }
                if rect.width == 1.0 && rect.height == 1.0 && color.a > 0.0 && color.a < 1.0)));
        }
    }
}

#[test]
fn mz_detail_options_all_items_choices_and_animated_clicks() {
    let mut renderer = renderer();
    for locale in [AppLocale::Ja, AppLocale::En] {
        for cursor in 0..CATALOG.len() {
            let mut s = snapshot(locale, cursor);
            for scroll in [-1.0, -0.5, 0.0, 0.5, 1.0] {
                s.detail_options_scroll = scroll;
                renderer.prepare_scene(AppSceneSnapshot::Select(s.clone()));
                let panel = s.detail_options.as_ref().unwrap();
                let commands = &renderer.last_plan().unwrap().commands;
                let has_text = |label: &str| {
                    commands.iter().any(|cmd| {
                        matches!(cmd,
                    DrawCommand::Text { text, .. } if text == label)
                    })
                };
                assert!(!has_text(&panel.title));
                assert!(!has_text(&panel.guide));
                assert!(has_text(&panel.selected().unwrap().description));
                assert!(!has_text("▼") && !has_text("●"));
                for slot in 0..9 {
                    let row = panel.row(slot).unwrap();
                    let column = bmz_render::scene::detail_options::detail_options_column(slot);
                    let x = 138.0 + (column as f32 + scroll) * 274.0;
                    if !(0.0..1920.0).contains(&x) {
                        continue;
                    }
                    assert!(has_text(&row.label), "missing item {}", row.item_id);
                    assert_eq!(event_at(&renderer, &s, x, 220.0), Some(19310 + slot as i32));
                    for (index, choice) in row.choices.iter().enumerate() {
                        assert!(has_text(&choice.label));
                        assert_eq!(
                            event_at(&renderer, &s, x, CHOICE_Y + index as f32 * CHOICE_PITCH),
                            Some(19500 + slot as i32 * 64 + index as i32 * 4)
                        );
                    }
                }
                // Transparent space still consumes clicks; no navigation buttons remain.
                assert_eq!(event_at(&renderer, &s, 1474.0, 958.0), None);
                assert!(renderer.select_skin_slider_hit(&s, 0.5, 0.3).is_none());
                assert_eq!(event_at(&renderer, &s, 960.0, 30.0), None);
            }
        }
    }
    for option_panel in [0, 1, 3] {
        let s = SelectSnapshot {
            option_panel,
            time: TimeUs(2_000_000),
            option_panel_time: TimeUs(500_000),
            option_panel_off_times: [None, Some(TimeUs(100_000)), None, None, None, None],
            ..Default::default()
        };
        renderer.prepare_scene(AppSceneSnapshot::Select(s.clone()));
        assert!(!renderer.last_plan().unwrap().commands.iter().any(|cmd| matches!(cmd,
            DrawCommand::Text { text, .. } if text.contains("DETAIL OPTIONS"))));
        assert!(
            !event_at(&renderer, &s, 1474.0, 958.0)
                .is_some_and(bmz_render::skin::is_detail_options_event)
        );
    }
}

#[test]
fn mz_detail_options_number_values_use_an_unselected_button() {
    let decoded = detail_options::decode_experimental(&skin_path(), SkinKind::Select).unwrap();
    detail_options::assert_number_values_unselected(
        decoded,
        "mz_detail_art",
        (0.0, 1156.0, 246.0, 1206.0),
    );
}

#[test]
fn mz_detail_options_frames_follow_row_categories() {
    // Source x of each option card: panel2 blue for LANE / HI-SPEED and JUDGE;
    // panel3 green GAUGE, orange LONG NOTE, red BGA and pink ASSIST / MODIFIER.
    let rim_x = |category| match category {
        1 | 7 => 0.0,
        2 => 260.0,
        4 => 520.0,
        6 => 780.0,
        5 => 1040.0,
        _ => panic!("unexpected category {category}"),
    };
    let mut cases: Vec<_> = [104, 201, 601, 501]
        .map(|id| (id, snapshot(AppLocale::Ja, cursor_of(id))))
        .into_iter()
        .collect();
    // The exit starts from the settled columns with the rows it froze.
    let mut closing = snapshot(AppLocale::Ja, cursor_of(601));
    close_panel(&mut closing, 0);
    cases.push((0, closing));
    detail_options::assert_frames_follow_categories(&mut renderer(), cases, (258.0, 550.0), rim_x);
}

#[test]
fn mz_detail_options_small_catalogue_inactive_locked_and_external_values() {
    let mut renderer = renderer();
    for count in [0, 1, 3, 6] {
        let mut s = snapshot(AppLocale::Ja, cursor_of(104));
        let panel = std::sync::Arc::make_mut(s.detail_options.as_mut().unwrap());
        panel.items = panel.items[..count].to_vec().into();
        renderer.prepare_scene(AppSceneSnapshot::Select(s.clone()));
        for slot in 0..9 {
            let column = bmz_render::scene::detail_options::detail_options_column(slot);
            let x = 138.0 + column as f32 * 274.0;
            let valid = s.detail_options.as_ref().unwrap().row(slot).is_some();
            assert_eq!(event_at(&renderer, &s, x, 220.0), valid.then_some(19310 + slot as i32));
        }
    }
    let mut s = snapshot(AppLocale::Ja, cursor_of(304));
    let panel = std::sync::Arc::make_mut(s.detail_options.as_mut().unwrap());
    let row = &mut std::sync::Arc::make_mut(&mut panel.items)[cursor_of(304)];
    row.value = 2;
    row.value_index = -1;
    row.value_label = "ADD".into();
    row.editable = false;
    row.effective = false;
    row.status = "[編集不可]".into();
    row.reason = "テスト用の編集不可理由".into();
    renderer.prepare_scene(AppSceneSnapshot::Select(s.clone()));
    for label in ["ADD", "[編集不可]", "テスト用の編集不可理由"] {
        assert!(renderer.last_plan().unwrap().commands.iter().any(|cmd| matches!(cmd,
            DrawCommand::Text { text, .. } if text == label)));
    }
    // A disabled value cannot fire its choice event, but its column stays selectable.
    assert_eq!(event_at(&renderer, &s, 960.0, CHOICE_Y), Some(19313));
    let s = snapshot(AppLocale::Ja, cursor_of(201));
    assert!(!s.detail_options.as_ref().unwrap().selected().unwrap().effective);
    assert_eq!(event_at(&renderer, &s, 960.0, CHOICE_Y), Some(19692));
}

#[test]
fn mz_detail_options_capability_requires_a_successfully_loaded_part() {
    let source = skin_path().parent().unwrap().to_path_buf();
    for version in [3, 4] {
        for state in [
            "loaded",
            "experimental-off",
            "disabled",
            "missing",
            "failed",
            "non-bmz",
            "old-menu-api",
            "v1",
            "mixed",
            "mixed-reversed",
        ] {
            let mixed = matches!(state, "mixed" | "mixed-reversed");
            let root = unique_test_dir("bmz-mz-detail-fallback");
            let advanced = root.join("customize/advanced");
            let legacy = format!("default_optionpanel{version}");
            std::fs::create_dir_all(advanced.join(&legacy)).unwrap();
            std::fs::create_dir_all(advanced.join("default_detailoptions")).unwrap();
            std::fs::create_dir_all(root.join("system")).unwrap();
            std::fs::copy(source.join("load.lua"), root.join("load.lua")).unwrap();
            std::fs::copy(
                source.join(format!("customize/advanced/{legacy}/parts.lua")),
                advanced.join(&legacy).join("parts.lua"),
            )
            .unwrap();
            std::fs::write(root.join("system/sound.lua"), "return {}").unwrap();
            if state != "missing" {
                std::fs::copy(
                    source.join("customize/advanced/default_detailoptions/parts.lua"),
                    advanced.join("default_detailoptions/parts.lua"),
                )
                .unwrap();
            }
            if state == "failed" {
                std::fs::write(
                    advanced.join("default_detailoptions/parts.lua"),
                    "return {load = function() error('test load failure') end}",
                )
                .unwrap();
            }
            if state == "v1" || mixed {
                std::fs::write(
                    advanced.join("default_detailoptions/v1.lua"),
                    detail_options::v1_detail_part("mz_detail"),
                )
                .unwrap();
            }
            let enable = if state == "disabled" {
                format!("{legacy}/parts.lua\n")
            } else if state == "v1" {
                format!("{legacy}/parts.lua\ndefault_detailoptions/v1.lua\n")
            } else if state == "mixed" {
                format!(
                    "{legacy}/parts.lua\ndefault_detailoptions/v1.lua\ndefault_detailoptions/parts.lua\n"
                )
            } else if state == "mixed-reversed" {
                format!(
                    "{legacy}/parts.lua\ndefault_detailoptions/parts.lua\ndefault_detailoptions/v1.lua\n"
                )
            } else {
                format!("{legacy}/parts.lua\ndefault_detailoptions/parts.lua\n")
            };
            std::fs::write(advanced.join("enable.txt"), enable).unwrap();
            std::fs::write(
                root.join("music_select.luaskin"),
                format!(
                    "{} return require('load').load_parts()",
                    if state == "non-bmz" { "bmz = nil;" } else { "" }
                ),
            )
            .unwrap();
            let mut loaded = bmz_skin::load_lua_skin(
                &root.join("music_select.luaskin"),
                bmz_skin::SkinKind::Select,
                &BTreeMap::from([
                    ("bmz_detail_menu".into(), "1".into()),
                    (
                        "bmz_detail_menu_templates".into(),
                        if state == "old-menu-api" { "0" } else { "1" }.into(),
                    ),
                    (
                        "bmz_detail_options".into(),
                        if state == "experimental-off" { "0" } else { "1" }.into(),
                    ),
                ]),
                &BTreeMap::new(),
            )
            .unwrap();
            assert!(
                super::super::decode::detail_menu::prepare(
                    &mut loaded.document,
                    &root.join("music_select.luaskin"),
                    state != "experimental-off",
                    None,
                )
                .is_none()
            );
            let active = matches!(state, "loaded" | "v1") || mixed;
            assert_eq!(loaded.document.uses_detail_options(), active, "{version}: {state}");
            assert_eq!(loaded.document.bmz_detail_options, u32::from(active), "{version}: {state}");
            assert_eq!(loaded.document.bmz_detail_options_close, active, "{version}: {state}");
            assert_eq!(loaded.document.detail_menu_layout.is_some(), state == "loaded" || mixed);
            assert_eq!(
                loaded.document.source.iter().any(|source| source.id == "test-v1-only-source"),
                state == "v1"
            );
            if mixed {
                detail_options::assert_mixed_detail_part_definitions(
                    &loaded.document,
                    "mz_detail",
                    21,
                );
            }
            assert_eq!(
                loaded.document.destination.iter().any(|entry| matches!(entry,
                    DestinationListEntry::Single(dst) if dst.id == "test-v1-detail")),
                state == "v1",
                "{version}: {state}"
            );
            for timer in [22, 32] {
                assert_eq!(
                    loaded.document.destination.iter().any(|entry| matches!(entry,
                        DestinationListEntry::Single(d) if d.timer == Some(timer) && d.bmz_legacy_assist
                    )),
                    !active,
                    "{version}: {state}, timer {timer}"
                );
            }
            for timer in [21, 23, 31, 33] {
                assert!(
                    loaded.document.destination.iter().any(|entry| matches!(entry,
                        DestinationListEntry::Single(d) if d.timer == Some(timer)
                    )),
                    "{version}: {state}, timer {timer}"
                );
            }
        }
    }
}

#[test]
#[ignore = "requires a GPU adapter; writes mz-select preview PNGs to a temporary directory"]
fn mz_detail_options_gpu_previews() {
    let output = unique_test_dir("bmz-mz-detail-options-preview");
    std::fs::create_dir_all(&output).unwrap();
    for (width, height) in [(1920, 1080), (1280, 720), (960, 540), (1024, 768), (2560, 1080)] {
        let mut renderer = renderer();
        renderer.set_default_font_search_paths(vec![test_app_paths().resource_dir.join("fonts")]);
        renderer.attach_offscreen(bmz_render::renderer::SurfaceSize { width, height }).unwrap();
        for (locale, cursor, scroll, elapsed) in [
            (AppLocale::Ja, cursor_of(104), 0.0, 500),
            (AppLocale::En, cursor_of(303), 0.0, 500),
            (AppLocale::Ja, cursor_of(201), 0.0, 500),
            (AppLocale::Ja, cursor_of(304), 0.0, 500),
            (AppLocale::Ja, cursor_of(702), 0.0, 500),
            (AppLocale::En, cursor_of(702), 0.0, 500),
            (AppLocale::En, cursor_of(501), -0.5, 500),
            (AppLocale::Ja, cursor_of(104), 0.5, 500),
            (AppLocale::Ja, cursor_of(104), 0.0, 0),
            (AppLocale::Ja, cursor_of(104), 0.0, 75),
            (AppLocale::Ja, cursor_of(104), 0.0, 150),
            (AppLocale::Ja, cursor_of(104), 0.0, 225),
            (AppLocale::Ja, cursor_of(104), 0.0, -1),
            (AppLocale::Ja, cursor_of(104), 0.0, -76),
            (AppLocale::En, cursor_of(303), 0.0, -151),
            (AppLocale::Ja, cursor_of(104), 0.5, -226),
            (AppLocale::Ja, cursor_of(104), 0.0, -301),
        ] {
            let mut s = snapshot(locale, cursor);
            s.detail_options_scroll = scroll;
            s.option_panel_time = TimeUs(elapsed * 1000);
            if elapsed < 0 {
                close_panel(&mut s, -elapsed - 1);
            }
            s.player_name = "BMZ Player".into();
            s.selected_title = "Sample song".into();
            s.current_folder = "Sample folder".into();
            s.rows = (0..12)
                .map(|index| SelectRowSnapshot {
                    index,
                    title: format!("Sample song {:02}", index + 1),
                    play_level: "10".into(),
                    difficulty_name: "ANOTHER".into(),
                    ..Default::default()
                })
                .collect();
            s.chart_count = s.rows.len() as u32;
            renderer.render_scene(AppSceneSnapshot::Select(s)).unwrap();
            let image =
                image::RgbaImage::from_raw(width, height, renderer.read_offscreen_rgba().unwrap())
                    .unwrap();
            if width == 2560 {
                for x in [160, 2400] {
                    assert_eq!(
                        image.get_pixel(x, 400).0,
                        [0, 0, 0, 255],
                        "overscan leaked into the pillarbox"
                    );
                }
            }
            image
                .save(output.join(format!(
                    "mz-{}-{cursor}-{scroll}-{elapsed}-{width}x{height}.png",
                    locale.code()
                )))
                .unwrap();
        }
    }
    println!("mz-select DETAIL OPTIONS previews: {}", output.display());
}

#[test]
#[ignore = "requires a GPU adapter; writes panel transition PNGs to a temporary directory"]
fn mz_detail_options_switch_gpu_previews() {
    let output = unique_test_dir("bmz-mz-detail-options-switch");
    std::fs::create_dir_all(&output).unwrap();
    for (width, height) in [(1920, 1080), (1280, 720)] {
        let mut renderer = renderer();
        renderer.set_default_font_search_paths(vec![test_app_paths().resource_dir.join("fonts")]);
        renderer.attach_offscreen(bmz_render::renderer::SurfaceSize { width, height }).unwrap();
        for (from, to) in [(2, 1), (1, 2)] {
            for elapsed in [0, 75, 150, 225, 300] {
                let mut s = switching_panel(from, to, elapsed);
                s.player_name = "BMZ Player".into();
                s.selected_title = "Sample song".into();
                s.rows =
                    vec![SelectRowSnapshot { title: "Sample song".into(), ..Default::default() }];
                s.chart_count = 1;
                renderer.render_scene(AppSceneSnapshot::Select(s)).unwrap();
                image::RgbaImage::from_raw(width, height, renderer.read_offscreen_rgba().unwrap())
                    .unwrap()
                    .save(
                        output.join(format!(
                            "mz-switch-{from}-to-{to}-{elapsed}-{width}x{height}.png"
                        )),
                    )
                    .unwrap();
            }
        }
    }
    println!("mz-select panel switch previews: {}", output.display());
}
