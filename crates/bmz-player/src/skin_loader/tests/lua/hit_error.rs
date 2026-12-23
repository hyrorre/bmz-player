use super::*;

#[test]
#[ignore = "requires an offscreen GPU"]
fn timing_effects_json_skin_shares_sheet_and_draws_outside_strip() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("play.json");
    image::save_buffer(
        dir.path().join("fx.png"),
        &[255, 0, 0, 255, 0, 255, 0, 255],
        2,
        1,
        image::ColorType::Rgba8,
    )
    .unwrap();
    fs::write(
        &path,
        r#"{
        "type":0,"w":320,"h":180,
        "source":[{"id":"src","path":"fx.png"}],
        "image":[{"id":"fx","src":"src","w":2,"h":1,"divx":2,"cycle":200}],
        "hiterrorvisualizer":[{"id":"test","width":301,"historyImage":"fx",
            "historyWidth":16,"historyHeight":20,"historyAnimation":"hold","drawDecay":0,
            "tickInterval":50,"tickLength":10,"tickWidth":4,"tickColor":"0000FFFF","tickLabels":true,
            "averageMethod":"ema","alpha":1,"averageLine":false,"markerImage":"fx",
            "markerWidth":16,"markerHeight":10,"markerGap":4,"markerPosition":"top"}],
        "destination":[{"id":"test","dst":[{"x":10,"y":80,"w":300,"h":20}]}]
    }"#,
    )
    .unwrap();
    let decoded = decode_beatoraja_skin_with_options(
        &path,
        SkinKind::Play,
        &BTreeMap::new(),
        &BTreeMap::new(),
    )
    .unwrap();
    let mut renderer = Renderer::default();
    renderer
        .attach_offscreen(bmz_render::renderer::SurfaceSize { width: 320, height: 180 })
        .unwrap();
    install_decoded_skin(&mut renderer, decoded, bmz_render::skin::default_skin_manifest())
        .unwrap();
    let mut frame = bmz_render::snapshot::RenderSnapshot {
        time: TimeUs(1_000_000),
        play_elapsed_time: TimeUs(1_000_000),
        resources_loaded: true,
        ready_elapsed_time: Some(TimeUs(1_000_000)),
        skin_attempt: bmz_render::snapshot::SkinAttemptState::resolved(
            bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7),
        ),
        duration: TimeUs(20_000_000),
        ..Default::default()
    };
    frame.hit_error_ring.index = 1;
    frame.hit_error_ring.sequence = 1;
    frame.hit_error_ring.values[1] = 30;
    frame.hit_error_ring.times_ms[1] = 700;
    renderer.render_scene(AppSceneSnapshot::Play(frame)).unwrap();
    let pixels = renderer.read_offscreen_rgba().unwrap();
    let pixel = |y: usize| &pixels[(y * 320 + 190) * 4..][..3];
    assert_eq!(pixel(71), [255, 0, 0], "static marker above strip");
    assert_eq!(pixel(90), [0, 255, 0], "last frame of hit animation");
    assert_eq!(&pixels[(90 * 320 + 210) * 4..][..3], [0, 0, 255], "50ms tick");
}

#[test]
#[ignore = "requires installed Play skins and an offscreen GPU"]
fn play_visualizers_follow_live_history_in_installed_skins() {
    let paths = test_app_paths();
    let mut renderer = Renderer::default();
    renderer.set_default_font_search_paths(vec![paths.resource_dir.join("fonts")]);
    renderer
        .attach_offscreen(bmz_render::renderer::SurfaceSize { width: 1920, height: 1080 })
        .unwrap();
    let output = std::env::var_os("BMZ_TIMING_PREVIEW_DIR").map(PathBuf::from);
    if let Some(dir) = &output {
        fs::create_dir_all(dir).unwrap();
    }
    let k24 = "タイミングビジュアライザーの表示";
    for (name, file, key, value, mode) in [
        ("kaleid", "Kaleid/play7.luaskin", "Judge History", "On", KeyMode::K7),
        (
            "simple",
            "simple-play/play7.luaskin",
            "タイミングビジュアライザーを表示する Timingvisualizer",
            "ON",
            KeyMode::K7,
        ),
        ("keyboard", "k24m-wide/play24k.luaskin", k24, "FRAME", KeyMode::K24),
        ("rotated", "k24m-wide/play24k.luaskin", k24, "JUDGELINE", KeyMode::K24),
        ("rmz", "Rmz-skin/play7main.luaskin", "Hiterror Visualizer", "On", KeyMode::K7),
    ] {
        let decoded = decode_beatoraja_skin_with_options(
            &paths.resource_dir.join("skins").join(file),
            SkinKind::Play,
            &BTreeMap::from([(key.into(), value.into())]),
            &BTreeMap::new(),
        )
        .unwrap_or_else(|e| panic!("{name}: {e:#}"));
        if name == "rmz" {
            assert!(!decoded.document.hiterror_visualizer.is_empty());
        } else {
            assert!(!decoded.document.timingvisualizer.is_empty(), "{name}");
        }
        install_decoded_skin(&mut renderer, decoded, SkinManifest::default()).unwrap();
        let now = TimeUs(12_000_000);
        let mut frame = bmz_render::snapshot::RenderSnapshot {
            time: now,
            play_elapsed_time: now,
            ready_elapsed_time: Some(now),
            resources_loaded: true,
            duration: TimeUs(120_000_000),
            skin_attempt: bmz_render::snapshot::SkinAttemptState::resolved(
                bmz_core::key_mode::PlayKeyModes::from_import(mode),
            ),
            now_bpm: 150.,
            total_notes: 1200,
            gauge: 78.,
            ..Default::default()
        };
        frame.play_note_graphs.judge = (0..120)
            .map(|i| bmz_render::snapshot::ResultJudgeGraphBucket {
                values: if i < 12 {
                    [0, 5 + i % 6, 3, 1, 0, 0]
                } else {
                    [4 + i % 9, 0, 0, 0, 0, 0]
                },
            })
            .collect();
        let render = |renderer: &mut Renderer, frame: &bmz_render::snapshot::RenderSnapshot| {
            renderer.render_scene(AppSceneSnapshot::Play(frame.clone())).unwrap();
            renderer.read_offscreen_rgba().unwrap()
        };
        let _ = render(&mut renderer, &frame);
        let before = render(&mut renderer, &frame);
        frame.hit_error_ring.index = 80;
        let history = &mut frame.hit_error_ring.values[..=frame.hit_error_ring.index];
        for (i, value) in history.iter_mut().enumerate().skip(1) {
            *value = ((i * 17 % 43) as i64 - 21) * if i % 7 == 0 { 4 } else { 1 };
        }
        let after = render(&mut renderer, &frame);
        if let Some(dir) = &output {
            image::save_buffer(
                dir.join(format!("{name}.png")),
                &after,
                1920,
                1080,
                image::ColorType::Rgba8,
            )
            .unwrap();
        }
        // Restrict the comparison to the HUD region. A video frame or
        // another animated object elsewhere is not evidence of a live graph.
        let (xs, ys) = match name {
            "kaleid" => (650..950, 404..440),
            "simple" => (30..600, 865..960),
            "keyboard" => (1076..1377, 221..250),
            "rotated" => (0..1920, 880..1050),
            "rmz" => (685..1091, 930..990),
            _ => unreachable!(),
        };
        let changed = before
            .as_chunks::<4>()
            .0
            .iter()
            .zip(after.as_chunks::<4>().0)
            .enumerate()
            .filter(|(i, (a, b))| a != b && xs.contains(&(i % 1920)) && ys.contains(&(i / 1920)))
            .count();
        eprintln!("{name}: {changed} pixels changed");
        assert!(changed > 10, "{name}: no visible judgement history");
    }
}

fn simple_play_hit_error() -> Option<DecodedSkin> {
    let skin_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../data/skins/simple-play-simple/system/play7.luaskin");
    if !skin_path.is_file() {
        return None;
    }
    let files = BTreeMap::from([(
        "ヒットエラービジュアライザ HitErrorVisualizer".into(),
        "default".into(),
    )]);
    let mut decoded = decode_beatoraja_skin_request(BeatorajaSkinDecodeRequest {
        pinned_sources: None,
        skin_path: &skin_path,
        kind: SkinKind::Play,
        options: &BTreeMap::new(),
        files: &files,
        runtime_state: &LuaLoadRuntimeState::default(),
        document_cache: None,
        source_cache: None,
        texture_cache: None,
        font_cache: None,
        installed_fonts: None,
        library_roots: &test_app_paths().skin_library_roots(),
    })
    .expect("decode unmodified Simple Play Simple with HitErrorVisualizer enabled");
    // Exercise the original visualizer through the real loader, independently
    // of unrelated images/fonts/notes in the external skin.
    decoded.document.destination.retain(|entry| {
        matches!(entry, DestinationListEntry::Single(destination) if destination.id == "hiterrorvisualizer")
    });
    assert_eq!(decoded.document.destination.len(), 1);
    assert_eq!(decoded.document.hiterror_visualizer.len(), 1);
    Some(decoded)
}

#[test]
fn simple_play_hit_error_fits_its_original_destination_when_available() {
    let Some(decoded) = simple_play_hit_error() else { return };
    let mut state = SkinDrawState::default();
    state.hit_error_ring[1] = 20;
    state.hit_error_ring_index = 1;
    DynamicTimerRuntime::default().advance(&decoded.document, &mut state, 0);
    let items = decoded.document.static_image_render_items(&HashMap::new(), &state);
    assert_eq!(items.len(), 3, "default hit, centre and EMA");
    for item in items {
        let SkinRenderItem::Rect { rect, .. } = item else { panic!("expected a line") };
        assert!(rect.x >= 126.0 / 1920.0 && rect.x + rect.width <= 598.0 / 1920.0 + 0.000001);
        assert!((rect.y - 888.0 / 1080.0).abs() < 0.000001);
        assert!((rect.height - 12.0 / 1080.0).abs() < 0.000001);
    }
}

#[test]
#[ignore = "requires installed Simple Play Simple assets and an offscreen GPU"]
fn simple_play_hit_error_gpu_changes_only_its_original_destination() {
    use bmz_render::renderer::SurfaceSize;

    let decoded = simple_play_hit_error().expect("Simple Play Simple assets are required");
    let mut renderer = Renderer::default();
    renderer.attach_offscreen(SurfaceSize { width: 1920, height: 1080 }).unwrap();
    set_decoded_skin_context(
        &mut renderer,
        SkinKind::Play,
        SkinManifest::default(),
        decoded.document,
        decoded.lua_runtime,
        Vec::new(),
        false,
    );
    let AppSceneSnapshot::Play(mut snapshot) = bmz_render::sample::sample_play_scene() else {
        panic!("expected Play sample")
    };
    snapshot.resources_loaded = true;
    snapshot.recent_judgements.clear();
    snapshot.hit_error_ring = Default::default();
    renderer.prepare_scene(AppSceneSnapshot::Play(snapshot.clone()));
    renderer.render_last_plan().unwrap();
    let before = renderer.read_offscreen_rgba().unwrap();
    snapshot.hit_error_ring.index = 1;
    snapshot.hit_error_ring.values[1] = 20;
    renderer.prepare_scene(AppSceneSnapshot::Play(snapshot));
    renderer.render_last_plan().unwrap();
    let after = renderer.read_offscreen_rgba().unwrap();
    let mut changed = 0;
    for (index, (before, after)) in
        before.as_chunks::<4>().0.iter().zip(after.as_chunks::<4>().0).enumerate()
    {
        if before != after {
            changed += 1;
            let (x, y) = (index % 1920, index / 1920);
            assert!((126..598).contains(&x) && (888..900).contains(&y), "changed {x},{y}");
        }
    }
    assert!(changed > 0, "a real hit and the updated EMA must change GPU pixels");
}
