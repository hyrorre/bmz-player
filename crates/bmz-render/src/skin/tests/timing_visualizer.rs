use super::*;
use serde_json::json;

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
