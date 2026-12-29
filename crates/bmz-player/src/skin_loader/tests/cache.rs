use super::*;

#[test]
fn chart_texture_ids_are_shared_with_skin_allocator_and_retired_explicitly() {
    let mut cache = SkinGpuTextureCache::default();
    let (texture, lease) = cache.reserve_chart_texture();
    let (other, other_lease) = cache.reserve_chart_texture();
    assert_ne!(texture, other);
    assert!(!cache.release_chart_texture(texture));
    assert!(!cache.evict_unused(&HashSet::new()).contains(&texture));
    drop(lease);
    // Even unleased external IDs must be removed from the renderer before reuse.
    assert!(!cache.evict_unused(&HashSet::new()).contains(&texture));
    cache.clear();
    let third = cache.allocate_texture_id(SkinKind::Select);
    assert_ne!(third, texture);
    assert_ne!(third, other);
    assert!(cache.release_chart_texture(texture));
    assert_eq!(cache.allocate_texture_id(SkinKind::Select), texture);
    drop(other_lease);
    assert!(cache.release_chart_texture(other));
}

#[test]
fn frame_sequence_cache_reuses_pixels_and_tracks_order_grid_and_backing_changes() {
    let root = tempfile::tempdir().unwrap();
    let a = root.path().join("a.png");
    let b = root.path().join("b.png");
    fs::write(&a, b"first").unwrap();
    fs::write(&b, b"second").unwrap();
    let paths = vec![a.clone(), b.clone()];
    let key = skin_frame_sequence_cache_key(&paths, 2).unwrap();
    assert_ne!(key, skin_frame_sequence_cache_key(&[b.clone(), a.clone()], 2).unwrap());
    assert_ne!(key, skin_frame_sequence_cache_key(&paths, 1).unwrap());
    assert_ne!(key, skin_source_asset_cache_key(&a, false).unwrap());
    let cache = Arc::new(Mutex::new(SkinSourceAssetCache::default()));
    let image = RgbaImageAsset { width: 2, height: 1, pixels: vec![255; 8] };
    assert_eq!(
        load_source_asset_with_cache_key(Some(key.clone()), Some(&cache), || Ok(image.clone()))
            .unwrap()
            .1,
        SourceCacheStatus::Miss
    );
    assert_eq!(
        load_source_asset_with_cache_key(Some(key.clone()), Some(&cache), || panic!(
            "must reuse atlas"
        ))
        .unwrap()
        .1,
        SourceCacheStatus::Hit
    );
    fs::write(&b, b"replacement of different length").unwrap();
    assert_ne!(key, skin_frame_sequence_cache_key(&paths, 2).unwrap());
    assert!(skin_frame_sequence_cache_key(&[PathBuf::from("bmz://lr2/empty"), a], 2).is_some());
}

#[test]
fn frame_sequence_gpu_cache_bypasses_decode_of_all_frames() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("skin.json");
    let frames = vec![root.path().join("a.png"), root.path().join("b.png")];
    for frame in &frames {
        fs::write(frame, b"not a PNG").unwrap();
    }
    fs::write(
        &path,
        r#"{"source":[{"id":"a","path":"a.png"}],
        "sourceFrames":{"a":{"paths":["a.png","b.png"],"columns":2}},
        "image":[{"id":"image","src":"a"}],
        "destination":[{"id":"image","dst":[{"x":0,"y":0,"w":10,"h":10}]}]}"#,
    )
    .unwrap();
    let textures = Arc::new(Mutex::new(SkinGpuTextureCache::default()));
    textures.lock().unwrap().insert(
        skin_frame_sequence_cache_key(&frames, 2).unwrap(),
        SkinTextureId(12345),
        SkinImageSize { width: 4.0, height: 2.0 },
    );
    let decoded = decode_beatoraja_skin_with_options_and_runtime_state_and_caches(
        &path,
        SkinKind::Play,
        &BTreeMap::new(),
        &BTreeMap::new(),
        &Default::default(),
        None,
        None,
        Some(textures),
        None,
        None,
    )
    .unwrap();
    assert_eq!(decoded.stats.source_texture_cache_hits, 1);
    assert_eq!(decoded.stats.decoded_source_bytes, 0);
    assert_eq!(decoded.sources[0].texture, SkinTextureId(12345));
    assert!(decoded.sources[0].asset.is_none());
}

#[test]
fn lr2_continue_source_changes_invalidate_document_cache() {
    let root = unique_test_dir("lr2-result-continue-cache");
    fs::create_dir_all(&root).unwrap();
    let path = root.join("result.lr2skin");
    fs::write(&path, "#INFORMATION,7,test,test\n#IMAGE,CONTINUE\n").unwrap();
    let cache = Arc::new(Mutex::new(SkinDocumentCache::default()));
    for (name, key) in
        [("first.png", [0, 255, 0]), ("second.png", [0, 0, 0]), ("second.png", [255, 0, 0])]
    {
        let source = bmz_render::skin::SkinSourceDef {
            id: "0".into(),
            path: root.join(name).to_string_lossy().into_owned(),
            lr2_color_key: Some(key),
            ..Default::default()
        };
        let state = LuaLoadRuntimeState {
            lr2_continue_assets: bmz_skin::Lr2ContinueAssets {
                sources: BTreeMap::from([("0".into(), source.clone())]),
                ..Default::default()
            }
            .into(),
            ..Default::default()
        };
        let loaded = load_skin_document(
            &path,
            SkinKind::Result,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &state,
            Some(cache.clone()),
        )
        .unwrap();
        assert_eq!(loaded.cache_status, DocumentCacheStatus::Miss);
        assert_eq!(loaded.document.source[0], source);
        assert_eq!(
            load_skin_document(
                &path,
                SkinKind::Result,
                &BTreeMap::new(),
                &BTreeMap::new(),
                &state,
                Some(cache.clone()),
            )
            .unwrap()
            .cache_status,
            DocumentCacheStatus::Hit
        );
    }
}

#[test]
fn lr2_play_mode_invalidates_documents_and_random_includes_are_not_cached() {
    let root = unique_test_dir("bmz-lr2-play-mode-cache");
    fs::create_dir_all(&root).unwrap();
    let path = root.join("play.lr2skin");
    fs::write(
        &path,
        "#INFORMATION,0,test,test\n#IF,32\n#IMAGE,normal.png\n#ELSE\n#IMAGE,auto.png\n#ENDIF\n",
    )
    .unwrap();
    let cache = Arc::new(Mutex::new(SkinDocumentCache::default()));
    let load = |autoplay: bool| {
        load_skin_document(
            &path,
            SkinKind::Play,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &LuaLoadRuntimeState {
                option_values: BTreeMap::from([(32, !autoplay), (33, autoplay)]),
                ..Default::default()
            },
            Some(cache.clone()),
        )
        .unwrap()
    };
    assert_eq!(load(false).cache_status, DocumentCacheStatus::Miss);
    assert_eq!(load(false).cache_status, DocumentCacheStatus::Hit);
    let auto = load(true);
    assert_eq!(auto.cache_status, DocumentCacheStatus::Miss);
    assert_eq!(auto.document.source[0].path, "auto.png");
    assert_eq!(load(true).cache_status, DocumentCacheStatus::Hit);
    let random = root.join("random.lr2skin");
    fs::write(&random, "#INFORMATION,0,test,test\n#INCLUDE,part-*.csv\n").unwrap();
    fs::write(root.join("part-1.csv"), "#IMAGE,one.png\n").unwrap();
    fs::write(root.join("part-2.csv"), "#IMAGE,two.png\n").unwrap();
    for _ in 0..2 {
        let result = load_skin_document(
            &random,
            SkinKind::Play,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &LuaLoadRuntimeState::default(),
            Some(cache.clone()),
        )
        .unwrap();
        assert_eq!(result.cache_status, DocumentCacheStatus::Uncacheable);
        assert_eq!(result.document.source.len(), 1);
    }
}

#[test]
fn skin_numbers_invalidate_lua_documents_but_notes_center_is_applied_after_cache_lookup() {
    use bmz_render::skin::{DestinationListEntry, NotesOffsetCenter};

    let root = unique_test_dir("skin-number-cache");
    fs::create_dir_all(&root).unwrap();
    let path = root.join("play.lua");
    fs::write(
        &path,
        r#"
        if not skin_config then
            return {type=0, number={{name="Size", min=1, max=10, def=2}}}
        end
        return {type=0, input=rawget(skin_config.number, "Size"),
            note={id="notes",dst={{x=0,y=0,w=5,h=100}}},
            destination={{id="notes",offset=30,offsetcenter=9}}}
        "#,
    )
    .unwrap();
    let cache = Arc::new(Mutex::new(SkinDocumentCache::default()));
    for (number, center, hits) in [
        (5, NotesOffsetCenter::Bottom, 0),
        (5, NotesOffsetCenter::Top, 1),
        (9, NotesOffsetCenter::Center, 0),
        (5, NotesOffsetCenter::Skin, 1),
    ] {
        let mut state = LuaLoadRuntimeState::default();
        state.skin_numeric.notes_offset_center = center;
        state.skin_numeric.number.insert("Size".into(), number);
        let decoded = decode_beatoraja_skin_with_options_and_runtime_state_and_caches(
            &path,
            SkinKind::Play,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &state,
            Some(cache.clone()),
            None,
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(decoded.stats.document_cache_hits, hits);
        assert_eq!(decoded.document.input, number);
        assert_eq!(decoded.document.notes_offset_center, center);
        let DestinationListEntry::Single(dst) = &decoded.document.destination[0] else { panic!() };
        assert_eq!(dst.offset_center, 9);
    }
}

#[test]
fn screen_dimensions_invalidate_only_documents_with_load_time_reads() {
    let root = unique_test_dir("screen-dimensions-cache");
    fs::create_dir_all(&root).unwrap();
    for (name, source, dependent) in [
        (
            "dependent",
            "local s=require('main_state'); return {type=5,name=tostring(s.screen_width()/s.screen_height())}",
            true,
        ),
        ("independent", "return {type=5,name='independent'}", false),
    ] {
        let path = root.join(format!("{name}.lua"));
        fs::write(&path, source).unwrap();
        let cache = Arc::new(Mutex::new(SkinDocumentCache::default()));
        let decode = |screen_size| {
            decode_beatoraja_skin_with_options_and_runtime_state_and_caches(
                &path,
                SkinKind::Select,
                &BTreeMap::new(),
                &BTreeMap::new(),
                &LuaLoadRuntimeState { screen_size, ..Default::default() },
                Some(cache.clone()),
                None,
                None,
                None,
                None,
            )
            .unwrap()
        };
        let first = decode([1920, 1080]);
        assert_eq!(first.load_dependencies.screen_size.is_some(), dependent);
        assert_eq!(decode([1920, 1080]).stats.document_cache_hits, 1);
        let resized = decode([800, 600]);
        assert_eq!(resized.stats.document_cache_hits, usize::from(!dependent));
        if dependent {
            assert_ne!(first.document.name, resized.document.name);
            assert_eq!(resized.load_dependencies.screen_size, Some([800, 600]));
        }
    }
}

#[test]
fn play_audio_mixer_invalidates_only_load_time_reads() {
    let root = unique_test_dir("lua-mixer-cache");
    fs::create_dir_all(&root).unwrap();
    for (name, source, dependent) in [
        (
            "profile",
            "local s=require('main_state'); return {type=5,name=tostring(s.effect_supported())..s.equalizer_gain(0)}",
            true,
        ),
        (
            "static",
            "local s=require('main_state'); return {type=5,name=tostring(s.equalizer_bands())}",
            false,
        ),
    ] {
        let path = root.join(format!("{name}.lua"));
        fs::write(&path, source).unwrap();
        let cache = Arc::new(Mutex::new(SkinDocumentCache::default()));
        let decode = |state: &LuaLoadRuntimeState| {
            decode_beatoraja_skin_with_options_and_runtime_state_and_caches(
                &path,
                SkinKind::Select,
                &BTreeMap::new(),
                &BTreeMap::new(),
                state,
                Some(cache.clone()),
                None,
                None,
                None,
                None,
            )
            .unwrap()
        };
        let mut state = LuaLoadRuntimeState::default();
        assert_eq!(decode(&state).load_dependencies.mixer.is_some(), dependent);
        assert_eq!(decode(&state).stats.document_cache_hits, 1);
        state.mixer_supported = true;
        assert_eq!(decode(&state).stats.document_cache_hits, usize::from(!dependent));
        state.mixer.gains[0] = -3;
        let changed = decode(&state);
        assert_eq!(changed.stats.document_cache_hits, usize::from(!dependent));
        if dependent {
            assert_eq!(changed.document.name, "true-3");
        }
    }
}

#[test]
fn lr2_transparency_separates_source_and_texture_caches() {
    let root = unique_test_dir("lr2-color-key-cache");
    std::fs::create_dir_all(&root).unwrap();
    image::RgbImage::from_pixel(1, 1, image::Rgb([0, 255, 0]))
        .save(root.join("source.bmp"))
        .unwrap();
    let skin_path = root.join("skin.lr2skin");
    std::fs::write(&skin_path, "#INFORMATION,0,test,test\n#ENDOFHEADER\n#IMAGE,source.bmp\n#TRANSCOLOR,255,0,255\n#IMAGE,source.bmp\n").unwrap();
    let source_cache = Arc::new(Mutex::new(SkinSourceAssetCache::default()));
    let texture_cache = Arc::new(Mutex::new(SkinGpuTextureCache::default()));
    let decode = || {
        decode_beatoraja_skin_with_options_and_runtime_state_and_caches(
            &skin_path,
            SkinKind::Play,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &LuaLoadRuntimeState::default(),
            None,
            Some(source_cache.clone()),
            Some(texture_cache.clone()),
            None,
            None,
        )
        .unwrap()
    };
    let first = decode();
    assert_eq!(first.sources.len(), 2);
    assert_eq!(first.sources[0].asset.as_ref().unwrap().pixels[3], 0);
    assert_eq!(first.sources[1].asset.as_ref().unwrap().pixels[3], 255);
    assert_ne!(first.sources[0].cache_key, first.sources[1].cache_key);
    let second = decode();
    assert_eq!(second.stats.source_cache_hits, 2);
    assert_eq!(second.sources[0].asset.as_ref().unwrap().pixels[3], 0);
    assert_eq!(second.sources[1].asset.as_ref().unwrap().pixels[3], 255);
    texture_cache.lock().unwrap().insert(
        first.sources[0].cache_key.clone().unwrap(),
        SkinTextureId(900),
        first.sources[0].size,
    );
    let third = decode();
    assert_eq!(third.stats.source_texture_cache_hits, 1);
    assert_eq!(third.sources[0].texture, SkinTextureId(900));
    assert_eq!(third.sources[1].asset.as_ref().unwrap().pixels[3], 255);
}

#[test]
fn result_refresh_pins_resolved_wildcard_source() {
    let root = unique_test_dir("result-pinned-background");
    std::fs::create_dir_all(root.join("bg")).unwrap();
    let root = std::fs::canonicalize(&root).unwrap();
    for name in ["one.png", "two.png"] {
        image::RgbaImage::from_pixel(1, 1, image::Rgba([255, 0, 0, 255]))
            .save(root.join("bg").join(name))
            .unwrap();
    }
    let entry = root.join("result.lua");
    std::fs::write(
        &entry,
        r#"
        return {type = 7, source = {{id = "bg", path = "bg/*"}},
            image = {{id = "background", src = "bg", w = 1, h = 1}},
            destination = {{id = "background", dst = {{w = 1920, h = 1080}}}}}
    "#,
    )
    .unwrap();
    // Pins use the decoder's canonical paths, without Windows verbatim prefixes.
    let context = SkinPathContext::for_entry(&entry).unwrap();
    let pinned_path = context.resolve_file("bg/two.png").unwrap();
    let pinned = BTreeMap::from([("bg/*".into(), pinned_path.to_string_lossy().into_owned())]);
    for _ in 0..3 {
        let decoded = decode_beatoraja_skin_request(BeatorajaSkinDecodeRequest {
            pinned_sources: Some(&pinned),
            skin_path: &entry,
            kind: SkinKind::Result,
            options: &BTreeMap::new(),
            files: &BTreeMap::new(),
            runtime_state: &LuaLoadRuntimeState::default(),
            document_cache: None,
            source_cache: None,
            texture_cache: None,
            font_cache: None,
            installed_fonts: None,
            library_roots: std::slice::from_ref(&root),
        })
        .unwrap();
        assert_eq!(decoded.sources.len(), 1, "pinned background must resolve");
        assert_eq!(
            std::fs::canonicalize(&decoded.sources[0].path).unwrap(),
            std::fs::canonicalize(root.join("bg/two.png")).unwrap()
        );
    }
}

#[test]
fn result_refresh_preserves_lua_random_file_selection_before_document_construction() {
    let root = unique_test_dir("result-pinned-lua-background");
    std::fs::create_dir_all(root.join("bg")).unwrap();
    let root = std::fs::canonicalize(&root).unwrap();
    for name in ["one.png", "two.png"] {
        image::RgbaImage::from_pixel(1, 1, image::Rgba([255, 0, 0, 255]))
            .save(root.join("bg").join(name))
            .unwrap();
    }
    let entry = root.join("result.lua");
    std::fs::write(
        &entry,
        r#"
        if not skin_config then
            return {type = 7, filepath = {{name = "Background", path = "bg/*.png"}}}
        end
        local state = require("main_state")
        local path = skin_config.get_path("bg/*.png")
        return {type = 7, source = {{id = "bg", path = path}},
            image = {{id = "background", src = "bg", w = 1, h = 1}},
            destination = {{id = "background", dst = {{w = 1920, h = 1080}}}},
            graph = {{id = "rank", x = path:match("one%.png$") and 1 or 2,
                      y = state.number(380)}}}
        "#,
    )
    .unwrap();
    let cache = Arc::new(Mutex::new(SkinDocumentCache::default()));
    let files = BTreeMap::from([("Background".into(), "Random".into())]);
    let decode = |state: &LuaLoadRuntimeState, pins: Option<&BTreeMap<String, String>>| {
        decode_beatoraja_skin_request(BeatorajaSkinDecodeRequest {
            pinned_sources: pins,
            skin_path: &entry,
            kind: SkinKind::Result,
            options: &BTreeMap::new(),
            files: &files,
            runtime_state: state,
            document_cache: Some(cache.clone()),
            source_cache: None,
            texture_cache: None,
            font_cache: None,
            installed_fonts: None,
            library_roots: std::slice::from_ref(&root),
        })
        .unwrap()
    };
    let mut state =
        LuaLoadRuntimeState { number_values: BTreeMap::from([(380, 100)]), ..Default::default() };
    let initial = decode(&state, None);
    let initial_path = &initial.sources[0].path;
    let pins = BTreeMap::from([(
        initial.document.source[0].path.clone(),
        initial_path.to_string_lossy().into_owned(),
    )]);
    state.pinned_random_file_paths = initial.load_dependencies.random_file_paths.clone();
    assert_eq!(
        state.pinned_random_file_paths["bg/*.png"],
        vec![pins.values().next().unwrap().clone()]
    );
    for value in 200..216 {
        state.number_values.insert(380, value);
        assert!(initial.load_dependencies.numbers_changed(&state.number_values));
        let refreshed = decode(&state, Some(&pins));
        assert_eq!(&refreshed.sources[0].path, initial_path);
        assert_eq!(refreshed.document.graph[0].x, initial.document.graph[0].x);
        assert_eq!(refreshed.document.graph[0].y, value);
        assert_eq!(refreshed.load_dependencies.random_file_paths, state.pinned_random_file_paths);
    }
    assert!(cache.lock().unwrap().entries.is_empty());

    // Entering a new result starts a new selection, even with the same document cache.
    std::fs::remove_file(initial_path).unwrap();
    state.pinned_random_file_paths.clear();
    let next_result = decode(&state, None);
    assert_ne!(&next_result.sources[0].path, initial_path);
}

#[test]
fn opaque_result_retains_load_dependencies_without_callback_reads() {
    let root = unique_test_dir("opaque-result-dependencies");
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("result.lua");
    for load_read in [false, true] {
        std::fs::write(
            &path,
            format!(
                r#"
            local state = require("main_state")
            local unused_random = math.random()
            local fixed = {}
            return {{type = 7, graph = {{{{
                id = "bar", y = fixed,
                value = function() return state.number(380) / 3000 end
            }}}}}}
        "#,
                if load_read { "state.number(380)" } else { "0" }
            ),
        )
        .unwrap();
        let initial = LuaLoadRuntimeState {
            number_values: BTreeMap::from([(380, 100)]),
            ..Default::default()
        };
        let loaded = load_skin_document(
            &path,
            SkinKind::Result,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &initial,
            Some(Arc::new(Mutex::new(SkinDocumentCache::default()))),
        )
        .unwrap();
        assert!(loaded.dependencies.opaque);
        let changed = BTreeMap::from([(380, 200)]);
        assert_eq!(loaded.dependencies.numbers_changed(&changed), load_read);
    }
}

#[test]
fn wmii_result_ranking_scroll_does_not_change_load_dependencies_when_available() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../data/skins/WMII_FHD/result/result.luaskin");
    if !path.is_file() {
        return;
    }
    let mut state = LuaLoadRuntimeState::default();
    state.number_values.insert(74, 1500);
    for id in 380..400 {
        state.number_values.insert(id, 100);
    }
    let loaded = load_skin_document(
        &path,
        SkinKind::Result,
        &BTreeMap::new(),
        &BTreeMap::new(),
        &state,
        None,
    )
    .unwrap();
    for id in 380..400 {
        state.number_values.insert(id, 200);
    }
    assert!(!loaded.dependencies.numbers_changed(&state.number_values));
}

#[test]
fn result_load_number_dependencies_refresh_graph_source() {
    let root = unique_test_dir("result-ranking-source");
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("result.lua");
    std::fs::write(
        &path,
        r#"
        local state = require("main_state")
        local y = 918
        if state.number(380) * 50 / state.number(74) >= 88.88 then y = 750 end
        return {type = 7, graph = {{id = "arbitrary", y = y}}}
    "#,
    )
    .unwrap();
    let cache = Arc::new(Mutex::new(SkinDocumentCache::default()));
    let initial = LuaLoadRuntimeState {
        number_values: BTreeMap::from([(74, 1484), (380, i32::MIN)]),
        ..Default::default()
    };
    let load = |state: &LuaLoadRuntimeState| {
        load_skin_document(
            &path,
            SkinKind::Result,
            &BTreeMap::new(),
            &BTreeMap::new(),
            state,
            Some(cache.clone()),
        )
        .unwrap()
    };
    assert_eq!(load(&initial).document.graph[0].y, 918);
    let mut current = initial.clone();
    current.number_values.insert(380, 2849);
    assert!(load(&initial).dependencies.numbers_changed(&current.number_values));
    assert_eq!(load(&current).document.graph[0].y, 750);
    let mut unrelated = current.clone();
    unrelated.number_values.insert(381, 2832);
    assert!(!load(&current).dependencies.numbers_changed(&unrelated.number_values));
    assert_eq!(load(&initial).document.graph[0].y, 918);
}

#[test]
fn lua_document_cache_key_includes_explicit_library_roots() {
    let base = unique_test_dir("bmz-lua-document-cache-library-roots");
    let library_root = base.join("skins");
    let entry_dir = library_root.join("GenericTheme/play");
    std::fs::create_dir_all(&entry_dir).unwrap();
    let skin_path = entry_dir.join("play.luaskin");
    std::fs::write(&skin_path, "return { type = 0 }").unwrap();
    let narrow = SkinPathContext::new(&skin_path, [library_root]).unwrap();
    let broad = SkinPathContext::new(&skin_path, [base.to_path_buf()]).unwrap();

    assert_ne!(
        skin_document_cache_key(&skin_path, SkinKind::Play, Some(&narrow)),
        skin_document_cache_key(&skin_path, SkinKind::Play, Some(&broad))
    );
}

#[test]
fn lua_document_cache_does_not_reuse_load_time_math_random() {
    let root = unique_test_dir("bmz-lua-document-cache-math-random");
    std::fs::create_dir_all(&root).unwrap();
    let skin_path = root.join("select.luaskin");
    std::fs::write(
        &skin_path,
        r#"
return {
    type = 5,
    name = tostring(math.random(1, 1000000)),
}
"#,
    )
    .unwrap();
    let cache = Arc::new(Mutex::new(SkinDocumentCache::default()));

    for _ in 0..2 {
        let loaded = load_skin_document(
            &skin_path,
            SkinKind::Select,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &LuaLoadRuntimeState::default(),
            Some(cache.clone()),
        )
        .unwrap();
        assert_eq!(loaded.cache_status, DocumentCacheStatus::Miss);
    }
    assert!(cache.lock().unwrap().entries.is_empty());
}

#[test]
fn lua_document_cache_does_not_reuse_random_get_path_selection() {
    let root = unique_test_dir("bmz-lua-document-cache-random-get-path");
    std::fs::create_dir_all(root.join("bg")).unwrap();
    std::fs::write(root.join("bg/one.png"), []).unwrap();
    std::fs::write(root.join("bg/two.png"), []).unwrap();
    let skin_path = root.join("result.luaskin");
    std::fs::write(
        &skin_path,
        r#"
local path = "bg/one.png"
if skin_config and skin_config.get_path then
    path = skin_config.get_path("bg/*.png")
end
return {
    type = 7,
    filepath = {
        { name = "Background", path = "bg/*.png", def = "one" },
    },
    source = {
        { id = "bg", path = path },
    },
}
"#,
    )
    .unwrap();
    let files = BTreeMap::from([("Background".to_string(), RANDOM_FILE_SELECTION.to_string())]);
    let cache = Arc::new(Mutex::new(SkinDocumentCache::default()));

    for _ in 0..2 {
        let loaded = load_skin_document(
            &skin_path,
            SkinKind::Result,
            &BTreeMap::new(),
            &files,
            &LuaLoadRuntimeState::default(),
            Some(cache.clone()),
        )
        .unwrap();
        assert_eq!(loaded.cache_status, DocumentCacheStatus::Miss);
    }
    assert!(cache.lock().unwrap().entries.is_empty());
}

#[test]
fn lua_document_cache_invalidates_cross_package_module_changes() {
    let library_root_dir = unique_test_dir("bmz-lua-document-cache-cross-package");
    let library_root = library_root_dir.join("skins");
    let entry_dir = library_root.join("GenericTheme-master/play");
    let hub_dir = library_root.join("Hub");
    std::fs::create_dir_all(&entry_dir).unwrap();
    std::fs::create_dir_all(&hub_dir).unwrap();
    let skin_path = entry_dir.join("Hub_play7.luaskin");
    let module_path = hub_dir.join("label.lua");
    std::fs::write(
        &skin_path,
        r#"
            package.path = "skin/Hub/?.lua"
            return { type = 0, name = require("label") }
        "#,
    )
    .unwrap();
    std::fs::write(&module_path, "return 'first'").unwrap();
    let path_context = SkinPathContext::new(&skin_path, [library_root]).unwrap();
    let cache = Arc::new(Mutex::new(SkinDocumentCache::default()));

    let load = || {
        load_skin_document_with_path_context(
            &skin_path,
            SkinKind::Play,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &LuaLoadRuntimeState::default(),
            Some(cache.clone()),
            Some(&path_context),
        )
        .unwrap()
    };
    let first = load();
    assert_eq!(first.cache_status, DocumentCacheStatus::Miss);
    assert_eq!(first.document.name, "first");
    let unchanged = load();
    assert_eq!(unchanged.cache_status, DocumentCacheStatus::Hit);

    std::fs::write(&module_path, "return 'second-value'").unwrap();
    let changed = load();
    assert_eq!(changed.cache_status, DocumentCacheStatus::Miss);
    assert_eq!(changed.document.name, "second-value");
}

#[test]
fn lua_document_cache_distinguishes_raw_options_with_the_same_op() {
    let root = unique_test_dir("bmz-lua-raw-options");
    fs::create_dir_all(&root).unwrap();
    let path = root.join("play.luaskin");
    fs::write(root.join("parts.lua"), r#"return bmz.option.Wait or "missing""#).unwrap();
    for expression in [
        r#"bmz.get_option("Wait", "missing")"#,
        r#"rawget(bmz.option, "Wait") or "missing""#,
        r#"require("parts")"#,
        r#"require("b" .. "mz").option.Wait or "missing""#,
        r#"load("return b" .. "mz.option.Wait")() or "missing""#,
    ] {
        fs::write(
            &path,
            r#"
local op = skin_config and skin_config.option.Wait or 932
return {
    type = 0, name = RAW_OPTION,
    property = {{name = "Wait", def = "2", item = {
        {name = "Other", op = 2}, {name = "2", op = 932}
    }}},
    source = {{id = "bg", path = op == 932 and "two.png" or "other.png"}}
}
"#
            .replace("RAW_OPTION", expression),
        )
        .unwrap();
        let cache = Arc::new(Mutex::new(SkinDocumentCache::default()));
        for (value, status) in [
            (Some("2"), DocumentCacheStatus::Miss),
            (Some("932"), DocumentCacheStatus::Miss),
            (Some("932"), DocumentCacheStatus::Hit),
            (None, DocumentCacheStatus::Miss),
            (Some(""), DocumentCacheStatus::Miss),
        ] {
            let options = value.map(|v| ("Wait".to_owned(), v.to_owned())).into_iter().collect();
            let loaded = load_skin_document(
                &path,
                SkinKind::Play,
                &options,
                &BTreeMap::new(),
                &LuaLoadRuntimeState::default(),
                Some(cache.clone()),
            )
            .unwrap();
            assert_eq!(loaded.document.name, value.unwrap_or("missing"), "{expression}");
            assert_eq!(loaded.document.source[0].path, "two.png");
            assert_eq!(loaded.cache_status, status, "{expression} {value:?}");
        }
    }
}

#[test]
fn lua_document_cache_tracks_raw_options_in_header_only_modules() {
    let root = unique_test_dir("bmz-lua-raw-header");
    fs::create_dir_all(&root).unwrap();
    let path = root.join("play.luaskin");
    fs::write(root.join("parts.lua"), r#"return tonumber(bmz.option.ModeId)"#).unwrap();
    fs::write(
        &path,
        r#"
if not skin_config then
    local item = {name = "On", op = require("parts")}
    return {type = 0, property = {{name = "Mode", item = {item}}}}
end
return {type = 0, name = tostring(skin_config.option.Mode)}
"#,
    )
    .unwrap();
    let cache = Arc::new(Mutex::new(SkinDocumentCache::default()));
    for value in ["901", "902"] {
        let loaded = load_skin_document(
            &path,
            SkinKind::Play,
            &BTreeMap::from([("ModeId".to_owned(), value.to_owned())]),
            &BTreeMap::new(),
            &LuaLoadRuntimeState::default(),
            Some(cache.clone()),
        )
        .unwrap();
        assert_eq!(loaded.document.name, value);
        assert_eq!(loaded.cache_status, DocumentCacheStatus::Miss);
    }
}

#[test]
fn lua_document_cache_reuses_when_unused_option_changes() {
    let root = unique_test_dir("bmz-lua-document-cache-option");
    std::fs::create_dir_all(&root).unwrap();
    let skin_path = root.join("play.luaskin");
    std::fs::write(
            &skin_path,
            r#"
local branch = 910
if skin_config and skin_config.option then
    branch = skin_config.option["Branch"] or 910
end
return {
    type = 0,
    property = {
        { name = "Unused", item = {{ name = "Off", op = 900 }, { name = "On", op = 901 }}, def = "Off" },
        { name = "Branch", item = {{ name = "Off", op = 910 }, { name = "On", op = 911 }}, def = "Off" },
    },
    source = {
        { id = "bg", path = branch == 911 and "on.png" or "off.png" },
    },
}
"#,
        )
        .unwrap();
    let cache = Arc::new(Mutex::new(SkinDocumentCache::default()));

    let first = load_skin_document(
        &skin_path,
        SkinKind::Play,
        &BTreeMap::new(),
        &BTreeMap::new(),
        &LuaLoadRuntimeState::default(),
        Some(cache.clone()),
    )
    .unwrap();
    assert_eq!(first.cache_status, DocumentCacheStatus::Miss);
    assert_eq!(first.document.source[0].path, "off.png");

    let unused_changed = BTreeMap::from([("Unused".to_string(), "On".to_string())]);
    let second = load_skin_document(
        &skin_path,
        SkinKind::Play,
        &unused_changed,
        &BTreeMap::new(),
        &LuaLoadRuntimeState::default(),
        Some(cache.clone()),
    )
    .unwrap();
    assert_eq!(second.cache_status, DocumentCacheStatus::Hit);
    assert_eq!(second.document.source[0].path, "off.png");
    assert!(second.document.enabled_options().contains(&901));

    let branch_changed = BTreeMap::from([("Branch".to_string(), "On".to_string())]);
    let third = load_skin_document(
        &skin_path,
        SkinKind::Play,
        &branch_changed,
        &BTreeMap::new(),
        &LuaLoadRuntimeState::default(),
        Some(cache),
    )
    .unwrap();
    assert_eq!(third.cache_status, DocumentCacheStatus::Miss);
    assert_eq!(third.document.source[0].path, "on.png");
}

#[test]
fn lua_document_cache_misses_when_required_module_option_changes() {
    let root = unique_test_dir("bmz-lua-document-cache-required-option");
    std::fs::create_dir_all(&root).unwrap();
    let skin_path = root.join("play.luaskin");
    let module_path = root.join("parts.lua");
    std::fs::write(
        &skin_path,
        r#"
local parts = require("parts")
return parts.build()
"#,
    )
    .unwrap();
    std::fs::write(
            &module_path,
            r#"
local M = {}
function M.build()
    local branch = 910
    if skin_config and skin_config.option then
        branch = skin_config.option["Branch"] or 910
    end
    return {
        type = 0,
        property = {
            { name = "Unused", item = {{ name = "Off", op = 900 }, { name = "On", op = 901 }}, def = "Off" },
            { name = "Branch", item = {{ name = "Off", op = 910 }, { name = "On", op = 911 }}, def = "Off" },
        },
        source = {
            { id = "bg", path = branch == 911 and "on.png" or "off.png" },
        },
    }
end
return M
"#,
        )
        .unwrap();
    let cache = Arc::new(Mutex::new(SkinDocumentCache::default()));

    let first = load_skin_document(
        &skin_path,
        SkinKind::Play,
        &BTreeMap::new(),
        &BTreeMap::new(),
        &LuaLoadRuntimeState::default(),
        Some(cache.clone()),
    )
    .unwrap();
    assert_eq!(first.cache_status, DocumentCacheStatus::Miss);
    assert_eq!(first.document.source[0].path, "off.png");

    let unused_changed = BTreeMap::from([("Unused".to_string(), "On".to_string())]);
    let second = load_skin_document(
        &skin_path,
        SkinKind::Play,
        &unused_changed,
        &BTreeMap::new(),
        &LuaLoadRuntimeState::default(),
        Some(cache.clone()),
    )
    .unwrap();
    assert_eq!(second.cache_status, DocumentCacheStatus::Hit);
    assert_eq!(second.document.source[0].path, "off.png");

    let branch_changed = BTreeMap::from([("Branch".to_string(), "On".to_string())]);
    let third = load_skin_document(
        &skin_path,
        SkinKind::Play,
        &branch_changed,
        &BTreeMap::new(),
        &LuaLoadRuntimeState::default(),
        Some(cache),
    )
    .unwrap();
    assert_eq!(third.cache_status, DocumentCacheStatus::Miss);
    assert_eq!(third.document.source[0].path, "on.png");
}

#[test]
fn lua_document_cache_misses_when_runtime_number_changes() {
    let root = unique_test_dir("bmz-lua-document-cache-number");
    std::fs::create_dir_all(&root).unwrap();
    let skin_path = root.join("result.luaskin");
    std::fs::write(
        &skin_path,
        r#"
local main_state = require("main_state")
local diff = main_state.number(178)
return {
    type = 7,
    source = {
        { id = "bg", path = diff == 0 and "zero.png" or "nonzero.png" },
    },
}
"#,
    )
    .unwrap();
    let cache = Arc::new(Mutex::new(SkinDocumentCache::default()));

    let zero_state = LuaLoadRuntimeState {
        number_values: BTreeMap::from([(178, 0)]),
        text_values: BTreeMap::new(),
        option_values: BTreeMap::new(),
        ..LuaLoadRuntimeState::default()
    };
    let first = load_skin_document(
        &skin_path,
        SkinKind::Result,
        &BTreeMap::new(),
        &BTreeMap::new(),
        &zero_state,
        Some(cache.clone()),
    )
    .unwrap();
    assert_eq!(first.cache_status, DocumentCacheStatus::Miss);
    assert_eq!(first.document.source[0].path, "zero.png");

    let nonzero_state = LuaLoadRuntimeState {
        number_values: BTreeMap::from([(178, -1)]),
        text_values: BTreeMap::new(),
        option_values: BTreeMap::new(),
        ..LuaLoadRuntimeState::default()
    };
    let second = load_skin_document(
        &skin_path,
        SkinKind::Result,
        &BTreeMap::new(),
        &BTreeMap::new(),
        &nonzero_state,
        Some(cache),
    )
    .unwrap();
    assert_eq!(second.cache_status, DocumentCacheStatus::Miss);
    assert_eq!(second.document.source[0].path, "nonzero.png");
}

#[test]
fn lua_document_cache_does_not_reuse_auto_document_for_compat_mode() {
    let root = unique_test_dir("bmz-lua-document-cache-runtime-mode");
    std::fs::create_dir_all(&root).unwrap();
    let skin_path = root.join("play.luaskin");
    std::fs::write(
        &skin_path,
        r#"
local main_state = require("main_state")
return {
    type = 0,
    destination = {{
        id = "runtime",
        draw = function() return main_state.option(46) end,
        dst = {{ x = 0, y = 0, w = 1, h = 1 }},
    }},
}
"#,
    )
    .unwrap();
    let cache = Arc::new(Mutex::new(SkinDocumentCache::default()));

    let auto = load_skin_document(
        &skin_path,
        SkinKind::Play,
        &BTreeMap::new(),
        &BTreeMap::new(),
        &LuaLoadRuntimeState::default(),
        Some(cache.clone()),
    )
    .unwrap();
    assert_eq!(auto.cache_status, DocumentCacheStatus::Miss);
    assert!(auto.lua_runtime.is_none());

    let compat_state = LuaLoadRuntimeState {
        runtime_mode: bmz_skin::LuaSkinRuntimeMode::Compat,
        ..Default::default()
    };
    let compat = load_skin_document(
        &skin_path,
        SkinKind::Play,
        &BTreeMap::new(),
        &BTreeMap::new(),
        &compat_state,
        Some(cache),
    )
    .unwrap();
    assert_eq!(compat.cache_status, DocumentCacheStatus::Miss);
    assert!(compat.lua_runtime.is_some());
}

#[test]
fn lua_document_cache_misses_when_runtime_offset_changes() {
    let root = unique_test_dir("bmz-lua-document-cache-offset");
    std::fs::create_dir_all(&root).unwrap();
    let skin_path = root.join("play.luaskin");
    std::fs::write(
        &skin_path,
        r#"
local skin = {
    type = 1,
    offset = {
        { name = "Panel", id = 42, x = true },
    },
}
if skin_config == nil then
    return skin
end
local panel_x = skin_config.offset["Panel"].x
skin.source = {
    { id = "bg", path = panel_x == 0 and "zero.png" or "nonzero.png" },
}
return skin
"#,
    )
    .unwrap();
    let cache = Arc::new(Mutex::new(SkinDocumentCache::default()));
    let offset = |x| LuaLoadRuntimeState {
        offset_values: BTreeMap::from([(
            "Panel".to_string(),
            bmz_skin::LuaSkinOffsetValue { x, ..Default::default() },
        )]),
        offset_id_values: BTreeMap::from([(
            42,
            bmz_skin::LuaSkinOffsetValue { x, ..Default::default() },
        )]),
        ..Default::default()
    };

    let first = load_skin_document(
        &skin_path,
        SkinKind::Play,
        &BTreeMap::new(),
        &BTreeMap::new(),
        &offset(0),
        Some(cache.clone()),
    )
    .unwrap();
    assert_eq!(first.cache_status, DocumentCacheStatus::Miss);
    assert_eq!(first.document.source[0].path, "zero.png");

    let same = load_skin_document(
        &skin_path,
        SkinKind::Play,
        &BTreeMap::new(),
        &BTreeMap::new(),
        &offset(0),
        Some(cache.clone()),
    )
    .unwrap();
    assert_eq!(same.cache_status, DocumentCacheStatus::Hit);

    let changed = load_skin_document(
        &skin_path,
        SkinKind::Play,
        &BTreeMap::new(),
        &BTreeMap::new(),
        &offset(12),
        Some(cache),
    )
    .unwrap();
    assert_eq!(changed.cache_status, DocumentCacheStatus::Miss);
    assert_eq!(changed.document.source[0].path, "nonzero.png");
}

#[test]
fn lua_document_cache_misses_when_runtime_event_index_changes() {
    let root = unique_test_dir("bmz-lua-document-cache-event-index");
    std::fs::create_dir_all(&root).unwrap();
    let skin_path = root.join("result.luaskin");
    std::fs::write(
        &skin_path,
        r#"
local main_state = require("main_state")
local lnmode = main_state.event_index(308)
return {
    type = 7,
    source = {
        { id = "bg", path = lnmode == 0 and "ln.png" or "charge.png" },
    },
}
"#,
    )
    .unwrap();
    let cache = Arc::new(Mutex::new(SkinDocumentCache::default()));

    let first = load_skin_document(
        &skin_path,
        SkinKind::Result,
        &BTreeMap::new(),
        &BTreeMap::new(),
        &LuaLoadRuntimeState {
            event_index_values: BTreeMap::from([(308, 0)]),
            ..LuaLoadRuntimeState::default()
        },
        Some(cache.clone()),
    )
    .unwrap();
    assert_eq!(first.cache_status, DocumentCacheStatus::Miss);
    assert_eq!(first.document.source[0].path, "ln.png");

    let second = load_skin_document(
        &skin_path,
        SkinKind::Result,
        &BTreeMap::new(),
        &BTreeMap::new(),
        &LuaLoadRuntimeState {
            event_index_values: BTreeMap::from([(308, 2)]),
            ..LuaLoadRuntimeState::default()
        },
        Some(cache),
    )
    .unwrap();
    assert_eq!(second.cache_status, DocumentCacheStatus::Miss);
    assert_eq!(second.document.source[0].path, "charge.png");
}

#[test]
fn lua_document_cache_misses_when_runtime_text_changes() {
    let root = unique_test_dir("bmz-lua-document-cache-text");
    std::fs::create_dir_all(&root).unwrap();
    let skin_path = root.join("select.luaskin");
    std::fs::write(
        &skin_path,
        r#"
local main_state = require("main_state")
return {
    type = 0,
    text = {
        { id = "player", constantText = main_state.text(2) },
    },
}
"#,
    )
    .unwrap();
    let cache = Arc::new(Mutex::new(SkinDocumentCache::default()));

    let first = load_skin_document(
        &skin_path,
        SkinKind::Select,
        &BTreeMap::new(),
        &BTreeMap::new(),
        &LuaLoadRuntimeState {
            text_values: BTreeMap::from([(2, "Player One".to_string())]),
            ..LuaLoadRuntimeState::default()
        },
        Some(cache.clone()),
    )
    .unwrap();
    assert_eq!(first.cache_status, DocumentCacheStatus::Miss);
    assert_eq!(first.document.text[0].constant_text, "Player One");

    let second = load_skin_document(
        &skin_path,
        SkinKind::Select,
        &BTreeMap::new(),
        &BTreeMap::new(),
        &LuaLoadRuntimeState {
            text_values: BTreeMap::from([(2, "Player Two".to_string())]),
            ..LuaLoadRuntimeState::default()
        },
        Some(cache),
    )
    .unwrap();
    assert_eq!(second.cache_status, DocumentCacheStatus::Miss);
    assert_eq!(second.document.text[0].constant_text, "Player Two");
}

#[test]
fn lua_document_cache_tracks_plain_file_path_reads_and_cleared_overrides() {
    let root = unique_test_dir("bmz-lua-document-cache-file-path");
    std::fs::create_dir_all(root.join("parts")).unwrap();
    for name in ["blue.png", "red.png"] {
        std::fs::write(root.join("parts").join(name), []).unwrap();
    }
    let skin_path = root.join("play.luaskin");
    std::fs::write(
        &skin_path,
        r#"
local selected = "header"
local missing = "none"
if skin_config then
    local files = skin_config.file_path
    selected = files.Parts
    missing = files.Missing or "none"
    -- Both names remain visible. The last choice controls get_path for the shared pattern.
    assert(files.OtherParts == "red.png")
    assert(string.find(skin_config.get_path("parts/*.png"), "red.png", 1, true))
    assert(rawget(files, "Parts") == selected)
    assert(next(files) ~= nil)
    local seen = false
    for name, choice in pairs(files) do
        if name == "Parts" then seen = choice == selected end
    end
    assert(seen)
end
return {
    type = 0,
    name = missing,
    filepath = {
        { name = "Parts", path = "parts/*.png", def = "blue" },
        { name = "OtherParts", path = "parts/*.png", def = "red" },
        { name = "Missing", path = "absent/*.png" },
    },
    source = {{ id = "bg", path = "parts/" .. selected }},
}
"#,
    )
    .unwrap();
    let cache = Arc::new(Mutex::new(SkinDocumentCache::default()));
    let load = |overrides: &[(&str, &str)]| {
        let files = overrides.iter().map(|&(k, v)| (k.to_owned(), v.to_owned())).collect();
        load_skin_document(
            &skin_path,
            SkinKind::Play,
            &BTreeMap::new(),
            &files,
            &LuaLoadRuntimeState::default(),
            Some(cache.clone()),
        )
        .unwrap()
    };
    let initial = load(&[("Other", "stale.png")]);
    assert_eq!(initial.cache_status, DocumentCacheStatus::Miss);
    assert_eq!(initial.document.source[0].path, "parts/blue.png");
    assert_eq!(
        initial.dependencies.files,
        ["Parts".into(), "OtherParts".into(), "Missing".into()].into()
    );
    let changed = load(&[("Parts", "red.png")]);
    assert_eq!(changed.cache_status, DocumentCacheStatus::Miss);
    assert_eq!(changed.document.source[0].path, "parts/red.png");
    for cleared in [load(&[]), load(&[("Parts", "")])] {
        assert_eq!(cleared.cache_status, DocumentCacheStatus::Hit);
        assert_eq!(cleared.document.source[0].path, "parts/blue.png");
        assert_eq!(cleared.files["Parts"], "blue.png");
        assert!(!cleared.files.contains_key("Other"));
    }
    let added = load(&[("Missing", "new.png")]);
    assert_eq!(added.cache_status, DocumentCacheStatus::Miss);
    assert_eq!(added.document.name, "new.png");
}

#[test]
fn lua_document_cache_misses_when_used_file_selection_changes() {
    let root = unique_test_dir("bmz-lua-document-cache-file");
    std::fs::create_dir_all(root.join("parts")).unwrap();
    std::fs::write(root.join("parts/blue.png"), []).unwrap();
    std::fs::write(root.join("parts/red.png"), []).unwrap();
    let skin_path = root.join("play.luaskin");
    std::fs::write(
        &skin_path,
        r#"
local path = "parts/blue.png"
if skin_config and skin_config.get_path then
    path = skin_config.get_path("parts/*.png")
end
return {
    type = 0,
    filepath = {
        { name = "Parts", path = "parts/*.png", def = "blue" },
    },
    source = {
        { id = "bg", path = path },
    },
}
"#,
    )
    .unwrap();
    let cache = Arc::new(Mutex::new(SkinDocumentCache::default()));

    let first = load_skin_document(
        &skin_path,
        SkinKind::Play,
        &BTreeMap::new(),
        &BTreeMap::new(),
        &LuaLoadRuntimeState::default(),
        Some(cache.clone()),
    )
    .unwrap();
    assert_eq!(first.cache_status, DocumentCacheStatus::Miss);
    assert_eq!(
        Path::new(&first.document.source[0].path).canonicalize().unwrap(),
        std::fs::canonicalize(root.join("parts/blue.png")).unwrap()
    );

    let selected = BTreeMap::from([("Parts".to_string(), "red.png".to_string())]);
    let second = load_skin_document(
        &skin_path,
        SkinKind::Play,
        &BTreeMap::new(),
        &selected,
        &LuaLoadRuntimeState::default(),
        Some(cache),
    )
    .unwrap();
    assert_eq!(second.cache_status, DocumentCacheStatus::Miss);
    assert_eq!(
        Path::new(&second.document.source[0].path).canonicalize().unwrap(),
        std::fs::canonicalize(root.join("parts/red.png")).unwrap()
    );
}

#[test]
fn required_skin_sources_excludes_unused_images() {
    let document: SkinDocument = serde_json::from_str(
        r#"
            {
                "source": [
                    { "id": 1, "path": "used.png" },
                    { "id": 2, "path": "unused.png" },
                    { "id": 3, "path": "lift.png" }
                ],
                "image": [
                    { "id": "used", "src": 1, "x": 0, "y": 0, "w": 8, "h": 8 },
                    { "id": "unused", "src": 2, "x": 0, "y": 0, "w": 8, "h": 8 }
                ],
                "liftCover": [
                    { "id": "lift", "src": 3, "x": 0, "y": 0, "w": 8, "h": 8 }
                ],
                "destination": [
                    { "id": "used", "dst": [{ "x": 0, "y": 0, "w": 8, "h": 8 }] },
                    { "id": "lift", "dst": [{ "x": 0, "y": 0, "w": 8, "h": 8 }] }
                ]
            }
            "#,
    )
    .unwrap();

    let required = required_skin_source_ids(&document);

    assert!(required.contains("1"));
    assert!(!required.contains("2"));
    assert!(required.contains("3"));
}

#[test]
fn supported_font_paths_include_vector_and_bitmap_fonts() {
    assert!(is_supported_font_path(Path::new("font.ttf")));
    assert!(is_supported_font_path(Path::new("font.OTF")));
    assert!(is_supported_font_path(Path::new("font.ttc")));
    assert!(is_supported_font_path(Path::new("font.fnt")));
    assert!(is_supported_font_path(Path::new("font.LR2FONT")));
    assert!(!is_supported_font_path(Path::new("font.png")));
    assert!(is_bitmap_font_path(Path::new("font.fnt")));
    assert!(is_bitmap_font_path(Path::new("font.lr2font")));
    assert!(!is_bitmap_font_path(Path::new("font.ttf")));
}

#[test]
fn skin_font_cache_hit_skips_loader() {
    let root = unique_test_dir("bmz-font-cache-hit");
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("font.ttf");
    std::fs::write(&path, b"not a real font").unwrap();
    let key = skin_font_cache_key(&path).unwrap();
    let expected = vec![1, 2, 3, 4];
    let cache = Arc::new(Mutex::new(SkinFontCache::default()));
    cache.lock().unwrap().insert(key.clone(), DecodedFontData::Vector(expected.clone()));

    let (actual, status, actual_key) = decode_font_with_cache(&path, Some(&cache)).unwrap();

    assert_eq!(status, FontCacheStatus::Hit);
    assert_eq!(actual_key, Some(key));
    match actual {
        DecodedFontData::Vector(bytes) => assert_eq!(bytes, expected),
        DecodedFontData::Bitmap(_) => panic!("expected cached vector font bytes"),
    }
}

#[test]
fn skin_font_cache_evicts_least_recently_used_entry() {
    let mut cache = SkinFontCache::with_limit_bytes(8);
    let a = test_font_cache_key("a.ttf");
    let b = test_font_cache_key("b.ttf");
    let c = test_font_cache_key("c.ttf");

    cache.insert(a.clone(), DecodedFontData::Vector(vec![1, 1, 1, 1]));
    cache.insert(b.clone(), DecodedFontData::Vector(vec![2, 2, 2, 2]));
    assert!(cache.get(&a).is_some());
    cache.insert(c.clone(), DecodedFontData::Vector(vec![3, 3, 3, 3]));

    assert!(cache.get(&a).is_some());
    assert!(cache.get(&b).is_none());
    assert!(cache.get(&c).is_some());
}

#[test]
fn skin_font_cache_skips_entries_larger_than_limit() {
    let mut cache = SkinFontCache::with_limit_bytes(4);
    let key = test_font_cache_key("too-large.ttf");

    cache.insert(key.clone(), DecodedFontData::Vector(vec![1, 2, 3, 4, 5]));

    assert!(cache.get(&key).is_none());
    assert_eq!(cache.total_bytes, 0);
}

#[test]
fn installed_font_snapshot_skips_font_payload_decode() {
    let root = unique_test_dir("bmz-installed-font-skip");
    std::fs::create_dir_all(&root).unwrap();
    let skin_path = root.join("skin.json");
    let font_path = root.join("font.ttf");
    std::fs::write(&font_path, b"not a real font").unwrap();
    std::fs::write(
        &skin_path,
        r#"
            {
                "type": 0,
                "font": [
                    { "id": "font1", "path": "font.ttf" }
                ]
            }
            "#,
    )
    .unwrap();
    let key = skin_font_cache_key(&font_path).unwrap();
    let installed = HashMap::from([("play:font1".to_string(), key.clone())]);

    let decoded = decode_beatoraja_skin_with_options_and_runtime_state_and_caches(
        &skin_path,
        SkinKind::Play,
        &BTreeMap::new(),
        &BTreeMap::new(),
        &LuaLoadRuntimeState::default(),
        None,
        None,
        None,
        None,
        Some(installed),
    )
    .unwrap();

    assert_eq!(decoded.stats.font_count, 1);
    assert_eq!(decoded.stats.font_payload_skipped, 1);
    assert_eq!(decoded.stats.font_cache_hits, 0);
    assert_eq!(decoded.stats.font_cache_misses, 0);
    assert_eq!(decoded.fonts.len(), 1);
    assert_eq!(decoded.fonts[0].stored_id, "play:font1");
    assert_eq!(decoded.fonts[0].cache_key.as_ref(), Some(&key));
    assert!(decoded.fonts[0].data.is_none());
}

#[test]
fn bitmap_page_changes_invalidate_cached_and_installed_fonts() {
    for (extension, definition) in [
        (
            "fnt",
            "info face=Test size=1\ncommon lineHeight=1 base=1 scaleW=1 scaleH=1\npage id=0 file=\"page.png\"\nchar id=65 x=0 y=0 width=1 height=1 xoffset=0 yoffset=0 xadvance=1 page=0\n",
        ),
        ("lr2font", "#S,1\n#T,0,page.png\n#R,65,0,0,0,1,1\n"),
    ] {
        let root = unique_test_dir("bmz-bitmap-page-change");
        fs::create_dir_all(&root).unwrap();
        let font_path = root.join(format!("font.{extension}"));
        let page_path = root.join("page.png");
        fs::write(&font_path, definition).unwrap();
        image::RgbaImage::from_pixel(1, 1, image::Rgba([255, 0, 0, 255])).save(&page_path).unwrap();
        let cache = Arc::new(Mutex::new(SkinFontCache::default()));
        let (first, _, old_key) = decode_font_with_cache(&font_path, Some(&cache)).unwrap();
        let (second, status, _) = decode_font_with_cache(&font_path, Some(&cache)).unwrap();
        assert_eq!(status, FontCacheStatus::Hit);
        let (DecodedFontData::Bitmap(first), DecodedFontData::Bitmap(second)) = (first, second)
        else {
            panic!("bitmap font payloads")
        };
        assert!(Arc::ptr_eq(&first.pages, &second.pages));
        assert!(Arc::ptr_eq(&first.glyphs, &second.glyphs));
        let old_key = old_key.unwrap();
        image::RgbaImage::from_pixel(2, 1, image::Rgba([0, 255, 0, 255])).save(&page_path).unwrap();
        fs::File::options()
            .write(true)
            .open(&page_path)
            .unwrap()
            .set_modified(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000))
            .unwrap();
        assert_ne!(skin_font_cache_key(&font_path).unwrap(), old_key);
        assert_eq!(fs::read_to_string(&font_path).unwrap(), definition);
        let skin_path = root.join("skin.json");
        fs::write(
            &skin_path,
            format!(r#"{{"type":0,"font":[{{"id":"page-test","path":"font.{extension}"}}]}}"#),
        )
        .unwrap();
        let decoded = decode_beatoraja_skin_with_options_and_runtime_state_and_caches(
            &skin_path,
            SkinKind::Play,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &LuaLoadRuntimeState::default(),
            None,
            None,
            None,
            Some(cache),
            Some(HashMap::from([("play:page-test".into(), old_key)])),
        )
        .unwrap();
        assert_eq!(decoded.stats.font_payload_skipped, 0);
        assert_eq!(decoded.stats.font_cache_misses, 1);
        let Some(DecodedFontData::Bitmap(font)) = &decoded.fonts[0].data else {
            panic!("bitmap font payload")
        };
        assert_eq!(font.pages[&0].image.width, 2);
        assert_eq!(&font.pages[&0].image.pixels[..4], &[0, 255, 0, 255]);
    }
}

#[test]
fn skin_source_asset_cache_hit_skips_loader() {
    let root = unique_test_dir("bmz-source-cache-hit");
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("source.png");
    std::fs::write(&path, b"cached").unwrap();
    let key = skin_source_asset_cache_key(&path, false).unwrap();
    let expected = RgbaImageAsset { width: 1, height: 1, pixels: vec![1, 2, 3, 4] };
    let cache = Arc::new(Mutex::new(SkinSourceAssetCache::default()));
    cache.lock().unwrap().insert(key, expected.clone());

    let (actual, status) = load_source_asset_with_cache(&path, false, Some(&cache), || {
        panic!("cache hit must not call source loader")
    })
    .unwrap();

    assert_eq!(actual, expected);
    assert_eq!(status, SourceCacheStatus::Hit);
}

#[test]
fn skin_source_asset_cache_misses_after_metadata_change() {
    let root = unique_test_dir("bmz-source-cache-metadata");
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("source.png");
    std::fs::write(&path, b"old").unwrap();
    let key = skin_source_asset_cache_key(&path, false).unwrap();
    let stale = RgbaImageAsset { width: 1, height: 1, pixels: vec![1, 2, 3, 4] };
    let fresh = RgbaImageAsset { width: 1, height: 1, pixels: vec![5, 6, 7, 8] };
    let cache = Arc::new(Mutex::new(SkinSourceAssetCache::default()));
    cache.lock().unwrap().insert(key, stale);

    std::fs::write(&path, b"new and longer").unwrap();
    let (actual, status) =
        load_source_asset_with_cache(&path, false, Some(&cache), || Ok(fresh.clone())).unwrap();

    assert_eq!(actual, fresh);
    assert_eq!(status, SourceCacheStatus::Miss);
}

#[test]
fn skin_gpu_texture_cache_reuses_inserted_source_textures() {
    let root = unique_test_dir("bmz-gpu-texture-cache");
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("source.png");
    std::fs::write(&path, b"cached").unwrap();
    let key = skin_source_asset_cache_key(&path, false).unwrap();
    let size = SkinImageSize { width: 64.0, height: 32.0 };
    let mut cache = SkinGpuTextureCache::default();

    let allocated = cache.allocate_texture_id(SkinKind::Play);
    cache.insert(key.clone(), allocated, size);

    let cached = cache.get(&key).unwrap();
    assert_eq!(cached.texture, allocated);
    assert_eq!(cached.size, size);
    assert_ne!(cache.allocate_texture_id(SkinKind::Play), allocated);

    cache.clear();

    assert!(cache.get(&key).is_none());
    assert_eq!(cache.allocate_texture_id(SkinKind::Play), SkinTextureId(10_000));
}

#[test]
fn skin_gpu_cache_evicts_lru_but_pins_active_and_pending_textures() {
    let mut cache = SkinGpuTextureCache::default();
    cache.limit_bytes = 8;
    let keys: Vec<_> = (0..3)
        .map(|i| SkinSourceAssetCacheKey {
            frames: None,
            color_key: None,
            path: PathBuf::from(format!("image-{i}.png")),
            modified: None,
            len: 4,
            is_video: false,
        })
        .collect();
    let ids: Vec<_> = keys
        .iter()
        .map(|key| {
            let id = cache.allocate_texture_id(SkinKind::Play);
            cache.insert(key.clone(), id, SkinImageSize { width: 1.0, height: 1.0 });
            id
        })
        .collect();
    drop(cache.get(&keys[0])); // newest access; entry 1 is the least recently used
    assert_eq!(cache.evict_unused(&HashSet::new()), vec![ids[1]]);
    assert_eq!(cache.allocate_texture_id(SkinKind::Play), ids[1]);
    let pending = cache.get(&keys[2]).unwrap();
    cache.limit_bytes = 0;
    let active = HashSet::from([ids[0]]);
    assert!(cache.evict_unused(&active).is_empty());
    drop(pending);
    assert_eq!(cache.evict_unused(&active), vec![ids[2]]);
    assert!(cache.get(&keys[2]).is_none());
    assert!(cache.get(&keys[0]).is_some());
    assert_eq!(cache.evict_unused(&HashSet::new()), vec![ids[0]]);
    assert!(cache.entries.is_empty());
}

#[test]
fn decode_uses_gpu_texture_cache_to_skip_source_decode() {
    let root = unique_test_dir("bmz-source-texture-cache-hit");
    std::fs::create_dir_all(&root).unwrap();
    let skin_path = root.join("skin.json");
    let source_path = root.join("source.png");
    std::fs::write(&source_path, b"not a png").unwrap();
    std::fs::write(
        &skin_path,
        r#"
            {
                "type": 0,
                "source": [
                    { "id": 1, "path": "source.png" }
                ],
                "image": [
                    { "id": "img", "src": 1, "x": 0, "y": 0, "w": 64, "h": 32 }
                ],
                "destination": [
                    { "id": "img", "dst": [{ "x": 0, "y": 0, "w": 64, "h": 32 }] }
                ]
            }
            "#,
    )
    .unwrap();
    let key = skin_source_asset_cache_key(&source_path, false).unwrap();
    let texture = SkinTextureId(12_345);
    let size = SkinImageSize { width: 64.0, height: 32.0 };
    let texture_cache = Arc::new(Mutex::new(SkinGpuTextureCache::default()));
    texture_cache.lock().unwrap().insert(key.clone(), texture, size);

    let decoded = decode_beatoraja_skin_with_options_and_runtime_state_and_caches(
        &skin_path,
        SkinKind::Play,
        &BTreeMap::new(),
        &BTreeMap::new(),
        &LuaLoadRuntimeState::default(),
        None,
        None,
        Some(texture_cache),
        None,
        None,
    )
    .unwrap();

    assert_eq!(decoded.stats.source_texture_cache_hits, 1);
    assert_eq!(decoded.stats.source_texture_cache_hit_bytes, 64 * 32 * 4);
    assert_eq!(decoded.stats.source_cache_hits, 0);
    assert_eq!(decoded.stats.source_cache_misses, 0);
    assert_eq!(decoded.stats.decoded_source_bytes, 0);
    assert_eq!(decoded.sources.len(), 1);
    assert_eq!(decoded.sources[0].texture, texture);
    assert_eq!(decoded.sources[0].size, size);
    assert_eq!(decoded.sources[0].cache_key.as_ref(), Some(&key));
    assert!(decoded.sources[0].asset.is_none());
}

#[test]
fn skin_gpu_texture_cache_reuses_inserted_video_textures_separately() {
    let root = unique_test_dir("bmz-gpu-video-texture-cache");
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("source.mp4");
    std::fs::write(&path, b"cached-video").unwrap();
    let image_key = skin_source_asset_cache_key(&path, false).unwrap();
    let video_key = skin_source_asset_cache_key(&path, true).unwrap();
    assert_ne!(image_key, video_key);

    let size = SkinImageSize { width: 320.0, height: 180.0 };
    let mut cache = SkinGpuTextureCache::default();
    let allocated = cache.allocate_texture_id(SkinKind::Play);
    cache.insert(video_key.clone(), allocated, size);

    assert!(cache.get(&image_key).is_none());
    let cached = cache.get(&video_key).unwrap();
    assert_eq!(cached.texture, allocated);
    assert_eq!(cached.size, size);
}

/// beatoraja `font.fallback` を JSON / Lua の両方から別フォントとして解決し、
/// 主フォントに優先順を関連付ける。存在しない fallback は無視する。
#[test]
fn skin_font_fallbacks_decode_from_json_and_lua_skins() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../bmz-render/testdata/fonts");
    let root = unique_test_dir("bmz-font-fallback");
    std::fs::create_dir_all(root.join("font")).unwrap();
    for name in ["bmz-test-latin.ttf", "bmz-test-symbols.ttf", "bmz-test-color.ttf"] {
        std::fs::copy(fixtures.join(name), root.join("font").join(name)).unwrap();
    }
    std::fs::write(
        root.join("skin.json"),
        r#"{ "type": 0, "font": [
            { "id": "main", "path": "font/bmz-test-latin.ttf", "fallback": [
                { "path": "font/bmz-test-symbols.ttf", "type": 0 },
                "font/missing.ttf",
                "font/bmz-test-color.ttf"
            ] }
        ] }"#,
    )
    .unwrap();
    std::fs::write(
        root.join("skin.luaskin"),
        r#"return { type = 0, font = {
            { id = "main", path = "font/bmz-test-latin.ttf", fallback = {
                { path = "font/bmz-test-symbols.ttf", type = 0 },
                "font/missing.ttf",
                "font/bmz-test-color.ttf",
            } },
        } }"#,
    )
    .unwrap();

    for skin in ["skin.json", "skin.luaskin"] {
        let decoded = decode_beatoraja_skin_with_options_and_runtime_state_and_caches(
            &root.join(skin),
            SkinKind::Play,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &LuaLoadRuntimeState::default(),
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let font = |id: &str| decoded.fonts.iter().find(|font| font.stored_id == id);
        let main = font("play:main").unwrap_or_else(|| panic!("{skin}: main font"));
        assert_eq!(main.fallbacks, ["play:main#fallback0", "play:main#fallback2"], "{skin}");
        for (id, file) in [
            ("play:main#fallback0", "bmz-test-symbols.ttf"),
            ("play:main#fallback2", "bmz-test-color.ttf"),
        ] {
            let fallback = font(id).unwrap_or_else(|| panic!("{skin}: {id}"));
            assert!(fallback.path.ends_with(file));
            assert!(matches!(fallback.data, Some(DecodedFontData::Vector(_))));
            assert!(fallback.fallbacks.is_empty());
        }
        assert_eq!(decoded.fonts.len(), 3, "{skin}");
    }
}
