//! JUDGE AREA（判定範囲の可視化）の描画座標と描画順。
//!
//! 外部スキンでは beatoraja `LaneRenderer.JudgeAreaOverlay` と同じく、スキンの
//! レーン領域（`note.dst`）の x・幅と、LIFT を反映した判定位置から帯を描く。
use super::*;
use crate::skin::{DynamicTimerRuntime, SkinContext, SkinManifest};
use crate::skin_offset::SkinOffsetValue;
use crate::snapshot::VisibleFreeZone;
use bmz_core::lane::KeyMode;

const CANVAS: f32 = 1000.0;
const KEY_EDGES: [f32; 5] = [0.1, 0.2, 0.3, 0.4, 0.5];
const SCRATCH_EDGES: [f32; 5] = [0.15, 0.3, 0.45, 0.6, 0.75];
const COLORS: [Color; 5] = [
    Color::rgba(0.0, 0.0, 1.0, 0.125),
    Color::rgba(0.0, 1.0, 0.0, 0.125),
    Color::rgba(1.0, 1.0, 0.0, 0.125),
    Color::rgba(1.0, 0.5, 0.0, 0.125),
    Color::rgba(1.0, 0.0, 0.0, 0.125),
];

/// スキン座標系（左下原点、1000x1000）のレーン矩形。
#[derive(Clone, Copy)]
struct Dst {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

const fn dst(x: i32, y: i32, w: i32, h: i32) -> Dst {
    Dst { x, y, w, h }
}

fn skin(lanes: &[Dst]) -> SkinContext {
    skin_with_destination(lanes, serde_json::json!([{"id": "notes", "offset": 30}]))
}

fn skin_with_destination(lanes: &[Dst], destination: serde_json::Value) -> SkinContext {
    let dst = lanes
        .iter()
        .map(|lane| serde_json::json!({"x": lane.x, "y": lane.y, "w": lane.w, "h": lane.h}))
        .collect::<Vec<_>>();
    let doc = serde_json::from_value(serde_json::json!({
        "type": 0, "w": CANVAS as i32, "h": CANVAS as i32,
        "note": {"id": "notes", "dst": dst, "size": vec![10; lanes.len()]},
        "destination": destination,
    }))
    .unwrap();
    SkinContext::from_manifest_and_document(SkinManifest::default(), doc, [])
}

/// 7KEY: 鍵盤 Key1..Key7 の後ろにスクラッチ（beatoraja の note index 順）。
/// スクラッチを鍵盤より広くし、画面右側に置く。
fn right_side_7k() -> Vec<Dst> {
    let mut lanes: Vec<_> = (0..7).map(|i| dst(640 + i * 40, 200, 40, 600)).collect();
    lanes.push(dst(570, 200, 70, 600));
    lanes
}

fn snapshot(key_mode: KeyMode) -> RenderSnapshot {
    RenderSnapshot {
        skin_attempt: crate::snapshot::SkinAttemptState::resolved(
            bmz_core::key_mode::PlayKeyModes::from_import(key_mode),
        ),
        judge_area: true,
        judge_area_key_y: KEY_EDGES,
        judge_area_scratch_y: SCRATCH_EDGES,
        ..RenderSnapshot::default()
    }
}

fn plan(snapshot: RenderSnapshot, skin: &SkinContext) -> DrawPlan {
    DrawPlan::from_scene_with_skin(
        &AppSceneSnapshot::Play(snapshot),
        skin,
        &mut DynamicTimerRuntime::default(),
    )
}

/// JUDGE AREA の帯 (コマンド位置, 矩形, 色番号)。
fn bands(plan: &DrawPlan) -> Vec<(usize, Rect, usize)> {
    plan.commands
        .iter()
        .enumerate()
        .filter_map(|(i, command)| match command {
            DrawCommand::Rect { rect, color } => {
                COLORS.iter().position(|c| c == color).map(|band| (i, *rect, band))
            }
            _ => None,
        })
        .collect()
}

/// 1レーン分の期待値。判定位置はレーン下端から LIFT 分だけ上がり、
/// 進捗 1 でレーン上端に届く（ノーツと同じ写像）。
fn expected_lane(lane: Dst, edges: [f32; 5], lift_px: f32) -> Vec<Rect> {
    let top = 1.0 - (lane.y + lane.h) as f32 / CANVAS;
    let judge = 1.0 - (lane.y as f32 + lift_px) / CANVAS;
    let y = |progress: f32| judge - progress * (judge - top);
    let mut inner = 0.0;
    edges
        .into_iter()
        .map(|edge| {
            let rect = Rect {
                x: lane.x as f32 / CANVAS,
                y: y(edge),
                width: lane.w as f32 / CANVAS,
                height: y(inner) - y(edge),
            };
            inner = edge;
            rect
        })
        .collect()
}

fn assert_rect(actual: Rect, expected: Rect) {
    assert!(
        approx_eq(actual.x, expected.x)
            && approx_eq(actual.y, expected.y)
            && approx_eq(actual.width, expected.width)
            && approx_eq(actual.height, expected.height),
        "actual {actual:?} expected {expected:?}"
    );
}

/// `lanes` は key_mode.active_lanes() と同じ順で、各レーンの期待スキン座標。
fn assert_lanes(plan: &DrawPlan, key_mode: KeyMode, lanes: &[(Lane, Dst)], lift_px: f32) {
    let actual = bands(plan);
    assert_eq!(actual.len(), lanes.len() * 5);
    assert_eq!(
        key_mode.active_lanes().to_vec(),
        lanes.iter().map(|(lane, _)| *lane).collect::<Vec<_>>()
    );
    for (chunk, &(lane, dst)) in actual.chunks(5).zip(lanes) {
        let edges =
            if matches!(lane, Lane::Scratch | Lane::Scratch2) { SCRATCH_EDGES } else { KEY_EDGES };
        for (band, ((_, rect, color), expected)) in
            chunk.iter().zip(expected_lane(dst, edges, lift_px)).enumerate()
        {
            assert_eq!(*color, band, "{lane:?}");
            assert_rect(*rect, expected);
        }
    }
}

fn lanes_7k(dsts: &[Dst]) -> Vec<(Lane, Dst)> {
    KeyMode::K7
        .active_lanes()
        .iter()
        .map(|&lane| {
            let index = match lane {
                Lane::Scratch => 7,
                lane => lane.index() - Lane::Key1.index(),
            };
            (lane, dsts[index])
        })
        .collect()
}

#[test]
fn document_judge_area_follows_right_side_skin_lanes_and_scratch_width() {
    let dsts = right_side_7k();
    let plan = plan(snapshot(KeyMode::K7), &skin(&dsts));
    assert_lanes(&plan, KeyMode::K7, &lanes_7k(&dsts), 0.0);
    // 内蔵レイアウトの盤面 (x=0.18..0.82) ではなく、スキンのレーン上にだけ描く。
    assert!(bands(&plan).iter().all(|(_, rect, _)| rect.x >= 0.57 - 0.0001));
}

#[test]
fn document_judge_area_follows_left_side_skin_lanes() {
    let mut dsts: Vec<_> = (0..7).map(|i| dst(90 + i * 30, 100, 30, 800)).collect();
    dsts.push(dst(20, 100, 70, 800));
    let plan = plan(snapshot(KeyMode::K7), &skin(&dsts));
    assert_lanes(&plan, KeyMode::K7, &lanes_7k(&dsts), 0.0);
    assert!(bands(&plan).iter().all(|(_, rect, _)| rect.x + rect.width <= 0.3 + 0.0001));
}

#[test]
fn document_judge_area_keeps_dp_sides_apart() {
    // DP: 1P は Key1..Key7, Scratch、2P は Key8..Key14, Scratch2 (note index 0..15)。
    let mut dsts: Vec<_> = (0..7).map(|i| dst(110 + i * 30, 150, 30, 700)).collect();
    dsts.push(dst(50, 150, 60, 700));
    dsts.extend((0..7).map(|i| dst(700 + i * 30, 150, 30, 700)));
    dsts.push(dst(910, 150, 60, 700));
    let lanes: Vec<_> = KeyMode::K14
        .active_lanes()
        .iter()
        .map(|&lane| {
            let index = match lane {
                Lane::Scratch => 7,
                Lane::Scratch2 => 15,
                lane if lane.index() <= Lane::Key7.index() => lane.index() - Lane::Key1.index(),
                lane => 8 + lane.index() - Lane::Key8.index(),
            };
            (lane, dsts[index])
        })
        .collect();
    let plan = plan(snapshot(KeyMode::K14), &skin(&dsts));
    assert_lanes(&plan, KeyMode::K14, &lanes, 0.0);
    // 1P と 2P の間 (x=0.32..0.70) には描かない。
    assert!(
        bands(&plan).iter().all(|(_, rect, _)| {
            rect.x + rect.width <= 0.32 + 0.0001 || rect.x >= 0.70 - 0.0001
        })
    );
}

#[test]
fn document_judge_area_supports_9key() {
    let dsts: Vec<_> = (0..9).map(|i| dst(300 + i * 45, 250, 45, 500)).collect();
    let lanes: Vec<_> = KeyMode::K9
        .active_lanes()
        .iter()
        .map(|&lane| (lane, dsts[lane.index() - Lane::Key1.index()]))
        .collect();
    let plan = plan(snapshot(KeyMode::K9), &skin(&dsts));
    assert_lanes(&plan, KeyMode::K9, &lanes, 0.0);
}

#[test]
fn document_judge_area_starts_at_lifted_judge_line_and_ignores_lane_cover() {
    let dsts = right_side_7k();
    let skin = skin(&dsts);
    let lifted = RenderSnapshot { lift: 0.25, ..snapshot(KeyMode::K7) };
    let covered = RenderSnapshot { lane_cover: 0.4, lanecover_enabled: true, ..lifted.clone() };
    // LIFT は Key1 レーンの高さ (600px) に対する割合。
    let lifted = plan(lifted, &skin);
    assert_lanes(&lifted, KeyMode::K7, &lanes_7k(&dsts), 150.0);
    // レーンカバーは前面のスキン要素で、判定範囲の座標は変えない。
    let rects = |plan: &DrawPlan| bands(plan).into_iter().map(|(_, r, _)| r).collect::<Vec<_>>();
    assert_eq!(rects(&lifted), rects(&plan(covered, &skin)));
}

fn first_mine(plan: &DrawPlan) -> Rect {
    plan.commands
        .iter()
        .find_map(|command| match command {
            DrawCommand::Image { texture, rect, .. } if *texture == DEFAULT_MINE_NOTE_TEXTURE => {
                Some(*rect)
            }
            _ => None,
        })
        .expect("mine")
}

fn snapshot_with_mine() -> RenderSnapshot {
    let mut snapshot = snapshot(KeyMode::K7);
    snapshot.visible_mines[Lane::Key1.index()].push(VisibleMine {
        lane: Lane::Key1,
        time: TimeUs(1_000_000),
        y: 0.5,
        alpha: 1.0,
        damage: 1.0,
    });
    snapshot
}

#[test]
fn document_judge_area_moves_with_play_skin_global_offset_like_notes() {
    let skin = skin(&right_side_7k());
    let baseline = plan(snapshot_with_mine(), &skin);
    let mut moved = snapshot_with_mine();
    moved.skin_offsets.set(10, SkinOffsetValue { x: 10, y: 5, ..Default::default() });
    let moved = plan(moved, &skin);
    let (note_before, note_after) = (first_mine(&baseline), first_mine(&moved));
    let dx = note_after.x - note_before.x;
    let dy = note_after.y - note_before.y;
    assert!(dx.abs() > 0.01 && dy.abs() > 0.01);
    for ((_, before, _), (_, after, _)) in bands(&baseline).into_iter().zip(bands(&moved)) {
        assert_rect(after, Rect { x: before.x + dx, y: before.y + dy, ..before });
    }
}

#[test]
fn document_judge_area_keeps_lane_geometry_under_notes_destination_offset() {
    // beatoraja の JudgeAreaOverlay はノーツ画像の offset を加えずレーン領域に描く。
    let skin = skin(&right_side_7k());
    let baseline = plan(snapshot_with_mine(), &skin);
    let mut offset = snapshot_with_mine();
    offset.skin_offsets.set(30, SkinOffsetValue { x: 8, y: 6, w: 4, h: 2, ..Default::default() });
    let offset = plan(offset, &skin);
    assert_ne!(first_mine(&baseline), first_mine(&offset));
    let rects = |plan: &DrawPlan| bands(plan).into_iter().map(|(_, r, _)| r).collect::<Vec<_>>();
    assert_eq!(rects(&baseline), rects(&offset));
}

#[test]
fn judge_area_off_draws_nothing() {
    let off = RenderSnapshot { judge_area: false, ..snapshot(KeyMode::K7) };
    assert!(bands(&plan(off.clone(), &skin(&right_side_7k()))).is_empty());
    assert!(bands(&DrawPlan::from_scene(&AppSceneSnapshot::Play(off))).is_empty());
}

#[test]
fn document_judge_area_skips_lanes_without_skin_geometry() {
    // Key1..Key3 しか定義しない。残りのレーンは別の場所へ代わりに描かない。
    let dsts: Vec<_> = (0..3).map(|i| dst(640 + i * 40, 200, 40, 600)).collect();
    let plan = plan(snapshot(KeyMode::K7), &skin(&dsts));
    let actual = bands(&plan);
    assert_eq!(actual.len(), 15);
    for (chunk, dst) in actual.chunks(5).zip(&dsts) {
        for ((_, rect, _), expected) in chunk.iter().zip(expected_lane(*dst, KEY_EDGES, 0.0)) {
            assert_rect(*rect, expected);
        }
    }
}

#[test]
fn document_judge_area_draws_inside_playfield_clip_before_notes() {
    let skin = skin_with_destination(
        &right_side_7k(),
        serde_json::json!([{
            "id": "notes",
            "dst": [{
                "time": 0, "x": 0, "y": 0, "w": 1000, "h": 1000,
                "clip_x": 500, "clip_y": 0, "clip_w": 500, "clip_h": 1000
            }]
        }]),
    );
    let mut snapshot = snapshot_with_mine();
    snapshot.visible_free_zones.push(VisibleFreeZone {
        lane: Lane::Key2,
        head_y: 0.0,
        tail_y: 0.8,
        alpha: 1.0,
    });
    let plan = plan(snapshot, &skin);
    let positions = bands(&plan).into_iter().map(|(i, _, _)| i).collect::<Vec<_>>();
    let first_band = *positions.first().unwrap();
    let last_band = *positions.last().unwrap();
    let free_zone = plan
        .commands
        .iter()
        .position(|command| {
            matches!(command, DrawCommand::Rect { color, .. }
                if *color == Color::rgba(59.0 / 255.0, 8.0 / 255.0, 8.0 / 255.0, 1.0))
        })
        .unwrap();
    let mine = plan
        .commands
        .iter()
        .position(|command| {
            matches!(command, DrawCommand::Image { texture, .. }
                if *texture == DEFAULT_MINE_NOTE_TEXTURE)
        })
        .unwrap();
    assert!(free_zone < first_band && last_band < mine);
    let push = plan
        .commands
        .iter()
        .position(|command| matches!(command, DrawCommand::PushClip { .. }))
        .expect("playfield clip");
    let pop =
        plan.commands.iter().position(|command| matches!(command, DrawCommand::PopClip)).unwrap();
    assert!(push < first_band && last_band < pop);
}

#[test]
fn fallback_judge_area_is_drawn_above_opaque_lane_backgrounds_and_below_notes() {
    let mut snapshot = snapshot(KeyMode::K7);
    snapshot.visible_notes[Lane::Key1.index()].push(VisibleNote {
        lane: Lane::Key1,
        time: TimeUs(1_000),
        y: 0.5,
        alpha: 1.0,
        kind: NoteVisualKind::Tap,
        processed_judge: None,
        pms_miss_fall: None,
    });
    let plan = DrawPlan::from_scene(&AppSceneSnapshot::Play(snapshot));
    let actual = bands(&plan);
    let lanes = KeyMode::K7.active_lanes();
    assert_eq!(actual.len(), lanes.len() * 5);
    let board = Rect { x: 0.18, y: 0.05, width: 0.64, height: 0.9 };
    let lane_width = board.width / lanes.len() as f32;
    let lane_backgrounds: Vec<_> = plan
        .commands
        .iter()
        .enumerate()
        .filter_map(|(i, command)| match command {
            DrawCommand::Rect { rect, color }
                if color.a == 1.0
                    && approx_eq(rect.width, lane_width)
                    && approx_eq(rect.height, board.height) =>
            {
                Some(i)
            }
            _ => None,
        })
        .collect();
    assert_eq!(lane_backgrounds.len(), lanes.len());
    let note = plan
        .commands
        .iter()
        .position(|command| {
            matches!(command, DrawCommand::Image { texture, .. } if *texture == DEFAULT_NOTE_TEXTURE)
        })
        .unwrap();
    assert!(lane_backgrounds.iter().all(|&bg| bg < actual[0].0));
    assert!(actual.last().unwrap().0 < note);
    // 内蔵レイアウトでは盤面の各レーン幅で、判定ラインから上に積む。
    for (display_index, (chunk, &lane)) in actual.chunks(5).zip(lanes).enumerate() {
        let edges =
            if matches!(lane, Lane::Scratch | Lane::Scratch2) { SCRATCH_EDGES } else { KEY_EDGES };
        let judge = judge_line_y(board, 0.0);
        let y = |progress: f32| play_object_y(board, 0.0, progress);
        let mut inner = judge;
        for ((_, rect, color), (band, edge)) in chunk.iter().zip(edges.into_iter().enumerate()) {
            assert_eq!(*color, band);
            assert_rect(
                *rect,
                Rect {
                    x: board.x + display_index as f32 * lane_width,
                    y: y(edge),
                    width: lane_width,
                    height: inner - y(edge),
                },
            );
            inner = y(edge);
        }
    }
}

fn mine_at(lane: Lane, y: f32) -> RenderSnapshot {
    let mut snapshot = snapshot(KeyMode::K7);
    snapshot.visible_mines[lane.index()].push(VisibleMine {
        lane,
        time: TimeUs(1_000_000),
        y,
        alpha: 1.0,
        damage: 1.0,
    });
    snapshot
}

#[test]
fn document_judge_area_edge_meets_note_bottom_at_the_same_progress() {
    // 帯の外側の端は、同じ進捗にあるノーツの下端と一致する。
    let skin = skin(&right_side_7k());
    let snapshot = RenderSnapshot { lift: 0.1, ..mine_at(Lane::Key3, KEY_EDGES[2]) };
    let plan = plan(snapshot, &skin);
    let mine = first_mine(&plan);
    let band =
        bands(&plan).into_iter().find(|(_, rect, band)| *band == 2 && approx_eq(rect.x, mine.x));
    let (_, band, _) = band.expect("Key3 GOOD band");
    assert!(approx_eq(band.y, mine.y + mine.height));
    assert!(approx_eq(band.width, mine.width));
}

#[test]
fn lr2_horizontal_judge_area_follows_horizontal_scroll() {
    let document = serde_json::from_str(
        r#"{"w":1000,"h":500,"note":{
        "lr2Horizontal":true,"size":[10],"dst":[{"x":100,"y":200,"w":20,"h":300}]}}"#,
    )
    .unwrap();
    let skin = SkinContext::from_manifest_and_document(SkinManifest::default(), document, []);
    let snapshot = RenderSnapshot { lift: 0.1, ..mine_at(Lane::Key1, KEY_EDGES[2]) };
    let plan = plan(snapshot, &skin);
    let mine = first_mine(&plan);
    let key1: Vec<_> = bands(&plan).into_iter().take(5).map(|(_, rect, _)| rect).collect();
    assert_eq!(key1.len(), 5);
    // 判定位置は LIFT 分（90px）だけ右へずれ、帯は横方向に隙間なく並ぶ。
    assert!(approx_eq(key1[0].x, (100.0 + 90.0) / 1000.0));
    for pair in key1.windows(2) {
        assert!(approx_eq(pair[0].x + pair[0].width, pair[1].x));
    }
    assert!(approx_eq(key1[2].x + key1[2].width, mine.x));
    assert!(
        key1.iter().all(|rect| approx_eq(rect.y, mine.y) && approx_eq(rect.height, mine.height))
    );
}
