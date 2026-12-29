use super::*;

#[test]
fn lr2_double_and_battle_keep_both_sides_with_option_901() {
    let files = BTreeMap::new();
    for (skin_type, right_slots) in
        [(1, [0, 7]), (2, [8, 15]), (3, [8, 15]), (12, [8, 15]), (13, [8, 15])]
    {
        let header =
            Header { skin_type, selected_ops: HashMap::from([(901, true)]), ..Header::default() };
        let builder = CsvBuilder::new(Path::new("play.lr2skin"), header, &files);
        assert_eq!(builder.lr2_lane_to_beatoraja_index(11), Some(right_slots[0]));
        assert_eq!(builder.lr2_lane_to_beatoraja_index(10), Some(right_slots[1]));
    }
}

#[test]
fn horizontal_mode_preserves_missed_note_x_coordinate() {
    let files = BTreeMap::new();
    for horizontal in [false, true] {
        let mut builder = CsvBuilder::new(Path::new("play.lr2skin"), Header::default(), &files);
        for line in ["#DST_NOTE,1,0,100,300,20,10,0,255,255,255,255,1,0,0,0,0,0", "#DST_NOTE2,-20"]
        {
            builder.execute(&parse_csv_line(line).unwrap()).unwrap();
        }
        if horizontal {
            builder.execute(&parse_csv_line("#HORIZONTAL").unwrap()).unwrap();
        }
        let (value, _) = builder.finish();
        assert_eq!(value["note"]["lr2Horizontal"], horizontal);
        assert_eq!(value["note"]["dst2"], if horizontal { -20 } else { 490 });
    }
}

#[test]
fn lr2_lanetop_last_static_declaration_wins_and_invalid_values_warn() {
    let files = BTreeMap::new();
    for (coordinate, horizontal, expected_top) in [
        ("30", false, Some(30)),
        ("0", false, Some(0)),
        ("60", true, None),
        ("310", false, None),
        ("-10", false, None),
        ("", false, None),
        ("oops", false, None),
    ] {
        let mut builder = CsvBuilder::new(Path::new("play.lr2skin"), Header::default(), &files);
        let lane_top = format!("#LANETOP,{coordinate}");
        for line in [
            "#LANETOP,60",
            lane_top.as_str(),
            "#DST_NOTE,1,0,100,300,20,10,0,255,255,255,255,1,0,0,0,0,0",
        ] {
            builder.execute(&parse_csv_line(line).unwrap()).unwrap();
        }
        if horizontal {
            builder.execute(&parse_csv_line("#HORIZONTAL").unwrap()).unwrap();
        }
        let (value, warnings) = builder.finish();
        assert_eq!(value["note"]["lr2LaneTop"], json!(expected_top));
        assert_eq!(value["note"]["dst"][0]["y"], 170);
        assert_eq!(value["note"]["dst"][0]["h"], 310 - expected_top.unwrap_or(0));
        assert_eq!(value["note"]["size"][0], 10);
        assert_eq!(warnings.len(), usize::from(expected_top.is_none()), "{coordinate:?}");
    }
}

#[test]
fn lr2_lanetop_respects_static_options_and_warns_about_runtime_options() {
    let dir = unique_test_dir("bmz-lr2-lanetop-options");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("play.lr2skin");
    fs::write(
        &path,
        "#INFORMATION,0,Lane top,BMZ\n#CUSTOMOPTION,Layout,920,Open,Covered\n\
         #IF,920\n#LANETOP,0\n#ELSE\n#LANETOP,60\n#ENDIF\n\
         #IF,271\n#LANETOP,80\n#ENDIF\n\
         #DST_NOTE,1,0,100,300,20,10,0,255,255,255,255,1,0,0,0,0,0\n",
    )
    .unwrap();
    for (layout, top) in [("Open", 0), ("Covered", 60)] {
        let options = BTreeMap::from([("Layout".to_string(), layout.to_string())]);
        let loaded = load_lr2_csv_skin_value(&path, &options, &BTreeMap::new()).unwrap();
        assert_eq!(loaded.value["note"]["lr2LaneTop"], top);
        assert_eq!(loaded.warnings.len(), 1);
        assert!(loaded.warnings[0].message.contains("runtime #IF"));
    }
}

#[test]
fn lr2_lanetop_requires_a_note_destination() {
    let files = BTreeMap::new();
    let mut builder = CsvBuilder::new(Path::new("play.lr2skin"), Header::default(), &files);
    for line in ["#LANETOP,60", "#IMAGE,notes.png", "#SRC_NOTE,1,0,0,0,20,10,1,1,0,0"] {
        builder.execute(&parse_csv_line(line).unwrap()).unwrap();
    }
    let (value, warnings) = builder.finish();
    assert!(!value["note"]["note"].as_array().unwrap().is_empty());
    assert!(value["note"]["lr2LaneTop"].is_null());
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].message.contains("requires a valid #DST_NOTE"));
}

#[test]
fn lr2_auto_note_sources_are_separate_regardless_of_declaration_order() {
    let files = BTreeMap::new();
    for reverse in [false, true] {
        let mut builder = CsvBuilder::new(Path::new("play.lr2skin"), Header::default(), &files);
        builder.add_source("notes.png");
        for part in ["NOTE", "LN_START", "LN_END", "LN_BODY", "MINE"] {
            for auto in if reverse { [true, false] } else { [false, true] } {
                let prefix = if auto { "AUTO_" } else { "" };
                let x = if auto { 100 } else { 0 };
                builder
                    .execute(
                        &parse_csv_line(&format!("#SRC_{prefix}{part},1,0,{x},0,10,10,1,1,0,0"))
                            .unwrap(),
                    )
                    .unwrap();
            }
        }
        let auto = builder.note.auto.as_ref().unwrap();
        for (normal, auto) in [
            (&builder.note.note, &auto.note),
            (&builder.note.lnstart, &auto.lnstart),
            (&builder.note.lnend, &auto.lnend),
            (&builder.note.lnbody, &auto.lnbody),
            (&builder.note.mine, &auto.mine),
        ] {
            assert_ne!(normal[0], auto[0]);
            assert_eq!(
                builder.images.iter().find(|image| image["id"] == normal[0]).unwrap()["x"],
                0
            );
            assert_eq!(
                builder.images.iter().find(|image| image["id"] == auto[0]).unwrap()["x"],
                100
            );
        }
        for line in [
            "#DST_NOTE,1,100,10,300,20,10,0,255,255,255,255,1,0,0,0,200,41,0,0,0",
            "#DST_NOTE,1,200,40,300,30,20,0,255,255,255,255,1,0,0,0,200,41,0,0,0",
        ] {
            builder.execute(&parse_csv_line(line).unwrap()).unwrap();
        }
        let dst = builder.note.destinations[0].as_ref().unwrap();
        assert_eq!(dst["timer"], 41);
        assert_eq!(dst["dst"].as_array().unwrap().len(), 2);
        assert_eq!(dst["dst"][1]["w"], 30);
    }
}

#[test]
fn lr2_destination_builders_preserve_timing_mode_and_first_row_loop() {
    let mut values = [0; 22];
    values[2] = 1000;
    values[12] = 3;
    values[13] = 1;
    values[15] = 9;
    let normal = destination_def_with_default_offsets("line", &values, 480, &[], &[]);
    let gauge = gauge_destination_def("gauge", &values, 480, 6, 0, &[]);
    let combo = judge_combo_destination_def("combo", &values, &[], &[]);
    for mut destination in [normal, gauge, combo] {
        assert_eq!(destination["lr2Timing"], true);
        assert_eq!(destination["loop"], 0);
        assert_eq!(destination["dst"][0]["lr2Style"], json!({"blend":3,"filter":1,"center":9}));
        let mut next = destination.clone();
        next["loop"] = json!(-1);
        next["dst"][0]["time"] = json!(2000);
        next["dst"][0]["lr2Style"]["blend"] = json!(2);
        assert!(merge_destination_entry(&mut destination, next));
        assert_eq!(destination["loop"], 0);
        assert_eq!(destination["dst"].as_array().unwrap().len(), 2);
        assert_eq!(destination["dst"][1]["lr2Style"]["blend"], 2);
        let decoded: bmz_skin_document::SkinDestinationDef =
            serde_json::from_value(destination).unwrap();
        assert!(decoded.lr2_timing);
    }
}

#[test]
fn lr2_resolution_accepts_presets_and_explicit_dimensions() {
    for (source, expected, has_explicit_dimensions) in [
        ("#RESOLUTION,0", (640, 480), false),
        ("#RESOLUTION,1", (1280, 720), false),
        ("#RESOLUTION,2,", (1920, 1080), false),
        ("#RESOLUTION,3", (3840, 2160), false),
        ("#RESOLUTION,1920,1080", (1920, 1080), true),
        ("#RESOLUTION,1280,720", (1280, 720), true),
    ] {
        let line = parse_csv_line(source).expect("valid RESOLUTION command");
        assert_eq!(lr2_resolution(&line), expected, "source: {source}");
        assert_eq!(
            lr2_resolution_has_explicit_dimensions(&line),
            has_explicit_dimensions,
            "source: {source}"
        );
    }
}

#[test]
fn lr2_omitted_resolution_uses_sd_for_included_destinations() {
    let root = unique_test_dir("bmz-lr2-default-resolution");
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("play.csv"),
        "#SRC_IMAGE,0,111,0,0,1,1,1,1,0,0\n\
         #DST_IMAGE,0,0,0,0,640,480,0,255,255,255,255,1,0,0,0,0,0,0,0,0\n\
         #SRC_NOTE,1,111,0,0,1,1,1,1,0,0\n\
         #DST_NOTE,1,0,100,422,30,15,0,255,255,255,255,0,0,0,0,0,0,0,0,0\n",
    )
    .unwrap();
    let path = root.join("play.lr2skin");
    for resolution in ["", "#RESOLUTION,0\n"] {
        fs::write(&path, format!("#INFORMATION,0,SD test,BMZ\n{resolution}#INCLUDE,play.csv\n"))
            .unwrap();
        let loaded = load_lr2_csv_skin_value(&path, &BTreeMap::new(), &BTreeMap::new()).unwrap();
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        let document = loaded.value;
        assert_eq!(document["w"], 640, "resolution: {resolution:?}");
        assert_eq!(document["h"], 480, "resolution: {resolution:?}");
        // LR2 SRC keeps DxLib's clipping to the image (`SkinImageDef::lr2_clip`).
        assert_eq!(document["image"][0]["lr2Clip"], true);
        let background = &document["destination"][0]["dst"][0];
        assert_eq!(background["x"], 0);
        assert_eq!(background["y"], 0);
        assert_eq!(background["w"], 640);
        assert_eq!(background["h"], 480);
        let lane = &document["note"]["dst"][0];
        assert_eq!(lane["x"], 100);
        assert_eq!(lane["y"], 43);
        assert_eq!(lane["w"], 30);
        assert_eq!(lane["h"], 437);
        assert_eq!(document["note"]["size"][0], 15);
    }
}

#[test]
fn lr2_omitted_resolution_is_inferred_from_full_screen_destinations() {
    let root = unique_test_dir("bmz-lr2-inferred-resolution");
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("body.csv"),
        "#SRC_IMAGE,0,111,0,0,1,1,1,1,0,0\n\
         #DST_IMAGE,0,0,0,0,640,480,0,255,255,255,255,0,0,0,0,0,0,0,0,0\n\
         #SRC_IMAGE,0,111,0,0,1,1,1,1,0,0\n\
         #DST_IMAGE,0,0,0,0,1280,720,0,255,255,255,255,0,0,0,0,0,0,0,0,0\n\
         #SRC_IMAGE,0,111,0,0,1,1,1,1,0,0\n\
         #DST_IMAGE,0,0,0,0,1280,720,0,255,255,255,255,0,0,0,0,0,0,0,0,0\n\
         #DST_IMAGE,0,0,0,400,1280,320,0,255,255,255,255,0,0,0,0,0,0,0,0,0\n",
    )
    .unwrap();
    let path = root.join("skin.lr2skin");
    let load = |skin_type: i32, resolution: &str, options: &[(&str, &str)]| {
        fs::write(
            &path,
            format!("#INFORMATION,{skin_type},HD test,BMZ\n{resolution}#INCLUDE,body.csv\n"),
        )
        .unwrap();
        let options = options
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect::<BTreeMap<_, _>>();
        let loaded = load_lr2_csv_skin_value(&path, &options, &BTreeMap::new()).unwrap();
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        loaded.value
    };
    let size = |document: &JsonValue| (document["w"].clone(), document["h"].clone());

    // Select, decide, result and play screens share the header inference.
    for skin_type in [0, 5, 6, 7, 15] {
        let document = load(skin_type, "", &[]);
        assert_eq!(size(&document), (json!(1280), json!(720)), "type {skin_type}");
        let resolution = document["property"]
            .as_array()
            .unwrap()
            .iter()
            .find(|property| property["name"] == "LR2 Resolution (BMZ)")
            .unwrap_or_else(|| panic!("type {skin_type} has no resolution option"));
        assert_eq!(resolution["def"], "Auto");
    }
    let background = &load(5, "", &[])["destination"][1]["dst"][0];
    assert_eq!((background["y"].clone(), background["h"].clone()), (json!(0), json!(720)));

    // Profiles saved before "Auto" still select the first item.
    let legacy = load(5, "", &[("LR2 Resolution (BMZ)", "Skin default")]);
    assert_eq!(size(&legacy), (json!(1280), json!(720)));
    // A declared resolution and the explicit override are never replaced by inference.
    assert_eq!(size(&load(5, "#RESOLUTION,0\n", &[])), (json!(640), json!(480)));
    let forced = load(0, "", &[("LR2 Resolution (BMZ)", "640x480")]);
    assert_eq!(size(&forced), (json!(640), json!(480)));
    let forced_fhd = load(6, "#RESOLUTION,1\n", &[("LR2 Resolution (BMZ)", "1920x1080")]);
    assert_eq!(size(&forced_fhd), (json!(1920), json!(1080)));
}

#[test]
fn lr2_resolution_inference_counts_only_active_branches() {
    let root = unique_test_dir("bmz-lr2-inferred-resolution-branch");
    fs::create_dir_all(&root).unwrap();
    let path = root.join("skin.lr2skin");
    fs::write(
        &path,
        "#INFORMATION,7,branch test,BMZ\n#CUSTOMOPTION,Layout,920,SD,HD\n\
         #SRC_IMAGE,0,111,0,0,1,1,1,1,0,0\n\
         #IF,920\n#DST_IMAGE,0,0,0,0,640,480,0,255,255,255,255,0,0,0,0,0,0,0,0,0\n\
         #ELSE\n#DST_IMAGE,0,0,0,0,1280,720,0,255,255,255,255,0,0,0,0,0,0,0,0,0\n\
         #DST_IMAGE,0,0,0,0,1280,720,0,255,255,255,255,0,0,0,0,0,0,0,0,0\n#ENDIF\n",
    )
    .unwrap();
    for (layout, expected) in [("SD", (640, 480)), ("HD", (1280, 720))] {
        let options = BTreeMap::from([("Layout".to_string(), layout.to_string())]);
        let document = load_lr2_csv_skin_value(&path, &options, &BTreeMap::new()).unwrap().value;
        assert_eq!(
            (document["w"].clone(), document["h"].clone()),
            (json!(expected.0), json!(expected.1))
        );
    }
}

#[test]
fn lr2_skin_info_matches_the_full_document_without_processing_the_body() {
    let root = unique_test_dir("bmz-lr2-skin-info");
    fs::create_dir_all(&root).unwrap();
    let path = root.join("select.lr2skin");
    fs::write(
        &path,
        "#INFORMATION,5,Info test,BMZ
#CUSTOMOPTION,Layout,920,SD,HD
         #SRC_IMAGE,0,111,0,0,1,1,1,1,0,0
         #DST_IMAGE,0,0,0,0,640,480,0,255,255,255,255,0,0,0,0,0,0,0,0,0
",
    )
    .unwrap();
    let info = load_lr2_csv_skin_info(&path).unwrap();
    let document =
        load_lr2_csv_skin_value(&path, &BTreeMap::new(), &BTreeMap::new()).unwrap().value;
    assert_eq!(json!(info.skin_type), document["type"]);
    assert_eq!(json!(info.name), document["name"]);
    assert_eq!(info.author, "BMZ");
}

#[test]
fn lr2_resolution_override_keeps_lr2_effect_mode() {
    let root = unique_test_dir("bmz-lr2-resolution-override-play");
    fs::create_dir_all(&root).unwrap();
    let path = root.join("play.lr2skin");
    fs::write(&path, "#INFORMATION,0,play,BMZ\n").unwrap();
    let options = BTreeMap::from([("LR2 Resolution (BMZ)".to_string(), "1280x720".to_string())]);
    let LoadedHeader { header, .. } = load_header(&path, &options).unwrap();
    assert_eq!((header.w, header.h), (1280, 720));
    assert!(header.resolution_fixed);
    assert!(!header.explicit_resolution_dimensions);
}

#[test]
fn explicit_resolution_lr2_effects_follow_lr2_note_adjustment() {
    let files = BTreeMap::new();
    let skin_path_dir = unique_test_dir("bmz-lr2-explicit-effects");
    let skin_path = skin_path_dir.join("play.lr2skin");
    let mut builder = CsvBuilder::new(
        &skin_path,
        Header { w: 1920, h: 1080, explicit_resolution_dimensions: true, ..Header::default() },
        &files,
    );
    builder.destinations = vec![
        json!({ "id": "bomb", "timer": 50, "offset": 0, "dst": [{ "h": 300 }] }),
        json!({ "id": "ln-bomb", "timer": 89, "offset": 0, "dst": [{ "h": 300 }] }),
        json!({
            "id": "key-beam",
            "timer": 100,
            "offset": 0,
            "dst": [{ "h": 0 }, { "h": 723 }]
        }),
        json!({
            "id": "scratch-key-beam",
            "timer": 110,
            "offset": 1,
            "dst": [{ "h": 0 }, { "h": 723 }]
        }),
        json!({
            "id": "short-key-light",
            "timer": 139,
            "offset": 0,
            "dst": [{ "h": 0 }, { "h": 99 }]
        }),
        json!({ "id": "unrelated", "timer": 49, "offset": 0, "dst": [{ "h": 300 }] }),
        json!({ "id": "custom-offset", "timer": 51, "offset": 32, "dst": [{ "h": 300 }] }),
        json!({
            "id": "offset-list",
            "timer": 101,
            "offset": 0,
            "offsets": [32],
            "dst": [{ "h": 723 }]
        }),
    ];

    builder.complete_lr2_note_adjustment_effects();

    for id in ["bomb", "ln-bomb", "key-beam", "scratch-key-beam"] {
        let destination =
            builder.destinations.iter().find(|destination| destination["id"] == id).unwrap();
        assert_eq!(destination["offsets"], json!([LR2_OFFSET_LIFT]), "id: {id}");
    }
    for id in ["short-key-light", "unrelated", "custom-offset", "offset-list"] {
        let destination =
            builder.destinations.iter().find(|destination| destination["id"] == id).unwrap();
        if id == "offset-list" {
            assert_eq!(destination["offsets"], json!([32]));
        } else {
            assert!(destination.get("offsets").is_none(), "id: {id}");
        }
    }
}

#[test]
fn preset_resolution_lr2_effects_do_not_gain_lift_offsets() {
    let files = BTreeMap::new();
    let skin_path_dir = unique_test_dir("bmz-lr2-preset-effects");
    let skin_path = skin_path_dir.join("play.lr2skin");
    let mut builder =
        CsvBuilder::new(&skin_path, Header { w: 1920, h: 1080, ..Header::default() }, &files);
    builder.destinations = vec![
        json!({ "id": "bomb", "timer": 50, "offset": 0, "dst": [{ "h": 300 }] }),
        json!({
            "id": "key-beam",
            "timer": 100,
            "offset": 0,
            "dst": [{ "h": 0 }, { "h": 723 }]
        }),
    ];

    builder.complete_lr2_note_adjustment_effects();

    assert!(builder.destinations.iter().all(|destination| destination.get("offsets").is_none()));
}

#[test]
fn lr2_asset_path_strips_theme_prefix() {
    assert_eq!(
        normalize_lr2_asset_path(r".\LR2files\Theme\WMII_FHD\play\parts\note\*.png"),
        "play/parts/note/*.png"
    );
}

#[test]
fn lr2_destination_converts_top_origin_to_bottom_origin() {
    let mut values = [0; 22];
    values[2] = 100;
    values[3] = 10;
    values[4] = 20;
    values[5] = 30;
    values[6] = 40;
    let frame = destination_frame(&values, 1080);
    assert_eq!(frame["time"], 100);
    assert_eq!(frame["x"], 10);
    assert_eq!(frame["y"], 1020);
    assert_eq!(frame["w"], 30);
    assert_eq!(frame["h"], 40);
}

#[test]
fn lr2_destination_preserves_angle_and_custom_offset_id() {
    let mut values = [0; 22];
    values[14] = -90;
    values[21] = 32;

    let destination = destination_def_with_default_offsets("image", &values, 1080, &[], &[]);

    assert_eq!(destination["dst"][0]["angle"], -90);
    assert_eq!(destination["offset"], 32);
}

#[test]
fn lr2_dst_line_defaults_to_lift_offset() {
    let files = BTreeMap::new();
    let skin_path_dir = unique_test_dir("bmz-lr2-dst-line");
    let skin_path = skin_path_dir.join("play.lr2skin");
    let mut builder = CsvBuilder::new(&skin_path, Header::default(), &files);
    builder.add_source("line.png");
    builder
        .execute(&parse_csv_line("#SRC_LINE,0,0,0,0,10,1,1,1,0,0").expect("valid SRC_LINE"))
        .unwrap();
    builder
        .execute(
            &parse_csv_line("#DST_LINE,0,0,10,20,40,2,0,255,255,255,255,0,0,0,0,0,0,0,0,0,")
                .expect("valid DST_LINE"),
        )
        .unwrap();
    builder.complete_play_lines();

    let group = builder.note.group.first().expect("DST_LINE should produce note.group");

    assert_eq!(group["offset"], 0);
    assert_eq!(group["offsets"].as_array().unwrap(), &[json!(LR2_OFFSET_LIFT)]);
    for destinations in [&builder.note.bpm, &builder.note.stop, &builder.note.time] {
        assert_eq!(destinations.len(), 1);
        assert_eq!(destinations[0]["offsets"].as_array().unwrap(), &[json!(LR2_OFFSET_LIFT)]);
    }
    let bpm_frame = builder.note.bpm[0]["dst"].as_array().unwrap().first().unwrap();
    assert_eq!(bpm_frame["h"], json!(4));
    assert_eq!(
        (bpm_frame["r"].as_i64(), bpm_frame["g"].as_i64(), bpm_frame["b"].as_i64()),
        (Some(0), Some(192), Some(0))
    );
    let stop_frame = builder.note.stop[0]["dst"].as_array().unwrap().first().unwrap();
    assert_eq!(
        (stop_frame["r"].as_i64(), stop_frame["g"].as_i64(), stop_frame["b"].as_i64()),
        (Some(192), Some(192), Some(0))
    );
    let time_frame = builder.note.time[0]["dst"].as_array().unwrap().first().unwrap();
    assert_eq!(time_frame["h"], json!(2));
    assert_eq!(
        (time_frame["r"].as_i64(), time_frame["g"].as_i64(), time_frame["b"].as_i64()),
        (Some(64), Some(192), Some(192))
    );
}

#[test]
fn lr2_nowjudge_indices_match_beatoraja_slots() {
    assert_eq!(lr2_judge_slot(5), 0);
    assert_eq!(lr2_judge_slot(4), 1);
    assert_eq!(lr2_judge_slot(3), 2);
    assert_eq!(lr2_judge_slot(2), 3);
    assert_eq!(lr2_judge_slot(1), 4);
    assert_eq!(lr2_judge_slot(0), 5);
    assert_eq!(lr2_judge_slot(6), 6);
}

#[test]
fn lr2_number_ref_preserves_poor_plus_miss() {
    let files = BTreeMap::new();
    let skin_path_dir = unique_test_dir("bmz-lr2-number-ref");
    let skin_path = skin_path_dir.join("play.lr2skin");
    let mut builder = CsvBuilder::new(&skin_path, Header::default(), &files);
    builder.add_source("numbers.png");
    builder
        .execute(
            &parse_csv_line("#SRC_NUMBER,0,0,0,0,10,20,1,10,0,0,426,0,4,0,1")
                .expect("valid SRC_NUMBER"),
        )
        .unwrap();

    let value = builder.values.first().unwrap();
    assert_eq!(value["ref"], json!(426));
    assert_eq!(value["digit"], json!(4));
    assert_eq!(value["zeropadding"], json!(0));
    assert_eq!(value["space"], json!(1));
}

#[test]
fn lr2_play_number_refs_map_modified_lr2_fast_slow_extension() {
    let files = BTreeMap::new();
    let skin_path_dir = unique_test_dir("bmz-lr2-fast-slow-refs");
    let skin_path = skin_path_dir.join("play.lr2skin");
    let mut builder = CsvBuilder::new(&skin_path, Header::default(), &files);
    builder.add_source("numbers.png");

    for ref_id in [210, 212, 214] {
        builder
            .execute(
                &parse_csv_line(&format!("#SRC_NUMBER,0,0,0,0,110,20,11,1,0,0,{ref_id},0,4,0,1"))
                    .expect("valid SRC_NUMBER"),
            )
            .unwrap();
        builder
            .execute(
                &parse_csv_line(
                    "#DST_NUMBER,0,0,10,20,30,40,0,255,255,255,255,1,1,0,0,-1,46,35,32,242",
                )
                .unwrap(),
            )
            .unwrap();
    }

    assert_eq!(builder.values[0]["ref"], json!(SKIN_REF_BMZ_FAST_SLOW_1P));
    assert_eq!(builder.values[1]["ref"], json!(423));
    assert_eq!(builder.values[2]["ref"], json!(424));
    let (skin, _) = builder.finish();
    let dests = skin["destination"].as_array().unwrap();
    assert_eq!(dests[0]["op"], json!([35, 32, 242]));
    assert_eq!(dests[0]["lr2FastSlow"], true);
    for counter in &dests[1..3] {
        assert_eq!(counter["op"], json!([35, 32, 242]));
        assert!(counter.get("lr2FastSlow").is_none());
    }
}

#[test]
fn lr2_select_number_210_is_the_ir_clear_class_not_fast_slow() {
    let files = BTreeMap::new();
    let skin_path_dir = unique_test_dir("bmz-lr2-non-play-fast-slow-refs");
    let skin_path = skin_path_dir.join("select.lr2skin");
    let header = Header { skin_type: 5, ..Header::default() };
    let mut builder = CsvBuilder::new(&skin_path, header, &files);
    builder.add_source("numbers.png");
    builder
        .execute(
            &parse_csv_line("#SRC_NUMBER,0,0,0,0,110,20,11,1,0,0,210,0,1,0,1")
                .expect("valid SRC_NUMBER"),
        )
        .unwrap();

    assert_eq!(builder.values[0]["ref"], json!(bmz_skin_document::LR2_NUMBER_BASE + 210));
}

#[test]
fn lr2_signed_number_reserves_sign_digit_and_defaults_to_blank_padding() {
    let files = BTreeMap::new();
    let skin_path_dir = unique_test_dir("bmz-lr2-signed-number");
    let skin_path = skin_path_dir.join("play.lr2skin");
    let mut builder = CsvBuilder::new(&skin_path, Header::default(), &files);
    builder.add_source("numbers.png");
    builder
        .execute(
            &parse_csv_line("#SRC_NUMBER,0,0,0,0,168,30,12,2,0,0,12,0,2,,,,,,,,")
                .expect("valid SRC_NUMBER"),
        )
        .unwrap();

    let value = builder.values.first().unwrap();
    assert_eq!(value["digit"], json!(3));
    assert_eq!(value["zeropadding"], json!(2));
    assert_eq!(value["space"], json!(0));
}

#[test]
fn lr2_unsigned_number_ignores_explicit_zero_padding_like_beatoraja() {
    let files = BTreeMap::new();
    let skin_path_dir = unique_test_dir("bmz-lr2-unsigned-number");
    let skin_path = skin_path_dir.join("play.lr2skin");
    let mut builder = CsvBuilder::new(&skin_path, Header::default(), &files);
    builder.add_source("numbers.png");
    builder
        .execute(
            &parse_csv_line("#SRC_NUMBER,0,0,0,0,100,20,10,1,0,0,100,0,4,2,0")
                .expect("valid SRC_NUMBER"),
        )
        .unwrap();

    let value = builder.values.first().unwrap();
    assert_eq!(value["digit"], json!(4));
    assert_eq!(value["zeropadding"], json!(0));
}

#[test]
fn lr2_button_keeps_state_reference_separate_from_clickability() {
    let files = BTreeMap::new();
    let skin_path_dir = unique_test_dir("bmz-lr2-button");
    let skin_path = skin_path_dir.join("play.lr2skin");
    let mut builder = CsvBuilder::new(&skin_path, Header::default(), &files);
    builder.add_source("button.png");
    builder
        .execute(
            &parse_csv_line("#SRC_BUTTON,0,0,0,0,20,10,2,1,0,0,77,0,0,-1,3")
                .expect("valid SRC_BUTTON"),
        )
        .unwrap();

    let image = builder.images.first().unwrap();
    assert_eq!(image["act"], json!(77));
    assert_eq!(image["clickable"], json!(false));
    assert_eq!(image["click"], json!(1));
    assert_eq!(image["len"], json!(3));
}

#[test]
fn lr2_play_bridges_keep_battle_values_and_gauge_display_separate() {
    let files = BTreeMap::new();
    let path_dir = unique_test_dir("bmz-lr2-battle-values");
    let path = path_dir.join("play.lr2skin");
    for skin_type in [0, 5, 12, 13] {
        let mut builder = CsvBuilder::new(&path, Header { skin_type, ..Header::default() }, &files);
        builder.add_source("parts.png");
        for ref_id in [10, 11, 121, 127] {
            builder
                .execute(
                    &parse_csv_line(&format!("#SRC_NUMBER,0,0,0,0,100,20,10,1,0,0,{ref_id},0,3"))
                        .unwrap(),
                )
                .unwrap();
        }
        let expected = if skin_type == 5 {
            [SKIN_REF_BMZ_LR2_HISPEED, bmz_skin_document::SKIN_REF_BMZ_LR2_HISPEED_2P, 121, 127]
        } else {
            [
                SKIN_REF_BMZ_LR2_HISPEED,
                bmz_skin_document::SKIN_REF_BMZ_LR2_HISPEED_2P,
                SKIN_REF_BMZ_LR2_2P_BASE + 1,
                SKIN_REF_BMZ_LR2_GAUGE_2P,
            ]
        };
        for (value, expected) in builder.values.iter().zip(expected) {
            assert_eq!(value["ref"], json!(expected));
        }
        for event_id in [40, 41, 55] {
            builder
                .execute(
                    &parse_csv_line(&format!(
                        "#SRC_BUTTON,0,0,0,0,128,84,1,6,0,0,{event_id},0,0,0"
                    ))
                    .unwrap(),
                )
                .unwrap();
        }
        for (image, event_id) in builder.images.iter().zip([40, 41, 55]) {
            let act = if skin_type == 5 {
                bmz_skin_document::LR2_BUTTON_BASE + event_id
            } else {
                event_id
            };
            assert_eq!(image["act"], json!(act));
            assert_eq!(image["clickable"], json!(false));
            if skin_type != 5 && event_id != 55 {
                assert_eq!(
                    image["ref"],
                    json!(if event_id == 40 {
                        SKIN_REF_BMZ_LR2_GAUGE_TYPE_1P
                    } else {
                        SKIN_REF_BMZ_LR2_GAUGE_TYPE_2P
                    })
                );
            } else {
                assert!(image.get("ref").is_none());
            }
        }
    }
}

#[test]
fn lr2_imageset_combines_registered_source_sets() {
    let files = BTreeMap::new();
    let skin_path_dir = unique_test_dir("bmz-lr2-imageset");
    let skin_path = skin_path_dir.join("play.lr2skin");
    let mut builder = CsvBuilder::new(&skin_path, Header::default(), &files);
    builder.add_source("set.png");
    builder
        .execute(&parse_csv_line("#IMAGESET,0,0,0,0,20,10,2,1,0,0").expect("valid IMAGESET"))
        .unwrap();
    builder
        .execute(&parse_csv_line("#SRC_IMAGESET,100,0,88,1,0").expect("valid SRC_IMAGESET"))
        .unwrap();

    let imageset = builder.imagesets.first().unwrap();
    assert_eq!(imageset["ref"], json!(88));
    assert_eq!(imageset["images"].as_array().unwrap().len(), 1);
    assert_eq!(builder.images.last().unwrap()["cycle"], json!(100));
}

#[test]
fn lr2_play_headers_and_stretch_are_preserved() {
    let path = Path::new("skin/play/test.lr2skin");
    let files = BTreeMap::new();
    let mut builder = CsvBuilder::new(path, Header::default(), &files);
    let lines = [
        parse_csv_line("#STARTINPUT,350").unwrap(),
        parse_csv_line("#SCENETIME,90000").unwrap(),
        parse_csv_line("#JUDGETIMER,3").unwrap(),
        parse_csv_line("#IMAGE,parts/frame.png").unwrap(),
        parse_csv_line("#SRC_IMAGE,0,0,0,0,10,10,1,1,0,0").unwrap(),
        parse_csv_line("#STRETCH,2").unwrap(),
        parse_csv_line("#DST_IMAGE,0,0,0,10,20,30,40,0,255,255,255,255,0,0,0,0,0,0,0,0,0").unwrap(),
    ];
    let mut processor = Processor::new(HashMap::new());

    processor.process_lines(&lines, path, &mut builder).unwrap();

    assert_eq!(builder.header.input, 350);
    assert_eq!(builder.header.scene, 90_000);
    assert_eq!(builder.header.judgetimer, 3);
    assert_eq!(builder.destinations[0]["stretch"], json!(2));
}

#[test]
fn lr2_bga_stretch_distinguishes_unspecified_from_explicit_full() {
    let path = Path::new("skin/play/test.lr2skin");
    let files = BTreeMap::new();
    for (directive, expected) in [(None, -1), (Some(0), 0), (Some(1), 1), (Some(8), 8)] {
        let mut builder = CsvBuilder::new(path, Header::default(), &files);
        if let Some(stretch) = directive {
            builder.execute(&parse_csv_line(&format!("#STRETCH,{stretch}")).unwrap()).unwrap();
        }
        for line in [
            "#IMAGE,parts/frame.png",
            "#SRC_IMAGE,0,0,0,0,10,10,1,1,0,0",
            "#DST_IMAGE,0,0,0,0,100,100,0,255,255,255,255,0,0,0,0,0,0,0,0,0",
            "#SRC_BGA,0",
            "#DST_BGA,0,0,0,0,100,100,0,255,255,255,255,0,0,0,0,0,0,0,0,0",
        ] {
            builder.execute(&parse_csv_line(line).unwrap()).unwrap();
        }
        assert_eq!(builder.destinations.len(), 2);
        for destination in &builder.destinations {
            assert_eq!(destination["stretch"], json!(expected));
        }
    }
}

#[test]
fn lr2_bargraph_preserves_negative_fill_direction() {
    let files = BTreeMap::new();
    let skin_path_dir = unique_test_dir("bmz-lr2-negative-graph");
    let skin_path = skin_path_dir.join("play.lr2skin");
    let mut builder = CsvBuilder::new(&skin_path, Header::default(), &files);
    builder.add_source("graph.png");
    builder
        .execute(
            &parse_csv_line("#SRC_BARGRAPH,0,0,0,0,100,10,1,1,0,0,0,0")
                .expect("valid SRC_BARGRAPH"),
        )
        .unwrap();
    builder
        .execute(
            &parse_csv_line("#DST_BARGRAPH,0,0,50,20,-30,8,0,255,255,255,255,0,0,0,0,0,0,0,0,0")
                .expect("valid DST_BARGRAPH"),
        )
        .unwrap();

    let frame = builder.destinations[0]["dst"].as_array().unwrap().first().unwrap();
    assert_eq!(frame["x"], json!(50));
    assert_eq!(frame["w"], json!(-30));
}

#[test]
fn lr2_play_chart_sources_keep_beatoraja_fields_and_destination_size() {
    let files = BTreeMap::new();
    let skin_path_dir = unique_test_dir("bmz-lr2-play-chart");
    let skin_path = skin_path_dir.join("play.lr2skin");
    let mut builder = CsvBuilder::new(&skin_path, Header::default(), &files);
    builder
        .execute(
            &parse_csv_line("#SRC_NOTECHART_1P,2,0,0,0,0,0,0,0,0,0,300,120,0,0,15,1,1,1,1")
                .expect("valid SRC_NOTECHART_1P"),
        )
        .unwrap();
    builder
        .execute(
            &parse_csv_line("#DST_NOTECHART_1P,0,0,50,200,0,0,0,255,255,255,255,0,0,0,0,0,0,0,0,0")
                .expect("valid DST_NOTECHART_1P"),
        )
        .unwrap();

    let graph = builder.judge_graphs.first().unwrap();
    assert_eq!(graph["type"], json!(2));
    assert_eq!(graph["delay"], json!(15));
    assert_eq!(graph["backTexOff"], json!(1));
    assert_eq!(graph["orderReverse"], json!(1));
    assert_eq!(graph["noGap"], json!(1));
    assert_eq!(graph["noGapX"], json!(1));
    let frame = builder.destinations[0]["dst"].as_array().unwrap().first().unwrap();
    assert_eq!(frame["x"], json!(50));
    assert_eq!(frame["y"], json!(280));
    assert_eq!(frame["w"], json!(300));
    assert_eq!(frame["h"], json!(120));
}

#[test]
fn lr2_nowjudge_adds_beatoraja_judge_detail_objects() {
    let files = BTreeMap::new();
    let skin_path_dir = unique_test_dir("bmz-lr2-judge-detail");
    let skin_path = skin_path_dir.join("play.lr2skin");
    let mut builder = CsvBuilder::new(&skin_path, Header::default(), &files);
    builder.add_source("judge.png");
    builder
        .execute(
            &parse_csv_line("#SRC_NOWJUDGE_1P,5,0,0,0,100,20,1,1,0,0,0")
                .expect("valid SRC_NOWJUDGE_1P"),
        )
        .unwrap();
    builder
        .execute(
            &parse_csv_line(
                "#DST_NOWJUDGE_1P,0,0,100,200,120,24,0,255,255,255,255,0,0,0,0,0,0,0,0,0",
            )
            .expect("valid DST_NOWJUDGE_1P"),
        )
        .unwrap();

    assert!(builder.sources.iter().any(|source| source["path"] == "bmz://lr2/judgedetail"));
    let detail_destinations = builder
        .destinations
        .iter()
        .filter(|destination| {
            destination["op"].as_array().is_some_and(|ops| {
                ops.iter().any(|op| {
                    op.as_i64() == Some(i64::from(SKIN_OPTION_BMZ_LR2_JUDGE_DETAIL_EARLY_LATE))
                        || op.as_i64() == Some(i64::from(SKIN_OPTION_BMZ_LR2_JUDGE_DETAIL_MS))
                })
            })
        })
        .collect::<Vec<_>>();
    assert_eq!(detail_destinations.len(), 4);
    assert!(detail_destinations.iter().all(|destination| {
        destination["offsets"]
            .as_array()
            .is_some_and(|offsets| offsets == &[json!(33), json!(LR2_OFFSET_LIFT)])
    }));
}

#[test]
fn lr2_text_defaults_to_shrink_overflow() {
    let files = BTreeMap::new();
    let skin_path_dir = unique_test_dir("bmz-lr2-text-shrink");
    let skin_path = skin_path_dir.join("play.lr2skin");
    let mut builder = CsvBuilder::new(&skin_path, Header::default(), &files);
    builder.execute(&parse_csv_line("#SRC_TEXT,0,0,10,1,0").expect("valid SRC_TEXT")).unwrap();
    builder
        .execute(
            &parse_csv_line("#DST_TEXT,0,0,10,20,120,30,0,255,255,255,255,0,0,0,0,0,0,0,0,0,0")
                .expect("valid DST_TEXT"),
        )
        .unwrap();

    let text = builder.texts.first().expect("SRC_TEXT should produce text");
    assert_eq!(text["overflow"], json!(1));

    let destination = builder.destinations.first().expect("DST_TEXT should produce destination");
    let frame = destination["dst"].as_array().unwrap().first().unwrap();
    assert_eq!(frame["w"], json!(120));
    assert_eq!(frame["h"], json!(30));
}

#[test]
fn lr2_hln_commands_keep_all_six_parts_separate() {
    let files = BTreeMap::new();
    let skin_path = unique_test_dir("bmz-lr2-hln").join("play.lr2skin");
    let mut builder = CsvBuilder::new(&skin_path, Header::default(), &files);
    builder.execute(&parse_csv_line("#IMAGE,notes.png").unwrap()).unwrap();
    for command in [
        "SRC_HLN_START",
        "SRC_HLN_END",
        "SRC_HLN_BODY_INACTIVE",
        "SRC_HLN_BODY_ACTIVE",
        "SRC_HLN_BODY_REACTIVE",
        "SRC_HLN_BODY_DAMAGE",
    ] {
        builder
            .execute(&parse_csv_line(&format!("#{command},0,0,0,0,10,20,1,1,0,0")).unwrap())
            .unwrap();
    }
    let parts = [
        &builder.note.hlnstart,
        &builder.note.hlnend,
        &builder.note.hlnbody,
        &builder.note.hlnactive,
        &builder.note.hlnreactive,
        &builder.note.hlndamage,
    ];
    let ids: std::collections::HashSet<_> = parts.iter().map(|part| part[7].as_str()).collect();
    assert_eq!(ids.len(), 6);
    assert!(builder.note.hcnstart.is_empty());
}

#[test]
fn lr2_ln_body_keeps_animation_only_while_held() {
    let files = BTreeMap::new();

    for command in ["SRC_LN_BODY", "SRC_AUTO_LN_BODY"] {
        let skin_path_dir = unique_test_dir("bmz-lr2-ln-body");
        let skin_path = skin_path_dir.join("play.lr2skin");
        let mut builder = CsvBuilder::new(&skin_path, Header::default(), &files);
        builder.execute(&parse_csv_line("#IMAGE,notes.png").expect("valid IMAGE")).unwrap();
        builder
            .execute(
                &parse_csv_line(&format!("#{command},0,0,0,0,10,20,4,6,266,123"))
                    .expect("valid LN body source"),
            )
            .unwrap();

        let inactive = &builder.images[0];
        let active = &builder.images[1];
        let note = if command == "SRC_AUTO_LN_BODY" {
            builder.note.auto.as_deref().unwrap()
        } else {
            &builder.note
        };
        assert_eq!(inactive["id"], json!(note.lnbody[7]));
        assert_eq!(active["id"], json!(note.lnbody_active[7]));
        assert_eq!(inactive["cycle"], json!(0), "{command} inactive body");
        assert!(inactive["timer"].is_null(), "{command} inactive body");
        assert_eq!(active["cycle"], json!(266), "{command} active body");
        assert_eq!(active["timer"], json!(123), "{command} active body");
    }
}

#[test]
fn lr2_customfile_default_replaces_wildcard_once() {
    assert_eq!(
        substitute_wildcard_default("parts/note/*.png", "parts/note/*.png", "photon"),
        "parts/note/photon.png"
    );
}

#[test]
fn lr2_customfile_selection_uses_existing_skin_file() {
    let root = unique_test_dir("bmz-lr2-customfile");
    let play_dir = root.join("play");
    std::fs::create_dir_all(play_dir.join("parts/gauge")).unwrap();
    std::fs::write(play_dir.join("parts/gauge/default.png"), []).unwrap();
    std::fs::write(play_dir.join("parts/gauge/blue.png"), []).unwrap();
    let skin_path = play_dir.join("FHDPLAY_AC.lr2skin");
    std::fs::write(&skin_path, []).unwrap();
    let mut header = Header::default();
    header.files.push(CustomFile {
        name: "GAUGE COLOR".to_string(),
        path: "parts/gauge/*.png".to_string(),
        default: "default".to_string(),
    });
    let files = BTreeMap::from([("GAUGE COLOR".to_string(), "parts/gauge/blue.png".to_string())]);
    let mut builder = CsvBuilder::new(&skin_path, header, &files);

    assert_eq!(
        builder.resolve_source_path(r".\LR2files\Theme\WMII_FHD\play\parts\gauge\*.png"),
        "parts/gauge/blue.png"
    );
}

#[test]
fn lr2_customfile_selection_accepts_legacy_basename_selection() {
    let root = unique_test_dir("bmz-lr2-customfile-basename");
    let play_dir = root.join("play");
    std::fs::create_dir_all(play_dir.join("parts/gauge")).unwrap();
    std::fs::write(play_dir.join("parts/gauge/default.png"), []).unwrap();
    std::fs::write(play_dir.join("parts/gauge/blue.png"), []).unwrap();
    let skin_path = play_dir.join("FHDPLAY_AC.lr2skin");
    std::fs::write(&skin_path, []).unwrap();
    let mut header = Header::default();
    header.files.push(CustomFile {
        name: "GAUGE COLOR".to_string(),
        path: "parts/gauge/*.png".to_string(),
        default: "default".to_string(),
    });
    let files = BTreeMap::from([("GAUGE COLOR".to_string(), "blue.png".to_string())]);
    let mut builder = CsvBuilder::new(&skin_path, header, &files);

    assert_eq!(
        builder.resolve_source_path(r".\LR2files\Theme\WMII_FHD\play\parts\gauge\*.png"),
        "parts/gauge/blue.png"
    );
}

#[test]
fn lr2_customfile_selection_falls_back_when_saved_file_is_missing() {
    let root = unique_test_dir("bmz-lr2-customfile-missing");
    let play_dir = root.join("play");
    std::fs::create_dir_all(play_dir.join("parts/gauge")).unwrap();
    std::fs::write(play_dir.join("parts/gauge/default.png"), []).unwrap();
    let skin_path = play_dir.join("FHDPLAY_AC.lr2skin");
    std::fs::write(&skin_path, []).unwrap();
    let mut header = Header::default();
    header.files.push(CustomFile {
        name: "GAUGE COLOR".to_string(),
        path: "parts/gauge/*.png".to_string(),
        default: "default".to_string(),
    });
    let files =
        BTreeMap::from([("GAUGE COLOR".to_string(), "parts/gauge/missing.png".to_string())]);
    let mut builder = CsvBuilder::new(&skin_path, header, &files);

    assert_eq!(
        builder.resolve_source_path(r".\LR2files\Theme\WMII_FHD\play\parts\gauge\*.png"),
        "parts/gauge/default.png"
    );
}
