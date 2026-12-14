use super::*;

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
