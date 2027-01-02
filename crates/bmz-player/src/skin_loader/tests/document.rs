use super::*;

#[test]
fn local_battle_skin_aliases_are_distinct_from_external_skins_with_the_same_name() {
    let paths = resolve_app_paths().unwrap();
    let external = tempfile::tempdir().unwrap();
    let mut skin = SkinConfig { play7: "solo.json".into(), ..Default::default() };
    for path in [
        "resource:skins/default/./battle7.json".to_owned(),
        paths.default_skin_root().join("battle7.json").to_string_lossy().into_owned(),
    ] {
        skin.battle7 = path;
        for mode in [SessionMode::GBattle, SessionMode::AutoplayBattle] {
            assert_eq!(
                play_skin_selection_for_session(&skin, InputKeyMode::K7, mode).path,
                "solo.json"
            );
        }
    }
    #[cfg(unix)]
    {
        let paths = test_app_paths();
        let alias = external.path().join("vs.json");
        std::os::unix::fs::symlink(paths.default_skin_root().join("battle7.json"), &alias).unwrap();
        assert!(alias.is_file());
        assert!(is_local_battle_skin(&paths, &alias.to_string_lossy()));
    }
    skin.battle7 = external.path().join("battle7.json").to_string_lossy().into_owned();
    std::fs::write(&skin.battle7, "{}").unwrap();
    assert!(!is_local_battle_skin(&test_app_paths(), &skin.battle7));
    assert_eq!(
        play_skin_selection_for_session(&skin, InputKeyMode::K7, SessionMode::GBattle).path,
        skin.battle7
    );
}

#[test]
fn local_battle_explicit_builtin_selection_keeps_ghost_and_auto_on_their_normal_skins() {
    let skin = SkinConfig {
        play5: "skin5.json".into(),
        play7: "skin7.json".into(),
        battle5: "resource:skins/default/battle5.json".into(),
        battle7: "resource:skins/default/battle7.json".into(),
        ..Default::default()
    };
    for (mode, battle, normal) in [
        (InputKeyMode::K5, &skin.battle5, &skin.play5),
        (InputKeyMode::K7, &skin.battle7, &skin.play7),
    ] {
        let select = |session| play_skin_selection_for_session(&skin, mode, session).path;
        assert_eq!(select(SessionMode::LocalBattle), battle);
        assert_eq!(select(SessionMode::AutoplayBattle), normal);
        assert_eq!(select(SessionMode::GBattle), normal);
    }
}

#[test]
fn local_battle_default_panel_routes_only_visible_options_and_loads_two_meters() {
    use bmz_render::skin::SkinClickTarget;
    let paths = test_app_paths();
    let path = default_skin_document_path_from_paths(&paths, SkinKind::Select);
    let decoded = decode_beatoraja_skin(&path, SkinKind::Select).unwrap();
    let mut snapshot = SelectSnapshot {
        option_panel: 1,
        assist: "LOCAL BATTLE".into(),
        local_battle: Some(Box::new(bmz_render::snapshot::LocalBattleSnapshot {
            name: "Guest 2".into(),
            guest: true,
            gauge_type: 4,
            ..Default::default()
        })),
        ..Default::default()
    };
    let hit = |snapshot: &SelectSnapshot, x: f32, y: f32| {
        decoded
            .document
            .select_click_hit(
                &Default::default(),
                snapshot,
                &Default::default(),
                x / 1280.0,
                1.0 - y / 720.0,
            )
            .map(|hit| hit.target)
    };
    for (x, y, event_id) in [
        (1060., 220., -10023),
        (140., 120., -10021),
        (330., 120., -10022),
        (500., 120., -10030),
        (605., 120., -10031),
        (775., 120., -10032),
        (925., 120., -10033),
        (1000., 120., -10034),
        (1150., 120., -10035),
    ] {
        assert_eq!(
            hit(&snapshot, x, y),
            Some(SkinClickTarget::Event { event_id, click: 0 }),
            "{x}, {y}"
        );
    }
    snapshot.local_battle = None;
    snapshot.assist = "NORMAL".into();
    assert!(hit(&snapshot, 500., 120.).is_none());
    assert_eq!(
        hit(&snapshot, 1060., 220.),
        Some(SkinClickTarget::Event { event_id: -10023, click: 0 })
    );
    for (file, kind, lanes) in [("battle5.json", 13, 12), ("battle7.json", 12, 16)] {
        let path = path.with_file_name(file);
        let skin = decode_beatoraja_skin(&path, SkinKind::Play).unwrap().document;
        assert_eq!(skin.skin_type, kind);
        assert_eq!(skin.note.as_ref().unwrap().dst.len(), lanes);
        assert_eq!(skin.gauges.iter().map(|g| g.player).collect::<Vec<_>>(), [0, 1]);
    }
}

#[test]
fn bundled_default_json_skin_documents_decode() {
    let app_paths = test_app_paths();
    for (kind, expected_type) in
        [(SkinKind::Select, 5), (SkinKind::Decide, 6), (SkinKind::Result, 7)]
    {
        let path = default_skin_document_path_from_paths(&app_paths, kind);
        let decoded = decode_beatoraja_skin(&path, kind)
            .unwrap_or_else(|error| panic!("failed to decode {}: {error:#}", path.display()));
        assert_eq!(decoded.document.skin_type, expected_type);
        assert!(!decoded.sources.is_empty(), "{} has no image sources", path.display());
    }

    for (key_mode, expected_type) in [
        (InputKeyMode::K4, 22),
        (InputKeyMode::K5, 1),
        (InputKeyMode::K6, 23),
        (InputKeyMode::K7, 0),
        (InputKeyMode::K8, 24),
        (InputKeyMode::K9, 4),
        (InputKeyMode::K10, 3),
        (InputKeyMode::K14, 2),
        (InputKeyMode::K24, 16),
        (InputKeyMode::K48, 17),
    ] {
        let path = default_play_skin_document_path_from_paths(&app_paths, key_mode);
        let decoded = decode_beatoraja_skin(&path, SkinKind::Play)
            .unwrap_or_else(|error| panic!("failed to decode {}: {error:#}", path.display()));
        assert_eq!(decoded.document.skin_type, expected_type);
        assert!(decoded.document.note.is_some(), "{} has no note definition", path.display());
        assert!(
            decoded.document.note.as_ref().is_some_and(|note| !note.group.is_empty()),
            "{} has no bar line group",
            path.display()
        );
        assert!(
            destination_ids(&decoded.document).contains("keybeam_img"),
            "{} has no keybeam destination",
            path.display()
        );
        assert!(!decoded.sources.is_empty(), "{} has no image sources", path.display());
    }
}

#[test]
fn bundled_default_select_displays_all_session_modes() {
    let app_paths = test_app_paths();
    let path = default_skin_document_path_from_paths(&app_paths, SkinKind::Select);
    let decoded = decode_beatoraja_skin(&path, SkinKind::Select)
        .unwrap_or_else(|error| panic!("failed to decode {}: {error:#}", path.display()));

    for (id, label) in [
        ("option_assist_0", "NORMAL"),
        ("option_assist_1", "PRACTICE"),
        ("option_assist_2", "AUTOPLAY"),
        ("option_assist_3", "AUTO BATTLE"),
        ("option_assist_4", "G-BATTLE"),
        ("option_assist_5", "LOCAL BATTLE"),
    ] {
        assert!(
            decoded.document.text.iter().any(|text| text.id == id && text.constant_text == label),
            "{} should decode {id} text",
            path.display()
        );
    }

    for index in 0..6 {
        let draw = format!("event_index({SKIN_REF_BMZ_SESSION_MODE}) == {index}");
        assert!(decoded.document.destination.iter().any(|entry| matches!(
            entry,
            DestinationListEntry::Single(destination)
                if destination.id == "panel_img" && destination.draw == draw
        )));
    }
}

#[test]
fn bundled_default_select_labels_hs_fix_in_event_index_order() {
    let app_paths = test_app_paths();
    let path = default_skin_document_path_from_paths(&app_paths, SkinKind::Select);
    let decoded = decode_beatoraja_skin(&path, SkinKind::Select)
        .unwrap_or_else(|error| panic!("failed to decode {}: {error:#}", path.display()));

    for (id, label) in [
        ("option_hsfix_0", "OFF"),
        ("option_hsfix_1", "START BPM"),
        ("option_hsfix_2", "MAX BPM"),
        ("option_hsfix_3", "MAIN BPM"),
        ("option_hsfix_4", "MIN BPM"),
    ] {
        assert!(
            decoded.document.text.iter().any(|text| text.id == id && text.constant_text == label),
            "{} should decode {id} as {label}",
            path.display()
        );
    }
}

#[test]
fn bundled_default_play_and_result_display_extended_arrange_labels() {
    let app_paths = test_app_paths();
    for (path, kind, ids) in [
        (
            default_play_skin_document_path_from_paths(&app_paths, InputKeyMode::K7),
            SkinKind::Play,
            [
                ("play_arrange_1p_f", "1P F-RANDOM", "event_index(344) == 10"),
                ("play_arrange_1p_mf", "1P MF-RANDOM", "event_index(344) == 11"),
                ("play_arrange_2p_f", "2P F-RANDOM", "event_index(345) == 10"),
                ("play_arrange_2p_mf", "2P MF-RANDOM", "event_index(345) == 11"),
            ],
        ),
        (
            default_skin_document_path_from_paths(&app_paths, SkinKind::Result),
            SkinKind::Result,
            [
                ("result_arrange_1p_f", "1P F-RANDOM", "event_index(344) == 10"),
                ("result_arrange_1p_mf", "1P MF-RANDOM", "event_index(344) == 11"),
                ("result_arrange_2p_f", "2P F-RANDOM", "event_index(345) == 10"),
                ("result_arrange_2p_mf", "2P MF-RANDOM", "event_index(345) == 11"),
            ],
        ),
    ] {
        let decoded = decode_beatoraja_skin(&path, kind)
            .unwrap_or_else(|error| panic!("failed to decode {}: {error:#}", path.display()));
        for (id, label, draw) in ids {
            assert!(
                decoded
                    .document
                    .text
                    .iter()
                    .any(|text| text.id == id && text.constant_text == label),
                "{} should decode {id} text",
                path.display()
            );
            assert!(decoded.document.destination.iter().any(|entry| matches!(
                entry,
                DestinationListEntry::Single(destination)
                    if destination.id == id && destination.draw == draw
            )));
        }
    }
}

#[test]
fn enabled_options_includes_unselected_property_default_for_real_skin() {
    // 実際の Starseeker play7.luaskin で「スコアグラフ=On」のみ選択した時、
    // 未選択の「プレーサイド」のデフォルト (1P=920) と「スコアグラフ=On」(901)
    // の両方が enabled_options に入ることを確認する。
    let skin_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../data/skins/Starseeker/play/play7.luaskin");
    if !skin_path.is_file() {
        eprintln!("skipping: skin not present at {}", skin_path.display());
        return;
    }
    let mut selections = BTreeMap::new();
    selections.insert("スコアグラフ".to_string(), "On".to_string());

    let loaded = load_skin_document(
        &skin_path,
        SkinKind::Play,
        &selections,
        &BTreeMap::new(),
        &LuaLoadRuntimeState::default(),
        None,
    )
    .expect("load skin document");
    let ops = enabled_options_from_selections(&loaded.document, &selections);
    assert!(ops.contains(&901), "expected 901 in ops, got {ops:?}");
    assert!(ops.contains(&920), "expected 920 (1P default) in ops, got {ops:?}");
}

#[test]
fn numeric_item_names_and_legacy_ops_agree_in_lua_json_and_cached_options() {
    let root = unique_test_dir("bmz-numeric-skin-option");
    std::fs::create_dir_all(&root).unwrap();
    let lua = root.join("play.luaskin");
    let json = root.join("play.json");
    std::fs::write(
        &lua,
        r#"
local op = skin_config and skin_config.option.Wait or 931
return {
    type = 0,
    property = {{name = "Wait", def = "1", item = {
        {name = "Other", op = 2}, {name = "1", op = 931}, {name = "2", op = 932}
    }}},
    source = {{id = "bg", path = op == 932 and "two.png" or "one.png"}}
}
"#,
    )
    .unwrap();
    std::fs::write(
        &json,
        r#"{
            "type": 0,
            "property": [{"name":"Wait", "def":"1", "item":[
                {"name":"Other","op":2}, {"name":"1","op":931}, {"name":"2","op":932}
            ]}],
            "source": [
                {"if":[932], "value":{"id":"bg","path":"two.png"}},
                {"if":[-932], "value":{"id":"bg","path":"one.png"}}
            ]
        }"#,
    )
    .unwrap();
    for path in [json, lua] {
        let cache = Arc::new(Mutex::new(SkinDocumentCache::default()));
        for (value, op, source) in [
            ("1", 931, "one.png"),
            ("2", 932, "two.png"),
            ("932", 932, "two.png"),
            ("999", 931, "one.png"),
            ("Other", 2, "one.png"),
        ] {
            let options = BTreeMap::from([("Wait".to_owned(), value.to_owned())]);
            let loaded = load_skin_document(
                &path,
                SkinKind::Play,
                &options,
                &BTreeMap::new(),
                &LuaLoadRuntimeState::default(),
                Some(cache.clone()),
            )
            .unwrap();
            assert_eq!(loaded.document.enabled_options(), vec![op], "{path:?} {value}");
            if is_lua_skin_path(&path) && value == "932" {
                assert_eq!(loaded.cache_status, DocumentCacheStatus::Hit);
            }
            assert_eq!(loaded.document.source.len(), 1, "{path:?} {value}");
            assert_eq!(loaded.document.source[0].path, source, "{path:?} {value}");
        }
    }
}

#[test]
fn enabled_options_rejects_stale_numeric_selection() {
    let document: SkinDocument = serde_json::from_str(
        r#"
            {
                "property": [
                    {
                        "name": "Graph",
                        "def": "AC",
                        "item": [
                            { "name": "AC", "op": 922 },
                            { "name": "TYPE-M", "op": 923 }
                        ]
                    }
                ]
            }
            "#,
    )
    .unwrap();
    let selections = BTreeMap::from([("Graph".to_string(), "999".to_string())]);

    assert_eq!(enabled_options_from_selections(&document, &selections), vec![922]);
}

#[test]
fn default_skin_can_be_applied_to_renderer() {
    let mut renderer = Renderer::default();

    apply_default_skin_from_paths(&mut renderer, &test_app_paths()).unwrap();
    assert!(renderer.play_skin_document().is_some());
}

#[test]
fn beatoraja_default_json_skin_can_be_applied_when_available() {
    let skin_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.local/beatoraja/skin/default/play7.json");
    if !skin_path.is_file() {
        return;
    }
    let mut renderer = Renderer::default();

    apply_beatoraja_json_skin_for_kind(
        &mut renderer,
        &test_app_paths(),
        &skin_path,
        SkinKind::Play,
    )
    .unwrap();
}

#[test]
fn beatoraja_default_select_json_skin_can_be_applied_when_available() {
    let skin_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.local/beatoraja/skin/default/select.json");
    if !skin_path.is_file() {
        return;
    }
    let mut renderer = Renderer::default();

    apply_beatoraja_json_skin_for_kind(
        &mut renderer,
        &test_app_paths(),
        &skin_path,
        SkinKind::Select,
    )
    .unwrap();
}

#[test]
fn beatoraja_default_result_json_skin_can_be_applied_when_available() {
    let skin_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.local/beatoraja/skin/default/result.json");
    if !skin_path.is_file() {
        return;
    }
    let mut renderer = Renderer::default();

    apply_beatoraja_json_skin_for_kind(
        &mut renderer,
        &test_app_paths(),
        &skin_path,
        SkinKind::Result,
    )
    .unwrap();
}

#[test]
#[ignore = "manual select skin profiling helper"]
fn profile_rgba_frame_clone_cost() {
    let width = 1920_usize;
    let height = 1080_usize;
    let rgba = vec![127_u8; width * height * 4];
    let frames = 240;

    let clone_start = Instant::now();
    let mut cloned_len = 0_usize;
    for _ in 0..frames {
        let cloned = black_box(rgba.clone());
        cloned_len += black_box(cloned.len());
    }
    let clone_elapsed = clone_start.elapsed();

    let borrow_start = Instant::now();
    let mut borrowed_len = 0_usize;
    for _ in 0..frames {
        borrowed_len += black_box(rgba.as_slice()).len();
    }
    let borrow_elapsed = borrow_start.elapsed();

    assert_eq!(cloned_len, borrowed_len);
    println!(
        "profile_rgba_frame_clone_cost frames={frames} bytes={} avg_clone_ms={:.3} avg_borrow_ms={:.6}",
        rgba.len(),
        clone_elapsed.as_secs_f64() * 1000.0 / frames as f64,
        borrow_elapsed.as_secs_f64() * 1000.0 / frames as f64
    );
}

#[test]
fn play_skin_selection_for_returns_per_mode_fields() {
    let mut skin = SkinConfig {
        play4: "skin4.json".to_string(),
        play5: "skin5.json".to_string(),
        play6: "skin6.json".to_string(),
        play7: "skin7.json".to_string(),
        play8: "skin8.json".to_string(),
        play9: "skin9.json".to_string(),
        play10: "skin10.json".to_string(),
        play14: "skin14.json".to_string(),
        battle5: "battle5.json".to_string(),
        battle7: "battle7.json".to_string(),
        ..SkinConfig::default()
    };
    skin.play4_options.insert("g".to_string(), "r".to_string());
    skin.play5_options.insert("a".to_string(), "x".to_string());
    skin.play6_options.insert("f".to_string(), "q".to_string());
    skin.play7_options.insert("b".to_string(), "y".to_string());
    skin.play8_options.insert("h".to_string(), "n".to_string());
    skin.play9_options.insert("e".to_string(), "p".to_string());
    skin.play10_files.insert("c".to_string(), "z.png".to_string());
    skin.play14_files.insert("d".to_string(), "w.png".to_string());
    skin.play7_offsets.push(SkinOffsetConfig { id: 30, h: 7, ..Default::default() });
    skin.play14_offsets.push(SkinOffsetConfig { id: 30, h: 14, ..Default::default() });
    for (slot, value) in [(SkinSlot::Play7, 7), (SkinSlot::Play14, 14), (SkinSlot::Battle7, 27)] {
        skin.numeric.entry(slot).or_default().number.insert("Height".into(), value);
    }

    let s4 = play_skin_selection_for(&skin, InputKeyMode::K4);
    assert_eq!(s4.path, "skin4.json");
    assert!(s4.options.contains_key("g"));

    let s5 = play_skin_selection_for(&skin, InputKeyMode::K5);
    assert_eq!(s5.path, "skin5.json");
    assert!(s5.options.contains_key("a"));

    let s6 = play_skin_selection_for(&skin, InputKeyMode::K6);
    assert_eq!(s6.path, "skin6.json");
    assert!(s6.options.contains_key("f"));

    let s7 = play_skin_selection_for(&skin, InputKeyMode::K7);
    assert_eq!(s7.path, "skin7.json");
    assert!(s7.options.contains_key("b"));
    assert_eq!(s7.offsets[0].h, 7);
    assert_eq!(s7.numeric.number["Height"], 7);

    let s8 = play_skin_selection_for(&skin, InputKeyMode::K8);
    assert_eq!(s8.path, "skin8.json");
    assert!(s8.options.contains_key("h"));

    let s9 = play_skin_selection_for(&skin, InputKeyMode::K9);
    assert_eq!(s9.path, "skin9.json");
    assert!(s9.options.contains_key("e"));

    let s10 = play_skin_selection_for(&skin, InputKeyMode::K10);
    assert_eq!(s10.path, "skin10.json");
    assert!(s10.files.contains_key("c"));

    let s14 = play_skin_selection_for(&skin, InputKeyMode::K14);
    assert_eq!(s14.path, "skin14.json");
    assert!(s14.files.contains_key("d"));
    assert_eq!(s14.offsets[0].h, 14);
    assert_eq!(s14.numeric.number["Height"], 14);

    let battle5 =
        play_skin_selection_for_session(&skin, InputKeyMode::K5, SessionMode::AutoplayBattle);
    assert_eq!(battle5.path, "battle5.json");
    assert_eq!(battle5.key_mode, InputKeyMode::K5);
    let battle7 =
        play_skin_selection_for_session(&skin, InputKeyMode::K7, SessionMode::AutoplayBattle);
    assert_eq!(battle7.path, "battle7.json");
    assert_eq!(battle7.key_mode, InputKeyMode::K7);
    let g_battle7 = play_skin_selection_for_session(&skin, InputKeyMode::K7, SessionMode::GBattle);
    assert_eq!(g_battle7.path, "battle7.json");
    assert_eq!(g_battle7.key_mode, InputKeyMode::K7);
    assert_eq!(g_battle7.numeric.number["Height"], 27);

    skin.battle5.clear();
    skin.battle7.clear();
    let fallback5 =
        play_skin_selection_for_session(&skin, InputKeyMode::K5, SessionMode::AutoplayBattle);
    assert_eq!(fallback5.path, "skin5.json");
    assert_eq!(fallback5.key_mode, InputKeyMode::K5);
    assert!(fallback5.options.contains_key("a"));
    let fallback7 = play_skin_selection_for_session(&skin, InputKeyMode::K7, SessionMode::GBattle);
    assert_eq!(fallback7.path, "skin7.json");
    assert_eq!(fallback7.key_mode, InputKeyMode::K7);
    assert!(fallback7.options.contains_key("b"));
    assert_eq!(fallback7.numeric.number["Height"], 7);

    let practice7 = play_skin_selection_for_session(&skin, InputKeyMode::K7, SessionMode::Practice);
    assert_eq!(practice7.path, "skin7.json");
    assert!(practice7.options.contains_key("b"));
    assert_eq!(
        play_skin_selection_for_session(&skin, InputKeyMode::K14, SessionMode::Normal).path,
        "skin14.json"
    );
}

#[test]
fn apply_skin_from_config_rejects_toml_skin_directory() {
    let mut renderer = Renderer::default();
    let app_paths = test_app_paths();
    let path = app_paths.default_skin_root();

    let error = apply_skin_from_config(&mut renderer, &app_paths, path.to_str().unwrap())
        .unwrap_err()
        .to_string();

    assert!(error.contains("BMZ TOML skin directories are no longer supported"), "{error}");
}
