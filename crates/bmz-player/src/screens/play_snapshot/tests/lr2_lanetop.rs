use super::*;
use bmz_chart::model::BarLine;
use bmz_render::plan::{Color, DrawCommand, DrawPlan, Rect, TextureId};
use bmz_render::scene::AppSceneSnapshot;
use bmz_render::skin::{DynamicTimerRuntime, SkinContext, SkinManifest};
use std::collections::BTreeMap;
use std::fs;

use crate::config::play::{green_number_from_duration_ms, visible_lane_fraction};
use crate::skin_loader::{SkinKind, decode_beatoraja_skin_with_options};

fn image_in_plan(plan: &DrawPlan, texture: TextureId) -> Option<(usize, Rect, Color)> {
    plan.commands.iter().enumerate().find_map(|(index, command)| match command {
        DrawCommand::Image { texture: actual, rect, tint, .. } if *actual == texture => {
            Some((index, *rect, *tint))
        }
        _ => None,
    })
}

fn bottom_px(rect: Rect) -> f32 {
    (rect.y + rect.height) * 600.0
}

#[test]
fn lr2_lanetop_keeps_the_judge_line_and_visible_duration_across_frames() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("play.lr2skin");
    fs::write(
        &entry,
        r#"#INFORMATION,0,Lane top test,BMZ
#RESOLUTION,640,600
#CUSTOMFILE,Frame,frames/*.csv,open
#IMAGE,note.png
#IMAGE,slider.png
#IMAGE,offset.png
#IMAGE,line.png
#IMAGE,long.png
#SRC_NOTE,0,0,0,0,20,8,1,1,0,0
#DST_NOTE,0,0,80,520,20,8,0,255,255,255,255,1,0,0,0,0,0
#SRC_NOTE,1,0,0,0,20,8,1,1,0,0
#DST_NOTE,1,0,100,520,20,8,0,255,255,255,255,1,0,0,0,0,0
#SRC_NOTE,2,0,0,0,20,8,1,1,0,0
#DST_NOTE,2,0,120,520,20,8,0,255,255,255,255,1,0,0,0,0,0
#SRC_LN_START,2,4,0,0,20,8,1,1,0,0
#SRC_LN_END,2,4,0,0,20,8,1,1,0,0
#SRC_LN_BODY,2,4,0,0,20,8,1,1,0,0
#SRC_LINE,0,3,0,0,20,1,1,1,0,0
#DST_LINE,0,0,100,527,40,1,0,255,255,255,255,1
#INCLUDE,frames/*.csv
"#,
    )
    .unwrap();
    fs::create_dir(dir.path().join("frames")).unwrap();
    let frames = [("open.csv", Some(0)), ("covered.csv", Some(60)), ("legacy.csv", None)];
    for (frame, top) in frames {
        let mut csv = top.map_or_else(String::new, |y| format!("#LANETOP,{y}\n"));
        let top = top.unwrap_or(0);
        let y = top as i32 - 200;
        let range = 528 - top;
        csv.push_str(&format!(
            "#SRC_SLIDER,0,1,0,0,20,8,1,1,0,0,2,{range},4,1\n\
             #DST_SLIDER,0,0,100,{y},20,200,0,128,255,255,255,1\n\
             #SRC_IMAGE,0,2,0,0,20,8,1,1,0,0\n\
             #DST_IMAGE,0,0,120,{y},20,200,0,128,255,255,255,1,0,0,0,0,0,271,0,0,4\n"
        ));
        fs::write(dir.path().join("frames").join(frame), csv).unwrap();
    }
    for image in ["note.png", "slider.png", "offset.png", "line.png", "long.png"] {
        image::RgbaImage::from_pixel(20, 8, image::Rgba([255; 4]))
            .save(dir.path().join(image))
            .unwrap();
    }

    let mut chart = chart();
    let mut long_chart = chart_with_long_note();
    for mut note in long_chart.lane_notes[Lane::Key1.index()].drain(..) {
        note.lane = Lane::Key2;
        note.id.0 += 10;
        chart.lane_notes[Lane::Key2.index()].push(note);
    }
    let mut long = long_chart.long_notes.remove(0);
    long.lane = Lane::Key2;
    long.start_note_id.0 += 10;
    long.end_note_id.0 += 10;
    chart.long_notes.push(long);
    chart.end_time = long_chart.end_time;
    chart.total_notes += long_chart.total_notes;
    chart.bar_lines.push(BarLine {
        measure: 1,
        tick: ChartTick(1920),
        sub_tick: 0,
        time: TimeUs(1_000_000),
    });

    let profile = ProfileConfig::new_default("default", "Default", 1);
    let mut session = build_game_session(Arc::new(chart), &profile, PlaySessionOptions::default());
    // Retain a nonzero saved SUDDEN+ amount in the disabled case as well.
    session.lane_cover = 0.25;

    for (frame, top) in frames {
        let decoded = decode_beatoraja_skin_with_options(
            &entry,
            SkinKind::Play,
            &BTreeMap::new(),
            &BTreeMap::from([("Frame".to_string(), frame.to_string())]),
        )
        .unwrap();
        assert_eq!(decoded.document.note.as_ref().unwrap().lr2_lane_top, top);
        let texture = |id: &str| {
            TextureId(
                decoded.sources.iter().find(|source| source.source_id == id).unwrap().texture.0,
            )
        };
        let [note, slider, offset, bar, long] = ["0", "1", "2", "3", "4"].map(texture);
        let skin = SkinContext::from_manifest_and_document(
            SkinManifest::default(),
            decoded.document,
            decoded.sources.iter().map(|source| SkinDocumentTexture {
                source_id: source.source_id.clone(),
                texture: source.texture,
                source_size: source.size,
            }),
        );

        for (lift, sudden) in [(0.0, false), (0.0, true), (0.25, false), (0.25, true)] {
            session.lift = lift;
            session.lift_enabled = lift > 0.0;
            session.lanecover_enabled = sudden;
            session.lane_cover_visible = sudden;
            let cover = if sudden { session.lane_cover } else { 0.0 };
            session.hispeed = hispeed_for_green_number_values(
                300.0,
                visible_lane_fraction(cover, session.lift),
                120.0,
                1.0,
            );
            let mut timers = DynamicTimerRuntime::default();
            for now_ms in [499, 501, 1_000] {
                let snapshot = build_render_snapshot(&session, TimeUs(now_ms * 1_000), &[], None);
                assert_eq!(
                    green_number_from_duration_ms(snapshot.note_display_duration_ms as u32),
                    300
                );
                let plan = DrawPlan::from_scene_with_skin(
                    &AppSceneSnapshot::Play(snapshot),
                    &skin,
                    &mut timers,
                );
                let clip =
                    plan.commands.iter().enumerate().find_map(|(index, command)| match command {
                        DrawCommand::PushClip { rect } => Some((index, *rect)),
                        _ => None,
                    });
                let top = top.unwrap_or(0);
                let lane_h = (528 - top) as f32;
                let cover_bottom = top as f32 + (lane_h * cover).round();
                assert_eq!(clip.is_some(), top > 0);
                if let Some((_, rect)) = clip {
                    assert!(approx_eq(rect.y * 600.0, top as f32));
                    assert!(approx_eq(bottom_px(rect), 600.0));
                }
                let note_image = image_in_plan(&plan, note);
                let visible_below_cover =
                    note_image.is_some_and(|(_, rect, _)| bottom_px(rect) > cover_bottom);
                assert_eq!(
                    visible_below_cover,
                    now_ms > 500,
                    "{frame}, LIFT={lift}, SUDDEN+={sudden}, {now_ms} ms"
                );
                for texture in [slider, offset] {
                    let image = image_in_plan(&plan, texture);
                    assert_eq!(image.is_some(), sudden);
                    if let Some((index, rect, tint)) = image {
                        assert!(approx_eq(bottom_px(rect), cover_bottom));
                        assert!(approx_eq(tint.a, 128.0 / 255.0));
                        if now_ms == 499 {
                            let (note_index, rect, _) = note_image.unwrap();
                            assert!(note_index < index);
                            assert!(bottom_px(rect) > top as f32);
                            assert!(bottom_px(rect) < cover_bottom);
                        }
                    }
                }
                if now_ms == 501
                    && let Some((clip_index, _)) = clip
                {
                    let pop = plan
                        .commands
                        .iter()
                        .position(|c| matches!(c, DrawCommand::PopClip))
                        .unwrap();
                    for texture in [bar, long, note] {
                        let (index, _, _) = image_in_plan(&plan, texture).unwrap();
                        assert!((clip_index + 1..pop).contains(&index));
                    }
                }
                if now_ms == 1_000 {
                    let (_, rect, _) = note_image.unwrap();
                    assert!(approx_eq(bottom_px(rect), 528.0 - (lane_h * lift).round()));
                    assert!(approx_eq(rect.height * 600.0, 8.0));
                }
            }
        }
    }
}
