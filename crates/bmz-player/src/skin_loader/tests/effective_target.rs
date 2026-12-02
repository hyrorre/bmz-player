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
fn json_effective_target_ref_follows_the_score_comparison_and_preserves_legacy_refs() {
    let dir = unique_test_dir("effective-target-json");
    let mut renderer = load_skin(
        &dir.join("play.json"),
        r#"{
            "type":0,"w":100,"h":100,
            "text":[
                {"id":"rival","ref":1,"size":12},
                {"id":"setting","ref":3,"size":12},
                {"id":"effective","ref":20278,"size":12},
                {"id":"named","value":"bmz_effective_target_name","size":12}
            ],
            "destination":[
                {"id":"rival","dst":[{"x":0,"y":0,"w":90,"h":12}]},
                {"id":"setting","dst":[{"x":0,"y":12,"w":90,"h":12}]},
                {"id":"effective","dst":[{"x":0,"y":24,"w":90,"h":12}]},
                {"id":"named","dst":[{"x":0,"y":36,"w":90,"h":12}]}
            ]
        }"#,
        bmz_skin::LuaSkinRuntimeMode::Auto,
    );
    let profile = crate::config::profile_config::ProfileConfig::new_default("default", "Player", 1);
    for (target, rival_name, rival_score, effective_score, expected) in [
        (
            TargetOption::RankAa,
            Some("Alice"),
            Some(120),
            Some(120),
            vec!["Alice", "RANK AA", "Alice", "Alice"],
        ),
        (
            TargetOption::RankAa,
            Some("Alice"),
            None,
            Some(140),
            vec!["Alice", "RANK AA", "RANK AA", "RANK AA"],
        ),
        (TargetOption::RankAa, None, None, Some(140), vec!["RANK AA"; 4]),
        (
            TargetOption::RankAa,
            Some("Alice"),
            Some(0),
            Some(0),
            vec!["Alice", "RANK AA", "Alice", "Alice"],
        ),
        (
            TargetOption::RankAa,
            Some("Alice"),
            Some(140),
            Some(140),
            vec!["Alice", "RANK AA", "Alice", "Alice"],
        ),
        (TargetOption::None, Some("Alice"), None, None, vec!["Alice", "NO TARGET"]),
    ] {
        let mut snapshot = RenderSnapshot {
            total_notes: 90,
            ready_elapsed_time: Some(TimeUs(0)),
            ..Default::default()
        };
        let options = PlaySessionOptions {
            target,
            rival_name: rival_name.map(str::to_string),
            resolved_target: rival_score
                .map(|ex_score| ResolvedTarget { name: "Alice".into(), ex_score }),
            ..Default::default()
        };
        apply_placeholder_session_visuals(&mut snapshot, &profile, KeyMode::K7, &options);
        assert_eq!(snapshot.target_ex_score, effective_score);
        assert_eq!(draw_texts(&mut renderer, snapshot), expected);
    }
}

#[test]
fn lua_effective_target_ref_reads_the_current_frame_after_unresolved_load() {
    let dir = unique_test_dir("effective-target-lua");
    for mode in [bmz_skin::LuaSkinRuntimeMode::Auto, bmz_skin::LuaSkinRuntimeMode::Compat] {
        let mut renderer = load_skin(
            &dir.join("play.lua"),
            r#"
                local state = require('main_state')
                return {type=0,w=100,h=100,
                    text={
                        {id='load',size=12,constantText='Load=' .. state.text(20278)},
                        {id='id',size=12,value=function() return 'ID=' .. state.text(20278) end},
                        {id='name',size=12,value=function()
                            return 'Name=' .. state.text('bmz_effective_target_name')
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
    }
}

#[test]
fn lr2_csv_effective_target_ref_reaches_the_common_text_evaluator() {
    let dir = unique_test_dir("effective-target-csv");
    let mut renderer = load_skin(
        &dir.join("play.lr2skin"),
        "#INFORMATION,0,Comparison target,Author\n#RESOLUTION,100,100\n\
         #SRC_TEXT,0,0,20278,0,0\n\
         #DST_TEXT,0,0,10,20,80,30,0,255,255,255,255,0,0,0,0,0,0,0,0,0,0\n",
        bmz_skin::LuaSkinRuntimeMode::Auto,
    );
    for (name, expected) in [(Some("Alice"), vec!["Alice"]), (None, vec![])] {
        let snapshot = RenderSnapshot {
            effective_target_name: name.map(str::to_string),
            ready_elapsed_time: Some(TimeUs(0)),
            ..Default::default()
        };
        assert_eq!(draw_texts(&mut renderer, snapshot), expected);
    }
}
