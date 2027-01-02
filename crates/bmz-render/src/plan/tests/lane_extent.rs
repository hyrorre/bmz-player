//! The x range of the lanes, used to place a panel beside them.
use super::*;
use crate::skin::{SkinContext, SkinManifest};
use bmz_core::key_mode::PlayKeyModes;
use bmz_core::lane::KeyMode;

fn skin(lanes: usize) -> SkinContext {
    let dst = (0..lanes)
        .map(|i| serde_json::json!({"x": 40 + i * 50, "y": 200, "w": 40, "h": 600}))
        .collect::<Vec<_>>();
    let doc = serde_json::from_value(serde_json::json!({
        "type": 0, "w": 1000, "h": 1000,
        "note": {"id": "notes", "dst": dst, "size": vec![12; lanes]},
        "destination": [{"id": "notes", "offset": 30}],
    }))
    .unwrap();
    SkinContext::from_manifest_and_document(SkinManifest::default(), doc, [])
}

fn k7() -> RenderSnapshot {
    RenderSnapshot {
        skin_attempt: crate::snapshot::SkinAttemptState::resolved(PlayKeyModes::from_import(
            KeyMode::K7,
        )),
        ..Default::default()
    }
}

#[test]
fn the_lane_extent_spans_every_lane_of_the_skin() {
    let snapshot = k7();
    let (x0, x1) = crate::plan::play_lane_x_extent(&snapshot, &skin(8)).unwrap();
    assert!((x0 - 0.04).abs() < 1e-6 && (x1 - 0.43).abs() < 1e-6, "{x0} {x1}");
}

#[test]
fn without_a_skin_the_lane_extent_is_the_built_in_board() {
    let snapshot = k7();
    let (x0, x1) = crate::plan::play_lane_x_extent(&snapshot, &SkinContext::default()).unwrap();
    assert!((x0 - 0.18).abs() < 1e-6 && (x1 - 0.82).abs() < 1e-6, "{x0} {x1}");
}
