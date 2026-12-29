use super::*;

fn process(commands: &[&str]) -> CsvBuilder<'static> {
    static FILES: BTreeMap<String, String> = BTreeMap::new();
    let mut builder = CsvBuilder::new(Path::new("play.lr2skin"), Header::default(), &FILES);
    let lines: Vec<_> = commands.iter().map(|line| parse_csv_line(line).unwrap()).collect();
    Processor::new(HashMap::new())
        .process_lines(&lines, Path::new("play.lr2skin"), &mut builder)
        .unwrap();
    builder
}

#[test]
fn lr2_play_notes_share_the_first_valid_destination_offsets() {
    let builder = process(&[
        "#DST_NOTE,99,0,20,300,20,10,0,255,255,255,255,1,0,0,0,0,0,0,0,0,43",
        "#DST_NOTE,1,0,20,300,20,10,0,255,255,255,255,1,0,0,0,0,0,0,0,0,41,42",
        "#DST_NOTE,2,0,40,300,20,10,0,255,255,255,255,1,0,0,0,0,0,0,0,0,44",
    ]);
    let (value, _) = builder.finish();
    assert_eq!(value["destination"], json!([{"id": "notes", "offsets": [30, 41, 42]}]));
}

#[test]
fn local_battle_judge_line_keeps_its_owner_even_on_a_swapped_layout() {
    let builder = process(&[
        "#IMAGE,atlas.png",
        "#SRC_JUDGELINE,0,0,0,0,200,5,1,1,0,0",
        "#DST_JUDGELINE,0,0,400,315,200,5,0,255,255,255,255,1",
        "#SRC_JUDGELINE,1,0,0,0,200,5,1,1,0,0",
        "#DST_JUDGELINE,1,0,20,315,200,5,0,255,255,255,255,1",
    ]);
    for (side, item) in builder.destinations.iter().enumerate() {
        assert_eq!(item["bmzBattleSide"], side + 1);
        assert_eq!(item["offsets"][0], LR2_OFFSET_LIFT);
    }
    assert_eq!(builder.destinations.len(), 2);
}

#[test]
fn lr2_play_all_offset_uses_a_separate_id_from_turntable_rotation() {
    let fixture = unique_test_dir("bmz-lr2-turntable-offset");
    let path = fixture.join("play.lr2skin");
    std::fs::write(
        &path,
        concat!(
            "#INFORMATION,0,Turntable,Test,\n",
            "#IMAGE,atlas.png\n",
            "#SRC_IMAGE,0,0,0,0,30,30,1,1,0,0\n",
            "#DST_IMAGE,0,0,50,520,30,30,0,255,255,255,255,1,1,0,0,0,0,0,0,0,1\n",
        ),
    )
    .unwrap();

    let loaded = load_lr2_csv_skin_value(&path, &BTreeMap::new(), &BTreeMap::new()).unwrap();
    assert!(
        loaded.value["offset"]
            .as_array()
            .unwrap()
            .iter()
            .any(|offset| { offset["name"] == "All offset(%)" && offset["id"] == 10 })
    );
    assert_eq!(loaded.value["destination"][0]["offset"], 1);
}

#[test]
fn repeated_guarded_writes_keep_earlier_alternatives_and_allow_reset() {
    let builder = process(&[
        "#IF,41",
        "#SETOPTION,950,1",
        "#ENDIF",
        "#IF,42",
        "#SETOPTION,950,1",
        "#ENDIF",
        "#IF,43",
        "#SETOPTION,950,0",
        "#ENDIF",
        "#SRC_BGA",
        "#IF,950",
        "#DST_BGA,0,0,0,0,10,10",
        "#ENDIF",
        "#SETOPTION,950,0",
        "#IF,950",
        "#IMAGE,wrong.png",
        "#ENDIF",
        "#SRC_BGA",
        "#DST_BGA,0,0,0,0,10,10,0,255,255,255,255,1,0,0,0,0,0,950",
    ]);
    assert!(builder.sources.is_empty());
    assert_eq!(builder.destinations[0]["op"], json!([-43]));
    assert_eq!(builder.destinations[0]["lr2Not"], json!([{"op":[-41,-42],"lr2Not":[]}]));
    assert_eq!(builder.destinations[1]["lr2Not"], json!([{"op":[],"lr2Not":[]}]));
}

#[test]
fn guarded_reset_of_enabled_option_selects_one_image_for_each_load() {
    let root = unique_test_dir("lr2-guarded-reset");
    fs::create_dir_all(&root).unwrap();
    let path = root.join("play.lr2skin");
    fs::write(
        &path,
        "#INFORMATION,0,test,test\n#CUSTOMOPTION,side,950,Left,Right\n\
         #IF,41,42\n#SETOPTION,950,0\n#ENDIF\n\
         #IF,950\n#IMAGE,left.png\n#ELSE\n#IMAGE,right.png\n#ENDIF\n\
         #IMAGE,tail.png\n",
    )
    .unwrap();
    for (a, b, expected) in
        [(true, true, "right.png"), (true, false, "left.png"), (false, true, "left.png")]
    {
        let loaded = load_lr2_csv_skin_value_with_runtime_options(
            &path,
            &BTreeMap::from([("side".into(), "Left".into())]),
            &BTreeMap::new(),
            &BTreeMap::from([(41, a), (42, b)]),
        )
        .unwrap();
        assert_eq!(loaded.value["source"][0]["path"], expected);
        assert_eq!(loaded.value["source"][1]["path"], "tail.png");
        assert_eq!(loaded.dependencies.option_values.get(&950), Some(&true));
    }
}

#[test]
fn interleaved_sources_keep_their_kind_and_keyframes_across_includes() {
    let root = unique_test_dir("lr2-interleaved-dst");
    fs::create_dir_all(&root).unwrap();
    let path = root.join("play.lr2skin");
    fs::write(
        &path,
        "#INFORMATION,0,test,test\n#IMAGE,atlas.png\n\
        #SRC_IMAGE,0,0,0,0,10,10,1,1,0,0\n#INCLUDE,parts.csv\n\
        #DST_NUMBER,0,0,30,20,10,10,0,255,255,255,255,1\n\
        #DST_IMAGE,0,500,50,20,10,10,0,255,255,255,255,1\n",
    )
    .unwrap();
    fs::write(
        root.join("parts.csv"),
        "#SRC_NUMBER,0,0,0,0,110,10,11,1,0,0,101,0,4\n\
        #SRC_TEXT,0,0,10,1\n#DST_IMAGE,0,0,20,20,10,10,0,255,255,255,255,2\n\
        #DST_TEXT,0,0,10,20,10,10,0,255,255,255,255,1\n",
    )
    .unwrap();
    let loaded = load_lr2_csv_skin_value(&path, &BTreeMap::new(), &BTreeMap::new()).unwrap();
    let doc = loaded.value;
    let dst = doc["destination"].as_array().unwrap();
    assert_eq!(dst.len(), 3);
    for (i, kind) in ["image", "text", "value"].iter().enumerate() {
        assert_eq!(dst[i]["id"], doc[*kind][0]["id"]);
    }
    assert_eq!(dst[0]["dst"][0]["lr2Style"]["blend"], 2);
    assert_eq!(dst[0]["dst"][1]["lr2Style"]["blend"], 1);
    assert_eq!(dst[0]["dst"][1]["time"], 500);
}

#[test]
fn destinations_keep_pending_sources_separate_by_kind() {
    let builder = process(&[
        "#IMAGE,atlas.png",
        "#SRC_IMAGE,0,0,0,0,10,10,1,1,0,0",
        "#SRC_NUMBER,0,0,0,0,110,10,11,1,0,0,101,0,4",
        "#DST_IMAGE,0,0,20,20,10,10,0,255,255,255,255,1",
        "#DST_NUMBER,0,0,30,20,10,10,0,255,255,255,255,1",
    ]);
    assert_eq!(builder.destinations[0]["id"], builder.images[0]["id"]);
    assert_eq!(builder.destinations[1]["id"], builder.values[0]["id"]);
}

#[test]
fn imageset_source_uses_the_image_destination_channel() {
    let builder = process(&[
        "#IMAGE,atlas.png",
        "#IMAGESET,0,0,0,0,10,10,1,1,0,0",
        "#SRC_IMAGESET,0,0,0,1,0",
        "#SRC_TEXT,0,0,10,1",
        "#DST_IMAGE,0,0,20,20,10,10,0,255,255,255,255,1",
    ]);
    assert_eq!(builder.destinations[0]["id"], builder.imagesets[0]["id"]);
}

#[test]
fn line_and_judge_destinations_do_not_become_image_fallbacks() {
    let builder = process(&[
        "#IMAGE,atlas.png",
        "#SRC_LINE,0,0,0,0,1,1,1,1,0,0",
        "#DST_LINE,0,0,20,20,10,1,0,255,255,255,255,1",
        "#SRC_NOWJUDGE_1P,0,0,0,0,10,10,1,1,0,0",
        "#DST_NOWJUDGE_1P,0,0,20,20,10,10,0,255,255,255,255,1",
        "#IF,154",
        "#SRC_IMAGE,0,0,30,0,10,10,1,1,0,0",
        "#ENDIF",
        "#DST_IMAGE,0,0,20,20,10,10,0,255,255,255,255,1",
    ]);
    assert!(
        builder.destinations.iter().all(|d| !d["id"].as_str().unwrap().starts_with("lr2-line"))
    );
    assert!(
        builder
            .destinations
            .iter()
            .all(|d| !d["id"].as_str().unwrap().starts_with("lr2-judge-image"))
    );
    assert_eq!(builder.destinations.last().unwrap()["id"], builder.images.last().unwrap()["id"]);
}

#[test]
fn conditional_source_replaces_the_default_and_earlier_alternatives() {
    let builder = process(&[
        "#IMAGE,atlas.png",
        "#SRC_IMAGE,0,0,0,0,10,10,1,1,0,0",
        "#IF,154",
        "#SRC_IMAGE,0,0,10,0,10,10,1,1,0,0",
        "#ENDIF",
        "#IF,33,241",
        "#SRC_IMAGE,0,0,20,0,10,10,1,1,0,0",
        "#ENDIF",
        "#DST_IMAGE,0,0,20,20,10,10,0,255,255,255,255,1",
    ]);
    assert_eq!(
        builder.destinations[0]["lr2Not"],
        json!([{"op":[154],"lr2Not":[]}, {"op":[33,241],"lr2Not":[]}])
    );
    assert_eq!(builder.destinations[1]["lr2Not"], json!([{"op":[33,241],"lr2Not":[]}]));
    assert_eq!(builder.destinations[2]["lr2Not"], json!([]));
}

#[test]
fn compound_runtime_else_and_its_source_replacement_are_preserved() {
    let builder = process(&[
        "#IMAGE,atlas.png",
        "#IF,33,154",
        "#SRC_IMAGE,0,0,0,0,10,10,1,1,0,0",
        "#ELSE",
        "#SRC_IMAGE,0,0,10,0,10,10,1,1,0,0",
        "#ENDIF",
        "#DST_IMAGE,0,0,20,20,10,10,0,255,255,255,255,1",
    ]);
    assert_eq!(builder.destinations.len(), 2);
    assert_eq!(builder.destinations[1]["lr2Not"], json!([{"op":[33,154],"lr2Not":[]}]));
    assert_eq!(
        builder.destinations[0]["lr2Not"][0]["lr2Not"],
        json!([{"op":[33,154],"lr2Not":[]}])
    );
}

#[test]
fn invalid_number_source_does_not_retarget_an_image_destination() {
    let builder = process(&[
        "#IMAGE,atlas.png",
        "#SRC_IMAGE,0,0,0,0,10,10,1,1,0,0",
        "#SRC_NUMBER,0,9,0,0,110,10,11,1,0,0,101,0,4",
        "#DST_NUMBER,0,0,30,20,10,10,0,255,255,255,255,1",
        "#DST_IMAGE,0,0,20,20,10,10,0,255,255,255,255,1",
    ]);
    assert_eq!(builder.destinations.len(), 1);
    assert_eq!(builder.destinations[0]["id"], builder.images[0]["id"]);
}

#[test]
fn play_include_selects_one_autoplay_layout_and_records_its_dependency() {
    let root = unique_test_dir("bmz-lr2-play-include-mode");
    fs::create_dir_all(&root).unwrap();
    let path = root.join("play.lr2skin");
    fs::write(&path,"#INFORMATION,0,test,test\n#CUSTOMOPTION,Side,900,Left,Right\n#IF,900,32\n#INCLUDE,normal.csv\n#ENDIF\n#IF,900,33\n#INCLUDE,auto.csv\n#ENDIF\n").unwrap();
    for (name, x) in [("normal", 10), ("auto", 90)] {
        fs::write(root.join(format!("{name}.csv")),format!("#IMAGE,{name}.png\n#IF,900\n#SRC_NUMBER,0,0,0,0,110,10,11,1,0,0,100,0,4\n#DST_NUMBER,0,0,{x},20,10,10,0,255,255,255,255,1\n#ENDIF\n")).unwrap();
    }
    for (autoplay, expected) in [(false, 10), (true, 90)] {
        let loaded = load_lr2_csv_skin_value_with_runtime_options(
            &path,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &BTreeMap::from([(32, !autoplay), (33, autoplay)]),
        )
        .unwrap();
        assert_eq!(loaded.value["source"].as_array().unwrap().len(), 1);
        assert_eq!(loaded.value["value"].as_array().unwrap().len(), 1);
        assert_eq!(loaded.value["destination"][0]["dst"][0]["x"], json!(expected));
        assert_eq!(loaded.dependencies.option_values[&32], !autoplay);
        assert_eq!(loaded.dependencies.option_values[&33], autoplay);
        let unused =
            root.join(if autoplay { "normal.csv" } else { "auto.csv" }).canonicalize().unwrap();
        assert!(!loaded.dependencies.loaded_files.contains_key(&unused));
    }
}

#[test]
fn lr2_conditions_preserve_extended_ids_and_reject_unrepresentable_ids() {
    let mut processor = Processor::new(HashMap::from([(0, true), (900, false), (1908, true)]));
    for (token, expected) in [
        ("!900", true),
        ("-900", true),
        ("1908", true),
        ("!1908", false),
        ("-2147483648", false),
        ("2147483648", false),
    ] {
        let line = parse_csv_line(&format!("#IF,{token}")).unwrap();
        assert_eq!(processor.eval_if(&line).matches, expected, "{token}");
    }
}

#[test]
fn play_chart_mode_override_and_nonzero_setoption_apply_to_canvas_and_images() {
    let root = unique_test_dir("bmz-lr2-play-mode-branches");
    fs::create_dir_all(&root).unwrap();
    let path = root.join("battle.lr2skin");
    fs::write(
        &path,
        "#INFORMATION,13,test,test\n#CUSTOMOPTION,Layout,900,Small,Large\n\
         #SETOPTION,950,0\n#IF,161,!160,901\n#SETOPTION,950,-1\n#ENDIF\n\
         #IF,950\n#IMAGE,large.png\n#SRC_IMAGE,0,0,0,0,1280,720,1,1,0,0\n\
         #DST_IMAGE,0,0,0,0,1280,720,0,255,255,255,255,1\n\
         #ELSE\n#IMAGE,small.png\n#SRC_IMAGE,0,0,0,0,640,480,1,1,0,0\n\
         #DST_IMAGE,0,0,0,0,640,480,0,255,255,255,255,1\n#ENDIF\n",
    )
    .unwrap();
    for (runtime, expected, width) in [
        (BTreeMap::new(), "large.png", 1280),
        (BTreeMap::from([(160, true), (161, false)]), "small.png", 640),
    ] {
        let loaded = load_lr2_csv_skin_value_with_runtime_options(
            &path,
            &BTreeMap::from([("Layout".into(), "Large".into())]),
            &BTreeMap::new(),
            &runtime,
        )
        .unwrap();
        assert_eq!(loaded.value["source"][0]["path"], expected);
        assert_eq!(loaded.value["w"], width);
        assert_eq!(loaded.value["destination"][0]["dst"][0]["w"], width);
        assert!(!loaded.dependencies.option_values.contains_key(&950));
    }
}

#[test]
fn result_fixed_conditions_keep_conditional_image_indices_stable() {
    let root = unique_test_dir("bmz-lr2-result-fixed-images");
    fs::create_dir_all(&root).unwrap();
    let path = root.join("result.lr2skin");
    fs::write(&path, "#INFORMATION,7,test,test\n#IMAGE,frame.png\n#IF,290\n#ELSEIF,182,43\n#SETOPTION,978,1\n#ENDIF\n#IF,978\n#IMAGE,yellow.png\n#ELSE\n#IMAGE,red.png\n#ENDIF\n#IMAGE,rank.png\n").unwrap();
    for (gauge, expected) in
        [(None, "red.png"), (Some(true), "yellow.png"), (Some(false), "red.png")]
    {
        let mut runtime = BTreeMap::from([(182, true), (290, false)]);
        if let Some(enabled) = gauge {
            runtime.insert(43, enabled);
        }
        let loaded = load_lr2_csv_skin_value_with_runtime_options(
            &path,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &runtime,
        )
        .unwrap();
        assert_eq!(loaded.value["source"].as_array().unwrap().len(), 3);
        assert_eq!(loaded.value["source"][1]["path"], expected);
        assert_eq!(loaded.value["source"][2]["path"], "rank.png");
        assert_eq!(loaded.dependencies.option_values[&43], gauge.unwrap_or(false));
    }
}

#[test]
fn random_include_reuses_the_choice_for_canvas_and_conversion() {
    let root = unique_test_dir("bmz-lr2-random-include");
    fs::create_dir_all(root.join("motions")).unwrap();
    let path = root.join("play.lr2skin");
    fs::write(&path,"#INFORMATION,0,test,test\n#IMAGE,atlas.png\n#SETOPTION,930,1\n#IF,930\n#INCLUDE,motions/TYPE-*.csv\n#ENDIF\n").unwrap();
    for (name, w, h) in [("TYPE-1.csv", 640, 480), ("TYPE-2.CSV", 1280, 720)] {
        fs::write(root.join("motions").join(name),format!("#SRC_IMAGE,0,0,0,0,{w},{h},1,1,0,0\n#DST_IMAGE,0,0,0,0,{w},{h},0,255,255,255,255,1\n")).unwrap();
    }
    let loaded = load_lr2_csv_skin_value(&path, &BTreeMap::new(), &BTreeMap::new()).unwrap();
    assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
    assert!(loaded.dependencies.opaque);
    assert_eq!(loaded.value["w"], loaded.value["destination"][0]["dst"][0]["w"]);
    assert_eq!(loaded.value["h"], loaded.value["destination"][0]["dst"][0]["h"]);
    assert_eq!(
        loaded.dependencies.loaded_files.len(),
        1,
        "only the selected include; the entry is in the cache key"
    );
    assert!(
        !loaded.dependencies.option_values.contains_key(&930),
        "SETOPTION is a file dependency, not a user option"
    );
}

#[test]
fn custom_include_selection_is_fixed_and_missing_glob_reports_its_command() {
    let root = unique_test_dir("bmz-lr2-custom-include");
    fs::create_dir_all(root.join("preset")).unwrap();
    let path = root.join("play.lr2skin");
    fs::write(root.join("preset/A.csv"), "#IMAGE,A.png\n").unwrap();
    fs::write(root.join("preset/B.csv"), "#IMAGE,B.png\n").unwrap();
    let files = BTreeMap::from([("PRESET".to_string(), "preset/B.csv".to_string())]);
    for resolution in ["", "#RESOLUTION,0\n"] {
        fs::write(&path, format!("#INFORMATION,0,test,test\n{resolution}#CUSTOMFILE,PRESET,preset/*.csv,A\n#INCLUDE,preset/*.csv\n#INCLUDE,missing-*.csv\n#INCLUDE,missing-dir/part-*.csv\n")).unwrap();
        let loaded = load_lr2_csv_skin_value(&path, &BTreeMap::new(), &files).unwrap();
        assert_eq!(loaded.value["source"][0]["path"], "B.png");
        assert!(!loaded.dependencies.opaque);
        assert_eq!(loaded.warnings.len(), 2);
        assert!(
            loaded.warnings.iter().all(|warning| warning.message.contains("play.lr2skin: command"))
        );
        assert!(loaded.warnings[0].message.contains("missing-*.csv"));
        assert!(loaded.warnings[1].message.contains("part-*.csv"));
    }
}

#[cfg(unix)]
#[test]
fn unmatched_glob_cannot_read_a_literal_star_link_outside_the_root() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("skin");
    fs::create_dir(&root).unwrap();
    let outside = temp.path().join("private.csv");
    fs::write(&outside, "#IMAGE,private.png\n").unwrap();
    let pattern = root.join("part-*.csv");
    std::os::unix::fs::symlink(&outside, &pattern).unwrap();
    let entry = root.join("play.lr2skin");
    for resolution in ["", "#RESOLUTION,0\n"] {
        fs::write(&entry, format!("#INFORMATION,0,test,test\n{resolution}#INCLUDE,part-*.csv\n"))
            .unwrap();
        let loaded = load_lr2_csv_skin_value(&entry, &BTreeMap::new(), &BTreeMap::new()).unwrap();
        assert_eq!(loaded.warnings.len(), 1);
        assert!(loaded.warnings[0].message.contains("part-*.csv"));
        assert!(loaded.dependencies.loaded_files.is_empty());
    }
    // A validated match may itself have a literal star in its filename.
    fs::remove_file(&pattern).unwrap();
    fs::write(&pattern, "#IMAGE,public.png\n").unwrap();
    let loaded = load_lr2_csv_skin_value(&entry, &BTreeMap::new(), &BTreeMap::new()).unwrap();
    assert!(loaded.warnings.is_empty());
    assert_eq!(loaded.value["source"][0]["path"], "public.png");
}

#[test]
fn resource_case_lr2_recognizes_theme_above_a_custom_scene() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["Theme/Play", "Theme/Font", "Theme/Other"] {
        fs::create_dir_all(dir.path().join(name)).unwrap();
    }
    let context = crate::SkinPathContext::for_directory(dir.path()).unwrap();
    let theme = context.entry_dir().join("Theme");
    assert_eq!(infer_skin_root(&theme.join("Other/play.lr2skin"), &context), theme);
}

#[test]
fn resource_case_lr2_includes_and_saved_customfile() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("Parts/Set")).unwrap();
    fs::write(root.join("Parts/Set/A.CSV"), "#IMAGE,wrong.png\n").unwrap();
    fs::write(root.join("Parts/Set/B.CsV"), "#IMAGE,Choice.png\n").unwrap();
    fs::write(root.join("Parts/Header.CSV"), "#IMAGE,Header.png\n").unwrap();
    let path = root.join("main.LR2Skin");
    fs::write(&path, "#INFORMATION,0,test,test\n#CUSTOMFILE,Style,parts/set/*.csv,A\n#INCLUDE,parts/header.csv\n#INCLUDE,PARTS/Set/*.CSV\n").unwrap();
    let files = BTreeMap::from([("Style".into(), "Parts/SET/b.csv".into())]);
    let loaded = load_lr2_csv_skin_value(&path, &BTreeMap::new(), &files).unwrap();
    assert_eq!(loaded.value["source"][0]["path"], "Header.png");
    assert_eq!(loaded.value["source"][1]["path"], "Choice.png");
}
