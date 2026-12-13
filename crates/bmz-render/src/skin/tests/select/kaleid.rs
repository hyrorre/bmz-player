use super::*;
use crate::scene::SelectSameFolderDifficulty;

#[test]
fn arbitrary_songlist_text_id_uses_the_row_label_unless_bound() {
    let state =
        SkinTextState { bar_text: "曲名 [HYPER]", player_name: "player", ..Default::default() };
    for (def, expected) in [
        (r#"{"id":"bt_song"}"#, "曲名 [HYPER]"),
        (r#"{"id":"other","ref":2}"#, "player"),
        (r#"{"id":"bt_folder","constantText":"fixed"}"#, "fixed"),
    ] {
        let text = serde_json::from_str(def).unwrap();
        assert_eq!(skin_state_text_with_draw_state(&text, None, &state), expected);
    }
    let text = serde_json::from_str(r#"{"id":"bt_song"}"#).unwrap();
    assert_eq!(skin_state_text_with_draw_state(&text, None, &SkinTextState::default()), "");
}

#[test]
fn owned_filter_reads_same_folder_charts_without_redefining_ordinary_skin_options() {
    let document: SkinDocument =
        serde_json::from_str(r#"{"type":5,"keysfilter":"owned"}"#).unwrap();
    let snapshot = SelectSnapshot {
        select_mode: "7K".into(),
        rows: vec![SelectRowSnapshot {
            kind: SelectRowKind::Song,
            in_library: true,
            play_level: "7".into(),
            same_folder_difficulties: Some([
                Default::default(),
                SelectSameFolderDifficulty { charts: 2, level: Some(7), clear_index: 7 },
                SelectSameFolderDifficulty { charts: 1, level: Some(11), clear_index: 2 },
                SelectSameFolderDifficulty { charts: 1, level: Some(12), clear_index: 9 },
                Default::default(),
            ]),
            ..Default::default()
        }],
        ..Default::default()
    };
    let (state, _) = document.select_draw_state(&snapshot, None);
    assert!(test_skin_op(2330, &[], &state));
    let returning = SelectSnapshot { first_select: false, ..snapshot.clone() };
    assert!(!test_skin_op(2330, &[], &document.select_draw_state(&returning, None).0));
    for op in [500, 506, 507, 512, 516, 536, 547, 555] {
        assert!(test_skin_op(op, &[], &state), "op {op}");
    }
    for op in [501, 505, 511, 517, 520, 534, 542, 557] {
        assert!(!test_skin_op(op, &[], &state), "op {op}");
    }
    assert_eq!(skin_state_number(45, &state), None);
    assert_eq!(skin_state_number(47, &state), Some(11));
    let ordinary: SkinDocument = serde_json::from_str(r#"{"type":5}"#).unwrap();
    let (normal, _) = ordinary.select_draw_state(&snapshot, None);
    assert!(!test_skin_op(506, &[], &normal));
    assert!(test_skin_op(505, &[505], &normal));
    assert_eq!(skin_state_number(47, &normal), Some(7));
}

#[test]
fn owned_filter_reports_the_skin_option_order_and_actual_toggles() {
    let document: SkinDocument =
        serde_json::from_str(r#"{"type":5,"keysfilter":"owned"}"#).unwrap();
    let snapshot = SelectSnapshot {
        select_mode: "6K".into(),
        select_sort: "BPM".into(),
        target: "RANK_AAA".into(),
        bga_expanded: true,
        assist_flags: [true, false, true, true, false, true, false],
        lanecover_enabled: true,
        lift_enabled: true,
        hidden_enabled: false,
        skin_attempt: SkinAttemptState { ghost_display: 2, ..Default::default() },
        ..Default::default()
    };
    let (state, _) = document.select_draw_state(&snapshot, None);
    for (id, value) in [
        (12, 2),
        (71, 2),
        (73, 1),
        (77, 9),
        (301, 1),
        (302, 0),
        (303, 1),
        (304, 1),
        (305, 0),
        (306, 1),
        (307, 0),
        (330, 1),
        (331, 1),
        (332, 0),
    ] {
        assert_eq!(skin_state_event_index(id, &state), value, "event {id}");
    }
    let text = SkinTextState {
        select_mode: select_mode_label(&snapshot.select_mode),
        ..Default::default()
    };
    assert_eq!(lua_main_state_text_values(&state, &text).get(&60).unwrap(), "6KEYS");
    assert!(test_skin_op(36, &[], &state));
    assert!(!test_skin_op(34, &[], &state));
}

#[test]
fn kaleid_cursor_follows_mouse_above_other_images_and_is_not_statically_cached() {
    let doc: SkinDocument = serde_json::from_str(
        r#"{
        "type":5,"w":100,"h":100,
        "image":[{"id":"pointer","src":1,"mouseCursor":true,"w":10,"h":10},
                 {"id":"bg","src":1,"w":100,"h":100}],
        "destination":[{"id":"pointer","dst":[{"x":-2,"y":-8,"w":10,"h":10}]},
                       {"id":"bg","dst":[{"x":0,"y":0,"w":100,"h":100}]}]
    }"#,
    )
    .unwrap();
    let sources = mock_source("1", 100.0, 100.0);
    let context = SkinContext::from_manifest_and_document(
        SkinManifest::default(),
        doc.clone(),
        sources.values().cloned(),
    );
    let mut snapshot = SelectSnapshot::default();
    assert_eq!(context.select_document_items(&snapshot).len(), 1);
    assert!(!context.select_cursor_drawn());
    for (x, y) in [(0.25, 0.5), (0.8, 0.9)] {
        snapshot.mouse_position = Some((x, y));
        let items = context.select_document_items(&snapshot);
        assert!(context.select_cursor_drawn());
        let [_, SkinRenderItem::Image { rect, .. }] = items.as_slice() else { panic!() };
        assert!(approx_eq(rect.x, x - 0.02) && approx_eq(rect.y, y - 0.02));
        let (state, _) = doc.select_draw_state(&snapshot, None);
        let result_items = doc.static_image_render_items(&sources, &state);
        assert_eq!(items, result_items);
    }
    snapshot.skin_cursor_hidden = true;
    assert_eq!(context.select_document_items(&snapshot).len(), 1);
    assert!(!context.select_cursor_drawn());
    assert!(doc.select_draw_state(&snapshot, None).0.mouse_x.is_some());
}
