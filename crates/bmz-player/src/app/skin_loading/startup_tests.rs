use super::*;
use crate::bootstrap::profile_tests::ProfileTestDir;
use crate::config::profile_config::SevenToNinePattern;

#[test]
fn select_lua_load_reads_only_the_selected_rival_name() {
    let stats = PlayerStatsSnapshot::default();
    for rival in [None, Some("Alice")] {
        let state = FrontendLuaLoadInputs {
            rule_mode: bmz_gameplay::rule::RuleMode::Dx,
            mixer: Default::default(),
            mixer_supported: true,
            player_name: "Player",
            ir_name: None,
            select_rival_name: rival,
            player_stats: &stats,
            display: Default::default(),
            conversion_buttons: Default::default(),
        }
        .select_lua_runtime_state(None);
        assert_eq!(state.text_values[&1], rival.unwrap_or_default());
        assert_eq!(state.text_values[&bmz_render::skin::STRING_PRIMARY_SCORING_RULE], "DX");
    }
}

#[test]
fn initial_select_is_queued_before_surface_and_not_installed_synchronously() {
    let data = ProfileTestDir::new();
    std::fs::create_dir_all(data.paths.data_dir.join("skins/test")).unwrap();
    let path = data.paths.data_dir.join("skins/test/initial-select.luaskin");
    std::fs::write(
        &path,
        r#"
        local ms = require('main_state')
        if skin_config then
            assert(ms.event_index(80) == 1 and ms.event_index(82) == 0)
            assert(ms.event_index(355) == 1 and ms.event_index(356) == 1)
            assert(ms.event_index(360) == 4)
        end
        return {type=5, name=ms.text(1)}
    "#,
    )
    .unwrap();
    let mut renderer = Renderer::default();
    let mut pipeline = SkinPipelineRuntime::new();
    let mut profile = ProfileConfig::new_default("test", "Player", 0);
    profile.skin.select = path.to_string_lossy().into_owned();
    profile.play.key_mode_conversion = KeyModeConversionConfig::SevenToNine;
    profile.play.seven_to_nine_pattern = SevenToNinePattern::try_from(4u8).unwrap();
    profile.play.double_mirror_auto_scratch = true;
    let result_settings = profile.skin.numeric.entry(SkinSlot::Result).or_default();
    result_settings.number.insert("Panel".into(), 17);
    let mut config = AppConfig::default();
    config.video.mode = WindowMode::BorderlessFullscreen;
    config.video.vsync_mode = crate::config::app_config::VsyncModeConfig::VsyncOff;
    profile.rival.entries.push(crate::bootstrap::profile_tests::local_rival("alice", "Alice"));
    profile.rival.active_rival = "alice".into();
    let (_, _, pending_select, pending_decide, pending_result) = load_initial_skin_textures(
        &mut renderer,
        &data.paths,
        &mut pipeline,
        0,
        &profile,
        &PlayerStatsSnapshot::default(),
        true,
        bmz_skin::LuaSkinRuntimeMode::default(),
        &config,
        Instant::now(),
    );
    assert!(pending_select);
    assert!(pending_decide && pending_result);
    assert!(pipeline.screen_request(SkinKind::Decide).is_some());
    assert!(pipeline.screen_request(SkinKind::Result).is_none());
    let result_state = &pipeline.initial_result_decode.as_ref().unwrap().runtime_state;
    assert_eq!(result_state.skin_numeric.number["Panel"], 17);
    assert_eq!(result_state.event_index_values[&82], 0);
    assert_eq!(result_state.event_index_values[&360], 4);
    assert!(renderer.select_skin_document().is_none());
    assert_eq!(pipeline.screen_request(SkinKind::Select).unwrap().path, path);
    loop {
        let result =
            pipeline.decode_rx.as_ref().unwrap().recv_timeout(Duration::from_secs(10)).unwrap();
        if result.kind == SkinKind::Select {
            assert_eq!(result.result.unwrap().document.name, "Alice");
            break;
        }
    }
    pipeline.bump_generation(SkinKind::Result);
    pipeline.start_initial_result_decode();
    assert!(pipeline.screen_request(SkinKind::Result).is_none());
    pipeline.shutdown_workers();
}

#[test]
fn frontend_reload_reuses_installed_fonts_after_cache_eviction_and_reloads_changes() {
    let data = ProfileTestDir::new();
    std::fs::create_dir_all(data.paths.data_dir.join("skins/test")).unwrap();
    let path = data.paths.data_dir.join("skins/test/decide.json");
    let font = data.paths.data_dir.join("skins/test/font.ttf");
    std::fs::write(&font, b"font payload").unwrap();
    std::fs::write(&path, r#"{"type":6,"font":[{"id":"shared","path":"font.ttf"}]}"#).unwrap();
    let skin = SkinConfig { decide: path.to_string_lossy().into_owned(), ..Default::default() };
    let mut pipeline = SkinPipelineRuntime::new();
    for attempt in 0..3 {
        if attempt == 1 {
            // The renderer still owns this font even after its CPU payload is evicted.
            *pipeline.font_cache.lock().unwrap() = Default::default();
        } else if attempt == 2 {
            std::fs::write(&font, b"changed font payload").unwrap();
        }
        let (_, pending_decide, _) = reload_skin_textures(
            &data.paths,
            &mut pipeline,
            SkinReloadRequest { decide: true, ..Default::default() },
            FrontendLuaLoadInputs {
                rule_mode: Default::default(),
                mixer: Default::default(),
                mixer_supported: true,
                player_name: "test",
                ir_name: None,
                select_rival_name: None,
                player_stats: &PlayerStatsSnapshot::default(),
                display: Default::default(),
                conversion_buttons: Default::default(),
            },
            &skin,
            bmz_skin::LuaSkinRuntimeMode::default(),
            false,
            None,
            None,
            None,
        );
        assert!(pending_decide);
        let decoded = pipeline
            .decode_rx
            .as_ref()
            .unwrap()
            .recv_timeout(Duration::from_secs(10))
            .unwrap()
            .result
            .unwrap();
        assert_eq!(decoded.stats.font_payload_skipped, usize::from(attempt == 1));
        let font = &decoded.fonts[0];
        assert_eq!(font.data.is_none(), attempt == 1);
        pipeline
            .installed_font_cache
            .insert(font.stored_id.clone(), font.cache_key.clone().unwrap());
    }
    pipeline.shutdown_workers();
}

#[test]
fn select_lua_load_reads_profile_player_stats_and_reloads_when_they_change() {
    let data = ProfileTestDir::new();
    let root = data.paths.resource_dir.join("skins/stats");
    std::fs::create_dir_all(&root).unwrap();
    // mz-select's player rank panel computes exp while loading.
    std::fs::write(
        root.join("select.luaskin"),
        r#"
local state = require("main_state")
local skin = { type = 5 }
if skin_config == nil then return skin end
local exp = state.number(33) * 2 + state.number(34)
skin.name = table.concat({
    exp, state.number(17), state.number(18), state.number(19),
    state.number(30), state.number(31), state.number(333),
}, ":")
return skin
"#,
    )
    .unwrap();
    let skin =
        SkinConfig { select: "resource:skins/stats/select.luaskin".into(), ..Default::default() };
    let mut pipeline = SkinPipelineRuntime::new();
    let mut load = |stats: &PlayerStatsSnapshot| {
        let (pending_select, _, _) = reload_skin_textures(
            &data.paths,
            &mut pipeline,
            SkinReloadRequest { select: true, ..Default::default() },
            FrontendLuaLoadInputs {
                rule_mode: Default::default(),
                mixer: Default::default(),
                mixer_supported: true,
                player_name: "test",
                ir_name: None,
                select_rival_name: None,
                player_stats: stats,
                display: Default::default(),
                conversion_buttons: Default::default(),
            },
            &skin,
            bmz_skin::LuaSkinRuntimeMode::default(),
            false,
            None,
            None,
            None,
        );
        assert!(pending_select);
        let result =
            pipeline.decode_rx.as_ref().unwrap().recv_timeout(Duration::from_secs(10)).unwrap();
        result.result.unwrap().document.name
    };
    let mut stats = PlayerStatsSnapshot {
        play_count: 12,
        clear_count: 7,
        playtime_seconds: 3 * 3_600 + 4 * 60 + 5,
        fast_pgreat: 600,
        slow_pgreat: 400,
        fast_great: 150,
        slow_great: 50,
        fast_good: 20,
        slow_bad: 5,
        fast_poor: 9,
        ..Default::default()
    };
    assert_eq!(load(&stats), "2200:3:4:5:12:7:1225");
    // Returning to Select after a play must not reuse the cached document.
    stats.slow_pgreat += 10;
    stats.play_count += 1;
    assert_eq!(load(&stats), "2220:3:4:5:13:7:1235");
    pipeline.shutdown_workers();
}

#[test]
fn mz_select_player_rank_panel_uses_profile_player_stats() {
    let skin_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../data/skins/mz-select/music_select.luaskin");
    if !skin_path.is_file() {
        return;
    }
    let data = ProfileTestDir::new();
    let mut skin =
        SkinConfig { select: skin_path.to_string_lossy().into_owned(), ..Default::default() };
    data.paths.approve_skin_path(&mut skin, &skin_path).unwrap();
    // exp = 1000 * 2 + 200 = 2200: rank 3 (500 + 1000 < 2200 < +1500), 700 / 1500 exp.
    let stats = PlayerStatsSnapshot {
        play_count: 12,
        clear_count: 7,
        playtime_seconds: 3 * 3_600 + 4 * 60,
        fast_pgreat: 1_000,
        fast_great: 200,
        ..Default::default()
    };
    let mut pipeline = SkinPipelineRuntime::new();
    let (pending_select, _, _) = reload_skin_textures(
        &data.paths,
        &mut pipeline,
        SkinReloadRequest { select: true, ..Default::default() },
        FrontendLuaLoadInputs {
            rule_mode: Default::default(),
            mixer: Default::default(),
            mixer_supported: true,
            player_name: "test",
            ir_name: None,
            select_rival_name: None,
            player_stats: &stats,
            display: Default::default(),
            conversion_buttons: Default::default(),
        },
        &skin,
        bmz_skin::LuaSkinRuntimeMode::default(),
        false,
        None,
        None,
        None,
    );
    assert!(pending_select);
    let document = pipeline
        .decode_rx
        .as_ref()
        .unwrap()
        .recv_timeout(Duration::from_secs(60))
        .unwrap()
        .result
        .unwrap()
        .document;
    pipeline.shutdown_workers();

    let text =
        |id: &str| document.text.iter().find(|text| text.id == id).unwrap().constant_text.clone();
    assert_eq!(text("default_playerrank2_profile_player_rank"), "3");
    assert_eq!(text("default_playerrank2_profile_play_cp"), "7 / 12");
    assert_eq!(text("default_playerrank2_profile_play_time"), "3:04:00");
    let graph_width = document
        .destination
        .iter()
        .find_map(|entry| match entry {
            DestinationListEntry::Single(destination)
                if destination.id == "default_playerrank2_graph" =>
            {
                destination.dst.first()
            }
            _ => None,
        })
        .and_then(|entry| match entry {
            SkinDstEntry::Frame(frame) => frame.w,
            _ => None,
        });
    assert_eq!(graph_width, Some(84));
}

/// ModernChic's rotations and play history read back on the next load what
/// an earlier load wrote; the pipeline keeps those files for the session.
#[test]
fn frontend_skin_loads_read_back_files_written_by_earlier_loads() {
    let data = ProfileTestDir::new();
    let root = data.paths.data_dir.join("skins/files");
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("decide.luaskin");
    std::fs::write(
        &path,
        r#"
        if skin_config == nil then return {type = 6, name = "header"} end
        local path = skin_config.get_path("count.txt")
        local f = io.open(path, "r")
        local count = f and tonumber(f:read("*l")) or 0
        if f then f:close() end
        io.open(path, "w"):write(count + 1):close()
        return {type = 6, name = tostring(count)}
        "#,
    )
    .unwrap();
    let skin = SkinConfig { decide: path.to_string_lossy().into_owned(), ..Default::default() };
    let mut pipeline = SkinPipelineRuntime::new();
    for expected in ["0", "1", "2"] {
        let (_, pending_decide, _) = reload_skin_textures(
            &data.paths,
            &mut pipeline,
            SkinReloadRequest { decide: true, ..Default::default() },
            FrontendLuaLoadInputs {
                rule_mode: Default::default(),
                mixer: Default::default(),
                mixer_supported: true,
                player_name: "test",
                ir_name: None,
                select_rival_name: None,
                player_stats: &PlayerStatsSnapshot::default(),
                display: Default::default(),
                conversion_buttons: Default::default(),
            },
            &skin,
            bmz_skin::LuaSkinRuntimeMode::default(),
            false,
            None,
            None,
            None,
        );
        assert!(pending_decide);
        let decoded = pipeline
            .decode_rx
            .as_ref()
            .unwrap()
            .recv_timeout(Duration::from_secs(10))
            .unwrap()
            .result
            .unwrap();
        assert_eq!(decoded.document.name, expected);
    }
    assert!(!root.join("count.txt").exists(), "nothing is written to disk");
    pipeline.shutdown_workers();
}
