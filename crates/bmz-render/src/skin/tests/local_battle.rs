use super::*;
use crate::snapshot::{LocalBattleSnapshot, OpponentRenderSnapshot};

fn battle_state() -> SkinDrawState {
    SkinDrawState {
        offset_lift_px: 5,
        second_offsets_px: [20, -25, 12],
        battle_lane_centres: Some([75.0, 25.0]),
        lr2_opponent: Some(OpponentRenderSnapshot::for_local_player(LocalBattleSnapshot {
            hidden_enabled: true,
            sudden_enabled: true,
            lift_enabled: true,
            lane_cover: 0.25,
            lift: 0.2,
            display_hispeed: 2.75,
            ..Default::default()
        })),
        ..Default::default()
    }
}

#[test]
fn local_battle_judge_totals_follow_the_play_destination_only() {
    let mut state = battle_state();
    state.play_screen = true;
    state.fast_slow_counts = Some(crate::snapshot::FastSlowJudgeCounts {
        fast_great: 12,
        slow_good: 4,
        ..Default::default()
    });
    state.judge_counts.bad = 2;
    state.judge_counts.poor = 1;
    let other = state.lr2_opponent.as_mut().unwrap();
    let counts = &mut other.fast_slow_counts;
    counts.fast_good = 3;
    counts.slow_great = 15;
    counts.slow_empty_poor = 2;
    counts.fast_pgreat = 10;
    other.judge_counts.bad = 5;
    other.judge_counts.poor = 3;
    other.judge_counts.empty_poor = 2;
    let mut dest: SkinDestinationDef = serde_json::from_str(r#"{"id":"count"}"#).unwrap();
    for (id, first, second) in [(423, 12, 3), (424, 4, 17), (425, 3, 8)] {
        let value: SkinValueDef =
            serde_json::from_value(serde_json::json!({"id":"count","ref":id})).unwrap();
        assert_eq!(lua_main_state_number(id, &state), first);
        assert_eq!(lua_main_state_number(id + 3000, &state), second);
        for (side, x, expected) in
            [(0, 70, first), (0, 20, second), (1, 20, first), (2, 70, second)]
        {
            dest.bmz_battle_side = side;
            let frame = ResolvedSkinFrame { x, w: 10, ..Default::default() };
            assert_eq!(skin_value_number_at_frame(&value, &dest, &frame, &state), Some(expected));
        }
        state.play_screen = false;
        assert_eq!(battle_number_ref(id, &dest, &ResolvedSkinFrame::default(), &state), id);
        state.play_screen = true;
    }
    state.lr2_opponent.as_mut().unwrap().local = None;
    state.skin_attempt.session_mode_index = Some(3);
    let frame = ResolvedSkinFrame::default();
    for (id, expected) in [(423, 3), (424, 17), (425, 8)] {
        dest.bmz_battle_side = 2;
        assert_eq!(battle_number_ref(id, &dest, &frame, &state), id + 3000);
        assert_eq!(skin_state_number(id + 3000, &state), Some(expected));
        dest.bmz_battle_side = 1;
        assert_eq!(battle_number_ref(id, &dest, &frame, &state), id);
    }
    dest.bmz_battle_side = 2;
    state.skin_attempt.session_mode_index = Some(4);
    assert_eq!(skin_state_number(3423, &state), None);
    assert_eq!(battle_number_ref(423, &dest, &ResolvedSkinFrame::default(), &state), 423);
}

#[test]
fn battle_play_gauge_tracks_the_second_players_current_type() {
    let mut state = battle_state();
    state.play_screen = true;
    state.gauge_type = 2;
    for mode in [5, 3, 4] {
        state.skin_attempt.session_mode_index = Some(mode);
        for gauge in [4, 3, 1, 0] {
            let other = state.lr2_opponent.as_mut().unwrap();
            other.gauge_type = gauge;
            if mode == 5 {
                other.local.as_mut().unwrap().gauge_type = gauge;
            } else {
                other.local = None;
            }
            assert_eq!(skin_state_event_index(20710, &state), gauge);
            assert_eq!(lua_main_state_number(20710, &state), i64::from(gauge));
            assert_eq!(state.gauge_type, 2);
        }
    }
}

#[test]
fn local_battle_targets_follow_the_other_seat_without_projecting_live_scores() {
    let mut state = battle_state();
    let other = state.lr2_opponent.as_mut().unwrap();
    other.ex_score = 59;
    let player = other.local.as_mut().unwrap();
    player.name = "Alice".into();
    player.bests = [Some(100), Some(0)];
    state.ex_score = 70;
    state.past_notes = 50;
    state.total_notes = 200;
    state.target_ex_score = Some(999);
    state.select_screen = true;
    assert_eq!(skin_state_number(121, &state), Some(0));
    assert_eq!(skin_state_number(20743, &state), Some(100));
    assert_eq!(skin_state_number(153, &state), None);
    state.select_screen = false;
    // Decide has no current score yet.
    assert_eq!(skin_state_number(121, &state), Some(0));
    assert_eq!(skin_state_number(20743, &state), Some(100));
    assert_eq!(skin_state_number(20746, &state), None);
    let text = SkinTextState { player_name: "Bob", ..Default::default() };
    for play in [true, false] {
        state.play_screen = play;
        state.result_failed = (!play).then_some(true);
        for (id, value) in [
            (150, 100),
            (20741, 0),
            (121, 59),
            (271, 59),
            (20743, 70),
            (152, -30),
            (20745, 59),
            (153, 11),
            (20747, -11),
        ] {
            assert_eq!(skin_state_number(id, &state), Some(value), "{id}");
        }
        assert_eq!(skin_main_state_text(1, Some(&state), &text), "Alice");
        assert_eq!(skin_main_state_text(20743, Some(&state), &text), "Bob");
        assert_eq!(
            skin_main_state_text(20749, Some(&state), &text),
            "MY BEST  0 (+59)    TARGET  Bob  70 (-11)"
        );
    }
    state.lr2_opponent.as_mut().unwrap().local.as_mut().unwrap().bests[1] = None;
    assert_eq!(skin_state_number(20741, &state), None);
    assert_eq!(skin_state_number(20745, &state), None);
    assert_eq!(skin_state_number(121, &state), Some(59));
}

#[test]
fn local_battle_target_rate_uses_opponent_notes_and_live_ex_including_lr2() {
    let mut state = battle_state();
    let other = state.lr2_opponent.as_mut().unwrap();
    other.ex_score = 120;
    other.total_notes = 100;
    state.target_ex_score = Some(120);
    state.total_notes = 50;
    state.past_notes = 25;
    for play in [true, false] {
        state.play_screen = play;
        state.result_failed = (!play).then_some(false);
        for base in [0, LR2_NUMBER_BASE] {
            assert_eq!(skin_state_number(base + 151, &state), Some(120));
            for id in [122, 135, 157] {
                assert_eq!(skin_state_number(base + id, &state), Some(60));
            }
        }
    }
}

#[test]
fn local_battle_select_target_and_second_gauge_use_distinct_indices() {
    let mut state = battle_state();
    state.select_screen = true;
    state.select_target_index = 0;
    for gauge in 0..6 {
        state.lr2_opponent.as_mut().unwrap().local.as_mut().unwrap().gauge_type = gauge;
        assert_eq!(skin_state_event_index(41, &state), 0);
        assert_eq!(skin_image_ref_number(41, &state), Some(0));
        assert_eq!(skin_state_event_index(20710, &state), gauge);
    }
}

#[test]
fn local_battle_judge_rates_use_the_opponents_own_note_count_even_when_zero() {
    let mut state = battle_state();
    state.play_screen = true;
    state.total_notes = 24;
    state.rival_judge_counts = Some([28, 17, 7, 1, 0]);
    state.lr2_opponent.as_mut().unwrap().total_notes = 28;
    for (id, count) in (285..=289).zip([28, 17, 7, 1, 0]) {
        assert_eq!(skin_state_number(id, &state), Some(count * 100 / 28));
        assert_eq!(skin_state_float_number(id, &state), Some(count as f32 / 28.0));
    }
    state.lr2_opponent.as_mut().unwrap().total_notes = 0;
    assert_eq!(skin_state_number(285, &state), None);
    assert_eq!(skin_state_float_number(285, &state), None);
    state.play_screen = false;
    state.select_screen = true;
    state.select_total_notes = 56;
    assert_eq!(skin_state_number(285, &state), Some(50));
}

#[test]
fn local_battle_judge_detail_conditions_use_each_players_threshold_mode() {
    let mut state = battle_state();
    for right in [false, true] {
        state.fast_slow_threshold_enabled = !right;
        state.lr2_opponent.as_mut().unwrap().local.as_mut().unwrap().fast_slow_threshold_enabled =
            right;
        for (region, timer, op) in [(0, 46, 1242), (1, 47, 1262)] {
            state.judge_index[region] = Some(0);
            state.judge_timing_sign[region] = Some(1);
            let detail: SkinDestinationDef = serde_json::from_value(serde_json::json!({
                "timer": timer, "offset": 33, "op": [op]
            }))
            .unwrap();
            assert_eq!(destination_ops_match(&detail, &[], &state), right == (region == 1));
        }
    }
}

#[test]
fn local_battle_scratch_options_track_each_side_for_skin_drawing() {
    let flags = |state: &SkinDrawState| [20730, 20731].map(|id| test_skin_op(id, &[], state));
    assert_eq!(flags(&SkinDrawState::default()), [false; 2]);
    for primary_auto_scratch in [false, true] {
        for auto_scratch in [false, true] {
            let state = SkinDrawState {
                lr2_opponent: Some(OpponentRenderSnapshot::for_local_player(LocalBattleSnapshot {
                    primary_auto_scratch,
                    auto_scratch,
                    ..Default::default()
                })),
                ..Default::default()
            };
            assert_eq!(flags(&state), [primary_auto_scratch, auto_scratch]);
        }
    }
}

#[test]
fn local_battle_lr2_select_uses_the_same_gauge_cells_on_both_sides() {
    let mut state = battle_state();
    state.select_screen = true;
    for index in 0..6 {
        state.select_gauge_index = index;
        state.opponent_gauge_type = Some(index as i32);
        assert_eq!(lr2_scene::button_index(40, &state), lr2_scene::button_index(41, &state));
    }
}

#[test]
fn local_battle_result_outcome_is_fixed_across_panels() {
    for (ex, notes, aborted, expected) in [
        (1555, 1000, false, [true, false, false]),
        (1900, 1000, false, [false, true, false]),
        (1888, 1000, false, [false, false, true]),
        (1555, 999, false, [false; 3]),
        (1555, 1000, true, [false; 3]),
    ] {
        let mut state = battle_state();
        state.result_failed = Some(false);
        state.ex_score = 1888;
        state.total_notes = 1000;
        let opponent = state.lr2_opponent.as_mut().unwrap();
        opponent.ex_score = ex;
        opponent.total_notes = notes;
        let player = opponent.local.as_mut().unwrap();
        player.clear = Some(bmz_core::clear::ClearType::Normal);
        player.aborted = aborted;
        let second = state.second_result_state().unwrap();
        for panel in [&state, &*second] {
            for base in [352, 20707] {
                assert_eq!([0, 1, 2].map(|i| test_skin_op(base + i, &[], panel)), expected);
            }
        }
    }
}

#[test]
fn local_battle_best_clear_rank_and_misses_are_independent() {
    use bmz_core::clear::ClearType;
    let mut state = battle_state();
    state.result_failed = Some(false);
    state.total_notes = 1000;
    state.previous_best_ex_score = Some(1800);
    state.previous_best_clear_index = Some(ClearType::Easy as i64);
    state.previous_best_bp = Some(20);
    state.result_bp = Some(8);
    let other = state.lr2_opponent.as_mut().unwrap();
    other.total_notes = 1000;
    other.judge_counts.bad = 42;
    let player = other.local.as_mut().unwrap();
    player.clear = Some(ClearType::Hard);
    player.bests = [Some(1800), Some(1610)];
    player.best_clear = Some(ClearType::Normal);
    player.best_bp = Some(30);
    let second = state.second_result_state().unwrap();
    for (draw, clear, rank, bp, diff) in
        [(&state, ClearType::Easy, 320, 20, -12), (&*second, ClearType::Normal, 321, 30, 12)]
    {
        assert_eq!(skin_image_ref_number(371, draw), Some(clear as i64));
        assert!(best_rank_op_matches(rank, draw));
        assert_eq!(skin_state_number(176, draw), Some(bp));
        assert_eq!(skin_state_number(178, draw), Some(diff));
    }
    let player = state.lr2_opponent.as_mut().unwrap().local.as_mut().unwrap();
    player.bests[1] = None;
    player.best_bp = None;
    let second = state.second_result_state().unwrap();
    assert_eq!(skin_image_ref_number(371, &second), Some(ClearType::Normal as i64));
    assert!(!(320..=327).any(|op| best_rank_op_matches(op, &second)));
    assert_eq!(skin_state_number(176, &second), None);
    assert_eq!(skin_state_number(178, &second), None);
}

#[test]
fn local_battle_result_reuses_the_same_score_destination_for_both_players() {
    use bmz_core::clear::ClearType;
    let mut state = battle_state();
    state.result_failed = Some(false);
    state.ex_score = 8;
    state.total_notes = 4;
    state.result_arrange_2p_index = 2;
    state.random_lane_refs[10] = 5;
    let other = state.lr2_opponent.as_mut().unwrap();
    other.total_notes = 10;
    other.past_notes = 7;
    other.ex_score = 3;
    other.judge_counts.bad = 2;
    other.judge_counts.poor = 1;
    other.judge_counts.empty_poor = 1;
    let local = other.local.as_mut().unwrap();
    local.clear = Some(ClearType::Failed);
    local.bests = [Some(6), Some(5)];
    local.name = "Right".into();
    other.fast_slow_counts.slow_good = 2;
    let second = state.second_result_state().unwrap();
    for (id, value) in [(101, 3), (74, 10), (370, 1), (177, 7), (425, 6), (424, 2), (450, 5)] {
        assert_eq!(skin_state_number(id, &second), Some(value), "{id}");
    }
    assert_eq!(second.result_arrange_index, 2);
    let text = SkinTextState { player_name: "Left", ..Default::default() };
    let lua = lua_main_state_text_values(&state, &text);
    for (id, name) in [(1, "Left"), (3, "Left"), (20742, "Right"), (20743, "Left")] {
        assert_eq!(skin_main_state_text(id, Some(&second), &text), name);
        assert_eq!(lua[&second.battle_text_ref(id)], name);
    }
    // Result draws this destination from a projected 2P state. Keep both
    // original EX values for the fixed refs and reverse shared refs once.
    for (id, expected) in [
        (150, 5),
        (121, 8),
        (152, -2),
        (153, -5),
        (20742, 3),
        (20743, 8),
        (20746, 5),
        (20747, -5),
        (122, 100),
    ] {
        assert_eq!(skin_state_number(id, &second), Some(expected), "{id}");
    }
    let doc: SkinDocument = serde_json::from_str(
        r#"{
        "type":7,"w":100,"h":100,
        "source":[{"id":12,"path":"digits.png"}],
        "value":[{"id":"score","src":12,"w":100,"h":10,"divx":10,"digit":1,"ref":101}],
        "destination":[
            {"id":"score","op":[90],"dst":[{"x":70,"y":0,"w":10,"h":10}]},
            {"id":"score","bmzBattleSide":2,"op":[91],"dst":[{"x":20,"y":0,"w":10,"h":10}]}
        ]
    }"#,
    )
    .unwrap();
    let items = doc.static_render_items(&mock_source("12", 100., 10.), &state, &Default::default());
    assert_eq!(items.len(), 2, "{items:?}");
    for (item, x) in items.iter().zip([0.8, 0.3]) {
        let SkinRenderItem::Image { uv, .. } = item else { panic!("{item:?}") };
        assert!(approx_eq(uv.x, x), "{item:?}");
    }
    state.result_failed = None;
    assert!(state.second_result_state().is_none());
}

#[test]
fn local_battle_result_has_both_fixed_patterns_while_retaining_source_mode() {
    let crate::scene::AppSceneSnapshot::Result(mut result) = crate::sample::sample_result_scene()
    else {
        panic!("sample result")
    };
    result.battle_opponent = battle_state().lr2_opponent;
    result.arrange = "NORMAL".into();
    result.arrange_2p = "RANDOM-EX".into();
    result.lane_shuffle_pattern = (0..LANE_COUNT as u8).collect();
    result.lane_shuffle_pattern.swap(Lane::Key8.index(), Lane::Scratch2.index());
    let document = serde_json::from_str(r#"{"type":7,"w":100,"h":100}"#).unwrap();
    for (mode, count) in [(KeyMode::K5, 6), (KeyMode::K7, 8)] {
        use bmz_core::key_mode::{KeyTransformation, PlayKeyModes, SourceKeyMode};
        let modes = PlayKeyModes::try_new(
            SourceKeyMode::new(mode),
            KeyTransformation::LocalBattle { auto_scratch: false },
        )
        .unwrap();
        result.skin_attempt.keys = result.skin_attempt.keys.resolve_chart(modes);
        let state = crate::plan::result_skin_draw_state_for_document(&result, &document);
        assert_eq!(state.rule_key_mode().raw(), mode);
        assert_eq!(state.random_lane_refs[..10], [0; 10]);
        assert_eq!(state.random_lane_refs[10], count);
        assert_eq!(state.random_lane_refs[19], 1);
    }
}

#[test]
fn local_battle_lift_and_hidden_clip_only_once_on_their_own_side() {
    for owner in [r#""offsets":[3003,3]"#, r#""bmzBattleSide":2"#, r#""offset":3"#] {
        let document: SkinDocument = serde_json::from_str(
            &r#"{
            "type":0, "w":100, "h":100,
            "source":[{"id":12, "path":"cover.png"}],
            "liftCover":[{"id":"lift", "src":12,"w":10,"h":50,"disapearLine":10}],
            "hiddenCover":[{"id":"hidden","src":12,"w":10,"h":50,"disapearLine":10}],
            "slider":[{"id":"sudden","src":12,"w":10,"h":50,"angle":2,"range":100,"type":4}],
            "destination":[
                {"id":"lift",OWNER,"dst":[{"x":20,"y":-40,"w":10,"h":50}]},
                {"id":"hidden",OWNER,"dst":[{"x":20,"y":-40,"w":10,"h":50}]},
                {"id":"sudden","dst":[{"x":20,"y":100,"w":10,"h":50}]}
            ]
        }"#
            .replace("OWNER", owner),
        )
        .unwrap();
        let items =
            document.static_image_render_items(&mock_source("12", 10.0, 50.0), &battle_state());
        let rects = items
            .iter()
            .filter_map(|item| match item {
                SkinRenderItem::Image { rect, .. } => Some(rect),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(rects.len(), 3, "{owner}: {rects:?}");
        for (rect, (y, height)) in rects.iter().zip([(0.7, 0.2), (0.58, 0.12), (-0.25, 0.5)]) {
            assert!(approx_eq(rect.y, y) && approx_eq(rect.height, height), "{owner}: {rect:?}");
        }
    }
}

#[test]
fn local_battle_type_five_always_follows_player_two_even_when_duplicated() {
    let document: SkinDocument = serde_json::from_str(
        r#"{
        "type":12,"w":100,"h":100,
        "source":[{"id":12,"path":"cover.png"}],
        "slider":[
            {"id":"a","src":12,"w":10,"h":50,"angle":2,"range":100,"type":5},
            {"id":"b","src":12,"w":10,"h":50,"angle":2,"range":100,"type":5}
        ],
        "destination":[
            {"id":"a","dst":[{"x":20,"y":100,"w":10,"h":50}]},
            {"id":"b","dst":[{"x":70,"y":100,"w":10,"h":50}]}
        ]
    }"#,
    )
    .unwrap();
    let sources = mock_source("12", 10.0, 50.0);
    let mut state = battle_state();
    for (centres, first, second, expected) in [
        ([25., 75.], 0.15, 0.25, [0.25, 0.25]),
        ([25., 75.], 0.30, 0.25, [0.25, 0.25]),
        ([75., 25.], 0.30, 0.10, [0.10, 0.10]),
    ] {
        state.battle_lane_centres = Some(centres);
        state.lane_cover = first;
        state.lr2_opponent.as_mut().unwrap().local.as_mut().unwrap().lane_cover = second;
        let items = document.static_image_render_items(&sources, &state);
        assert_eq!(items.len(), 2);
        for (item, edge) in items.iter().zip(expected) {
            let SkinRenderItem::Image { rect, .. } = item else { panic!() };
            assert!(approx_eq(rect.y + rect.height, edge), "{rect:?} expected {edge}");
        }
    }
}

#[test]
fn local_battle_type_five_slider_moves_and_clips_with_the_same_player() {
    let document: SkinDocument = serde_json::from_str(r#"{
        "type":0,"w":100,"h":100,"bmzLocalBattle":{},
        "source":[{"id":12,"path":"cover.png"}],
        "hiddenCover":[{"id":"hidden","src":12,"w":10,"h":50,"disapearLine":10,"isDisapearLineLinkLift":true}],
        "slider":[{"id":"sudden","src":12,"w":10,"h":50,"angle":2,"range":100,"type":5}],
        "destination":[
            {"id":"sudden","dst":[{"x":20,"y":50,"w":10,"h":50}]},
            {"id":"sudden","bmzBattleSide":1,"dst":[{"x":20,"y":50,"w":10,"h":50}]}
        ]
    }"#).unwrap();
    let mut state = battle_state();
    state.battle_lane_centres = None;
    state.lane_cover = 0.4;
    let items = document.static_image_render_items(&mock_source("12", 10.0, 50.0), &state);
    let rects: Vec<_> = items
        .iter()
        .filter_map(|item| match item {
            SkinRenderItem::Image { rect, .. } => Some(rect),
            _ => None,
        })
        .collect();
    assert_eq!(rects.len(), 2);
    // 2P starts at 25, clipped to 30. 1P starts at 10, clipped to 15.
    for (rect, y) in rects.into_iter().zip([0.25, 0.4]) {
        assert!(approx_eq(rect.height, 0.45) && approx_eq(rect.y, y), "{rect:?}");
    }
}

#[test]
fn local_battle_full_result_blocks_only_the_invisible_skin_controls() {
    let crate::scene::AppSceneSnapshot::Result(mut snapshot) = crate::sample::sample_result_scene()
    else {
        panic!("sample result")
    };
    let document = serde_json::from_str(r#"{
        "type":7,"w":100,"h":100,"input":0,"bmzLocalBattle":{"fullResult":true},
        "image":[{"id":"fav","src":1,"act":90,"x":0,"y":0,"w":10,"h":10}],
        "slider":[{"id":"slider","src":1,"x":0,"y":0,"w":10,"h":5,"angle":2,"range":50,"type":8,"changeable":true}],
        "destination":[
            {"id":"fav","dst":[{"x":50,"y":40,"w":10,"h":10}]},
            {"id":"slider","dst":[{"x":10,"y":70,"w":10,"h":5}]}
        ]
    }"#).unwrap();
    let mut renderer = crate::renderer::Renderer::default();
    renderer.set_result_skin_context(SkinContext::from_manifest_and_document(
        SkinManifest::default(),
        document,
        mock_source("1", 10.0, 10.0).into_values(),
    ));
    let button = |snapshot: &crate::scene::ResultSnapshot| {
        renderer.result_skin_click_hit(snapshot, 0.55, 0.55)
    };
    assert!(button(&snapshot).is_some());
    let slider = renderer.result_skin_slider_hit(&snapshot, 0.15, 0.55).unwrap();
    snapshot.battle_opponent = battle_state().lr2_opponent;
    assert!(button(&snapshot).is_none());
    assert!(renderer.result_skin_slider_hit(&snapshot, 0.15, 0.55).is_none());
    assert!(renderer.result_skin_slider_drag(&snapshot, slider, 0.15, 0.55).is_none());
    snapshot.result_panel = 1;
    assert!(button(&snapshot).is_some());
    assert!(renderer.result_skin_slider_drag(&snapshot, slider, 0.15, 0.55).is_some());
}

#[test]
fn local_battle_shared_number_text_uses_its_destination_side() {
    let mut state = battle_state();
    state.play_screen = true;
    state.ex_score = 101;
    let other = state.lr2_opponent.as_mut().unwrap();
    other.ex_score = 82;
    other.local.as_mut().unwrap().bests = [Some(132), Some(140)];
    state.lane_cover = 0.1;
    state.lift = 0.2;
    let dest: SkinDestinationDef =
        serde_json::from_str(r#"{"id":"hs","bmzBattleSide":2,"offset":3003}"#).unwrap();
    let frame = ResolvedSkinFrame::default();
    let render = |side, id| {
        let text: SkinTextDef = serde_json::from_value(serde_json::json!({
            "id":"hs", "numberRef":id, "suffix":"%"
        }))
        .unwrap();
        let mut target = dest.clone();
        target.bmz_battle_side = side;
        skin_state_text_for_destination(
            &text,
            Some(&state),
            &SkinTextState::default(),
            Some((&target, &frame)),
        )
    };
    assert_eq!(render(2, 311), "75%");
    assert_eq!(render(2, 150), "140%");
    assert_eq!(render(1, 121), "82%");
    assert_eq!(render(2, 121), "101%");
    assert_eq!(render(2, 20742), "82%");
    assert_eq!(render(2, 153), "-19%");
    assert_ne!(render(1, 311), "75%");
    assert_eq!(render(1, 3311), "75%");
    assert_eq!(render(2, 3311), "75%");
    assert_eq!(render(1, 316), "300%");
    assert_eq!(render(2, 316), "450%");
}

#[test]
fn local_battle_explicit_second_cover_uses_the_same_owner_for_lift_and_value() {
    let state = battle_state();
    for offsets in [vec![], vec![3004]] {
        let dest: SkinDestinationDef =
            serde_json::from_value(serde_json::json!({"id":"cover","offset":6,"offsets":offsets}))
                .unwrap();
        let mut frame = ResolvedSkinFrame { x: 70, w: 10, ..Default::default() };
        assert_eq!(destination_lift_px(&dest, &frame, &state), 20);
        assert_eq!(battle_number_ref(14, &dest, &frame, &state), 15);
        apply_skin_offset_to_frame(&dest, &mut frame, &state, false);
        assert_eq!(frame.y, -25);
    }
}

#[test]
fn local_battle_cover_and_lift_numbers_follow_their_offsets() {
    let mut state = battle_state();
    state.lane_cover = 0.15;
    state.lift = 0.05;
    state.offset_lanecover_px = -15;
    for (id, offset, values, shifts) in
        [(14, 4, [150, 250], [-15, -25]), (314, 3, [50, 200], [5, 20])]
    {
        let value: SkinValueDef =
            serde_json::from_value(serde_json::json!({"id":"value","ref":id})).unwrap();
        let dest: SkinDestinationDef =
            serde_json::from_value(serde_json::json!({"id":"value","offset":offset})).unwrap();
        for (side, x) in [70, 20].into_iter().enumerate() {
            let mut frame = ResolvedSkinFrame { x, w: 10, ..Default::default() };
            apply_skin_offset_to_frame(&dest, &mut frame, &state, false);
            assert_eq!(frame.y, shifts[side]);
            assert_eq!(
                skin_value_number_at_frame(&value, &dest, &frame, &state),
                Some(values[side])
            );
        }
    }
}

#[test]
fn local_battle_uses_the_lane_axis_for_shared_refs_and_keeps_explicit_owners() {
    let mut state = battle_state();
    let mut dest: SkinDestinationDef = serde_json::from_str(r#"{"id":"hs","offset":3}"#).unwrap();
    let speed: SkinValueDef = serde_json::from_str(r#"{"id":"hs","ref":311}"#).unwrap();
    let frame = ResolvedSkinFrame { x: 20, y: 70, w: 10, h: 10, ..Default::default() };
    assert_eq!(skin_value_number_at_frame(&speed, &dest, &frame, &state), Some(75));
    let mut moved = frame;
    apply_skin_offset_to_frame(&dest, &mut moved, &state, false);
    assert_eq!((moved.x, moved.y), (20, 90));
    state.lr2_horizontal = true;
    assert!(!destination_is_player2(&dest, &frame, &state));
    dest.bmz_battle_side = 2;
    let mut moved = frame;
    apply_skin_offset_to_frame(&dest, &mut moved, &state, false);
    assert_eq!((moved.x, moved.y), (40, 70));
    state.lr2_opponent = None;
    let mut moved = frame;
    apply_skin_offset_to_frame(&dest, &mut moved, &state, false);
    assert_eq!((moved.x, moved.y), (25, 70));
}
