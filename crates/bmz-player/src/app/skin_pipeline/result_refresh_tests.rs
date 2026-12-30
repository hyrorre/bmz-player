use super::*;
use bmz_skin::{LuaLoadRuntimeState, SkinLoadDependencies};

fn state(score: i32) -> LuaLoadRuntimeState {
    LuaLoadRuntimeState { number_values: BTreeMap::from([(380, score)]), ..Default::default() }
}

fn installed(score: i32) -> SkinPipelineRuntime {
    let mut pipeline = SkinPipelineRuntime::new();
    pipeline.result_load_dependencies = Some(SkinLoadDependencies {
        number_values: state(score).number_values,
        ..Default::default()
    });
    pipeline
}

fn queue_refresh(
    pipeline: &mut SkinPipelineRuntime,
    previous: &mut LuaLoadRuntimeState,
    current: LuaLoadRuntimeState,
) -> u64 {
    assert!(pipeline.result_load_numbers_need_refresh(previous, current.clone()));
    *previous = current;
    let generation = pipeline.begin_result_load(true);
    pipeline.set_pending(SkinKind::Result, true);
    generation
}

#[test]
fn play_audio_result_setters_do_not_restart_their_own_vm() {
    let mut pipeline = installed(100);
    let mut previous = state(100);
    pipeline.result_load_dependencies.as_mut().unwrap().mixer =
        Some((previous.mixer, previous.mixer_supported));
    let mut changed = previous.clone();
    changed.mixer.eq_enabled = true;
    assert!(!pipeline.result_load_numbers_need_refresh(&mut previous, changed));

    let mut requested = state(200);
    // The signature includes configured offsets. Live snapshots omit them.
    requested
        .offset_id_values
        .insert(1, bmz_skin::LuaSkinOffsetValue { x: 20, ..Default::default() });
    let generation = queue_refresh(&mut pipeline, &mut previous, requested);
    for db in 1..=12 {
        let mut frame = state(200);
        frame.mixer_supported = true;
        frame.mixer.gains[0] = db;
        assert!(!pipeline.result_load_numbers_need_refresh(&mut previous, frame));
    }
    assert!(pipeline.finish_upload(SkinKind::Result, generation));
}

#[test]
fn rule_switch_only_refreshes_text_read_at_load_and_rejects_an_obsolete_refresh() {
    let id = bmz_render::skin::STRING_DISPLAY_SCORING_RULE;
    let mut a = state(100);
    a.text_values.insert(id, "beatoraja".into());
    let mut b = a.clone();
    b.text_values.insert(id, "DX".into());
    let mut pipeline = installed(100);
    let mut previous = a.clone();
    assert!(!pipeline.result_load_numbers_need_refresh(&mut previous, b.clone()));

    pipeline.result_load_dependencies.as_mut().unwrap().text_values = a.text_values.clone();
    let mut previous = a.clone();
    let generation = queue_refresh(&mut pipeline, &mut previous, b);
    assert!(!pipeline.result_load_numbers_need_refresh(&mut previous, a));
    assert!(!pipeline.finish_upload(SkinKind::Result, generation));
}

#[test]
fn lua_result_reading_only_rule_event_index_refreshes_and_rejects_stale_loads() {
    use bmz_gameplay::rule::RuleMode;

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("rule.luaskin");
    std::fs::write(
        &path,
        r#"
        local row = require("main_state").event_index(1987)
        return {type=7, image={{id="rule",src=1,x=0,y=row,w=1,h=1}}}
    "#,
    )
    .unwrap();
    let rule_state = |comparison| {
        let mut state = LuaLoadRuntimeState::default();
        crate::app::result_support::apply_scoring_rule_lua_load_state(
            &mut state,
            RuleMode::Dx,
            comparison,
            Some(2),
        );
        state
    };
    let a = rule_state(None);
    let b = rule_state(Some(RuleMode::Lr2Oraja));
    let mut pipeline = installed(0);
    let mut previous = a.clone();
    assert!(!pipeline.result_load_numbers_need_refresh(&mut previous, b.clone()));
    let decode = |state| {
        bmz_skin::load_lua_skin_with_runtime_state(&path, &BTreeMap::new(), &BTreeMap::new(), state)
            .unwrap()
    };
    let loaded = decode(&a);
    assert_eq!(loaded.document.image[0].y, 2);
    assert_eq!(decode(&b).document.image[0].y, 1);
    pipeline.install_result_load_dependencies(loaded.dependencies, false);
    let mut previous = a.clone();
    let generation = queue_refresh(&mut pipeline, &mut previous, b);
    assert!(!pipeline.result_load_numbers_need_refresh(&mut previous, a));
    assert!(!pipeline.finish_upload(SkinKind::Result, generation));
}

#[test]
fn result_refresh_keeps_random_file_choices_until_next_result() {
    let mut pipeline = SkinPipelineRuntime::new();
    let dependencies = |paths: &[&str]| SkinLoadDependencies {
        random_file_paths: BTreeMap::from([(
            "bg/*.png".into(),
            paths.iter().map(|path| (*path).into()).collect(),
        )]),
        ..Default::default()
    };
    pipeline.install_result_load_dependencies(dependencies(&["bg/one.png"]), false);
    // An IR-dependent branch can disappear for one refresh, then return with another call.
    pipeline.install_result_load_dependencies(SkinLoadDependencies::default(), true);
    assert_eq!(pipeline.result_random_file_selections["bg/*.png"], ["bg/one.png"]);
    pipeline.install_result_load_dependencies(dependencies(&["bg/one.png", "bg/two.png"]), true);
    assert_eq!(pipeline.result_random_file_selections["bg/*.png"], ["bg/one.png", "bg/two.png"]);
    pipeline.install_result_load_dependencies(dependencies(&["bg/one.png"]), true);
    assert_eq!(pipeline.result_random_file_selections["bg/*.png"], ["bg/one.png", "bg/two.png"]);

    pipeline.install_result_load_dependencies(dependencies(&["bg/three.png"]), false);
    assert_eq!(pipeline.result_random_file_selections["bg/*.png"], ["bg/three.png"]);
}

#[test]
fn result_refresh_return_to_installed_values_rejects_late_upload() {
    // Hold B's completion until after the user has scrolled back to A.
    // Unrelated values may also change; only installed dependencies matter.
    for unrelated_change in [false, true] {
        let mut pipeline = installed(100);
        let mut previous = state(100);
        let b = queue_refresh(&mut pipeline, &mut previous, state(200));
        assert!(!pipeline.result_load_numbers_need_refresh(&mut previous, state(200)));
        assert!(pipeline.is_pending(SkinKind::Result));

        let mut a = state(100);
        if unrelated_change {
            a.number_values.insert(381, 999);
        }
        assert!(!pipeline.result_load_numbers_need_refresh(&mut previous, a.clone()));
        assert!(!pipeline.finish_upload(SkinKind::Result, b), "obsolete B must be rejected");
        assert!(!pipeline.is_pending(SkinKind::Result));
        assert_eq!(pipeline.result_refresh_generation, None);
        assert_eq!(previous, a);
        assert_eq!(pipeline.result_load_dependencies.as_ref().unwrap().number_values[&380], 100);
        let generation = pipeline.generation(SkinKind::Result);
        assert!(!pipeline.result_load_numbers_need_refresh(&mut previous, a));
        assert_eq!(pipeline.generation(SkinKind::Result), generation);

        // Returning to B again must create a new request. A second late result
        // from the cancelled generation cannot clear this request's pending flag.
        let next_b = queue_refresh(&mut pipeline, &mut previous, state(200));
        assert!(!pipeline.finish_upload(SkinKind::Result, b));
        assert!(pipeline.is_pending(SkinKind::Result));
        assert!(pipeline.finish_upload(SkinKind::Result, next_b));
        assert!(!pipeline.is_pending(SkinKind::Result));
    }
}

#[test]
fn result_refresh_newer_values_win_in_either_completion_order() {
    for stale_first in [false, true] {
        let mut pipeline = installed(100);
        let mut previous = state(100);
        let b = queue_refresh(&mut pipeline, &mut previous, state(200));
        let c = queue_refresh(&mut pipeline, &mut previous, state(300));
        if stale_first {
            assert!(!pipeline.finish_upload(SkinKind::Result, b));
            assert!(pipeline.is_pending(SkinKind::Result));
        }
        assert!(pipeline.finish_upload(SkinKind::Result, c));
        if !stale_first {
            assert!(!pipeline.finish_upload(SkinKind::Result, b));
        }
        assert!(!pipeline.is_pending(SkinKind::Result));
        assert_eq!(previous, state(300));
        assert_eq!(pipeline.result_refresh_generation, Some(c));
    }
}

#[test]
fn result_refresh_does_not_supersede_pending_full_reload() {
    let mut pipeline = installed(100);
    let mut previous = state(100);
    let b = queue_refresh(&mut pipeline, &mut previous, state(200));
    let full = pipeline.begin_result_load(false);
    pipeline.set_pending(SkinKind::Result, true);
    assert_eq!(pipeline.result_refresh_generation, None);

    for current in [state(100), state(300)] {
        assert!(!pipeline.result_load_numbers_need_refresh(&mut previous, current));
        assert_eq!(previous, state(200));
        assert_eq!(pipeline.generation(SkinKind::Result), full);
        assert!(pipeline.is_pending(SkinKind::Result));
    }
    assert!(!pipeline.finish_upload(SkinKind::Result, b));
    assert!(pipeline.is_pending(SkinKind::Result));
    assert!(pipeline.finish_upload(SkinKind::Result, full));

    // Once the full load is installed, IR changes can be refreshed normally.
    assert!(pipeline.result_load_numbers_need_refresh(&mut previous, state(300)));
}

#[test]
fn result_refresh_reuses_installed_skin_without_disturbing_other_scenes() {
    let mut pipeline = installed(100);
    let mut previous = state(100);
    let select = pipeline.bump_generation(SkinKind::Select);
    pipeline.set_pending(SkinKind::Select, true);
    let result = pipeline.generation(SkinKind::Result);
    let mut current = state(100);
    current.number_values.insert(381, 200);

    assert!(!pipeline.result_load_numbers_need_refresh(&mut previous, current.clone()));
    assert_eq!(previous, current);
    assert_eq!(pipeline.generation(SkinKind::Result), result);
    assert!(pipeline.is_pending(SkinKind::Select));
    assert_eq!(pipeline.generation(SkinKind::Select), select);

    let b = queue_refresh(&mut pipeline, &mut previous, state(200));
    assert!(!pipeline.result_load_numbers_need_refresh(&mut previous, state(100)));
    assert!(!pipeline.finish_upload(SkinKind::Result, b));
    assert!(pipeline.is_pending(SkinKind::Select));
    assert_eq!(pipeline.generation(SkinKind::Select), select);
}
