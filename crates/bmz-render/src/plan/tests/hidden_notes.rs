use super::*;
use crate::skin_offset::SkinOffsetValue;

fn coincident_hidden_note_and_mine() -> RenderSnapshot {
    let mut snapshot = RenderSnapshot { show_hidden_notes: true, ..Default::default() };
    let lane = Lane::Key1;
    let time = TimeUs(2_000_000);
    snapshot.visible_notes[lane.index()].push(VisibleNote {
        lane,
        time,
        y: 0.5,
        alpha: 0.5,
        kind: NoteVisualKind::Invisible,
        processed_judge: None,
        pms_miss_fall: None,
    });
    snapshot.visible_mines[lane.index()].push(VisibleMine {
        lane,
        time,
        y: 0.5,
        alpha: 1.0,
        damage: 1.0,
    });
    snapshot.visible_mines[lane.index()].push(VisibleMine {
        lane,
        time: TimeUs(2_100_000),
        y: 0.75,
        alpha: 1.0,
        damage: 1.0,
    });
    snapshot
}

fn document_skin() -> SkinContext {
    document_skin_with_center(crate::skin::NotesOffsetCenter::Skin)
}

fn document_skin_with_center(center: crate::skin::NotesOffsetCenter) -> SkinContext {
    let mut doc: crate::skin::SkinDocument = serde_json::from_str(
        r#"{
        "type": 0, "w": 100, "h": 100,
        "note": {"id":"notes","dst":[{"x":10,"y":20,"w":5,"h":60}]},
        "destination": [{"id":"notes","offset":30}]
    }"#,
    )
    .unwrap();
    doc.notes_offset_center = center;
    SkinContext::from_manifest_and_document(SkinManifest::default(), doc, [])
}

fn document_plan(global: SkinOffsetValue, notes: SkinOffsetValue) -> DrawPlan {
    let mut snapshot = coincident_hidden_note_and_mine();
    snapshot.skin_offsets.set(10, global);
    snapshot.skin_offsets.set(30, notes);
    DrawPlan::from_scene_with_skin(
        &AppSceneSnapshot::Play(snapshot),
        &document_skin(),
        &mut crate::skin::DynamicTimerRuntime::default(),
    )
}

fn mines(plan: &DrawPlan) -> impl Iterator<Item = (usize, Rect)> + '_ {
    plan.commands.iter().enumerate().filter_map(|(i, command)| match command {
        DrawCommand::Image { texture, rect, .. } if *texture == DEFAULT_MINE_NOTE_TEXTURE => {
            Some((i, *rect))
        }
        _ => None,
    })
}

fn borders(plan: &DrawPlan) -> Vec<(usize, Rect)> {
    let orange = Color::rgba(1.0, 165.0 / 255.0, 0.0, 0.5);
    let borders: Vec<_> = plan
        .commands
        .iter()
        .enumerate()
        .filter_map(|(i, command)| match command {
            DrawCommand::Rect { rect, color } if *color == orange => Some((i, *rect)),
            _ => None,
        })
        .collect();
    assert_eq!(borders.len(), 4);
    borders
}

#[test]
fn hidden_note_follows_global_translation_and_scale() {
    let plan = document_plan(
        SkinOffsetValue { x: 10, y: 5, w: 50, h: -25, ..Default::default() },
        Default::default(),
    );
    let (_, target) = mines(&plan).next().unwrap();
    assert!(approx_eq(target.x, 0.25));
    let edges = borders(&plan);
    let bounds = |edge: fn(Rect) -> f32, op: fn(f32, f32) -> f32| {
        edges.iter().map(|(_, rect)| edge(*rect)).reduce(op).unwrap()
    };
    assert!(approx_eq(bounds(|r| r.x, f32::min), target.x));
    assert!(approx_eq(bounds(|r| r.y, f32::min), target.y));
    assert!(approx_eq(bounds(|r| r.x + r.width, f32::max), target.x + target.width));
    assert!(approx_eq(bounds(|r| r.y + r.height, f32::max), target.y + target.height));
}

#[test]
fn processed_fallback_and_hidden_note_share_global_translation_and_scale() {
    let mut snapshot = coincident_hidden_note_and_mine();
    let notes = &mut snapshot.visible_notes[Lane::Key1.index()];
    let processed = VisibleNote {
        kind: NoteVisualKind::Tap,
        processed_judge: Some(Judge::Great),
        ..notes[0].clone()
    };
    notes.insert(0, processed);
    snapshot.mark_processed_note = true;
    snapshot
        .skin_offsets
        .set(10, SkinOffsetValue { x: 10, y: 5, w: 50, h: -25, ..Default::default() });
    let plan = DrawPlan::from_scene_with_skin(
        &AppSceneSnapshot::Play(snapshot),
        &document_skin(),
        &mut crate::skin::DynamicTimerRuntime::default(),
    );
    let cyan = Color::rgba(0.0, 1.0, 1.0, 0.5);
    let processed_edges: Vec<_> = plan
        .commands
        .iter()
        .filter_map(|command| match command {
            DrawCommand::Rect { rect, color } if *color == cyan => Some(*rect),
            _ => None,
        })
        .collect();
    let hidden_edges: Vec<_> = borders(&plan).into_iter().map(|(_, rect)| rect).collect();
    assert_eq!(processed_edges, hidden_edges);
}

#[test]
fn hidden_note_keeps_lane_geometry_under_notes_destination_offset() {
    let baseline = document_plan(Default::default(), Default::default());
    let offset = document_plan(
        Default::default(),
        SkinOffsetValue { x: 8, y: 6, w: 4, h: 2, ..Default::default() },
    );
    assert_ne!(mines(&baseline).next().unwrap().1, mines(&offset).next().unwrap().1);
    assert_eq!(borders(&baseline), borders(&offset));
}

#[test]
fn hidden_note_draws_over_coincident_mine_in_both_playfields() {
    let default = DrawPlan::from_scene(&AppSceneSnapshot::Play(coincident_hidden_note_and_mine()));
    for plan in [default, document_plan(Default::default(), Default::default())] {
        let mut images = mines(&plan);
        let (same_time, _) = images.next().unwrap();
        let (later, _) = images.next().unwrap();
        assert!(borders(&plan).iter().all(|(index, _)| same_time < *index && *index < later));
    }
}

#[test]
fn notes_offset_center_applies_to_both_outlines_and_mines_in_the_draw_plan() {
    use crate::skin::NotesOffsetCenter;

    let mut snapshot = coincident_hidden_note_and_mine();
    let notes = &mut snapshot.visible_notes[Lane::Key1.index()];
    notes.push(VisibleNote { kind: NoteVisualKind::ReplayInput(None), ..notes[0].clone() });
    snapshot.skin_offsets.set(30, SkinOffsetValue { x: 3, y: 7, w: 6, h: 8, ..Default::default() });
    let scene = AppSceneSnapshot::Play(snapshot);
    let mut bottom = None;
    for (center, delta) in [
        (NotesOffsetCenter::Bottom, 0.0),
        (NotesOffsetCenter::Center, 0.04),
        (NotesOffsetCenter::Top, 0.08),
    ] {
        let plan = DrawPlan::from_scene_with_skin(
            &scene,
            &document_skin_with_center(center),
            &mut crate::skin::DynamicTimerRuntime::default(),
        );
        let (_, mine) = mines(&plan).next().unwrap();
        assert!(approx_eq(mine.y, *bottom.get_or_insert(mine.y) + delta));
        let hidden = borders(&plan).into_iter().map(|(_, rect)| rect);
        let replay = plan.commands.iter().filter_map(|command| match command {
            DrawCommand::Rect { color, rect } if *color == Color::rgba(1.0, 1.0, 1.0, 0.5) => {
                Some(*rect)
            }
            _ => None,
        });
        let expected = note_outline_borders(mine);
        assert!(hidden.eq(expected.iter().copied()));
        assert!(replay.eq(expected.iter().copied()));
    }
}

#[test]
fn replay_input_outlines_match_note_geometry_and_keep_their_judgement_colors() {
    let cases = [
        (Some((Judge::PGreat, TimingSide::Fast)), Color::rgba(0.0, 1.0, 0.0, 0.5)),
        (Some((Judge::PGreat, TimingSide::Slow)), Color::rgba(0.0, 1.0, 0.0, 0.5)),
        (Some((Judge::Great, TimingSide::Fast)), Color::rgba(0.0, 0.35, 1.0, 0.5)),
        (Some((Judge::Bad, TimingSide::Slow)), Color::rgba(1.0, 0.0, 0.0, 0.5)),
        (None, Color::rgba(1.0, 1.0, 1.0, 0.5)),
    ];
    for (judgement, expected_color) in cases {
        let mut snapshot = coincident_hidden_note_and_mine();
        let notes = &mut snapshot.visible_notes[Lane::Key1.index()];
        notes
            .push(VisibleNote { kind: NoteVisualKind::ReplayInput(judgement), ..notes[0].clone() });
        snapshot.mark_processed_note = true;
        snapshot.skin_offsets.set(10, SkinOffsetValue { x: 5, y: 8, ..Default::default() });
        snapshot.skin_offsets.set(30, SkinOffsetValue { x: 6, w: 4, ..Default::default() });
        let scene = AppSceneSnapshot::Play(snapshot);
        for plan in [
            DrawPlan::from_scene(&scene),
            DrawPlan::from_scene_with_skin(
                &scene,
                &document_skin(),
                &mut crate::skin::DynamicTimerRuntime::default(),
            ),
        ] {
            let (mine, rect) = mines(&plan).next().unwrap();
            let edges = plan
                .commands
                .iter()
                .enumerate()
                .filter_map(|(index, command)| match command {
                    DrawCommand::Rect { color, rect } if *color == expected_color => {
                        assert!(index > mine);
                        Some(*rect)
                    }
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(edges.len(), 4, "{judgement:?}");
            for (edge, expected) in edges.into_iter().zip(note_outline_borders(rect)) {
                assert!(approx_eq(edge.x, expected.x) && approx_eq(edge.y, expected.y));
                assert!(approx_eq(edge.width, expected.width));
                assert!(approx_eq(edge.height, expected.height));
            }
            assert_eq!(borders(&plan).len(), 4);
        }
    }
}

#[test]
fn hidden_note_fade_covers_each_border_pixel_once() {
    let plan = DrawPlan::from_scene(&AppSceneSnapshot::Play(coincident_hidden_note_and_mine()));
    let (_, rect) = mines(&plan).next().unwrap();
    let edges = borders(&plan);
    // Sample the centres of the original 32 x 8 sprite's pixels.
    for row in 0..8 {
        for column in 0..32 {
            let x = rect.x + (column as f32 + 0.5) * rect.width / 32.0;
            let y = rect.y + (row as f32 + 0.5) * rect.height / 8.0;
            let layers = edges
                .iter()
                .filter(|(_, edge)| {
                    x >= edge.x
                        && x < edge.x + edge.width
                        && y >= edge.y
                        && y < edge.y + edge.height
                })
                .count();
            let on_border = !(2..30).contains(&column) || !(2..6).contains(&row);
            assert_eq!(layers, usize::from(on_border), "pixel ({column}, {row})");
        }
    }
}

#[test]
#[ignore = "requires an offscreen GPU adapter"]
fn notes_offset_center_gpu_keeps_both_outlines_on_the_expanded_left_edge() {
    use crate::renderer::{InternalResolutionMode, Renderer, SurfaceSize};
    use crate::skin::NotesOffsetCenter;

    let mut renderer = Renderer::default();
    renderer.set_internal_resolution_mode(InternalResolutionMode::Native);
    renderer.attach_offscreen(SurfaceSize { width: 1000, height: 1000 }).unwrap();
    for (center, dy) in [
        (NotesOffsetCenter::Bottom, 0),
        (NotesOffsetCenter::Center, 30),
        (NotesOffsetCenter::Top, 60),
    ] {
        renderer.set_skin_context(document_skin_with_center(center));
        let mut snapshot = coincident_hidden_note_and_mine();
        snapshot.visible_mines[Lane::Key1.index()].clear();
        let notes = &mut snapshot.visible_notes[Lane::Key1.index()];
        notes[0].alpha = 1.0;
        notes.push(VisibleNote {
            y: 0.25,
            kind: NoteVisualKind::ReplayInput(None),
            ..notes[0].clone()
        });
        snapshot.skin_offsets.set(30, SkinOffsetValue { w: 4, h: 6, ..Default::default() });
        renderer.render_scene(AppSceneSnapshot::Play(snapshot)).unwrap();
        let pixels = renderer.read_offscreen_rgba().unwrap();
        let pixel = |x: usize, y: usize| &pixels[(1000 * y + x) * 4..(1000 * y + x + 1) * 4];
        for (y, color) in [(430 + dy, [255, 165, 0, 255]), (580 + dy, [255, 255, 255, 255])] {
            assert_eq!(pixel(81, y), &color, "{center:?} at {y}");
            assert_eq!(pixel(79, y), &[0, 0, 0, 255]);
            assert_eq!(pixel(81, y - 30), &[0, 0, 0, 255]);
        }
    }
}

#[test]
#[ignore = "requires an offscreen GPU adapter"]
fn note_outlines_gpu_follow_global_offset_and_blend_once() {
    use crate::renderer::{InternalResolutionMode, Renderer, SurfaceSize};
    let mut renderer = Renderer::default();
    renderer.set_skin_context(document_skin());
    renderer.set_internal_resolution_mode(InternalResolutionMode::Native);
    renderer.attach_offscreen(SurfaceSize { width: 1000, height: 1000 }).unwrap();
    renderer.upsert_rgba_texture_ref(DEFAULT_MINE_NOTE_TEXTURE, 1, 1, &[0, 0, 255, 255]).unwrap();
    let mut snapshot = coincident_hidden_note_and_mine();
    snapshot.mark_processed_note = true;
    snapshot.visible_notes[Lane::Key1.index()].insert(
        0,
        VisibleNote {
            lane: Lane::Key1,
            time: TimeUs(1_000_000),
            y: 0.25,
            alpha: 1.0,
            kind: NoteVisualKind::Tap,
            processed_judge: Some(Judge::Great),
            pms_miss_fall: None,
        },
    );
    snapshot.skin_offsets.set(10, SkinOffsetValue { x: 10, ..Default::default() });
    for (y, judgement) in [
        (0.1, Some((Judge::PGreat, TimingSide::Fast))),
        (0.4, Some((Judge::Great, TimingSide::Fast))),
        (0.6, Some((Judge::Good, TimingSide::Slow))),
        (0.9, None),
    ] {
        snapshot.visible_notes[Lane::Key1.index()].push(VisibleNote {
            lane: Lane::Key1,
            time: TimeUs(2_000_000),
            y,
            alpha: 1.0,
            kind: NoteVisualKind::ReplayInput(judgement),
            processed_judge: None,
            pms_miss_fall: None,
        });
    }
    renderer.render_scene(AppSceneSnapshot::Play(snapshot)).unwrap();
    let pixels = renderer.read_offscreen_rgba().unwrap();
    let pixel = |x: usize, y: usize| &pixels[(1000 * y + x) * 4..(1000 * y + x + 1) * 4];
    let top = pixel(225, 483);
    assert!(
        (127..=129).contains(&top[0])
            && (81..=84).contains(&top[1])
            && (126..=129).contains(&top[2]),
        "{top:?}"
    );
    assert_eq!(pixel(201, 483), top, "corner");
    assert_eq!(pixel(201, 490), top, "left edge");
    assert_eq!(pixel(225, 490), &[0, 0, 255, 255], "mine inside outline");
    assert_eq!(pixel(201, 640), &[0, 255, 255, 255], "translated processed note");
    assert_eq!(pixel(101, 640), &[0, 0, 0, 255], "former position");
    for (y, color) in [
        (730, [0, 255, 0, 255]),
        (550, [0, 89, 255, 255]),
        (430, [255, 0, 0, 255]),
        (250, [255, 255, 255, 255]),
    ] {
        assert_eq!(pixel(201, y), &color, "replay border at {y}");
        assert_eq!(pixel(225, y), &[0, 0, 0, 255], "hollow interior at {y}");
    }
}
