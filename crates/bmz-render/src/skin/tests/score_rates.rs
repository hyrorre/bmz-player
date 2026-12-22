use super::*;

#[test]
fn lr2_ex_rates_use_integer_hundredths_on_both_sides_before_and_after_flip() {
    let pair =
        |id, state: &SkinDrawState| [id, id + 1].map(|id| skin_state_number(id, state).unwrap());
    for (score, beatoraja) in [(39, [39, 99]), (53, [52, 99])] {
        let mut state = SkinDrawState {
            play_screen: true,
            total_notes: 50,
            past_notes: 50,
            ex_score: score,
            best_ex_score: Some(score),
            target_ex_score: Some(score),
            ..Default::default()
        };
        let lr2 = [i64::from(score), 0];
        for id in [102, 115, 155, 157, 183] {
            assert_eq!(pair(LR2_NUMBER_BASE + id, &state), lr2, "LR2 {id}");
            assert_eq!(pair(id, &state), beatoraja, "beatoraja {id}");
        }
        for offset in [2, 15] {
            assert_eq!(pair(SKIN_REF_BMZ_LR2_2P_BASE + offset, &state), lr2);
        }
        state.play_screen = false;
        state.result_failed = Some(false);
        state.previous_best_ex_score = Some(score);
        state.lr2_opponent = Some(crate::snapshot::OpponentRenderSnapshot {
            total_notes: 50,
            past_notes: 50,
            ex_score: 100 - score,
            ..Default::default()
        });
        for flipped in [false, true] {
            state.lr2_result_flip = flipped;
            for offset in [2, 15] {
                let base = LR2_RESULT_NUMBER_BASE + offset;
                assert_eq!(pair(base + if flipped { 20 } else { 0 }, &state), lr2);
                assert_eq!(pair(base + if flipped { 0 } else { 20 }, &state), [100 - lr2[0], 0]);
            }
            assert_eq!(pair(LR2_NUMBER_BASE + 183, &state), lr2);
            assert_eq!(pair(183, &state), beatoraja);
        }
    }
}

#[test]
fn lr2_current_rate_uses_progress_and_wide_intermediates() {
    let mut state =
        SkinDrawState { play_screen: true, total_notes: 1_000_000, ..Default::default() };
    let rate = |id, state: &SkinDrawState| {
        [id, id + 1].map(|id| skin_state_number(LR2_NUMBER_BASE + id, state).unwrap())
    };
    assert_eq!(rate(102, &state), [100, 0]);
    assert_eq!(rate(115, &state), [0, 0]);
    state.past_notes = 500_000;
    state.ex_score = 530_000;
    assert_eq!(rate(102, &state), [53, 0]);
    assert_eq!(rate(115, &state), [26, 50]);
}

#[test]
fn play_and_result_rates_expose_the_displayed_score_over_the_full_chart() {
    let mut state = SkinDrawState {
        play_screen: true,
        total_notes: 100,
        past_notes: 40,
        ex_score: 55,
        max_combo: 32,
        judge_counts: DisplayJudgeCounts {
            pgreat: 20,
            great: 15,
            good: 2,
            bad: 1,
            poor: 2,
            empty_poor: 4,
        },
        ..Default::default()
    };
    let doc: SkinDocument = serde_json::from_str(
        r#"{
        "slider": [{"value":"rate_maxcombo"}, {"type":147}],
        "graph": [{"value":"rate_pgreat"}, {"value":"rate_exscore"}]
    }"#,
    )
    .unwrap();
    for scene in ["play", "result", "course", "comparison"] {
        state.play_screen = scene == "play";
        state.result_failed = (!state.play_screen).then_some(true);
        state.past_notes = if state.play_screen { 40 } else { 100 };
        state.course_result.stage_count = if scene == "course" { 2 } else { 0 };
        state.skin_attempt.display_rule_index = (scene == "comparison").then_some(2);
        for (id, value) in [
            (140, 0.2),
            (141, 0.15),
            (142, 0.02),
            (143, 0.01),
            (144, 0.02),
            (145, 0.32),
            (147, 0.275),
        ] {
            assert_eq!(graph_value(id, &state), value, "{scene} graph {id}");
            assert_eq!(skin_slider_progress_by_type(id, &state), Some(value));
            assert_eq!(lua_main_state_float(id, &state), f64::from(value));
            if id <= 144 {
                assert_eq!(skin_state_float_number(id - 55, &state), Some(value));
            }
        }
        assert_eq!(skin_slider_progress(&doc.slider[0], &state), Some(0.32));
        assert_eq!(skin_slider_progress(&doc.slider[1], &state), Some(0.275));
        assert_eq!(graph_raw_value(&doc.graph[0], &state), 0.2);
        assert_eq!(graph_raw_value(&doc.graph[1], &state), 0.275);
        for id in [110, 155, 1115] {
            assert_eq!(skin_state_float_number(id, &state), Some(0.275));
        }
        for id in [111, 1102] {
            let expected = if state.play_screen { 0.6875 } else { 0.275 };
            assert_eq!(skin_state_float_number(id, &state), Some(expected));
        }
    }
}

#[test]
fn selected_song_and_course_rates_use_the_selected_best() {
    let document: SkinDocument = serde_json::from_str(r#"{"w":1280,"h":720}"#).unwrap();
    for kind in [SelectRowKind::Song, SelectRowKind::Course] {
        let row = SelectRowSnapshot {
            kind,
            total_notes: 80,
            ex_score: Some(100),
            max_combo: Some(60),
            in_library: true,
            ..Default::default()
        };
        let snapshot = SelectSnapshot { rows: vec![row], ..Default::default() };
        let (state, _) = document.select_draw_state(&snapshot, None);
        for id in [110, 111, 112, 113, 147, 183, 1102, 1115] {
            assert_eq!(skin_state_float_number(id, &state), Some(0.625), "{kind:?} {id}");
        }
        assert_eq!(skin_state_float_number(145, &state), Some(0.75));
        assert_eq!(skin_state_number(150, &state), Some(100));
        assert_eq!(skin_state_number(152, &state), Some(0));
        assert_eq!(skin_state_number(183, &state), Some(62));
        assert_eq!(skin_state_number(184, &state), Some(50));
    }
}

#[test]
fn selected_rates_distinguish_a_recorded_zero_from_no_score() {
    let document: SkinDocument = serde_json::from_str(r#"{"w":1280,"h":720}"#).unwrap();
    for ex_score in [None, Some(0)] {
        let row = SelectRowSnapshot {
            kind: SelectRowKind::Song,
            total_notes: 80,
            ex_score,
            in_library: true,
            ..Default::default()
        };
        let snapshot = SelectSnapshot { rows: vec![row], ..Default::default() };
        let (state, _) = document.select_draw_state(&snapshot, None);
        for id in [85, 86, 87, 88, 89, 102, 103, 115, 116, 155, 156] {
            assert_eq!(skin_state_number(id, &state), ex_score.map(i64::from));
            let expected = if ex_score.is_some() { 0 } else { i32::MIN };
            assert_eq!(lua_main_state_number(id, &state), i64::from(expected));
            assert_eq!(
                eval_skin_draw_operand(&format!("number({id})"), &state),
                Some(expected as f32)
            );
        }
        for id in [183, 184] {
            assert_eq!(lua_main_state_number(id, &state), 0);
            assert_eq!(eval_skin_draw_operand(&format!("number({id})"), &state), Some(0.0));
        }
        for id in [85, 89, 1102, 1115, 155] {
            assert_eq!(skin_state_float_number(id, &state), ex_score.map(|_| 0.0));
        }
    }
}

#[test]
fn target_progress_uses_projected_integer_ex_and_distinguishes_final_target() {
    let state = SkinDrawState {
        play_screen: true,
        total_notes: 80,
        past_notes: 20,
        ex_score: 36,
        target_ex_score: Some(101),
        ..Default::default()
    };
    assert_eq!(skin_state_number(153, &state), Some(11));
    assert_eq!(skin_state_float_number(114, &state), Some(25.0 / 160.0));
    for id in [121, 151, 271] {
        assert_eq!(skin_state_number(id, &state), Some(101));
    }
    for id in [115, 122, 135, 157] {
        assert_eq!(skin_state_float_number(id, &state), Some(101.0 / 160.0));
    }
    for id in [122, 135, 157] {
        assert_eq!(skin_state_number(id, &state), Some(63));
        assert_eq!(skin_state_number(id + 1, &state), Some(12));
    }
}

fn assert_target_rate_numbers(state: &SkinDrawState, rate: Option<[i32; 2]>) {
    for first in [122, 135, 157] {
        for (index, id) in [first, first + 1].into_iter().enumerate() {
            let digit = rate.map(|digits| digits[index]);
            let expected = digit.unwrap_or(i32::MIN);
            assert_eq!(skin_state_number(id, state), digit.map(i64::from), "number {id}");
            assert_eq!(lua_main_state_number(id, state), i64::from(expected), "Lua {id}");
            assert_eq!(
                eval_skin_draw_operand(&format!("number({id})"), state),
                Some(expected as f32),
                "expression {id}"
            );
        }
    }
}

#[test]
fn target_rate_numbers_distinguish_zero_from_an_unavailable_target() {
    let mut state = SkinDrawState { play_screen: true, total_notes: 80, ..Default::default() };
    assert_target_rate_numbers(&state, None);
    state.target_ex_score = Some(0);
    assert_target_rate_numbers(&state, Some([0, 0]));
    state.target_ex_score = Some(101);
    assert_target_rate_numbers(&state, Some([63, 12]));
}

#[test]
fn switching_result_rules_hides_only_the_primary_target() {
    let crate::scene::AppSceneSnapshot::Result(mut snapshot) = crate::sample::sample_result_scene()
    else {
        unreachable!();
    };
    snapshot.total_notes = 100;
    snapshot.ex_score = 120;
    snapshot.previous_best_ex_score = Some(110);
    snapshot.target_ex_score = Some(150);
    for comparison in [None, Some(2), None] {
        snapshot.skin_attempt.display_rule_index = comparison;
        let state = crate::plan::result_skin_draw_state(&snapshot, 0);
        assert_eq!(skin_state_number(150, &state), Some(110));
        assert_eq!(skin_state_number(152, &state), Some(10));
        let visible = comparison.is_none();
        assert_target_rate_numbers(&state, visible.then_some([75, 0]));
        for id in [121, 151, 271] {
            assert_eq!(skin_state_number(id, &state), visible.then_some(150));
        }
        assert_eq!(skin_state_number(153, &state), visible.then_some(-30));
        assert_eq!(test_skin_op(353, &[], &state), visible);
        for id in [114, 115, 122, 135, 157] {
            assert_eq!(skin_state_float_number(id, &state), Some(if visible { 0.75 } else { 0.0 }));
        }
    }
}

#[test]
fn rival_judgements_without_notes_do_not_divide_by_zero() {
    let state = SkinDrawState { rival_judge_counts: Some([1; 5]), ..Default::default() };
    for id in 285..=289 {
        assert_eq!(skin_state_number(id, &state), None);
        assert_eq!(lua_main_state_number(id, &state), i64::from(i32::MIN));
        assert_eq!(skin_state_float_number(id, &state), None);
    }
    for id in [110, 111, 112, 113, 114, 115, 140, 141, 142, 143, 144, 145, 147] {
        assert_eq!(graph_value(id, &state), 0.0);
    }
}
