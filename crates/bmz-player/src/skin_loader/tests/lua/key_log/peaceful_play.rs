use super::*;

// Independently check the callbacks handed to the engine by the 0.9.0 package.
// The older tracker-based release is covered by the renderer expression tests.
#[test]
fn peaceful_play_native_key_log_respects_the_configured_column_when_available() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/skins/PeacefulPlay");
    if !fs::read_to_string(dir.join("play9main.lua"))
        .is_ok_and(|s| s.contains("main_state.key_log_rate"))
    {
        return;
    }
    let callback = |expr: &str, prefix: &str| -> usize {
        expr.strip_prefix(prefix)
            .unwrap_or_else(|| panic!("expected {prefix}, got {expr}"))
            .parse()
            .unwrap()
    };
    for (file, mode, column) in
        [("play9.luaskin", KeyMode::K9, 1), ("play7_9lane.luaskin", KeyMode::K7, 3)]
    {
        let mut options = BTreeMap::from([
            ("ノーツ色 Note Color".into(), "JUDGE".into()),
            ("(COUNT GRAPH) COOLを数に含めない Exclude COOL from Count".into(), "OFF".into()),
        ]);
        if mode == KeyMode::K7 {
            options.insert("割り当て assign".into(), "SC1 KEY3-9".into());
        }
        let loaded = bmz_skin::load_lua_skin_with_runtime_state(
            &dir.join(file),
            &options,
            &BTreeMap::new(),
            &LuaLoadRuntimeState::default(),
        )
        .unwrap();
        assert!(loaded.warnings.is_empty(), "{file}: {:?}", loaded.warnings);
        let doc = loaded.document;
        let great = doc
            .graph
            .iter()
            .find(|g| g.id == format!("keylogger-graph-judge-{column}-great"))
            .unwrap();
        let rate = callback(&great.value_expr, "bmz:lua_value_callback:");
        let timers: Vec<_> = doc
            .all_destinations(&doc.enabled_options())
            .into_iter()
            .filter(|dst| dst.id == format!("keylogger-note-judge-{column}-great"))
            .map(|dst| callback(&dst.timer_expr, "bmz:lua_timer_callback:"))
            .collect();
        assert!(timers.len() >= 16, "{file}: {timers:?}");
        let mut context = SkinContext::from_manifest_and_document(
            bmz_render::skin::default_skin_manifest(),
            doc,
            [],
        );
        let adapter = Arc::new(LuaSkinDrawRuntimeAdapter::new(loaded.lua_runtime.unwrap()));
        context.set_lua_draw_runtime(Some(adapter.clone()));
        let mut runtime_timers = DynamicTimerRuntime::default();
        let scene = AppSceneSnapshot::Play(bmz_render::snapshot::RenderSnapshot {
            skin_attempt: bmz_render::snapshot::SkinAttemptState::resolved(
                bmz_core::key_mode::PlayKeyModes::from_import(mode),
            ),
            time: TimeUs(100_000),
            play_elapsed_time: TimeUs(5_100_000),
            duration: TimeUs(20_000_000),
            resources_loaded: true,
            skin_events: vec![
                edge(
                    1,
                    Lane::Key1,
                    InputKind::Press,
                    1_000,
                    Some((Judge::PGreat, TimingSide::Fast)),
                ),
                edge(2, Lane::Key1, InputKind::Release, 9_000, None),
                edge(
                    3,
                    Lane::Key1,
                    InputKind::Press,
                    19_000,
                    Some((Judge::Great, TimingSide::Slow)),
                ),
            ],
            ..Default::default()
        });
        for _ in 0..2 {
            context.begin_frame();
            let _ = DrawPlan::from_scene_with_skin(&scene, &context, &mut runtime_timers);
            let mut state = SkinDrawState {
                skin_attempt: bmz_render::snapshot::SkinAttemptState::resolved(
                    bmz_core::key_mode::PlayKeyModes::from_import(mode),
                ),
                play_screen: true,
                play_timer_ms: Some(100),
                elapsed_ms: 5100,
                ..Default::default()
            };
            runtime_timers.advance(context.document().unwrap(), &mut state, 5100);
            assert_eq!(state.key_log.as_ref().unwrap().log.total(), 2);
            let provider = RenderLuaMainState {
                state: &state,
                enabled_options: &[],
                text_values: &BTreeMap::new(),
                chart_text_read: &AtomicBool::new(false),
            };
            let mut guard = adapter.runtime.lock().unwrap();
            let runtime = guard.as_mut().unwrap();
            assert_eq!(runtime.evaluate_number(rate, &provider), Some(0.5), "{file}");
            assert_eq!(runtime.evaluate_timer(timers[0], &provider), Some(5_001_000), "{file}");
            assert_eq!(runtime.evaluate_timer(timers[1], &provider), Some(5_019_000), "{file}");
            assert_eq!(runtime.evaluate_timer(timers[2], &provider), None, "{file}");
            assert_eq!(runtime.failure_log_count(), 0, "{file}");
        }
    }
}
