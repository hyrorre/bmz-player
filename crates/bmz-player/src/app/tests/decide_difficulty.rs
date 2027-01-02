use super::*;

/// ModernChic picks the difficulty color at load and indexes it without a nil
/// check; mz-select builds its difficulty label from the level and table text.
/// Like those skins, the header pass (no `skin_config`) returns only a header.
const DECIDE_DIFFICULTY_SKIN: &str = r#"
if skin_config == nil then return {type=6, name='header'} end
local s = require('main_state')
local rgb
if s.option(151) then rgb = {6, 255, 0}
elseif s.option(152) then rgb = {18, 210, 215}
elseif s.option(153) then rgb = {255, 192, 0}
elseif s.option(154) then rgb = {255, 0, 0}
elseif s.option(155) then rgb = {148, 44, 150}
elseif s.option(150) then rgb = {195, 195, 195}
end
local label = s.number(96)
if s.option(150) then label = 'UNKNOWN' .. label .. ' ' .. s.text(1003)
elseif s.option(153) then label = 'HYPER' .. label .. ' ' .. s.text(1003)
end
if s.option(183) then label = label .. ' J' .. s.number(400) end
local duration = s.number(312)
if duration > 0 then label = label .. string.format(' | %d ms | %d', duration, s.number(313)) end
return {type=6, name=string.format('%d,%d,%d|%s', rgb[1], rgb[2], rgb[3], label)}
"#;

fn decide_snapshot(difficulty: &str, level: &str, table: &str) -> RenderSnapshot {
    RenderSnapshot {
        difficulty_name: difficulty.to_string(),
        play_level: level.to_string(),
        table_text_primary: "Table".to_string(),
        table_text_secondary: "Lv".to_string(),
        table_text_fallback: table.to_string(),
        ..RenderSnapshot::default()
    }
}

#[test]
fn decide_chart_load_state_matches_decide_rendering() {
    let frontend = lua_runtime_state_for_frontend("Player", None);
    assert!((150..=155).all(|option| !frontend.option_values.contains_key(&option)));
    for (label, expected) in [
        ("", 150),
        ("unknown", 150),
        ("6", 150),
        ("1", 151),
        ("BEGINNER", 151),
        ("normal", 152),
        ("Hyper", 153),
        ("3", 153),
        (" ANOTHER ", 154),
        ("insane", 155),
    ] {
        let mut state = lua_runtime_state_for_frontend("Player", None);
        apply_decide_chart_lua_load_state(&mut state, &decide_snapshot(label, "☆12", "★12"));
        for option in 150..=155 {
            assert_eq!(state.option_values.get(&option), Some(&(option == expected)), "{label:?}");
        }
        assert_eq!(state.number_values[&96], 12);
        assert_eq!(state.text_values[&1001], "Table");
        assert_eq!(state.text_values[&1002], "Lv");
        assert_eq!(state.text_values[&1003], "★12");
        assert_eq!(state.text_values[&2], "Player", "frontend values stay");
    }
}

/// Drives the same reload function as Decide scene entry and receives the
/// decoded document from the skin pipeline.
#[test]
fn decide_scene_entry_reload_passes_the_selected_chart_to_lua_skins() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("data/skins/test/decide.luaskin");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, DECIDE_DIFFICULTY_SKIN).unwrap();
    let paths = crate::paths::AppPaths::from_dirs(
        temp.path().join("resources"),
        temp.path().join("data"),
        temp.path().join("cache"),
        temp.path().join("logs"),
    );
    let skin = SkinConfig { decide: path.to_string_lossy().into_owned(), ..Default::default() };
    let mut pipeline = SkinPipelineRuntime::new();
    let decoded = pipeline.decode_rx.take().unwrap();
    let decide =
        |pipeline: &mut SkinPipelineRuntime, chart: Option<&RenderSnapshot>, rank: Option<i32>| {
            let chart_state = rank.map(|percent| {
                let state = PlaySkinChartState::default();
                state.finish(Ok(Arc::new(crate::screens::play_snapshot::PlaySkinChartFacts {
                    judge_rank: Some(percent),
                    ..Default::default()
                })));
                state
            });
            let (_, pending_decide, _) = reload_skin_textures(
                &paths,
                pipeline,
                SkinReloadRequest { decide: true, ..Default::default() },
                FrontendLuaLoadInputs {
                    rule_mode: Default::default(),
                    mixer: Default::default(),
                    mixer_supported: true,
                    player_name: "Player",
                    ir_name: None,
                    select_rival_name: Some("Alice"),
                    player_stats: &PlayerStatsSnapshot::default(),
                    display: Default::default(),
                    conversion_buttons: bmz_render::snapshot::SkinConversionButtons {
                        index: 1,
                        pattern: 5,
                        ..Default::default()
                    },
                },
                &skin,
                bmz_skin::LuaSkinRuntimeMode::Auto,
                false,
                None,
                chart,
                chart_state,
            );
            assert!(pending_decide);
            let request = pipeline.screen_request(SkinKind::Decide).unwrap();
            let result = decoded.recv_timeout(Duration::from_secs(30)).unwrap();
            assert_eq!(result.generation, request.generation);
            (request.runtime_state, result.result)
        };

    // Without a selected chart the load reads undefined difficulty (150), so the
    // color lookup that beatoraja never runs without a song does not index nil.
    let (state, result) = decide(&mut pipeline, None, None);
    assert_eq!(state.event_index_values[&355], 1);
    assert_eq!(state.event_index_values[&360], 5);
    assert_eq!(state.text_values[&1], "");
    assert_eq!(state.option_values.get(&150), Some(&true));
    assert!((151..=155).all(|option| state.option_values.get(&option) == Some(&false)));
    assert_eq!(result.unwrap().document.name, "195,195,195|UNKNOWN0 ");

    let hyper = RenderSnapshot {
        note_display_duration_ms: 472,
        skin_attempt: bmz_render::snapshot::SkinAttemptState {
            keys: bmz_render::snapshot::SkinKeyState::Planned(bmz_render::snapshot::SkinPlayKeys {
                seven_to_nine_type: 2,
                ..bmz_render::snapshot::SkinPlayKeys::new(
                    bmz_core::key_mode::PlayKeyModes::try_new(
                        bmz_core::key_mode::SourceKeyMode::new(KeyMode::K7),
                        bmz_core::key_mode::KeyTransformation::DoubleBattle { auto_scratch: true },
                    )
                    .unwrap(),
                )
            }),
            ..Default::default()
        },
        ..decide_snapshot("HYPER", "12", "★12")
    };
    let (state, result) = decide(&mut pipeline, Some(&hyper), None);
    // Play-only GHOST options must not leak into Decide.
    assert_ne!(state.option_values.get(&34), Some(&true));
    for (button, expected) in [(355, 2), (356, 1), (360, 0), (361, 2)] {
        assert_eq!(state.event_index_values[&button], expected, "button {button}");
        if matches!(button, 360 | 361) {
            assert_eq!(state.number_values[&button], expected, "number {button}");
        }
    }
    assert_eq!(state.option_values.get(&153), Some(&true));
    assert_eq!(result.unwrap().document.name, "255,192,0|HYPER12 ★12 | 472 ms | 283");

    // A different RANDOM branch from the scan must reach both Lua properties.
    let branched = RenderSnapshot { judge_rank: Some(75), ..hyper };
    let (_, result) = decide(&mut pipeline, Some(&branched), Some(100));
    assert_eq!(result.unwrap().document.name, "255,192,0|HYPER12 ★12 J100 | 472 ms | 283");

    let mut local = decide_snapshot("HYPER", "12", "★12");
    local.skin_attempt.session_mode_index = Some(5);
    local.opponent = Some(bmz_render::snapshot::OpponentRenderSnapshot::for_local_player(
        bmz_render::snapshot::LocalBattleSnapshot {
            guest: true,
            auto_scratch: true,
            ..Default::default()
        },
    ));
    let (state, result) = decide(&mut pipeline, Some(&local), None);
    assert_eq!(result.unwrap().document.name, "255,192,0|HYPER12 ★12");
    assert_ne!(state.option_values.get(&34), Some(&true));
    assert!(state.option_values[&20700] && state.option_values[&20703]);
    assert!(!state.option_values[&20730] && state.option_values[&20731]);
    for values in [&state.event_index_values, &state.number_values] {
        assert_eq!(values[&1970], 0);
        assert_eq!(values[&20702], 5);
    }

    // The difficulty is a document dependency, so a different chart reloads.
    let unknown = decide_snapshot("", "", "");
    let (state, result) = decide(&mut pipeline, Some(&unknown), None);
    assert_eq!(state.event_index_values[&355], 1);
    assert_eq!(state.event_index_values[&360], 5);
    assert_eq!(result.unwrap().document.name, "195,195,195|UNKNOWN0 ");
}

fn installed_decide(relative: &str) -> Option<(PathBuf, PathBuf)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/skins");
    let path = root.join(relative);
    if path.is_file() {
        Some((root, path))
    } else {
        eprintln!("SKIP missing {}", path.display());
        None
    }
}

fn load_installed_decide(
    root: &Path,
    path: &Path,
    state: &bmz_skin::LuaLoadRuntimeState,
) -> Result<bmz_skin::LoadedSkinDocument> {
    let context = bmz_skin::SkinPathContext::new(path, [root.to_path_buf()]).unwrap();
    bmz_skin::load_lua_skin_with_path_context(
        &context,
        &BTreeMap::new(),
        &BTreeMap::new(),
        state,
        &BTreeMap::new(),
    )
}

#[test]
fn installed_decide_skins_load_with_the_selected_chart_when_available() {
    let mut state = lua_runtime_state_for_frontend("Player", None);
    apply_decide_chart_lua_load_state(&mut state, &decide_snapshot("HYPER", "12", "★12"));
    if let Some((root, path)) = installed_decide("mz-select/decide/decide.luaskin") {
        let loaded = load_installed_decide(&root, &path, &state).unwrap();
        let label = loaded.document.text.iter().find(|text| text.id == "difficulty").unwrap();
        assert_eq!(label.constant_text, "HYPER12 ★12");
        eprintln!("mz-select decide label: {}", label.constant_text);
    }
    let mut no_chart = lua_runtime_state_for_frontend("Player", None);
    apply_decide_chart_lua_load_state(&mut no_chart, &RenderSnapshot::default());
    for skin in ["ModernChic", "ModernChicOld", "ModernChic471"] {
        let Some((root, path)) = installed_decide(&format!("{skin}/decide.luaskin")) else {
            continue;
        };
        let frontend = lua_runtime_state_for_frontend("Player", None);
        assert!(load_installed_decide(&root, &path, &frontend).is_err());
        load_installed_decide(&root, &path, &state).unwrap();
        load_installed_decide(&root, &path, &no_chart).unwrap();
        eprintln!("{skin} decide loads with the selected chart and without one");
    }
}
