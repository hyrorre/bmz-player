use super::*;

#[test]
fn lr2_result_uses_separate_player_number_and_rank_references() {
    let root = unique_test_dir("lr2-result-refs");
    fs::create_dir_all(&root).unwrap();
    let path = root.join("result.lr2skin");
    fs::write(&path, "#INFORMATION,7,test,test\n#IMAGE,a.png\n#SRC_NUMBER,0,0,0,0,100,10,10,1,0,0,121,0,4\n#DST_NUMBER,0,0,0,0,20,10,0,255,255,255,255,0,0,0,0,0,0,314\n").unwrap();
    let loaded = load_lr2_csv_skin_value_with_path_context(
        &crate::SkinPathContext::new(&path, [root.to_path_buf()]).unwrap(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &crate::Lr2ContinueAssets::default(),
    )
    .unwrap();
    assert_eq!(loaded.value["value"][0]["ref"], bmz_skin_document::LR2_RESULT_NUMBER_BASE + 21);
    let destinations = loaded.value["destination"].as_array().unwrap();
    assert_eq!(destinations[0]["op"][0], bmz_skin_document::LR2_RESULT_RANK_BASE + 14);
}

#[test]
fn lr2_scene_resolves_sibling_theme_assets_and_custom_files() {
    let root = unique_test_dir("lr2-scene-paths");
    fs::create_dir_all(root.join("Select")).unwrap();
    fs::create_dir_all(root.join("Decide")).unwrap();
    fs::write(root.join("Decide/parts.png"), []).unwrap();
    let path = root.join("Select/select.lr2skin");
    assert!(root.join("Decide/parts.png").is_file());
    assert!(bmz_skin_assets::is_file(&root.join("Decide/parts.png")));
    fs::write(&path, "#INFORMATION,5,test,test\n#CUSTOMFILE,Shared,LR2files/Theme/test/Decide/*.png,parts\n#IMAGE,LR2files/Theme/test/Decide/parts.png\n#IMAGE,LR2files/Theme/test/Decide/*.png\n").unwrap();
    let loaded = load_lr2_csv_skin_value_with_path_context(
        &crate::SkinPathContext::new(&path, [root.to_path_buf()]).unwrap(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &crate::Lr2ContinueAssets::default(),
    )
    .unwrap();
    assert_eq!(loaded.value["source"][0]["path"], "../Decide/parts.png");
    assert_eq!(loaded.value["source"][1]["path"], "../Decide/parts.png");
    fs::write(root.join("Decide/custom.png"), []).unwrap();
    let selected = BTreeMap::from([("Shared".into(), "../Decide/custom.png".into())]);
    let loaded = load_lr2_csv_skin_value_with_path_context(
        &crate::SkinPathContext::new(&path, [root.to_path_buf()]).unwrap(),
        &BTreeMap::new(),
        &selected,
        &BTreeMap::new(),
        &crate::Lr2ContinueAssets::default(),
    )
    .unwrap();
    assert_eq!(loaded.value["source"][1]["path"], "../Decide/custom.png");
}

#[test]
fn lr2_includes_preserve_explicit_sibling_theme_and_nested_dependencies() {
    let root = unique_test_dir("lr2-cross-theme-include");
    for directory in ["Current/Result", "Current/setting", "Shared/setting"] {
        fs::create_dir_all(root.join(directory)).unwrap();
    }
    let path = root.join("Current/Result/result.lr2skin");
    fs::write(
        &path,
        "#INFORMATION,7,test,test\n#INCLUDE,.\\LR2files\\Theme\\Shared\\setting\\common.csv\n",
    )
    .unwrap();
    fs::write(root.join("Current/setting/common.csv"), "#IMAGE,wrong-theme.png\n").unwrap();
    fs::write(root.join("Shared/setting/common.csv"), "#INCLUDE,nested.csv\n").unwrap();
    fs::write(root.join("Shared/setting/nested.csv"), "#IMAGE,shared.png\n").unwrap();
    let loaded = load_lr2_csv_skin_value_with_path_context(
        &crate::SkinPathContext::new(&path, [root.to_path_buf()]).unwrap(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &crate::Lr2ContinueAssets::default(),
    )
    .unwrap();
    assert_eq!(loaded.value["source"][0]["path"], "shared.png");
    for relative in ["Shared/setting/common.csv", "Shared/setting/nested.csv"] {
        assert!(loaded.dependencies.loaded_files.keys().any(|path| path.ends_with(relative)));
    }
    assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
}

#[test]
fn lr2_red_belt_loads_shared_settings_when_available() {
    let root = std::env::var_os("BMZ_TEST_LR2_SKIN_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/skins"));
    let path = root.join("RED_BELT/Result/result.lr2skin");
    if !path.is_file() || !root.join("OA_DX+/setting/yellow_gauge_setting.csv").is_file() {
        eprintln!("SKIP missing RED_BELT or OA_DX+ settings");
        return;
    }
    let loaded = load_lr2_csv_skin_value_with_path_context(
        &crate::SkinPathContext::new(&path, [root.to_path_buf()]).unwrap(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &crate::Lr2ContinueAssets::default(),
    )
    .unwrap();
    for name in ["yellow_gauge_setting.csv", "ghost_battle_setting.csv"] {
        assert!(
            loaded
                .dependencies
                .loaded_files
                .keys()
                .any(|path| { path.ends_with(Path::new("OA_DX+/setting").join(name)) }),
            "missing {name}"
        );
    }
    assert!(!loaded.warnings.iter().any(|warning| warning.message.contains("include not found")));
    eprintln!("RED_BELT: both OA_DX+ setting includes loaded");
}

#[test]
fn lr2_stray_filename_quotes_do_not_consume_delimiters_or_comments() {
    for line in ["#IMAGE,parts/beam.png\",,\t//15\",,", "#IMAGE,parts/beam.png\" //15\",,"] {
        let parsed = parse_csv_line(line).unwrap();
        assert_eq!(normalize_lr2_asset_path(field(&parsed, 1)), "parts/beam.png");
        assert!(parsed.fields.iter().skip(2).all(String::is_empty));
    }
    assert_eq!(
        split_csv_line("#IMAGE,\"parts/a,b.png\",, // quoted name"),
        ["#IMAGE", "parts/a,b.png", "", ""]
    );
    assert_eq!(split_csv_line("#IF,38,32 // trailing condition comment"), ["#IF", "38", "32"]);
}

#[test]
fn lr2_3r_stray_quotes_resolve_existing_play_images_when_available() {
    let root = std::env::var_os("BMZ_TEST_LR2_SKIN_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/skins"));
    for name in ["3RMain.lr2skin", "3RBT.lr2skin"] {
        let path = root.join("3R/Play").join(name);
        if !path.is_file() {
            eprintln!("SKIP missing {}", path.display());
            continue;
        }
        let loaded = load_lr2_csv_skin_value_with_path_context(
            &crate::SkinPathContext::new(&path, [root.to_path_buf()]).unwrap(),
            &BTreeMap::new(),
            &BTreeMap::new(),
            &BTreeMap::new(),
            &crate::Lr2ContinueAssets::default(),
        )
        .unwrap();
        for part in [
            "parts/judgeline/RED.png",
            "parts/beam/DEF.png",
            "parts/keyflash/DEF.png",
            "parts/grow/DEF.png",
        ] {
            let source = loaded.value["source"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|source| source["path"].as_str())
                .find(|source| source.ends_with(part))
                .unwrap_or_else(|| panic!("{name}: missing {part}"));
            assert!(path.parent().unwrap().join(source).is_file(), "{name}: {source}");
        }
        eprintln!("3R {name}: all four formerly malformed image paths exist");
    }
}

#[test]
fn wmix_course_result_emits_stage_levels_from_course_options() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../data/skins/WMIX_HD/courseresult/courseresult.lr2skin");
    if !path.is_file() {
        eprintln!("SKIP missing WMIX_HD courseresult");
        return;
    }
    // Two stages: ANOTHER, then an undefined difficulty.
    let runtime_state = crate::LuaLoadRuntimeState {
        option_values: [(580, true), (581, true), (704, true), (710, true)].into(),
        ..Default::default()
    };
    let loaded = crate::load_lr2_csv_skin_with_path_context(
        &installed_skin_context(&path),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &runtime_state,
    )
    .unwrap();
    let refs = loaded.document.value.iter().map(|value| value.ref_id).collect::<BTreeSet<_>>();
    let level = |stage: i32| bmz_skin_document::LR2_NUMBER_BASE + 250 + stage;
    assert!(refs.contains(&level(0)) && refs.contains(&level(1)), "{refs:?}");
    assert!(!refs.contains(&level(2)) && !refs.contains(&250), "{refs:?}");
    // The "1st".."5th" stage labels are drawn on the LR2 stage-count options.
    let ops = loaded
        .document
        .destination
        .iter()
        .flat_map(|entry| match entry {
            bmz_skin_document::DestinationListEntry::Single(destination) => destination.op.clone(),
            bmz_skin_document::DestinationListEntry::Conditional { destinations, .. } => {
                destinations.iter().flat_map(|destination| destination.op.clone()).collect()
            }
        })
        .collect::<BTreeSet<_>>();
    for stage in 0..5 {
        assert!(ops.contains(&(bmz_skin_document::LR2_OPTION_BASE + 580 + stage)), "{ops:?}");
    }
}

#[test]
fn lr2_scene_assets_decode_select_when_available() {
    check_installed_scenes(
        crate::SkinKind::Select,
        &[
            "LR2/Select/select.lr2skin",
            "WMIX_HD/select/select.lr2skin",
            "Seraphic/Select/[+]select.lr2skin",
            "ECBE/Select/select.lr2skin",
        ],
    );
}

#[test]
fn lr2_scene_assets_decode_result_when_available() {
    check_installed_scenes(
        crate::SkinKind::Result,
        &[
            "LR2/Result/result.lr2skin",
            "WMIX_HD/result/WMIX_RESULT.lr2skin",
            "WMIX_HD/courseresult/courseresult.lr2skin",
            "Seraphic/Result/[+]result.lr2skin",
        ],
    );
}

fn check_installed_scenes(kind: crate::SkinKind, paths: &[&str]) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/skins");
    for relative in paths {
        let path = root.join(relative);
        if !path.is_file() {
            eprintln!("SKIP missing {relative}");
            continue;
        }
        let loaded = crate::load_lr2_csv_skin_with_path_context(
            &installed_skin_context(&path),
            &BTreeMap::new(),
            &BTreeMap::new(),
            &crate::LuaLoadRuntimeState {
                option_values: [(90, true)].into(),
                ..Default::default()
            },
        )
        .unwrap();
        let warnings = loaded.warnings.iter().map(|w| &w.message).collect::<BTreeSet<_>>();
        eprintln!(
            "{relative}: {} images, {} destinations, {:?}",
            loaded.document.image.len(),
            loaded.document.destination.len(),
            warnings
        );
        assert!(loaded.document.lr2);
        assert!(loaded.document.image.len() > 10, "{relative}");
        assert!(
            !loaded.warnings.iter().any(|w| w.message.contains("include not found")),
            "{relative}: {:?}",
            loaded.warnings
        );
        if kind == crate::SkinKind::Select {
            assert!(
                loaded
                    .document
                    .songlist
                    .as_ref()
                    .is_some_and(|l| l.lr2_bottom_origin && !l.listoff.is_empty()),
                "{relative}"
            );
        } else {
            assert!(loaded.document.lr2_result.is_some(), "{relative}");
            if loaded.document.skin_type != 15 {
                assert!(!loaded.document.lr2_charts.is_empty(), "{relative}");
            }
        }
    }
}

#[test]
fn lr2_bar_sources_are_indexed_and_children_use_local_coordinates() {
    let root = unique_test_dir("lr2-bars");
    fs::create_dir_all(&root).unwrap();
    let path = root.join("select.lr2skin");
    fs::write(&path, "#INFORMATION,5,test,test\n#IMAGE,a.png\n#FONT,20,1,0\n#SRC_BAR_BODY,0,0,0,0,100,30,1,1,0,0\n#SRC_BAR_BODY,1,0,0,30,100,30,1,1,0,0\n#DST_BAR_BODY_OFF,0,0,100,200,100,30,0,255,255,255,255,0,0,0,0,0,0\n#DST_BAR_BODY_ON,0,0,100,200,100,30,0,255,255,255,255,0,0,0,0,0,0\n#SRC_BAR_TITLE,0,0,0,0\n#DST_BAR_TITLE,0,0,10,5,90,20,0,255,255,255,255,0,0,0,0,0,0\n#BAR_CENTER,0\n#BAR_AVAILABLE,0,0\n").unwrap();
    let loaded = load_lr2_csv_skin_value_with_path_context(
        &crate::SkinPathContext::new(&path, [root.to_path_buf()]).unwrap(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &crate::Lr2ContinueAssets::default(),
    )
    .unwrap();
    assert_eq!(loaded.value["songlist"]["listoff"][0]["dst"][0]["y"], 250);
    assert_eq!(loaded.value["songlist"]["text"][0]["dst"][0]["y"], -25);
    assert_eq!(loaded.value["songlist"]["clickable"], json!([0]));
    assert_eq!(loaded.value["imageset"][0]["images"][0], loaded.value["image"][0]["id"]);
    assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
}

#[test]
fn lr2_bar_sources_preserve_course_and_random_course_bodies() {
    let root = unique_test_dir("lr2-native-bar-bodies");
    fs::create_dir_all(&root).unwrap();
    let path = root.join("select.lr2skin");
    let mut csv = String::from("#INFORMATION,5,test,test\n#IMAGE,a.png\n");
    for index in 0..10 {
        csv.push_str(&format!("#SRC_BAR_BODY,{index},0,0,{},100,10,1,1,0,0\n", index * 10));
    }
    csv.push_str("#DST_BAR_BODY_OFF,0,0,100,200,100,30\n");
    fs::write(&path, csv).unwrap();
    let loaded = load_lr2_csv_skin_value_with_path_context(
        &crate::SkinPathContext::new(&path, [root.to_path_buf()]).unwrap(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &crate::Lr2ContinueAssets::default(),
    )
    .unwrap();
    let bodies = loaded.value["imageset"][0]["images"].as_array().unwrap();
    assert_eq!(bodies.len(), 10);
    for (index, body) in bodies.iter().enumerate() {
        let image = loaded.value["image"]
            .as_array()
            .unwrap()
            .iter()
            .find(|image| image["id"] == *body)
            .unwrap();
        assert_eq!(image["y"], index * 10);
    }
    assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
}

#[test]
fn lr2_bar_new_title_and_rival_sources_keep_distinct_slots() {
    let root = unique_test_dir("lr2-bar-new-title-rival");
    fs::create_dir_all(&root).unwrap();
    let path = root.join("select.lr2skin");
    let mut csv = String::from("#INFORMATION,5,test,test\n#IMAGE,a.png\n#FONT,20,1,0\n");
    for index in 0..2 {
        csv.push_str(&format!(
            "#SRC_BAR_TITLE,{index},0,0,0\n#DST_BAR_TITLE,{index},0,10,5,90,20\n"
        ));
    }
    for index in 0..4 {
        csv.push_str(&format!(
            "#SRC_BAR_RIVAL,{index},0,{},0,10,10,1,1,0,0\n#DST_BAR_RIVAL,{index},0,10,5,10,10\n",
            index * 10
        ));
    }
    fs::write(&path, csv).unwrap();
    let loaded = load_lr2_csv_skin_value_with_path_context(
        &crate::SkinPathContext::new(&path, [root.to_path_buf()]).unwrap(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &crate::Lr2ContinueAssets::default(),
    )
    .unwrap();
    let titles = loaded.value["songlist"]["text"].as_array().unwrap();
    assert_eq!(titles.len(), 2);
    assert_ne!(titles[0]["id"], titles[1]["id"]);
    let rivals = loaded.value["songlist"]["lr2rival"].as_array().unwrap();
    for (index, rival) in rivals.iter().take(4).enumerate() {
        let image = loaded.value["image"]
            .as_array()
            .unwrap()
            .iter()
            .find(|image| image["id"] == rival["id"])
            .unwrap();
        assert_eq!(image["x"], index * 10);
    }
    assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
}

#[test]
fn lr2_bar_title_ignores_reserved_options_but_preserves_if_conditions() {
    let root = unique_test_dir("lr2-bar-title-conditions");
    fs::create_dir_all(&root).unwrap();
    let path = root.join("select.lr2skin");
    fs::write(
        &path,
        "#INFORMATION,5,test,test\n#FONT,20,1,0\n\
         #IF,32\n#SRC_BAR_TITLE,0,0,0,0\n\
         #DST_BAR_TITLE,0,0,10,5,90,20,0,255,255,255,255,0,0,0,0,0,0,1,2,3\n\
         #DST_BAR_TITLE,0,100,20,5,90,20,0,255,255,255,255,0,0,0,0,0,0\n#ENDIF\n",
    )
    .unwrap();
    let loaded = load_lr2_csv_skin_value_with_path_context(
        &crate::SkinPathContext::new(&path, [root.to_path_buf()]).unwrap(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &crate::Lr2ContinueAssets::default(),
    )
    .unwrap();
    let title = &loaded.value["songlist"]["text"][0];
    assert_eq!(title["op"], json!([32]));
    assert_eq!(title["dst"].as_array().unwrap().len(), 2);
    assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
}

#[test]
fn lr2_scene_resolution_button_and_hover_metadata_are_preserved() {
    let root = unique_test_dir("lr2-scene-controls");
    fs::create_dir_all(&root).unwrap();
    let path = root.join("select.lr2skin");
    fs::write(&path, "#INFORMATION,5,test,test\n#IMAGE,a.png\n#SRC_BUTTON,0,0,0,0,60,10,6,1,0,0,40,1,1,2\n#DST_BUTTON,0,0,1,2,60,10\n#SRC_ONMOUSE,0,0,0,0,20,30,1,1,0,0,0,1,2,15,25\n#DST_ONMOUSE,0,0,4.5,6.5,20,30\n").unwrap();
    let options = BTreeMap::from([("LR2 Resolution (BMZ)".into(), "1280x720".into())]);
    let loaded =
        crate::load_lr2_csv_skin(&path, crate::SkinKind::Select, &options, &BTreeMap::new())
            .unwrap();
    assert_eq!((loaded.document.w, loaded.document.h), (1280, 720));
    assert_eq!(loaded.document.image[0].act, Some(bmz_skin_document::LR2_BUTTON_BASE + 40));
    assert_eq!(loaded.document.image[0].click, 1);
    assert_eq!(loaded.document.image[0].lr2_panel, Some(1));
    let value = load_lr2_csv_skin_value(&path, &options, &BTreeMap::new()).unwrap().value;
    assert_eq!(value["destination"][1]["dst"][0]["x"], 4);
    assert_eq!(value["destination"][1]["mouseRect"], json!({"x":1,"y":3,"w":15,"h":25}));
    assert_eq!(loaded.dependencies.option_values.get(&99_002), Some(&true));
}

#[test]
fn lr2_bar_level_with_undefined_image_keeps_earlier_number_reference() {
    let root = unique_test_dir("lr2-bar-level-undefined");
    fs::create_dir_all(&root).unwrap();
    let path = root.join("select.lr2skin");
    fs::write(
        &path,
        "#INFORMATION,5,test,test\n#IMAGE,a.png\n\
         #SRC_NUMBER,0,0,0,0,110,20,11,1,0,0,71,0,4,0,1\n\
         #DST_NUMBER,0,0,10,10,10,20,0,255,255,255,255,0,0,0,0,0,0\n\
         #SRC_BAR_LEVEL,0,9,0,0,110,20,11,1,0,0,0,0,2\n",
    )
    .unwrap();
    let loaded = load_lr2_csv_skin_value_with_path_context(
        &crate::SkinPathContext::new(&path, [root.to_path_buf()]).unwrap(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &crate::Lr2ContinueAssets::default(),
    )
    .unwrap();
    let values = loaded.value["value"].as_array().unwrap();
    assert_eq!(values.len(), 1);
    assert_eq!(values[0]["ref"], 71);
}
