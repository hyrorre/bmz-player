use super::*;
use crate::screens::play_session::{PlaySessionOptions, apply_placeholder_session_visuals};
use crate::select_options::{ResolvedTarget, TargetOption};
use bmz_render::snapshot::RenderSnapshot;

fn load_skin(path: &Path, source: &str, mode: bmz_skin::LuaSkinRuntimeMode) -> Renderer {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, source).unwrap();
    let decoded = decode_beatoraja_skin_with_options_and_runtime_state_and_caches(
        path,
        SkinKind::Play,
        &BTreeMap::new(),
        &BTreeMap::new(),
        &LuaLoadRuntimeState { runtime_mode: mode, ..Default::default() },
        None,
        None,
        None,
        None,
        None,
    )
    .unwrap();
    let mut renderer = Renderer::default();
    install_decoded_skin(&mut renderer, decoded, bmz_render::skin::default_skin_manifest())
        .unwrap();
    renderer
}

fn draw_texts(renderer: &mut Renderer, snapshot: RenderSnapshot) -> Vec<String> {
    renderer.prepare_scene(AppSceneSnapshot::Play(snapshot));
    renderer
        .last_plan()
        .unwrap()
        .commands
        .iter()
        .filter_map(|command| match command {
            DrawCommand::Text { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn json_ref_one_follows_the_score_comparison_and_ref_three_keeps_the_setting() {
    let dir = unique_test_dir("effective-target-json");
    let mut renderer = load_skin(
        &dir.join("play.json"),
        r#"{
            "type":0,"w":100,"h":100,
            "text":[
                {"id":"rival","ref":1,"size":12},
                {"id":"setting","ref":3,"size":12},
                {"id":"retiredRef","ref":20278,"size":12},
                {"id":"retiredName","value":"bmz_effective_target_name","size":12},
                {"id":"named","value":"rival","size":12}
            ],
            "destination":[
                {"id":"rival","dst":[{"x":0,"y":0,"w":90,"h":12}]},
                {"id":"setting","dst":[{"x":0,"y":12,"w":90,"h":12}]},
                {"id":"retiredRef","dst":[{"x":0,"y":24,"w":90,"h":12}]},
                {"id":"retiredName","dst":[{"x":0,"y":36,"w":90,"h":12}]},
                {"id":"named","dst":[{"x":0,"y":48,"w":90,"h":12}]}
            ]
        }"#,
        bmz_skin::LuaSkinRuntimeMode::Auto,
    );
    let profile = crate::config::profile_config::ProfileConfig::new_default("default", "Player", 1);
    for (target, rival_score, effective_score, expected) in [
        (TargetOption::RankAa, Some(120), Some(120), vec!["Alice", "RANK AA", "Alice"]),
        (TargetOption::RankAa, None, Some(140), vec!["RANK AA"; 3]),
        (TargetOption::RankAa, Some(0), Some(0), vec!["Alice", "RANK AA", "Alice"]),
        (TargetOption::RankAa, Some(140), Some(140), vec!["Alice", "RANK AA", "Alice"]),
        (TargetOption::RankNext, None, None, vec!["NEXT RANK"; 3]),
        (TargetOption::IrTop, None, Some(0), vec!["NO DATA", "IR TOP", "NO DATA"]),
        (TargetOption::RivalTop, None, Some(0), vec!["NO RIVAL", "RIVAL TOP", "NO RIVAL"]),
        (TargetOption::None, None, None, vec!["NO TARGET"]),
    ] {
        let mut snapshot = RenderSnapshot {
            total_notes: 90,
            ready_elapsed_time: Some(TimeUs(0)),
            ..Default::default()
        };
        let options = PlaySessionOptions {
            target,
            resolved_target: rival_score.map(|ex_score| ResolvedTarget::new("Alice", ex_score)),
            ..Default::default()
        };
        apply_placeholder_session_visuals(
            &mut snapshot,
            &profile,
            bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7),
            &options,
        );
        assert_eq!(snapshot.target_ex_score, effective_score);
        assert_eq!(draw_texts(&mut renderer, snapshot), expected);
    }
    let options = PlaySessionOptions {
        target: TargetOption::RivalIndex(1),
        resolved_target: ResolvedTarget::ranking_fallback(TargetOption::RivalIndex(1), 1),
        ..Default::default()
    };
    let mut snapshot = RenderSnapshot { ready_elapsed_time: Some(TimeUs(0)), ..Default::default() };
    apply_placeholder_session_visuals(
        &mut snapshot,
        &profile,
        bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7),
        &options,
    );
    assert_eq!(snapshot.target_ex_score, Some(0));
    assert_eq!(draw_texts(&mut renderer, snapshot), ["NO DATA", "RIVAL 1", "NO DATA"]);
}

#[test]
fn lua_effective_target_ref_reads_the_current_frame_after_unresolved_load() {
    let dir = unique_test_dir("effective-target-lua");
    let profile = crate::config::profile_config::ProfileConfig::new_default("default", "Player", 1);
    for mode in [bmz_skin::LuaSkinRuntimeMode::Auto, bmz_skin::LuaSkinRuntimeMode::Compat] {
        let mut renderer = load_skin(
            &dir.join("play.lua"),
            r#"
                local state = require('main_state')
                return {type=0,w=100,h=100,
                    text={
                        {id='load',size=12,constantText='Load=' .. state.text(1)},
                        {id='id',size=12,value=function() return 'ID=' .. state.text(1) end},
                        {id='name',size=12,value=function()
                            return 'Name=' .. state.text('rival')
                        end},
                    },
                    destination={
                        {id='load',dst={{x=0,y=0,w=90,h=12}}},
                        {id='id',dst={{x=0,y=12,w=90,h=12}}},
                        {id='name',dst={{x=0,y=24,w=90,h=12}}},
                    }
                }
            "#,
            mode,
        );
        for (name, expected) in [
            (None, ["Load=", "ID=", "Name="]),
            (Some("IR_TOP"), ["Load=", "ID=IR_TOP", "Name=IR_TOP"]),
            (None, ["Load=", "ID=", "Name="]),
        ] {
            let snapshot = RenderSnapshot {
                effective_target_name: name.map(str::to_string),
                ready_elapsed_time: Some(TimeUs(0)),
                ..Default::default()
            };
            assert_eq!(draw_texts(&mut renderer, snapshot), expected, "{mode:?}");
        }

        let options = PlaySessionOptions { target: TargetOption::RankNext, ..Default::default() };
        let expected = ["Load=", "ID=NEXT RANK", "Name=NEXT RANK"];
        let mut loading = RenderSnapshot::default();
        apply_placeholder_session_visuals(
            &mut loading,
            &profile,
            bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7),
            &options,
        );
        assert_eq!(loading.target_ex_score, None);
        assert_eq!(draw_texts(&mut renderer, loading.clone()), expected, "{mode:?}");

        // Publishing the prepared chart replaces the placeholder's note count.
        loading.total_notes = 90;
        ResolvedTarget::apply_to_loading_snapshot(None, options.target, &mut loading);
        assert_eq!(loading.target_ex_score, None);
        assert_eq!(draw_texts(&mut renderer, loading.clone()), expected, "{mode:?}");

        let target = options.target.resolve_local_target(loading.total_notes, Some(100));
        ResolvedTarget::apply_to_snapshot(target.as_ref(), &mut loading);
        loading.resources_loaded = true;
        loading.ready_elapsed_time = Some(TimeUs(0));
        assert_eq!(loading.target_ex_score, Some(120));
        assert_eq!(draw_texts(&mut renderer, loading), expected, "{mode:?}");
    }
}

#[test]
fn lr2_csv_effective_target_ref_reaches_the_common_text_evaluator() {
    let dir = unique_test_dir("effective-target-csv");
    let mut renderer = load_skin(
        &dir.join("play.lr2skin"),
        "#INFORMATION,0,Comparison target,Author\n#RESOLUTION,100,100\n\
         #SRC_TEXT,0,0,1,0,0\n\
         #DST_TEXT,0,0,10,20,80,30,0,255,255,255,255,0,0,0,0,0,0,0,0,0,0\n",
        bmz_skin::LuaSkinRuntimeMode::Auto,
    );
    for (name, expected) in [
        (Some("Alice"), vec!["Alice"]),
        (Some("NO DATA"), vec!["NO DATA"]),
        (Some("NO RIVAL"), vec!["NO RIVAL"]),
        (Some("YOU"), vec!["YOU"]),
        (None, vec![]),
    ] {
        let snapshot = RenderSnapshot {
            effective_target_name: name.map(str::to_string),
            ready_elapsed_time: Some(TimeUs(0)),
            ..Default::default()
        };
        assert_eq!(draw_texts(&mut renderer, snapshot), expected);
    }
}
