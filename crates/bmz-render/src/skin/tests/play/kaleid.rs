use super::*;

fn image_x(item: &SkinRenderItem) -> f32 {
    let SkinRenderItem::Image { rect, .. } = item else { panic!("expected an image") };
    rect.x
}

#[test]
fn fixed_gap_is_left_aligned_to_the_shifted_judgment_for_every_digit_count() {
    let mut doc: SkinDocument = serde_json::from_str(
        r#"{
        "type":0,"w":1920,"h":1080,
        "image":[{"id":"pg","src":1,"w":246,"h":60}],
        "value":[{"id":"num","src":1,"w":450,"h":60,"divx":10,"digit":5,"space":-6}],
        "judge":[{"id":"judge","shift":true,
           "images":[{"id":"pg","dst":[{"x":500,"y":200,"w":246,"h":60},{"time":500}]}],
           "numbers":[{"id":"num","fixedGap":true,"dst":[{"x":240,"w":45,"h":60},{"time":500}]}]}]
    }"#,
    )
    .unwrap();
    let sources = mock_source("1", 500.0, 128.0);
    for shift in [true, false] {
        doc.judge[0].shift = shift;
        for (i, combo) in [1, 12, 123, 1234, 12345].into_iter().enumerate() {
            let items = doc.judge_render_items("PGREAT", combo, 50, &sources).unwrap();
            assert_eq!(items.len(), i + 2);
            let x = (image_x(&items[0]) * 1920.0).round() as i32;
            assert_eq!(x, 500 - if shift { 39 * (i as i32 + 1) / 2 } else { 0 });
            for (digit, item) in items.iter().skip(1).enumerate() {
                assert_eq!((image_x(item) * 1920.0).round() as i32 - x, 240 + 39 * digit as i32);
            }
        }
    }
}

#[test]
fn cn_and_pressed_cap_sprites_are_selected_per_note_and_fall_back_to_ln() {
    use LongBodyState::{HcnActive, HcnDamage, Inactive, Processing};
    use LongNoteMode::{Cn, Hcn, Ln};
    let mut doc: SkinDocument = serde_json::from_str(
        r#"{
       "type":1,"w":100,"h":100,
       "note":{"note":["tap"],"lnstart":["lh"],"lnend":["lt"],"lnbody":["lb"],"lnbodyActive":["la"],
           "lnstartActive":["lha"],"lnendActive":["lta"],
           "cnstart":["ch"],"cnend":["ct"],"cnstartActive":["cha"],"cnendActive":["cta"],
           "cnbody":["cb"],"cnbodyActive":["ca"],"hcnstart":["hh"],"hcnend":["ht"],
           "hcnstartActive":["hha"],"hcnendActive":["hta"]}
    }"#,
    )
    .unwrap();
    let ids = [
        "tap", "lh", "lt", "lb", "la", "lha", "lta", "ch", "ct", "cha", "cta", "cb", "ca", "hh",
        "ht", "hha", "hta",
    ];
    doc.image = ids
        .iter()
        .enumerate()
        .map(|(x, id)| {
            serde_json::from_value(serde_json::json!({
                "id":id,"src":1,"x":x,"w":1,"h":1
            }))
            .unwrap()
        })
        .collect();
    let sources = mock_source("1", 20.0, 1.0);
    let skin = SkinContext::from_manifest_and_document(
        default_skin_manifest(),
        doc.clone(),
        sources.values().cloned(),
    );
    let state = SkinDrawState::default();
    let layout = skin.prepare_note_layout(LayoutKeyMode::K5, &state);
    let rect = Rect { x: 0.0, y: 0.0, width: 0.2, height: 0.1 };
    let selected = |item: Option<SkinRenderItem>| {
        let Some(SkinRenderItem::Image { uv, .. }) = item else { panic!("missing sprite") };
        ids[(uv.x * 20.0).round() as usize]
    };
    for (mode, body, head, tail) in [
        (Ln, Inactive, "lh", "lt"),
        (Ln, Processing, "lha", "lta"),
        (Cn, Inactive, "ch", "ct"),
        (Cn, Processing, "cha", "cta"),
        (Hcn, Processing, "hha", "hta"),
        (Hcn, HcnActive, "hha", "hta"),
        (Hcn, HcnDamage, "hh", "ht"),
    ] {
        assert_eq!(selected(layout.cap_item_for_state(Lane::Key1, rect, mode, false, body)), head);
        assert_eq!(selected(layout.cap_item_for_state(Lane::Key1, rect, mode, true, body)), tail);
    }
    for (mode, body, id) in
        [(Ln, Inactive, "lb"), (Ln, Processing, "la"), (Cn, Inactive, "cb"), (Cn, Processing, "ca")]
    {
        assert_eq!(selected(layout.body_item(Lane::Key1, rect, mode, body)), id);
        assert_eq!(
            selected(doc.note_long_body_render_item(
                Lane::Key1,
                LayoutKeyMode::K5,
                rect,
                mode,
                body,
                &state,
                &sources
            )),
            id
        );
    }
    let note = doc.note.as_mut().unwrap();
    note.cnbody.clear();
    note.cnbody_active.clear();
    note.cnstart.clear();
    assert_eq!(
        selected(doc.note_ln_start_render_item(Lane::Key1, LayoutKeyMode::K5, rect, Cn, &sources)),
        "lh"
    );
    assert_eq!(
        selected(doc.note_long_body_render_item(
            Lane::Key1,
            LayoutKeyMode::K5,
            rect,
            Cn,
            Processing,
            &state,
            &sources
        )),
        "la"
    );
    doc.note.as_mut().unwrap().hcnstart[0].clear();
    assert!(
        doc.note_ln_start_render_item(Lane::Key1, LayoutKeyMode::K5, rect, Hcn, &sources).is_none()
    );
    assert_eq!(
        selected(doc.note_ln_start_render_item(
            Lane::Key1,
            LayoutKeyMode::K5,
            rect,
            LongNoteMode::Hln,
            &sources
        )),
        "lh"
    );
    doc.note.as_mut().unwrap().lnstart[0].clear();
    assert!(
        doc.note_ln_start_render_item(Lane::Key1, LayoutKeyMode::K5, rect, Ln, &sources).is_none()
    );
    doc.note.as_mut().unwrap().lnstart.clear();
    assert_eq!(
        selected(doc.note_ln_start_render_item(Lane::Key1, LayoutKeyMode::K5, rect, Ln, &sources)),
        "tap"
    );
}

#[test]
fn draw_order_uses_one_based_skin_slots_and_rejects_a_partial_permutation() {
    for order in [
        vec![6, 5, 4, 3, 2, 1],
        vec![0, 5, 4, 3, 2, 1],
        vec![6, 5, 4, 3, 2, 2],
        vec![1, 2, 3],
        vec![],
    ] {
        let doc: SkinDocument =
            serde_json::from_value(serde_json::json!({"type":1,"note":{"drawOrder":order}}))
                .unwrap();
        let skin = SkinContext::from_manifest_and_document(default_skin_manifest(), doc, []);
        let state = SkinDrawState::default();
        let layout = skin.prepare_note_layout(LayoutKeyMode::K5, &state);
        let result = layout.ordered_lanes(KeyMode::K5.active_lanes());
        if order == [6, 5, 4, 3, 2, 1] {
            assert_eq!(
                result.unwrap()[..6],
                [Lane::Scratch, Lane::Key5, Lane::Key4, Lane::Key3, Lane::Key2, Lane::Key1]
            );
        } else {
            assert!(result.is_none());
        }
    }
}

#[test]
fn battle_gauge_uses_opponents_type_maximum_border_and_value() {
    let ids: Vec<_> = (0..36).map(|i| i.to_string()).collect();
    let images: Vec<_> = ids
        .iter()
        .enumerate()
        .map(|(x, id)| serde_json::json!({"id":id,"src":"atlas","x":x,"w":1,"h":1}))
        .collect();
    let document: SkinDocument = serde_json::from_value(serde_json::json!({
        "type": 12, "w": 100, "h": 100, "image": images,
        "gauge": {"id": "p1", "nodes": ids, "parts": 4, "range": 0},
        "gauge2p": {"id": "p2", "nodes": ids, "parts": 4, "range": 0},
        "destination": [
            {"id": "p1", "dst": [{"x": 0, "y": 0, "w": 40, "h": 10}]},
            {"id": "p2", "dst": [{"x": 50, "y": 0, "w": 40, "h": 10}]}
        ]
    }))
    .unwrap();
    let mut state = SkinDrawState {
        gauge: 100.0,
        gauge_max: 100.0,
        gauge_border: 0.0,
        gauge_type: 0,
        ..Default::default()
    };
    let sources = mock_source("atlas", 36.0, 1.0);
    assert_eq!(document.static_image_render_items(&sources, &state).len(), 4);
    state.lr2_opponent = Some(crate::snapshot::OpponentRenderSnapshot {
        gauge: 100.0,
        gauge_max: 200.0,
        gauge_border: 120.0,
        gauge_type: 3,
        ..Default::default()
    });
    let items = document.static_image_render_items(&sources, &state);
    let cells: Vec<_> = items
        .iter()
        .map(|item| match item {
            SkinRenderItem::Image { uv, .. } => (uv.x * 36.0).round() as u32,
            _ => panic!(),
        })
        .collect();
    assert_eq!(cells, [0, 0, 0, 4, 19, 23, 20, 20]);
}
