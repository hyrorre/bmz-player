use super::*;
use crate::bootstrap::profile_tests::ProfileTestDir;
use bmz_render::skin::default_skin_manifest;

pub(super) fn select_upload(generation: u64, name: &str) -> PendingUploadResult {
    let now = Instant::now();
    let document = serde_json::from_value(serde_json::json!({
        "type": 5, "name": name, "w": 100, "h": 100,
        "text": [{ "id": "name", "constantText": name, "size": 12 }],
        "destination": [{ "id": "name", "dst": [{ "x": 0, "y": 0, "w": 100, "h": 12 }] }]
    }))
    .unwrap();
    PendingUploadResult {
        generation,
        path: "select.json".into(),
        kind: SkinKind::Select,
        queued_at: now,
        decode_started_at: now,
        decode_finished_at: now,
        upload_started_at: now,
        upload_finished_at: now,
        uploaded: Ok(UploadedSkin {
            load_dependencies: Default::default(),
            kind: SkinKind::Select,
            document,
            detail_menu_warning: None,
            lua_runtime: None,
            fonts: Vec::new(),
            prepared: Vec::new(),
            audio_assets: Vec::new(),
            decode_stats: Default::default(),
            upload_stats: Default::default(),
        }),
    }
}

#[test]
fn profile_select_skin_rejects_failure_stale_wrong_scene_and_missing_manifest() {
    let manifest = default_skin_manifest();
    let mut skin = select_upload(3, "new");
    assert!(validate_profile_select_skin(&skin, 3, Some(&manifest)).is_ok());
    assert!(validate_profile_select_skin(&skin, 4, Some(&manifest)).is_err());
    assert!(validate_profile_select_skin(&skin, 3, None).is_err());
    skin.uploaded.as_mut().unwrap().document.skin_type = 0;
    assert!(validate_profile_select_skin(&skin, 3, Some(&manifest)).is_err());
    skin.uploaded = Err(anyhow::anyhow!("decode failed"));
    let error = validate_profile_select_skin(&skin, 3, Some(&manifest)).unwrap_err();
    assert!(error.to_string().contains("decode failed"));
    assert!(error.to_string().contains("select.json"));
}

#[test]
fn screen_dimensions_profile_retry_replaces_only_the_waiting_skin_generation() {
    let data = ProfileTestDir::new();
    drop(data.boot());
    let action = ProfileManagerAction::Switch("default".into());
    let prepared = prepare_profile_action(&data.paths, &action).unwrap().unwrap();
    let mut change = PendingProfileChange::new(
        action,
        ProfileChangeStage::WaitingForSkin {
            prepared: Box::new(prepared),
            generation: 4,
            uploaded: Some(Box::new(select_upload(4, "old-size"))),
        },
    );
    change.replace_skin_generation(3, 5);
    assert!(matches!(
        &change.stage,
        ProfileChangeStage::WaitingForSkin { generation: 4, uploaded: Some(_), .. }
    ));
    change.replace_skin_generation(4, 5);
    assert!(matches!(
        &change.stage,
        ProfileChangeStage::WaitingForSkin { generation: 5, uploaded: None, .. }
    ));
    assert!(change.stage_uploaded_skin(select_upload(4, "stale")).is_some());
    assert!(change.stage_uploaded_skin(select_upload(5, "new-size")).is_none());
    let ProfileChangeStage::WaitingForSkin { prepared, uploaded: Some(uploaded), .. } =
        change.stage
    else {
        panic!("waiting profile must be retained")
    };
    assert_eq!(prepared.profile.config.id, "default");
    assert_eq!(uploaded.uploaded.unwrap().document.name, "new-size");
}

#[test]
fn profile_select_skin_preparation_uses_target_settings_and_fresh_lua() {
    let data = ProfileTestDir::new();
    let root = data.paths.resource_dir.join("skins/test");
    std::fs::create_dir_all(root.join("parts")).unwrap();
    for name in ["one", "two"] {
        std::fs::write(root.join(format!("parts/{name}.txt")), name).unwrap();
    }
    std::fs::write(root.join("select.luaskin"), r#"
local state = require("main_state")
local skin = {
    type = 5,
    property = {{ name = "Theme", item = {{ name = "One", op = 900 }, { name = "Two", op = 901 }} }},
    filepath = {{ name = "Parts", path = "parts/*.txt" }},
    offset = {{ name = "Panel", id = 42, x = true }},
    number = {{ name = "Panel", min = 1, max = 20, def = 5 }},
}
if skin_config == nil then return skin end
skin.input = skin_config.number.Panel
skin.fadeout = state.event_index(356)
skin.name = state.text(2) .. ":" .. skin_config.option.Theme .. ":" .. skin_config.offset.Panel.x
skin.text = {{ id = "file", constantText = skin_config.get_path("parts/*.txt") }}
skin.name = skin.name .. ":" .. state.text(1)
    .. ":" .. tostring(state.effect_supported()) .. ":" .. state.equalizer_gain(0)
local count = 0
skin.text[2] = { id = "count", value = function() count = count + 1; return tostring(count) end }
skin.destination = {{ id = "count", dst = {{ x = 0, y = 0, w = 100, h = 12 }} }}
return skin
"#).unwrap();
    let mut pipeline = SkinPipelineRuntime::new();
    let mut renderer = Renderer::default();
    for (index, player, theme, file) in [(0, "First", "One", "one"), (1, "Second", "Two", "two")] {
        let mut profile = ProfileConfig::new_default("test", player, 0);
        profile.audio_mix.mixer.gains[0] = index as i8;
        profile.rival.entries.push(crate::bootstrap::profile_tests::local_rival("alice", "Alice"));
        if index == 0 {
            profile.rival.active_rival = "alice".into();
        }
        profile.skin.select = "resource:skins/test/select.luaskin".into();
        profile.skin.select_options.insert("Theme".into(), theme.into());
        profile.skin.select_files.insert("Parts".into(), format!("parts/{file}.txt"));
        profile.play.double_mirror_auto_scratch = index == 0;
        if index == 0 {
            let settings = profile.skin.numeric.entry(SkinSlot::Select).or_default();
            settings.number.insert("Panel".into(), 17);
        }
        profile.skin.select_offsets.push(SkinOffsetConfig {
            id: 42,
            name: Some("Panel".into()),
            x: index * 10,
            ..Default::default()
        });
        let generation = queue_profile_select_skin(
            &data.paths,
            &profile,
            &mut pipeline,
            bmz_skin::LuaSkinRuntimeMode::Compat,
            &AppConfig::default(),
            &PlayerStatsSnapshot::default(),
            index == 0,
        )
        .unwrap();
        let result =
            pipeline.decode_rx.as_ref().unwrap().recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(result.generation, generation);
        let decoded = result.result.unwrap();
        let rival = if index == 0 { "Alice" } else { "" };
        assert_eq!(decoded.document.input, if index == 0 { 17 } else { 5 });
        assert_eq!(decoded.document.fadeout, if index == 0 { 1 } else { 0 });
        assert_eq!(
            decoded.document.name,
            format!("{player}:{}:{}:{rival}:{}:{index}", 900 + index, index * 10, index == 0)
        );
        assert!(decoded.document.text[0].constant_text.ends_with(&format!("{file}.txt")));
        assert!(decoded.lua_runtime.is_some());
        install_decoded_skin(&mut renderer, decoded, default_skin_manifest()).unwrap();
        // 同じLuaファイルを再使用してもclosureは前profileのカウンタを引き継がない。
        for count in [1, 2] {
            renderer.prepare_scene(AppSceneSnapshot::Select(SelectSnapshot::default()));
            assert!(renderer.last_plan().unwrap().commands.iter().any(|command| matches!(
                command, bmz_render::plan::DrawCommand::Text { text, .. } if text == &count.to_string()
            )));
        }
    }
}

#[test]
fn profile_select_skin_preparation_handles_default_missing_and_unsupported_paths() {
    let data = ProfileTestDir::new();
    let default_path = default_skin_document_path_from_paths(&data.paths, SkinKind::Select);
    std::fs::create_dir_all(default_path.parent().unwrap()).unwrap();
    std::fs::write(&default_path, r#"{"type":5,"name":"default"}"#).unwrap();
    let mut pipeline = SkinPipelineRuntime::new();
    let mut profile = ProfileConfig::new_default("test", "Test", 0);
    profile.skin.select.clear();
    queue_profile_select_skin(
        &data.paths,
        &profile,
        &mut pipeline,
        Default::default(),
        &AppConfig::default(),
        &PlayerStatsSnapshot::default(),
        false,
    )
    .unwrap();
    let result =
        pipeline.decode_rx.as_ref().unwrap().recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(result.path, default_path);
    assert_eq!(result.result.unwrap().document.name, "default");
    profile.skin.select = "resource:skins/missing.json".into();
    queue_profile_select_skin(
        &data.paths,
        &profile,
        &mut pipeline,
        Default::default(),
        &AppConfig::default(),
        &PlayerStatsSnapshot::default(),
        false,
    )
    .unwrap();
    assert!(
        pipeline
            .decode_rx
            .as_ref()
            .unwrap()
            .recv_timeout(Duration::from_secs(10))
            .unwrap()
            .result
            .is_err()
    );
    profile.skin.select = "resource:skins/unsupported.txt".into();
    assert!(
        queue_profile_select_skin(
            &data.paths,
            &profile,
            &mut pipeline,
            Default::default(),
            &AppConfig::default(),
            &PlayerStatsSnapshot::default(),
            false,
        )
        .is_err()
    );
}

#[test]
fn profile_activation_preserves_app_detail_option_for_switch_create_and_copy() {
    for enabled in [false, true] {
        let data = ProfileTestDir::new();
        let mut boot = data.boot();
        let default_path = default_skin_document_path_from_paths(&data.paths, SkinKind::Select);
        std::fs::create_dir_all(default_path.parent().unwrap()).unwrap();
        std::fs::write(
            &default_path,
            r#"{
            "type": 5, "name": "default", "bmzDetailOptions": 1,
            "bmzDetailOptionsNumbers": true
        }"#,
        )
        .unwrap();
        let custom_path = default_path.with_file_name("custom.luaskin");
        std::fs::write(&custom_path, r#"
local skin = {
    type = 5, bmzDetailOptions = 1, bmzDetailOptionsNumbers = true,
    property = {{ name = "Theme", item = {{ name = "One", op = 900 }, { name = "Two", op = 901 }} }},
}
if skin_config == nil then return skin end
skin.name = tostring(skin_config.option.Theme)
return skin
"#).unwrap();
        boot.profile_config.skin.select = custom_path.to_string_lossy().into_owned();
        boot.profile_config.skin.select_options = BTreeMap::from([
            ("Theme".into(), "Two".into()),
            // Even stale customization cannot override the application setting.
            ("bmz_detail_options".into(), if enabled { "0" } else { "1" }.into()),
        ]);
        save_profile_config(&boot.profile_paths.profile_toml, &boot.profile_config).unwrap();
        let mut app_config = AppConfig::default();
        app_config.select.experimental_detail_options = enabled;
        drop(boot);
        let mut pipeline = SkinPipelineRuntime::new();
        for action in [
            ProfileManagerAction::Switch("default".into()),
            ProfileManagerAction::Copy {
                source_id: "default".into(),
                id: "copy".into(),
                display_name: None,
                activate: true,
            },
            ProfileManagerAction::Create { id: "new".into(), display_name: None, activate: true },
        ] {
            let prepared = prepare_profile_action(&data.paths, &action).unwrap().unwrap();
            let profile = &prepared.profile.config;
            let original_options = profile.skin.select_options.clone();
            queue_profile_select_skin(
                &data.paths,
                profile,
                &mut pipeline,
                Default::default(),
                &app_config,
                &PlayerStatsSnapshot::default(),
                false,
            )
            .unwrap();
            let decoded = pipeline
                .decode_rx
                .as_ref()
                .unwrap()
                .recv_timeout(Duration::from_secs(10))
                .unwrap()
                .result
                .unwrap();
            assert_eq!(decoded.document.uses_detail_options(), enabled);
            assert_eq!(profile.skin.select_options, original_options);
            if !matches!(action, ProfileManagerAction::Create { .. }) {
                assert_eq!(
                    decoded.document.name, "901",
                    "preserve target profile's custom options"
                );
            }
            // The empty-path default fallback must receive the same reserved flag.
            let mut fallback = profile.clone();
            fallback.skin.select.clear();
            queue_profile_select_skin(
                &data.paths,
                &fallback,
                &mut pipeline,
                Default::default(),
                &app_config,
                &PlayerStatsSnapshot::default(),
                false,
            )
            .unwrap();
            let decoded = pipeline
                .decode_rx
                .as_ref()
                .unwrap()
                .recv_timeout(Duration::from_secs(10))
                .unwrap()
                .result
                .unwrap();
            assert_eq!(decoded.document.uses_detail_options(), enabled);
        }
    }
}

// WinitAppの実際のpoll/install経路を、window/GPU/audioなしで検証する。
// Windowsはテストスレッドからevent proxyを生成できる。他OSのmain-thread制約は持ち込まない。
#[cfg(target_os = "windows")]
#[test]
fn profile_switch_keeps_rendering_old_skin_until_commit_and_on_failure() {
    use winit::platform::windows::EventLoopBuilderExtWindows;
    let event_loop =
        EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
    let data = ProfileTestDir::new();
    let boot = data.boot();
    let (maintenance_tx, _) = tokio::sync::watch::channel(false);
    let mut app = WinitApp::new(
        boot,
        AppOptions { viewer_play: true, ..Default::default() },
        Instant::now(),
        None,
        None,
        Arc::new(AtomicBool::new(false)),
        event_loop.create_proxy(),
        LogBuffer::default(),
        maintenance_tx,
        None,
    )
    .unwrap();
    app.skin.default_skin_manifest = Some(default_skin_manifest());
    assert!(app.apply_uploaded_skin(select_upload(0, "old")));

    let assert_frame = |app: &mut WinitApp, profile: &str, skin: &str| {
        assert_eq!(app.boot.profile_config.id, profile);
        assert_eq!(app.renderer.select_skin_document().unwrap().name, skin);
        app.renderer.prepare_scene(AppSceneSnapshot::Select(SelectSnapshot::default()));
        let commands = &app.renderer.last_plan().unwrap().commands;
        assert!(commands.iter().any(|command| matches!(command,
            bmz_render::plan::DrawCommand::Text { text, .. } if text == skin)));
        assert!(!commands.iter().any(|command| matches!(command,
            bmz_render::plan::DrawCommand::Text { text, .. } if text == "SELECT")));
    };
    let begin = |app: &mut WinitApp, action: ProfileManagerAction| {
        let prepared = prepare_profile_action(&data.paths, &action).unwrap().unwrap();
        let generation = app.skin.skin_pipeline.bump_generation(SkinKind::Select);
        app.skin.skin_pipeline.set_pending(SkinKind::Select, true);
        app.jobs.profile_change = Some(PendingProfileChange::new(
            action,
            ProfileChangeStage::WaitingForSkin {
                prepared: Box::new(prepared),
                generation,
                uploaded: None,
            },
        ));
        generation
    };
    let generation = begin(
        &mut app,
        ProfileManagerAction::Create { id: "next".into(), display_name: None, activate: true },
    );
    for _ in 0..3 {
        app.poll_profile_change();
        assert!(app.jobs.profile_change.is_some());
        assert_frame(&mut app, "default", "old");
    }
    // 古い結果は保留中の切替も画面も上書きしない。
    let mut stale = select_upload(generation - 1, "stale");
    stale.uploaded.as_mut().unwrap().detail_menu_warning = Some("stale warning".into());
    assert!(!app.apply_uploaded_skin(stale));
    app.poll_profile_change();
    assert!(app.jobs.profile_change.is_some());
    let mut new = select_upload(generation, "new");
    new.uploaded.as_mut().unwrap().detail_menu_warning =
        Some("bmzDetailMenu.rows[0]: unknown field `categroies`".into());
    assert!(!app.apply_uploaded_skin(new));
    assert!(app.smoke.left_overlay_toast.is_none());
    assert_frame(&mut app, "default", "old");
    app.poll_profile_change();
    assert!(app.jobs.profile_change.is_none());
    let toast = app.smoke.left_overlay_toast.as_ref().unwrap();
    for text in ["旧Assist", "bmzDetailMenu.rows[0]", "categroies", "未定義"] {
        assert!(toast.message.contains(text), "{}", toast.message);
    }
    assert!(!toast.message.contains("unknown field"));
    assert_frame(&mut app, "next", "new");
    assert!(!app.select.select_scene_timer_armed);
    assert_eq!(
        crate::config::load::load_app_config(&data.paths.config_toml).unwrap().active_profile,
        "next"
    );

    let generation = begin(&mut app, ProfileManagerAction::Switch("default".into()));
    let mut failure = select_upload(generation, "failed");
    failure.uploaded = Err(anyhow::anyhow!("decode failed"));
    assert!(!app.apply_uploaded_skin(failure));
    app.poll_profile_change();
    assert!(app.jobs.profile_change.is_none());
    assert!(!app.skin.skin_pipeline.is_pending(SkinKind::Select));
    assert_frame(&mut app, "next", "new");

    let generation = begin(&mut app, ProfileManagerAction::Switch("default".into()));
    assert!(!app.apply_uploaded_skin(select_upload(generation, "unsaved")));
    app.boot.app_paths.config_toml = data.paths.data_dir.join("config-is-directory");
    std::fs::create_dir(&app.boot.app_paths.config_toml).unwrap();
    app.poll_profile_change();
    assert!(app.jobs.profile_change.is_none());
    assert_frame(&mut app, "next", "new");
    assert_eq!(
        crate::config::load::load_app_config(&data.paths.config_toml).unwrap().active_profile,
        "next"
    );
}
