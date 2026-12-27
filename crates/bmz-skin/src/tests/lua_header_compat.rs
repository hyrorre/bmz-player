use super::*;

#[test]
fn lua_header_labels_match_json_and_leave_runtime_selections_unchanged() {
    let dir = TestDir::created("bmz-labels");
    fs::create_dir(dir.join("indicator")).unwrap();
    fs::write(dir.join("indicator/b.png"), []).unwrap();
    let lua_path = dir.join("skin.luaskin");
    fs::write(&lua_path, r#"
        local header = {
            type=5,w=640,h=480,
            property={{name='judge_indicator',def='off',item={{name='off',op=984},{name='above',op=991}}}},
            filepath={{name='indicator',path='indicator/*.png'}},
            offset={{name='offset',id=101,x=true}},
            propertyLabels={judge_indicator={name={en='Judgment',['zh-HK']=' ',['zh-TW']='Judgment TW'},
                items={off={},above={en='Above',['zh-HK']='',['zh-TW']='Above TW'}}},empty={}},
            filepathLabels={indicator={name={en='Picture',['zh-HK']=' ',['zh-TW']='Picture TW'},
                items={['indicator/a.png']={en='Shared'},['indicator/b.png']={en='Shared',['zh-HK']='',['zh-TW']='Picture B TW'}}},empty={name={},items={}}},
            offsetLabels={offset={en='Position X',['zh-HK']=' ',['zh-TW']='Position TW'},empty={}}
        }
        if not skin_config then return header end
        assert(skin_config.option.judge_indicator == 991)
        assert(skin_config.get_path('indicator/*.png'):match('b%.png$'))
        assert(skin_config.offset.offset.x == 7)
        return {type=5,w=640,h=480,property=header.property,filepath=header.filepath,offset=header.offset}
    "#).unwrap();
    let json_doc: SkinDocument = serde_json::from_value(serde_json::json!({
        "propertyLabels": {"judge_indicator": {
            "name": {"en": "Judgment", "zh-HK": " ", "zh-TW": "Judgment TW"},
            "items": {"off": {}, "above": {"en": "Above", "zh-HK": "", "zh-TW": "Above TW"}}
        }, "empty": {}},
        "filepathLabels": {"indicator": {
            "name": {"en": "Picture", "zh-HK": " ", "zh-TW": "Picture TW"},
            "items": {"indicator/a.png": {"en": "Shared"}, "indicator/b.png": {
                "en": "Shared", "zh-HK": "", "zh-TW": "Picture B TW"
            }}
        }, "empty": {"name": {}, "items": {}}},
        "offsetLabels": {"offset": {"en": "Position X", "zh-HK": " ", "zh-TW": "Position TW"}, "empty": {}}
    })).unwrap();
    let lua_header = load_lua_skin_header_value(&lua_path).unwrap();
    let lua_doc: SkinDocument = serde_json::from_value(lua_header.value).unwrap();
    assert_eq!(lua_doc.property_labels, json_doc.property_labels);
    assert_eq!(lua_doc.filepath_labels, json_doc.filepath_labels);
    assert_eq!(lua_doc.offset_labels, json_doc.offset_labels);
    let loaded = load_lua_skin_with_runtime_state(
        &lua_path,
        &BTreeMap::from([("judge_indicator".into(), "above".into())]),
        &BTreeMap::from([("indicator".into(), "b.png".into())]),
        &LuaLoadRuntimeState {
            offset_values: BTreeMap::from([(
                "offset".into(),
                LuaSkinOffsetValue { x: 7, ..Default::default() },
            )]),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(loaded.document.property_labels, lua_doc.property_labels);
    assert_eq!(loaded.document.filepath_labels, lua_doc.filepath_labels);
    assert_eq!(loaded.document.offset_labels, lua_doc.offset_labels);
}

#[test]
fn luaj_escapes_in_skin_entries_and_file_loaders() {
    let root = TestDir::created("bmz-luaj-escapes");
    let entry = root.join("result.luaskin");
    fs::write(root.join("name.lua"), r#"return "\?""#).unwrap();
    fs::write(root.join("label.lua"), r#"return "\S""#).unwrap();
    fs::write(root.join("suffix.lua"), r#"return "\)""#).unwrap();
    fs::write(
        &entry,
        r#"
        local header = {type = 7, w = 640, h = 480, name = '\(' .. require('name')}
        header.name = header.name .. dofile('label.lua') .. loadfile('suffix.lua')()
        if skin_config then
            header.text = {{id = 'label', value = function() return header.name end}}
        end
        return header
        "#,
    )
    .unwrap();
    let header = load_lua_skin_header_value(&entry).unwrap();
    assert_eq!(header.value["name"], "(?S)");
    let mut loaded = load_lua_skin_with_runtime_state(
        &entry,
        &BTreeMap::new(),
        &BTreeMap::new(),
        &LuaLoadRuntimeState { runtime_mode: LuaSkinRuntimeMode::Compat, ..Default::default() },
    )
    .unwrap();
    assert_eq!(loaded.document.name, "(?S)");
    let runtime = loaded.lua_runtime.as_mut().unwrap();
    assert_eq!(runtime.callback_path(0), Some("$.text[1].value"));
    let state = TestLuaMainState::default();
    assert_eq!(runtime.evaluate_text(0, &state).as_deref(), Some("(?S)"));
}

#[test]
fn lua_header_properties_use_beatoraja_scalar_coercions() {
    let root = TestDir::created("bmz-lua-header-coercions");
    let entry = root.join("select.luaskin");
    fs::write(
        &entry,
        r#"
        local header = {type=5, property={
            {name='Direction', item={{name='Normal', op=920}, {name='Reverse', op='縦'}}},
            {name='Label', item={{name='Bottom', op=955}, {name='Top', op=956}}, def=955},
            {name='Numbers', item={{name='A', op='923.9'}, {name='B', op=-2.9},
                {name='C', op=false}, {name='D', op={}}, {name='E', op='0x20'}}},
        }, filepath={{name='Image', path='*.png', def=123}}}
        if skin_config then
            assert(skin_config.option.Direction == 920)
            assert(skin_config.option.Label == 955)
        end
        return header
        "#,
    )
    .unwrap();
    let header = load_lua_skin_header_value(&entry).unwrap();
    let header: SkinDocument = serde_json::from_value(header.value).unwrap();
    assert_eq!(header.property[0].item[1].op, 0);
    assert_eq!(header.property[1].def, "955");
    assert_eq!(header.filepath[0].def, "123");
    assert_eq!(
        header.property[2].item.iter().map(|item| item.op).collect::<Vec<_>>(),
        [923, -2, 0, 0, 32]
    );
    let loaded =
        load_lua_skin(&entry, SkinKind::Select, &BTreeMap::new(), &BTreeMap::new()).unwrap();
    assert_eq!(loaded.document.property, header.property);
}

#[test]
fn installed_social_skin_headers_decode_when_available() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/skins");
    for name in ["select", "result", "result_course"] {
        let entry = root.join(format!("SocialSkin/lua/{name}.luaskin"));
        if !entry.is_file() {
            continue;
        }
        let context = SkinPathContext::new(&entry, [root.clone()]).unwrap();
        let loaded = load_lua_skin_header_value_with_path_context(&context).unwrap();
        let document: SkinDocument = serde_json::from_value(loaded.value).unwrap();
        assert_eq!(
            document.skin_type,
            if name == "select" {
                5
            } else if name == "result" {
                7
            } else {
                15
            }
        );
    }
}
