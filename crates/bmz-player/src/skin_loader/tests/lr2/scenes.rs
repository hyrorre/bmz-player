use super::*;

#[test]
fn lr2_notes_offset_resizes_the_shared_lane_and_keeps_ln_caps_joined() {
    use bmz_core::lane::{KeyMode, Lane};
    use bmz_render::plan::Color;
    use bmz_render::skin::NotesOffsetCenter;
    use bmz_render::skin_offset::SkinOffsetValue;
    use bmz_render::snapshot::{NoteVisualKind, RenderSnapshot, VisibleNote};

    let root = unique_test_dir("lr2-notes-offset");
    fs::create_dir_all(&root).unwrap();
    let path = root.join("play.lr2skin");
    fs::write(
        &path,
        "#INFORMATION,0,Notes offset,Test\n\
         #DST_NOTE,1,0,100,300,20,10,0,255,255,255,255,1,0,0,0,0,0,0,0,0,30,42\n\
         #DST_NOTE,2,0,120,300,20,10,0,255,255,255,255,1,0,0,0,0,0\n",
    )
    .unwrap();
    let mut state = SkinDrawState::default();
    state.skin_offsets.set(30, SkinOffsetValue { h: 8, ..Default::default() });
    state.skin_offsets.set(42, SkinOffsetValue { x: 3, ..Default::default() });
    for (center, y) in [
        (NotesOffsetCenter::Skin, 292.0),
        (NotesOffsetCenter::Bottom, 292.0),
        (NotesOffsetCenter::Center, 296.0),
        (NotesOffsetCenter::Top, 300.0),
    ] {
        let mut runtime = LuaLoadRuntimeState::default();
        runtime.skin_numeric.notes_offset_center = center;
        let doc = decode_beatoraja_skin_with_options_and_runtime_state(
            &path,
            SkinKind::Play,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &runtime,
        )
        .unwrap()
        .document;
        let defs = crate::ui::SceneSkinDefs::from_play_document(Some(&doc));
        let mut notes = defs.offset.iter().filter(|offset| offset.name == "Notes offset");
        assert_eq!(notes.next().unwrap().id, 30);
        assert!(notes.next().is_none());
        let (w, h) = (doc.w as f32, doc.h as f32);
        let skin = SkinContext::from_manifest_and_document(SkinManifest::default(), doc, []);
        for (lane, x) in [(Lane::Key1, 103.0), (Lane::Key2, 123.0)] {
            let cap = |progress| {
                skin.note_rect_for_progress(
                    lane,
                    bmz_core::key_mode::LayoutKeyMode::K7,
                    progress,
                    10.0 / h,
                    &state,
                )
                .unwrap()
            };
            let head = cap(0.0);
            assert!((head.x * w - x).abs() < 0.001, "{center:?} {head:?}");
            assert!((head.y * h - y).abs() < 0.001, "{center:?} {head:?}");
            assert!((head.height * h - 18.0).abs() < 0.001);
            let tail = cap(0.5);
            let body = skin
                .note_body_rect(lane, bmz_core::key_mode::LayoutKeyMode::K7, 0.0, 0.5, &state)
                .unwrap();
            assert!((body.y - (tail.y + tail.height)).abs() < 0.0001);
            assert!((body.y + body.height - head.y).abs() < 0.0001);
        }
        let mut snapshot = RenderSnapshot {
            skin_attempt: bmz_render::snapshot::SkinAttemptState::resolved(
                bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7),
            ),
            show_hidden_notes: true,
            skin_offsets: state.skin_offsets,
            ..Default::default()
        };
        for kind in [NoteVisualKind::Invisible, NoteVisualKind::ReplayInput(None)] {
            snapshot.visible_notes[Lane::Key1.index()].push(VisibleNote {
                lane: Lane::Key1,
                time: TimeUs(0),
                y: 0.0,
                alpha: 0.5,
                kind,
                processed_judge: None,
                pms_miss_fall: None,
            });
        }
        let plan = DrawPlan::from_scene_with_skin(
            &AppSceneSnapshot::Play(snapshot),
            &skin,
            &mut DynamicTimerRuntime::default(),
        );
        let hidden_y = if center == NotesOffsetCenter::Skin { 300.0 } else { y };
        for (outline, top) in [
            (Color::rgba(1.0, 165.0 / 255.0, 0.0, 0.5), hidden_y),
            (Color::rgba(1.0, 1.0, 1.0, 0.5), y),
        ] {
            let edges = plan.commands.iter().filter_map(|command| match command {
                DrawCommand::Rect { rect, color } if *color == outline => Some(rect.y * h),
                _ => None,
            });
            assert_eq!(edges.clone().count(), 4);
            assert!((edges.reduce(f32::min).unwrap() - top).abs() < 0.001);
        }
    }
}

#[test]
fn lr2_cache_tracks_deferred_image_conditions_without_shifting_later_slots() {
    let root = unique_test_dir("lr2-runtime-image-cache");
    fs::create_dir_all(&root).unwrap();
    let path = root.join("play.lr2skin");
    fs::write(
        &path,
        "#INFORMATION,0,test,test\n\
         #IF,1242\n#INCLUDE,early.csv\n#ELSE\n#IMAGE,other.png\n#ENDIF\n\
         #IMAGE,tail.png\n#SRC_IMAGE,0,1,0,0,10,10,1,1,0,0\n\
         #DST_IMAGE,0,0,0,0,10,10,0,255,255,255,255,1\n",
    )
    .unwrap();
    fs::write(root.join("early.csv"), "#IMAGE,early.png\n").unwrap();
    let cache = Arc::new(Mutex::new(SkinDocumentCache::default()));
    for (enabled, status) in [
        (false, DocumentCacheStatus::Miss),
        (true, DocumentCacheStatus::Miss),
        (false, DocumentCacheStatus::Hit),
    ] {
        let mut runtime = LuaLoadRuntimeState::default();
        runtime.option_values.insert(1242, enabled);
        let loaded = load_skin_document(
            &path,
            SkinKind::Play,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &runtime,
            Some(cache.clone()),
        )
        .unwrap();
        assert_eq!(loaded.cache_status, status);
        assert_eq!(loaded.document.source.len(), 2);
        assert_eq!(loaded.document.source[0].path, if enabled { "early.png" } else { "other.png" });
        assert_eq!(loaded.document.source[1].path, "tail.png");
        assert_eq!(loaded.document.image[0].src, "1");
    }
}

#[test]
fn lr2_play_cache_uses_chart_keys_for_graph_includes_and_image_indices() {
    let root = unique_test_dir("bmz-lr2-play-mode-cache");
    fs::create_dir_all(&root).unwrap();
    let path = root.join("play.lr2skin");
    fs::write(root.join("five.csv"), "#IMAGE,five.png\n").unwrap();
    fs::write(
        &path,
        "#INFORMATION,0,test,test\n\
         #IF,161,39\n#SETOPTION,950,-1\n#ENDIF\n\
         #IF,950\n#INCLUDE,five.csv\n#ELSEIF,160\n#IMAGE,seven.png\n\
         #ELSE\n#IMAGE,other.png\n#ENDIF\n\
         #IMAGE,tail.png\n#SRC_IMAGE,0,1,0,0,10,10,1,1,0,0\n\
         #DST_IMAGE,0,0,0,0,10,10,0,255,255,255,255,2\n",
    )
    .unwrap();
    let cache = Arc::new(Mutex::new(SkinDocumentCache::default()));
    for (keys, graph, expected, status) in [
        (None, "On", "seven.png", DocumentCacheStatus::Miss),
        (Some(5), "On", "five.png", DocumentCacheStatus::Miss),
        (Some(5), "On", "five.png", DocumentCacheStatus::Hit),
        (Some(5), "Off", "other.png", DocumentCacheStatus::Miss),
        (Some(7), "On", "seven.png", DocumentCacheStatus::Hit),
        (Some(6), "On", "seven.png", DocumentCacheStatus::Hit),
        (Some(4), "On", "seven.png", DocumentCacheStatus::Hit),
        (Some(8), "On", "seven.png", DocumentCacheStatus::Hit),
    ] {
        let mut runtime = LuaLoadRuntimeState::default();
        if let Some(keys) = keys {
            runtime.number_values.insert(bmz_render::skin::SKIN_REF_BMZ_KEY_MODE, keys);
        }
        let loaded = load_skin_document(
            &path,
            SkinKind::Play,
            &BTreeMap::from([("Score Graph".into(), graph.into())]),
            &BTreeMap::new(),
            &runtime,
            Some(cache.clone()),
        )
        .unwrap();
        assert_eq!(loaded.cache_status, status, "{keys:?} {graph}");
        assert_eq!(loaded.document.source.len(), 2);
        assert_eq!(loaded.document.source[0].path, expected, "{keys:?} {graph}");
        assert_eq!(loaded.document.source[1].path, "tail.png");
        assert_eq!(loaded.document.image[0].src, "1");
    }
}

#[test]
fn lr2_decide_provider_fills_course_slots_without_overwriting_normal_images() {
    let root = unique_test_dir("lr2-course-continue");
    fs::create_dir_all(&root).unwrap();
    let path = root.join("decide.lr2skin");
    for file in ["normal.png", "course.png", "mark.png"] {
        fs::write(root.join(file), []).unwrap();
    }
    fs::write(
        &path,
        "#INFORMATION,6,test,test\n#IF,290\n#IMAGE,course.png\n\
         #IF,100\n#IMAGE,mark.png\n#ENDIF\n#ELSE\n#IMAGE,normal.png\n#ENDIF\n",
    )
    .unwrap();
    let mut state = LuaLoadRuntimeState::default();
    let cache = Arc::new(Mutex::new(SkinDocumentCache::default()));
    for _ in 0..2 {
        let assets = resolve_lr2_continue_assets(&path, &state, Some(cache.clone())).unwrap();
        assert!(assets.sources["0"].path.ends_with("normal.png"));
        assert!(assets.sources["1"].path.ends_with("mark.png"));
    }
    state.option_values.insert(290, false);
    let assets = resolve_lr2_continue_assets(&path, &state, Some(cache)).unwrap();
    assert_eq!(assets.sources.len(), 1);
    assert!(assets.sources["0"].path.ends_with("normal.png"));
}

#[test]
fn lr2_play_cache_separates_dynamic_and_local_battle_scratch_branches() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("play.lr2skin");
    fs::write(
        &path,
        "#INFORMATION,0,test,test\n#IF,57\n#IMAGE,auto.png\n#ELSE\n#IMAGE,manual.png\n#ENDIF\n\
         #SRC_IMAGE,0,0,0,0,10,10,1,1,0,0\n\
         #IF,57\n#DST_IMAGE,0,0,0,0,10,10,0,255,255,255,255,1\n#ENDIF\n",
    )
    .unwrap();
    for states in [[None, Some(false), Some(true)], [Some(false), None, Some(true)]] {
        let cache = Arc::new(Mutex::new(SkinDocumentCache::default()));
        for expected in [DocumentCacheStatus::Miss, DocumentCacheStatus::Hit] {
            for right in states {
                let mut runtime = LuaLoadRuntimeState::default();
                if let Some(on) = right {
                    runtime.option_values.extend([(54, true), (55, false), (56, !on), (57, on)]);
                }
                let loaded = load_skin_document(
                    &path,
                    SkinKind::Play,
                    &BTreeMap::new(),
                    &BTreeMap::new(),
                    &runtime,
                    Some(cache.clone()),
                )
                .unwrap();
                assert_eq!(loaded.cache_status, expected, "{right:?}");
                let files: Vec<_> =
                    loaded.document.source.iter().map(|s| s.path.as_str()).collect();
                // LR2 allocates IMAGE slots against the load-time snapshot.
                // An absent flag still keeps the dynamic DST for draw time,
                // whereas an explicit false removes it altogether.
                assert_eq!(files, [if right == Some(true) { "auto.png" } else { "manual.png" }]);
                assert_eq!(loaded.document.destination.len(), usize::from(right != Some(false)));
            }
        }
    }
}

#[test]
fn lr2_continue_provider_accepts_single_custom_offset() {
    let root = unique_test_dir("bmz-lr2-continue-single-offset");
    let select_dir = root.join("Select");
    fs::create_dir_all(&select_dir).unwrap();
    fs::write(select_dir.join("background.png"), []).unwrap();
    let path = select_dir.join("select.lr2skin");
    fs::write(
        &path,
        "#INFORMATION,5,test,test\n#CUSTOMOFFSET,Position,40,1,1,0,0,0,0\n#IMAGE,background.png\n",
    )
    .unwrap();
    let assets = resolve_lr2_continue_assets(&path, &LuaLoadRuntimeState::default(), None).unwrap();
    let source = &assets.sources["0"];
    assert!(Path::new(&source.path).is_file(), "{}", source.path);
}

#[test]
fn lr2_result_cache_follows_clear_assets_and_canvas_selection() {
    let root = unique_test_dir("bmz-lr2-result-cache");
    fs::create_dir_all(&root).unwrap();
    let path = root.join("result.lr2skin");
    fs::write(&path, "#INFORMATION,7,test,test\n#IF,90\n#IMAGE,clear.png\n#ELSE\n#IMAGE,fail.png\n#ENDIF\n#SRC_IMAGE,0,0,0,0,10,10,1,1,0,0\n#DST_IMAGE,0,0,0,0,10,10\n").unwrap();
    let cache = Arc::new(Mutex::new(SkinDocumentCache::default()));
    let load = |clear: bool, options: &BTreeMap<String, String>| {
        let runtime = LuaLoadRuntimeState {
            option_values: BTreeMap::from([(90, clear), (91, !clear)]),
            ..Default::default()
        };
        load_skin_document(
            &path,
            SkinKind::Result,
            options,
            &BTreeMap::new(),
            &runtime,
            Some(cache.clone()),
        )
        .unwrap()
    };
    let first = load(true, &BTreeMap::new());
    assert_eq!(first.document.source[0].path, "clear.png");
    assert_eq!(load(true, &BTreeMap::new()).cache_status, DocumentCacheStatus::Hit);
    let fail = load(false, &BTreeMap::new());
    assert_eq!(fail.cache_status, DocumentCacheStatus::Miss);
    assert_eq!(fail.document.source[0].path, "fail.png");
    let hd = load(false, &BTreeMap::from([("LR2 Resolution (BMZ)".into(), "1280x720".into())]));
    assert_eq!(hd.cache_status, DocumentCacheStatus::Miss);
    assert_eq!((hd.document.w, hd.document.h), (1280, 720));
}

#[test]
fn lr2_result_cache_follows_rank_branch_changes() {
    let root = unique_test_dir("bmz-lr2-result-rank-cache");
    fs::create_dir_all(&root).unwrap();
    let path = root.join("result.lr2skin");
    fs::write(&path, "#INFORMATION,7,test,test\n#IF,300\n#IMAGE,aaa.png\n#ELSEIF,301\n#IMAGE,aa.png\n#ELSE\n#IMAGE,other.png\n#ENDIF\n").unwrap();
    let cache = Arc::new(Mutex::new(SkinDocumentCache::default()));
    for (rank, expected, status) in [
        (-1, "other.png", DocumentCacheStatus::Miss), // Startup preload has no score.
        (300, "aaa.png", DocumentCacheStatus::Miss),
        (300, "aaa.png", DocumentCacheStatus::Hit),
        (301, "aa.png", DocumentCacheStatus::Miss),
        (307, "other.png", DocumentCacheStatus::Hit),
        (300, "aaa.png", DocumentCacheStatus::Hit),
    ] {
        let runtime = LuaLoadRuntimeState {
            option_values: (300..=308).map(|option| (option, option == rank)).collect(),
            ..Default::default()
        };
        let loaded = load_skin_document(
            &path,
            SkinKind::Result,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &runtime,
            Some(cache.clone()),
        )
        .unwrap();
        assert_eq!(loaded.document.source[0].path, expected);
        assert_eq!(loaded.cache_status, status);
    }
}

#[test]
fn lr2_added_scene_assets_default() {
    assert_scene_assets(&[
        ("LR2/Select/select.lr2skin", SkinKind::Select),
        ("LR2/Result/result.lr2skin", SkinKind::Result),
    ]);
}

#[test]
fn lr2_added_scene_assets_wmix_select() {
    assert_scene_assets(&[("WMIX_HD/select/select.lr2skin", SkinKind::Select)]);
}

#[test]
fn lr2_added_scene_assets_wmix_results() {
    assert_scene_assets(&[
        ("WMIX_HD/result/WMIX_RESULT.lr2skin", SkinKind::Result),
        ("WMIX_HD/courseresult/courseresult.lr2skin", SkinKind::Result),
    ]);
}

#[test]
fn lr2_added_scene_assets_seraphic() {
    assert_scene_assets(&[
        ("Seraphic/Select/[+]select.lr2skin", SkinKind::Select),
        ("Seraphic/Result/[+]result.lr2skin", SkinKind::Result),
    ]);
}

#[test]
fn lr2_added_scene_assets_ecbe() {
    assert_scene_assets(&[("ECBE/Select/select.lr2skin", SkinKind::Select)]);
}

#[test]
fn lr2_added_scene_assets_litone() {
    assert_scene_assets(&[
        ("LITONE5/Select/select.lr2skin", SkinKind::Select),
        ("LITONE5/Play/AC9.lr2skin", SkinKind::Play),
    ]);
}

fn assert_scene_assets(cases: &[(&str, SkinKind)]) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/skins");
    for &(relative, kind) in cases {
        let path = root.join(relative);
        if !path.is_file() {
            eprintln!("SKIP missing {relative}");
            continue;
        }
        let options = if relative.starts_with("WMIX_HD") {
            BTreeMap::from([("LR2 Resolution (BMZ)".into(), "1280x720".into())])
        } else {
            BTreeMap::new()
        };
        let runtime_state = LuaLoadRuntimeState {
            option_values: BTreeMap::from([(90, true), (91, false)]),
            ..Default::default()
        };
        let decoded = decode_beatoraja_skin_request(BeatorajaSkinDecodeRequest {
            skin_path: &path,
            kind,
            options: &options,
            files: &BTreeMap::new(),
            runtime_state: &runtime_state,
            document_cache: None,
            source_cache: None,
            texture_cache: None,
            font_cache: None,
            installed_fonts: None,
            library_roots: std::slice::from_ref(&root),
            pinned_sources: None,
        })
        .unwrap_or_else(|error| panic!("{relative}: {error:#}"));
        assert!(
            decoded.sources.iter().any(|source| source.source_id == "0"),
            "{relative}: primary atlas was not decoded"
        );
        eprintln!("{relative}: {} decoded image sources", decoded.sources.len());
        if relative == "LR2/Select/select.lr2skin" {
            assert!(
                decoded.sources.iter().any(|source| source.source_id == "2"),
                "sibling Decide atlas"
            );
        }
    }
}
