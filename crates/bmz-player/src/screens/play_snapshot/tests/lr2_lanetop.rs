use super::*;
use bmz_render::plan::{DrawCommand, DrawPlan, TextureId};
use bmz_render::scene::AppSceneSnapshot;
use bmz_render::skin::{DynamicTimerRuntime, SkinContext, SkinManifest};
use std::collections::BTreeMap;
use std::fs;

use crate::config::play::{green_number_from_duration_ms, visible_lane_fraction};
use crate::skin_loader::{SkinKind, decode_beatoraja_skin_with_options};

#[test]
fn lr2_lanetop_keeps_the_judge_line_and_visible_duration_across_frames() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("play.lr2skin");
    fs::write(
        &entry,
        r#"#INFORMATION,0,Lane top test,BMZ
#RESOLUTION,640,600
#CUSTOMFILE,Frame,frames/*.csv,open
#INCLUDE,frames/*.csv
#IMAGE,note.png
#SRC_NOTE,0,0,0,0,20,8,1,1,0,0
#DST_NOTE,0,0,80,520,20,8,0,255,255,255,255,1,0,0,0,0,0
#SRC_NOTE,1,0,0,0,20,8,1,1,0,0
#DST_NOTE,1,0,100,520,20,8,0,255,255,255,255,1,0,0,0,0,0
"#,
    )
    .unwrap();
    fs::create_dir(dir.path().join("frames")).unwrap();
    fs::write(dir.path().join("frames/open.csv"), "#LANETOP,0\n").unwrap();
    fs::write(dir.path().join("frames/covered.csv"), "#LANETOP,60\n").unwrap();
    fs::write(dir.path().join("frames/legacy.csv"), "// No lane top override\n").unwrap();
    image::RgbaImage::from_pixel(20, 8, image::Rgba([255; 4]))
        .save(dir.path().join("note.png"))
        .unwrap();

    let profile = ProfileConfig::new_default("default", "Default", 1);
    let mut session =
        build_game_session(Arc::new(chart()), &profile, PlaySessionOptions::default());
    session.lift = 0.0;
    // Retain a nonzero saved SUDDEN+ amount in the disabled case as well.
    session.lane_cover = 0.25;

    for (frame, top) in [("open.csv", Some(0)), ("covered.csv", Some(60)), ("legacy.csv", None)] {
        let decoded = decode_beatoraja_skin_with_options(
            &entry,
            SkinKind::Play,
            &BTreeMap::new(),
            &BTreeMap::from([("Frame".to_string(), frame.to_string())]),
        )
        .unwrap();
        assert_eq!(decoded.document.note.as_ref().unwrap().lr2_lane_top, top);
        let source = &decoded.sources[0];
        let note_texture = TextureId(source.texture.0);
        let skin = SkinContext::from_manifest_and_document(
            SkinManifest::default(),
            decoded.document,
            [SkinDocumentTexture {
                source_id: source.source_id.clone(),
                texture: source.texture,
                source_size: source.size,
            }],
        );

        for sudden in [false, true] {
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
                let clip_top = plan.commands.iter().find_map(|command| match command {
                    DrawCommand::PushClip { rect } => Some(rect.y),
                    _ => None,
                });
                let note_rect = plan.commands.iter().find_map(|command| match command {
                    DrawCommand::Image { texture, rect, .. } if *texture == note_texture => {
                        Some(rect)
                    }
                    _ => None,
                });
                let visible =
                    note_rect.is_some_and(|rect| rect.y + rect.height > clip_top.unwrap_or(0.0));
                if let Some(top) = top {
                    assert_eq!(visible, now_ms > 500, "{frame}, SUDDEN+={sudden}, {now_ms} ms");
                    if now_ms > 500 {
                        let expected_top = top as f32 + (528 - top) as f32 * cover;
                        assert!(approx_eq(clip_top.unwrap() * 600.0, expected_top));
                    }
                } else {
                    assert_eq!(clip_top, None);
                    assert_eq!(visible, sudden || now_ms > 500);
                }
                if now_ms == 1_000 {
                    let rect = note_rect.unwrap();
                    assert!(approx_eq((rect.y + rect.height) * 600.0, 528.0));
                    assert!(approx_eq(rect.height * 600.0, 8.0));
                }
            }
        }
    }
}
