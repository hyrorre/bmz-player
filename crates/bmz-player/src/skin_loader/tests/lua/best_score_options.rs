use super::*;

#[test]
fn play_audio_saved_records_and_profile_mixer_reach_practice_draw_callbacks() {
    let root = unique_test_dir("bmz-play-records");
    fs::create_dir_all(&root).unwrap();
    let path = root.join("skin.luaskin");
    fs::write(
        &path,
        r#"
        local s = require("main_state")
        local best = s.clear_best
        return {type=0, w=1280,h=720,
            text={{id='status',size=20,value=function()
                assert(s.set_effect_enabled(1, true))
                return string.format('%d:%d:%d:%d:%d:%d:%s', best(), s.minbp_best(),
                    s.maxcombo_best(), s.playcount(), s.clearcount(), s.equalizer_gain(0),
                    tostring(s.effect_supported()))
            end}},
            destination={{id='status',dst={{x=0,y=0,w=640,h=20}}}}}
    "#,
    )
    .unwrap();
    let loaded = bmz_skin::load_lua_skin_with_runtime_state(
        &path,
        &BTreeMap::new(),
        &BTreeMap::new(),
        &LuaLoadRuntimeState::default(),
    )
    .unwrap();
    let mut context = SkinContext::from_manifest_and_document(
        bmz_render::skin::default_skin_manifest(),
        loaded.document,
        [],
    );
    context.set_lua_draw_runtime(Some(Arc::new(LuaSkinDrawRuntimeAdapter::new(
        loaded.lua_runtime.unwrap(),
    ))));
    let mut snapshot = bmz_render::snapshot::RenderSnapshot {
        practice_mode: true,
        resources_loaded: true,
        ..Default::default()
    };
    snapshot.skin_attempt.chart_records = bmz_skin::SkinChartRecords {
        clear: 7,
        min_bp: Some(0),
        max_combo: Some(678),
        play_count: 12,
        clear_count: 4,
    };
    snapshot.skin_input.mixer.gains[0] = -3;
    snapshot.skin_input.mixer_supported = true;
    context.begin_frame();
    let plan = DrawPlan::from_scene_with_skin(
        &AppSceneSnapshot::Play(snapshot),
        &context,
        &mut DynamicTimerRuntime::default(),
    );
    assert!(
        plan.commands
            .iter()
            .any(|c| matches!(c, DrawCommand::Text { text, .. } if text == "7:0:678:12:4:-3:true"))
    );
    assert!(matches!(
        context.take_lua_effects().as_slice(),
        [bmz_render::skin::SkinLuaEffect::Mixer(bmz_render::skin::mixer::MixerEdit::Enabled(
            1, true
        ))]
    ));
    assert!(context.take_lua_effects().is_empty());
}

#[test]
fn best_score_options_lua_auto_and_compat_follow_snapshot_changes() {
    let root = unique_test_dir("bmz-best-score-options");
    fs::create_dir_all(&root).unwrap();
    let path = root.join("skin.luaskin");
    fs::write(
        &path,
        r#"
        local state = require('main_state')
        return { type = 7, w = 1280, h = 720,
            text = {
                {id='label', size=24, value=function() return state.text(19201) end},
                {id='details', size=24, value=function()
                    return tostring(state.number(19201)) .. ':' ..
                        tostring(state.event_index(19202)) .. ':' .. state.text(19203)
                end},
                {id='random', size=24, constantText='RANDOM BADGE'}
            },
            destination = {
                {id='label', op={19200}, dst={{x=0,y=0,w=320,h=24}}},
                {id='details', draw=function() return state.option(19200) end,
                    dst={{x=0,y=30,w=320,h=24}}},
                {id='random', draw=function()
                    return state.option(19200) and state.number(19201) == 2
                end, dst={{x=0,y=60,w=320,h=24}}}
            }
        }
    "#,
    )
    .unwrap();
    for mode in [bmz_skin::LuaSkinRuntimeMode::Auto, bmz_skin::LuaSkinRuntimeMode::Compat] {
        let loaded = bmz_skin::load_lua_skin_with_runtime_state(
            &path,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &LuaLoadRuntimeState { runtime_mode: mode, ..Default::default() },
        )
        .unwrap();
        let mut context = SkinContext::from_manifest_and_document(
            bmz_render::skin::default_skin_manifest(),
            loaded.document,
            [],
        );
        context.set_lua_draw_runtime(loaded.lua_runtime.map(|runtime| {
            Arc::new(LuaSkinDrawRuntimeAdapter::new(runtime))
                as Arc<dyn bmz_render::skin::SkinLuaDrawRuntime>
        }));
        let graph = Arc::new(bmz_render::snapshot::ResultGraphSnapshot::default());
        for (options, expected) in [
            (None, vec![]),
            (Some((2, 1, 1)), vec!["RANDOM", "2:1:FLIP", "RANDOM BADGE"]),
            (Some((11, 10, 0)), vec!["MF-RANDOM", "11:10:OFF"]),
            (Some((0, 0, 0)), vec!["NORMAL", "0:0:OFF"]),
            (None, vec![]),
        ] {
            let state = SkinDrawState {
                skin_attempt: bmz_render::snapshot::SkinAttemptState {
                    best_score_options: options.map(|(arrange_1p, arrange_2p, double_option)| {
                        bmz_render::snapshot::SkinBestScoreOptions {
                            arrange_1p,
                            arrange_2p,
                            double_option,
                        }
                    }),
                    ..Default::default()
                },
                ..Default::default()
            };
            context.begin_frame();
            let texts = context
                .static_document_items_for_result_state_and_text(
                    &graph,
                    &state,
                    &SkinTextState::default(),
                )
                .into_iter()
                .filter_map(|item| match item {
                    SkinRenderItem::Text { text, .. } => Some(text),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(texts, expected, "{mode:?}: {options:?}");
        }
    }
}
