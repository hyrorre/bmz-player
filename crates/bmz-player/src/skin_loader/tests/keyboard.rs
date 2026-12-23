use super::*;
use bmz_chart::model::LongNoteMode;
use bmz_core::judge::Judge;
use bmz_core::lane::Lane;
use bmz_render::skin::{SkinDstEntry, SkinKeyProperty};
use bmz_render::snapshot::{
    DisplayJudgement, LongBodyState, NoteVisualKind, RenderSnapshot, VisibleLongNote, VisibleNote,
};

fn keyboard_skins() -> [(InputKeyMode, SessionMode, i32); 3] {
    [
        (InputKeyMode::K24, SessionMode::Normal, 16),
        (InputKeyMode::K48, SessionMode::Normal, 17),
        (InputKeyMode::K24, SessionMode::GBattle, 18),
    ]
}

#[test]
fn keyboard_slots_and_battle_are_independent_and_restore_saved_files() {
    let mut skin = SkinConfig {
        play24: "single.json".into(),
        play48: "double.json".into(),
        battle24: "battle.luaskin".into(),
        ..Default::default()
    };
    skin.battle24_files.insert("image".into(), "wheel.png".into());
    skin.play48_options.insert("side".into(), "right".into());
    let skin: SkinConfig = toml::from_str(&toml::to_string(&skin).unwrap()).unwrap();
    let select = |mode, session| play_skin_selection_for_session(&skin, mode, session);
    assert_eq!(select(InputKeyMode::K24, SessionMode::Normal).path, "single.json");
    assert_eq!(select(InputKeyMode::K24, SessionMode::Practice).path, "single.json");
    assert_eq!(select(InputKeyMode::K48, SessionMode::Normal).options["side"], "right");
    assert_eq!(select(InputKeyMode::K48, SessionMode::GBattle).path, "double.json");
    for session in [SessionMode::GBattle, SessionMode::AutoplayBattle] {
        let battle = select(InputKeyMode::K24, session);
        assert_eq!(battle.path, "battle.luaskin");
        assert_eq!(battle.files["image"], "wheel.png");
    }
}

#[test]
fn bundled_keyboard_skins_cover_all_columns_and_both_wheel_directions() {
    for (source, session, ty) in keyboard_skins() {
        let mode = if ty == 18 { KeyMode::K48 } else { source.raw() };
        let path = default_session_skin_path(&test_app_paths(), source, session);
        let decoded = decode_beatoraja_skin(&path, SkinKind::Play).unwrap();
        let doc = &decoded.document;
        assert_eq!(doc.skin_type, ty);
        if ty == 18 {
            for region in 0..2 {
                let id = |field: &str| format!("battle_{}p_{field}", region + 1);
                let text = |field: &str| doc.text.iter().find(|t| t.id == id(field)).unwrap();
                assert_eq!(text("judge").judge_region, Some(region));
                assert_eq!(text("timing").judge_timing_region, Some(region));
                assert_eq!(text("combo").number_ref, Some([104, 19224][region]));
                for field in ["player", "judge", "timing", "combo"] {
                    let entry = doc
                        .destination
                        .iter()
                        .find_map(|entry| match entry {
                            DestinationListEntry::Single(d) if d.id == id(field) => Some(d),
                            _ => None,
                        })
                        .unwrap();
                    let SkinDstEntry::Frame(f) = &entry.dst[0] else { panic!("missing field") };
                    let (left, right) = [(194, 515), (521, 842)][region];
                    assert!(f.x.unwrap() >= left && f.x.unwrap() + f.w.unwrap() <= right);
                }
            }
        }
        let note = doc.note.as_ref().unwrap();
        let n = mode.lane_count();
        for part in [
            &note.note,
            &note.lnstart,
            &note.lnend,
            &note.lnbody,
            &note.lnbody_active,
            &note.hcnstart,
            &note.hcnend,
            &note.hcnbody,
            &note.hcnbody_active,
            &note.hcnbody_reactive,
            &note.hcnbody_miss,
            &note.mine,
        ] {
            assert_eq!(part.len(), n);
            assert!(part.iter().all(|id| doc.image.iter().any(|image| image.id == *id)));
        }
        assert_eq!(note.dst.len(), n);
        assert_eq!(note.group.len(), n / 26);
        let lane_box = |i: usize| {
            let SkinDstEntry::Frame(f) = &note.dst[i] else { panic!("missing key geometry") };
            (f.x.unwrap(), f.w.unwrap())
        };
        for i in (0..n).step_by(26) {
            assert!(lane_box(i).1 > lane_box(i + 1).1);
            for j in i..i + 23 {
                assert!(lane_box(j).0 + lane_box(j).1 <= lane_box(j + 1).0);
            }
            let (x, w) = lane_box(i + 24);
            let (x2, w2) = lane_box(i + 25);
            assert_eq!(2 * x + w, 2 * x2 + w2);
            assert!(w > w2);
            assert_ne!(note.note[i + 24], note.note[i + 25]);
        }
        for kind in [SkinKeyProperty::KeyOn, SkinKeyProperty::Bomb] {
            let mut lanes = doc
                .destination
                .iter()
                .filter_map(|item| {
                    let DestinationListEntry::Single(d) = item else { return None };
                    kind.lane(
                        d.timer?,
                        bmz_core::key_mode::PlayKeyModes::from_import(mode).layout(),
                    )
                })
                .collect::<Vec<_>>();
            lanes.sort();
            let mut expected = mode.active_lanes().to_vec();
            expected.sort();
            assert_eq!(lanes, expected);
        }
    }
}

#[test]
#[ignore = "requires the installed Kaleid play24 and play48 skins"]
fn kaleid_keyboard_layouts_cover_every_key_and_wheel() {
    let root = test_app_paths().resource_dir.join("skins/Kaleid");
    let mut renderer = Renderer::default();
    for (mode, ty, file, sides) in [
        (KeyMode::K24, 16, "play24.luaskin", ["Info Side", "Wheel Side"]),
        (KeyMode::K48, 17, "play48.luaskin", ["1P Wheel Side", "2P Wheel Side"]),
    ] {
        for layout in ["Piano", "Separate"] {
            for (a, b) in
                [("Left", "Left"), ("Left", "Right"), ("Right", "Left"), ("Right", "Right")]
            {
                let options = BTreeMap::from([
                    ("Key Layout".into(), layout.into()),
                    (sides[0].into(), a.into()),
                    (sides[1].into(), b.into()),
                ]);
                let decoded = decode_beatoraja_skin_with_options(
                    &root.join(file),
                    SkinKind::Play,
                    &options,
                    &BTreeMap::new(),
                )
                .unwrap_or_else(|e| panic!("{file} {options:?}: {e:#}"));
                let doc = &decoded.document;
                assert_eq!(doc.skin_type, ty);
                let note = doc.note.as_ref().unwrap();
                let n = mode.lane_count();
                assert_eq!(note.dst.len(), n);
                let mut order = note.draw_order.clone();
                order.sort_unstable();
                assert_eq!(order, (1..=n as i32).collect::<Vec<_>>());
                let bounds = |i: usize| {
                    let SkinDstEntry::Frame(f) = &note.dst[i] else { panic!("missing geometry") };
                    (f.x.unwrap(), f.w.unwrap())
                };
                for start in (0..n).step_by(26) {
                    let wheel = if n == 52 && start == 0 { a } else { b };
                    assert_eq!(bounds(start + 24), bounds(start + 25));
                    assert_ne!(note.note[start + 24], note.note[start + 25]);
                    assert_eq!(bounds(start + 24).0 < bounds(start).0, wheel == "Left");
                    let (x, w) = bounds(start);
                    assert_eq!(bounds(start + 1).0 < x + w, layout == "Piano");
                    if layout == "Piano" {
                        let layer = |i: usize| {
                            note.draw_order.iter().position(|&id| id as usize == i + 1).unwrap()
                        };
                        assert!(layer(start + 1) > layer(start + 2));
                    }
                }
                for kind in [SkinKeyProperty::KeyOn, SkinKeyProperty::Hold, SkinKeyProperty::Bomb] {
                    let lanes = doc
                        .all_destinations(&doc.enabled_options())
                        .iter()
                        .filter_map(|d| {
                            kind.lane(
                                d.timer?,
                                bmz_core::key_mode::PlayKeyModes::from_import(mode).layout(),
                            )
                        })
                        .collect::<BTreeSet<_>>();
                    assert_eq!(
                        lanes,
                        mode.active_lanes().iter().copied().collect(),
                        "{file} {options:?}"
                    );
                }
                install_decoded_skin(&mut renderer, decoded, SkinManifest::default()).unwrap();
                assert_kaleid_keyboard_taps(&mut renderer, mode);
            }
        }
    }
}

fn assert_kaleid_keyboard_taps(renderer: &mut Renderer, mode: KeyMode) {
    let now = TimeUs(12_000_000);
    let mut frame = RenderSnapshot {
        time: now,
        play_elapsed_time: now,
        ready_elapsed_time: Some(now),
        resources_loaded: true,
        skin_attempt: bmz_render::snapshot::SkinAttemptState::resolved(
            bmz_core::key_mode::PlayKeyModes::from_import(mode),
        ),
        ..Default::default()
    };
    let mut images = |frame: &RenderSnapshot| {
        renderer.prepare_scene(AppSceneSnapshot::Play(frame.clone()));
        renderer
            .last_plan()
            .unwrap()
            .commands
            .iter()
            .filter(|c| matches!(c, DrawCommand::Image { .. }))
            .count()
    };
    let blank = images(&frame);
    for &lane in mode.active_lanes() {
        frame.visible_notes[lane.index()].push(VisibleNote {
            lane,
            time: now,
            y: 0.5,
            alpha: 1.,
            kind: NoteVisualKind::Tap,
            processed_judge: None,
            pms_miss_fall: None,
        });
        assert_eq!(images(&frame), blank + 1, "{mode:?} {lane:?}");
        frame.visible_notes[lane.index()].clear();
    }
}

/// Run explicitly with the unmodified beatoraja defaults under .local.
#[test]
#[ignore = "requires the beatoraja reference skins and an offscreen GPU"]
fn keyboard_render_default_and_reference_skins() {
    let paths = test_app_paths();
    let reference =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.local/beatoraja/skin/default");
    let output = std::env::var_os("BMZ_KEYBOARD_PREVIEW_DIR").map(PathBuf::from);
    if let Some(dir) = &output {
        fs::create_dir_all(dir).unwrap();
    }
    let mut cases = Vec::new();
    for (source, session, ty) in keyboard_skins() {
        let mode = if ty == 18 { KeyMode::K48 } else { source.raw() };
        cases.push((
            format!("bmz-{ty}"),
            mode,
            ty,
            default_session_skin_path(&paths, source, session),
        ));
    }
    for (name, mode, ty, file) in [
        ("json-24", KeyMode::K24, 16, "play24.json"),
        ("json-48", KeyMode::K48, 17, "play24double.json"),
        ("lua-24", KeyMode::K24, 16, "play24.luaskin"),
    ] {
        cases.push((name.into(), mode, ty, reference.join(file)));
    }
    let mut renderer = Renderer::default();
    renderer.set_default_font_search_paths(vec![paths.resource_dir.join("fonts")]);
    const W: u32 = 1280;
    const H: u32 = 720;
    renderer.attach_offscreen(bmz_render::renderer::SurfaceSize { width: W, height: H }).unwrap();
    for (name, mode, ty, path) in cases {
        let decoded = decode_beatoraja_skin(&path, SkinKind::Play)
            .unwrap_or_else(|error| panic!("{name}: {error:#}"));
        assert_eq!(decoded.document.skin_type, ty);
        let note = decoded.document.note.as_ref().unwrap();
        assert_eq!(note.note.len(), mode.lane_count(), "{name}");
        assert!(note.dst.len() >= mode.lane_count(), "{name}");
        install_decoded_skin(&mut renderer, decoded, SkinManifest::default()).unwrap();
        let now = TimeUs(12_000_000);
        let mut frame = RenderSnapshot {
            time: now,
            play_elapsed_time: now,
            ready_elapsed_time: Some(now),
            duration: TimeUs(105_000_000),
            resources_loaded: true,
            skin_attempt: bmz_render::snapshot::SkinAttemptState::resolved(
                bmz_core::key_mode::PlayKeyModes::from_import(mode),
            ),
            title: format!("BMZ   /   {}", mode.as_str()),
            artist: "Keyboard test".into(),
            now_bpm: 150.,
            combo: 123,
            ex_score: 246,
            total_notes: 600,
            gauge: 78.,
            hispeed: 2.5,
            ..Default::default()
        };
        if ty == 18 {
            frame.skin_attempt = bmz_render::snapshot::SkinAttemptState::resolved(
                bmz_core::key_mode::PlayKeyModes::try_new(
                    bmz_core::key_mode::SourceKeyMode::new(KeyMode::K24),
                    bmz_core::key_mode::KeyTransformation::OpponentBattle,
                )
                .unwrap(),
            );
            frame.opponent = Some(bmz_render::snapshot::OpponentRenderSnapshot {
                combo: 456,
                max_combo: 500,
                ..Default::default()
            });
        }
        let render = |renderer: &mut Renderer, snapshot: &RenderSnapshot, suffix: &str| {
            renderer.render_scene(AppSceneSnapshot::Play(snapshot.clone())).unwrap();
            let pixels = renderer.read_offscreen_rgba().unwrap();
            if let Some(dir) = &output {
                image::save_buffer(
                    dir.join(format!("{name}-{suffix}.png")),
                    &pixels,
                    W,
                    H,
                    image::ColorType::Rgba8,
                )
                .unwrap();
            }
            pixels
        };
        let diff = |a: &[u8], b: &[u8]| {
            a.as_chunks::<4>()
                .0
                .iter()
                .zip(b.as_chunks::<4>().0)
                .filter(|(x, y)| x[..3] != y[..3])
                .count()
        };
        let blank = render(&mut renderer, &frame, "base");
        let before = renderer.last_plan().unwrap().commands.len();
        for (i, &lane) in mode.active_lanes().iter().enumerate() {
            let y = 0.12 + (i % 13) as f32 * 0.058;
            frame.visible_notes[lane.index()].push(VisibleNote {
                lane,
                time: now,
                y,
                alpha: 1.,
                kind: NoteVisualKind::Tap,
                processed_judge: None,
                pms_miss_fall: None,
            });
        }
        let notes = render(&mut renderer, &frame, "notes");
        assert!(
            renderer.last_plan().unwrap().commands.len() >= before + mode.lane_count(),
            "{name}"
        );
        for &lane in mode.active_lanes().iter().filter(|l| l.is_wheel() || mode.side_key(**l) == 12)
        {
            frame.keyon_ms[lane.index()] = Some(60);
        }
        let beams = render(&mut renderer, &frame, "beams");
        for &lane in [Lane::Key1, Lane::Key17, Lane::WheelUp, Lane::Key48]
            .iter()
            .filter(|lane| mode.active_lanes().contains(lane))
        {
            frame.visible_long_notes.push(VisibleLongNote {
                lane,
                mode: LongNoteMode::Hcn,
                head_y: 0.24,
                tail_y: 0.74,
                tail_clipped: false,
                alpha: 1.,
                body_state: LongBodyState::HcnActive,
            });
            frame.hold_ms[lane.index()] = Some(80);
        }
        let longs = render(&mut renderer, &frame, "long");
        frame.recent_judgements.push(DisplayJudgement {
            lane: Lane::Key12,
            judge: Judge::PGreat,
            side: None,
            text: "PGREAT".into(),
            combo: 123,
            delta_us: 0,
            time: TimeUs(now.0 - 50_000),
            is_miss: false,
            timing_ms_suppressed: false,
        });
        if ty == 18 {
            frame.recent_judgements.push(DisplayJudgement {
                lane: Lane::WheelUp2,
                judge: Judge::Great,
                side: Some(bmz_core::judge::TimingSide::Slow),
                text: "GREAT".into(),
                combo: 456,
                delta_us: 32_000,
                ..frame.recent_judgements[0].clone()
            });
        }
        let judge = render(&mut renderer, &frame, "judge");
        if ty == 18 {
            let changed = |xs: std::ops::Range<usize>, ys: std::ops::Range<usize>| {
                ys.map(|y| {
                    let start = (y * W as usize + xs.start) * 4;
                    let end = (y * W as usize + xs.end) * 4;
                    diff(&longs[start..end], &judge[start..end])
                })
                .sum::<usize>()
            };
            assert!(changed(234..364, 389..418) > 50);
            assert!(changed(561..691, 389..418) > 50);
            assert!(changed(594..793, 367..384) > 20);
        }
        frame.lift = 0.1;
        let lift = render(&mut renderer, &frame, "lift");
        frame.lane_cover = 0.25;
        frame.lanecover_enabled = true;
        let cover = render(&mut renderer, &frame, "cover");
        let counts = [
            diff(&blank, &notes),
            diff(&notes, &beams),
            diff(&beams, &longs),
            diff(&longs, &judge),
            diff(&judge, &lift),
            diff(&lift, &cover),
        ];
        eprintln!("{name} changed pixels [notes, beams, holds, judge, lift, cover] {counts:?}");
        assert!(counts.into_iter().all(|n| n > 100), "{name}");
    }
}
