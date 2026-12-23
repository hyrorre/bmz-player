use super::*;

#[test]
fn first_axis_tick_preserves_default_digital_phase() {
    let mut snapshot = RenderSnapshot {
        skin_attempt: crate::snapshot::SkinAttemptState::resolved(
            bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7),
        ),
        ..Default::default()
    };
    let skin = SkinContext::default();
    let angle = |s: &RenderSnapshot| {
        play::build_play_skin_state(s, &skin, 300).skin_offsets.get(1).unwrap().r
    };
    // 200 frames of 1.5 ms contribute 400 ms of legacy input, minus 300 ms idle.
    snapshot
        .skin_offsets
        .set(1, crate::skin_offset::SkinOffsetValue { r: 16, ..Default::default() });
    snapshot.scratch_motion = Some((
        TimeUs(300_000),
        bmz_gameplay::session::ScratchMotion {
            held_us: [300_000, 0],
            signed_us: [300_000, 0],
            digital_delta_ms: [400, 0],
            ..Default::default()
        },
    ));
    assert_eq!(angle(&snapshot), 16);
    snapshot.analog_rotation[0] = (2.5, 2.5);
    assert_eq!(angle(&snapshot), 19);
}

#[test]
fn scratchangle_axis_replaces_only_synthetic_holds() {
    let angles = |json: &str, duration| {
        let doc: SkinDocument = serde_json::from_str(json).unwrap();
        let skin = SkinContext::from_manifest_and_document(SkinManifest::default(), doc, []);
        let snapshot = RenderSnapshot {
            skin_attempt: crate::snapshot::SkinAttemptState::resolved(
                bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K14),
            ),
            analog_rotation: [(90., 180.), (-90., 180.)],
            scratch_motion: Some((
                TimeUs(duration),
                bmz_gameplay::session::ScratchMotion {
                    held_us: [duration; 2],
                    signed_us: [duration; 2],
                    analog_held_us: [duration, duration - 100_000],
                    analog_signed_us: [duration, duration - 100_000],
                    digital_delta_ms: [0, 200],
                },
            )),
            ..Default::default()
        };
        let state = play::build_play_skin_state(&snapshot, &skin, 0);
        [1, 2].map(|id| state.skin_offsets.get(id).unwrap().r)
    };
    for (duration, default_angles, mixed_angles) in
        [(200_000, [56, 270], [10, 270]), (400_000, [23, 236], [20, 260])]
    {
        assert_eq!(angles(r#"{"type":1}"#, duration), default_angles);
        assert_eq!(
            angles(
                r#"{"type":1,"scratchangle":{"analog":false,"idle":50,"scratch":100,"player2":{"analog":true}}}"#,
                duration
            ),
            mixed_angles
        );
        assert_eq!(
            angles(
                r#"{"type":1,"scratchangle":{"idle":0,"scratch":100,"analogScale":0.5,"scratchDirection":"reverse","player2":{"analog":false}}}"#,
                duration
            ),
            [315, 360 - duration as i32 / 10000]
        );
        assert_eq!(
            angles(
                r#"{"type":1,"scratchangle":{"idle":0,"scratch":100,"scratchDirection":"clockwise","player2":{"analogScale":0.5}}}"#,
                duration
            ),
            [180, 260]
        );
    }
}

#[test]
fn scratchangle_merges_each_side_and_preserves_input_history() {
    let angles = |settings: &str| {
        let doc: SkinDocument =
            serde_json::from_str(&format!(r#"{{"type":1,"scratchangle":{settings}}}"#)).unwrap();
        let skin = SkinContext::from_manifest_and_document(SkinManifest::default(), doc, []);
        let mut snapshot = RenderSnapshot {
            skin_attempt: crate::snapshot::SkinAttemptState::resolved(
                bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K14),
            ),
            time: TimeUs(-1_000_000),
            scratch_motion: Some((
                TimeUs(1_200_000),
                bmz_gameplay::session::ScratchMotion {
                    // 600 ms idle, then 450 ms Up and 150 ms Down (reversed on 2P).
                    held_us: [600_000; 2],
                    signed_us: [300_000, -300_000],
                    ..Default::default()
                },
            )),
            ..Default::default()
        };
        for id in [1, 2] {
            snapshot
                .skin_offsets
                .set(id, crate::skin_offset::SkinOffsetValue { r: 42, ..Default::default() });
        }
        let state = play::build_play_skin_state(&snapshot, &skin, 1200);
        [1, 2].map(|id| state.skin_offsets.get(id).unwrap().r)
    };
    assert_eq!(angles("{}"), [42, 42]);
    assert_eq!(angles(r#"{"player1":{"idle":0,"scratch":0}}"#), [0, 42]);
    assert_eq!(
        angles(
            r#"{"idle":100,"scratch":200,"player2":{"idleDirection":"counterclockwise","scratchDirection":"reverse"}}"#
        ),
        [300, 180]
    );
    assert_eq!(
        angles(
            r#"{"idle":100,"scratch":200,"scratchDirection":"clockwise","player1":{"scratchDirection":"counterclockwise"},"player2":{"idle":0}}"#
        ),
        [0, 240]
    );
    assert_eq!(
        angles(r#"{"idleDirection":"counterclockwise","scratchDirection":"reverse"}"#),
        [100, 300]
    );
    assert_eq!(angles(r#"{"scratch":0}"#), [160, 160]);
    assert_eq!(angles(r#"{"idle":0}"#), [100, 260]);
    assert_eq!(
        angles(
            r#"{"idle":0,"scratchDirection":"clockwise","player2":{"scratchDirection":"counterclockwise"}}"#
        ),
        [160, 200]
    );
}

#[test]
fn kaleid_battle_numbers_and_scratch_speeds_use_independent_sides() {
    let doc: SkinDocument = serde_json::from_str(
        r#"{
        "type":1, "w":1280, "h":720,
        "scratchangle":{"idle":120,"scratch":540},
        "gauge2p":{"id":"p2","nodes":[],"parts":4,"range":0}
    }"#,
    )
    .unwrap();
    let skin = SkinContext::from_manifest_and_document(SkinManifest::default(), doc, []);
    let mut snapshot = RenderSnapshot {
        skin_attempt: crate::snapshot::SkinAttemptState::resolved(
            bmz_core::key_mode::PlayKeyModes::from_import(bmz_core::lane::KeyMode::K14),
        ),
        time: TimeUs(-1_000_000),
        play_elapsed_time: TimeUs(1_000_000),
        opponent: Some(crate::snapshot::OpponentRenderSnapshot {
            max_combo: 312,
            gauge: 66.9,
            judge_counts: DisplayJudgeCounts {
                pgreat: 501,
                great: 86,
                good: 27,
                bad: 5,
                poor: 3,
                empty_poor: 8,
            },
            ..Default::default()
        }),
        lane_cover: 0.25,
        lanecover_enabled: true,
        note_display_duration_ms: 550,
        ..Default::default()
    };
    let state = play::build_play_skin_state(&snapshot, &skin, 1000);
    let number = |id| crate::skin::lua_main_state_number(id, &state);
    for (id, expected) in
        [(125, 312), (127, 66), (130, 501), (131, 86), (132, 27), (133, 5), (134, 3)]
    {
        assert_eq!(number(id), expected, "ref {id}");
    }
    assert_eq!(number(15), number(14));
    assert_eq!(number(3313), number(313));
    assert_eq!(state.skin_offsets.get(1).unwrap().r, 240);
    assert_eq!(state.skin_offsets.get(2).unwrap().r, 240);
    snapshot.scratch_motion = Some((
        TimeUs(1_500_000),
        bmz_gameplay::session::ScratchMotion {
            held_us: [500_000, 500_000],
            signed_us: [500_000, -500_000],
            ..Default::default()
        },
    ));
    let state = play::build_play_skin_state(&snapshot, &skin, 1000);
    assert_eq!(state.skin_offsets.get(1).unwrap().r, 90);
    assert_eq!(state.skin_offsets.get(2).unwrap().r, 270);
    let ordinary = play::build_play_skin_state(&snapshot, &SkinContext::default(), 1000);
    assert_eq!(ordinary.skin_offsets, snapshot.skin_offsets);
}

#[test]
fn play_chart_length_is_independent_of_clock_and_note_display_duration() {
    for (length_ms, minute, second) in
        [(59_999, 0, 59), (60_000, 1, 0), (183_456, 3, 3), (3_600_000, 0, 0), (i64::MAX, 12, 55)]
    {
        for time_ms in [-2_000, 0, 40_000, 200_000] {
            let snapshot = RenderSnapshot {
                duration: TimeUs(70_000_000),
                skin_chart_length_ms: Some(length_ms),
                time: TimeUs(time_ms * 1_000),
                note_display_duration_ms: 500,
                ..Default::default()
            };
            let state = play::build_play_skin_state(&snapshot, &SkinContext::default(), 0);
            assert_eq!(crate::skin::lua_main_state_number(1163, &state), minute);
            assert_eq!(crate::skin::lua_main_state_number(1164, &state), second);
            assert_eq!(state.total_duration_ms, 500);
            assert_eq!(crate::skin::lua_main_state_number(161, &state), time_ms.max(0) / 60_000);
            assert_eq!(
                crate::skin::lua_main_state_number(162, &state),
                (time_ms.max(0) / 1_000) % 60
            );
            assert_eq!(
                crate::skin::lua_main_state_number(163, &state),
                (71_000 - time_ms).max(0) / 60_000
            );
            assert_eq!(
                crate::skin::lua_main_state_number(164, &state),
                ((71_000 - time_ms).max(0) / 1_000) % 60
            );
        }
    }
}

#[test]
fn missing_play_chart_length_does_not_fall_back_to_duration() {
    let snapshot = RenderSnapshot { duration: TimeUs(183_456_000), ..Default::default() };
    let state = play::build_play_skin_state(&snapshot, &SkinContext::default(), 0);
    for id in [1163, 1164] {
        assert_eq!(crate::skin::lua_main_state_number(id, &state), i64::from(i32::MIN));
    }
}

#[test]
fn skin_level_number_extracts_digits_without_requiring_numeric_label() {
    assert_eq!(skin_level_number("12"), 12);
    assert_eq!(skin_level_number("LV 10+"), 10);
    assert_eq!(skin_level_number("no level"), 0);
}

#[test]
fn skin_difficulty_code_matches_numeric_and_case_insensitive_names() {
    assert_eq!(skin_difficulty_code("1"), 1);
    assert_eq!(skin_difficulty_code(" hyper "), 3);
    assert_eq!(skin_difficulty_code("ANOTHER"), 4);
    assert_eq!(skin_difficulty_code("unknown"), 0);
}

#[test]
fn play_snapshot_exports_result_timing_numbers_without_a_visualizer() {
    let mut snapshot = RenderSnapshot::default();
    snapshot.play_note_graphs.timing_stats = Some((-0.75, 4.25));
    let state = play::build_play_skin_state(&snapshot, &SkinContext::default(), 0);
    assert_eq!(
        [374, 375, 376, 377].map(|id| crate::skin::lua_main_state_number(id, &state)),
        [0, -75, 4, 25]
    );
}

#[test]
fn play_skin_state_carries_frozen_rule_and_ln_score_policy() {
    let window = bmz_gameplay::judge::window::judge_windows_for_keymode_and_rule_mode(
        bmz_core::key_mode::RuleKeyMode::K9,
        bmz_gameplay::rule::RuleMode::Dx,
    )
    .note;
    let snapshot = RenderSnapshot {
        has_long_notes: Some(true),
        rule_mode_index: 2,
        ln_score_policy_index: Some(4),
        note_judge_window: Some(window),
        ..RenderSnapshot::default()
    };

    let state = play::build_play_skin_state(&snapshot, &SkinContext::default(), 0);

    assert_eq!(state.rule_mode_index, 2);
    assert_eq!(state.note_judge_window, Some(window));
    assert_eq!(state.ln_score_policy_index, Some(4));
    assert_eq!(state.ln_policy_setting_index, None);
    assert_eq!(state.chart_has_long_notes, Some(true));
    assert!(crate::skin::test_skin_ops(&[173], &[], &state));
    assert!(!crate::skin::test_skin_ops(&[172], &[], &state));

    let no_ln_state = play::build_play_skin_state(
        &RenderSnapshot { has_long_notes: Some(false), ..RenderSnapshot::default() },
        &SkinContext::default(),
        0,
    );
    assert!(crate::skin::test_skin_ops(&[172], &[], &no_ln_state));
    assert!(!crate::skin::test_skin_ops(&[173], &[], &no_ln_state));
}

#[test]
fn lr2_judgetimer_limits_bomb_judgements() {
    assert!(judge_starts_bomb(Some(0), 1));
    assert!(judge_starts_bomb(Some(1), 1));
    assert!(!judge_starts_bomb(Some(2), 1));
    assert!(judge_starts_bomb(Some(3), 3));
    assert!(!judge_starts_bomb(None, 3));
}

#[test]
fn play_plan_renders_long_note_body() {
    let mut snapshot = RenderSnapshot::default();
    snapshot.visible_long_notes.push(VisibleLongNote {
        lane: Lane::Key4,
        mode: bmz_chart::model::LongNoteMode::Ln,
        head_y: 0.1,
        tail_y: 0.7,
        tail_clipped: false,
        alpha: 1.0,
        body_state: LongBodyState::Inactive,
    });

    let plan = DrawPlan::from_scene(&AppSceneSnapshot::Play(snapshot));

    // 胴体は LONG_NOTE_BODY_COLOR の Rect。終端(tail)が始端(head)より画面上方にある。
    let body = plan.commands.iter().find_map(|command| match command {
        DrawCommand::Rect { rect, color } if *color == LONG_NOTE_BODY_COLOR => Some(*rect),
        _ => None,
    });
    let body = body.expect("long note body rect should be present");
    assert!(body.height > NOTE_HEIGHT, "body should be taller than a tap note");
    let board = Rect { x: 0.18, y: 0.05, width: 0.64, height: 0.9 };
    assert!(approx_eq(body.y, play_object_y(board, 0.0, 0.7)));
    assert!(approx_eq(body.y + body.height, play_object_y(board, 0.0, 0.1)));
}

#[test]
fn play_plan_colors_long_note_body_by_mode() {
    let mut snapshot = RenderSnapshot::default();
    snapshot.visible_long_notes.push(VisibleLongNote {
        lane: Lane::Key4,
        mode: LongNoteMode::Cn,
        head_y: 0.1,
        tail_y: 0.7,
        tail_clipped: false,
        alpha: 1.0,
        body_state: LongBodyState::Inactive,
    });
    snapshot.visible_long_notes.push(VisibleLongNote {
        lane: Lane::Key6,
        mode: LongNoteMode::Hcn,
        head_y: 0.1,
        tail_y: 0.7,
        tail_clipped: false,
        alpha: 1.0,
        body_state: LongBodyState::Inactive,
    });

    let plan = DrawPlan::from_scene(&AppSceneSnapshot::Play(snapshot));

    assert!(plan.commands.iter().any(
        |command| matches!(command, DrawCommand::Rect { color, .. } if *color == CN_BODY_COLOR)
    ));
    assert!(plan.commands.iter().any(
        |command| matches!(command, DrawCommand::Rect { color, .. } if *color == HCN_BODY_COLOR)
    ));
}

#[test]
fn constant_clipping_fills_the_default_tail_without_drawing_a_cap() {
    for mode in [LongNoteMode::Ln, LongNoteMode::Cn, LongNoteMode::Hcn, LongNoteMode::Hln] {
        let render = |clipped| {
            let plan = DrawPlan::from_scene(&constant_long_scene(mode, clipped));
            let caps = images_for_texture(&plan, DEFAULT_NOTE_TEXTURE);
            let body = plan.commands.iter().find_map(|command| match command {
                DrawCommand::Rect { rect, color } if *color == long_note_body_color(mode) => {
                    Some(*rect)
                }
                _ => None,
            });
            (caps, body.unwrap())
        };
        let (full_caps, full_body) = render(false);
        let (caps, body) = render(true);
        assert_eq!(full_caps.len(), 2);
        assert_eq!(caps, full_caps[..1]);
        assert!(approx_eq(body.y, full_caps[1].y));
        assert!(approx_eq(body.y + body.height, full_body.y + full_body.height));
    }
}

fn constant_long_scene(mode: LongNoteMode, tail_clipped: bool) -> AppSceneSnapshot {
    let mut snapshot = RenderSnapshot { show_ln_tail_cap: true, ..Default::default() };
    snapshot.visible_long_notes.push(VisibleLongNote {
        lane: Lane::Key1,
        mode,
        head_y: 0.0,
        tail_y: 0.5,
        tail_clipped,
        alpha: 1.0,
        body_state: LongBodyState::Processing,
    });
    snapshot
        .skin_offsets
        .set(30, crate::skin_offset::SkinOffsetValue { w: 5, h: 3, ..Default::default() });
    AppSceneSnapshot::Play(snapshot)
}

fn images_for_texture(plan: &DrawPlan, id: TextureId) -> Vec<Rect> {
    plan.commands
        .iter()
        .filter_map(|command| match command {
            DrawCommand::Image { rect, texture, .. } if *texture == id => Some(*rect),
            _ => None,
        })
        .collect()
}

#[test]
fn constant_clipping_fills_the_resized_document_tail_and_keeps_the_held_head() {
    let document = serde_json::from_value(serde_json::json!({
        "type":0, "w":100, "h":100,
        "source":[{"id":1,"path":"note.png"}],
        "image":[{"id":"note","src":1,"w":1,"h":1}],
        "note":{"id":"lanes","note":["note"],"size":[10],
                "dst":[{"x":10,"y":20,"w":20,"h":60}]},
        "destination":[{"id":"lanes","offsetcenter":9,"offset":30}]
    }))
    .unwrap();
    let skin = SkinContext::from_manifest_and_document(
        SkinManifest::default(),
        document,
        [SkinDocumentTexture {
            source_id: "1".into(),
            texture: SkinTextureId(78),
            source_size: SkinImageSize { width: 1.0, height: 1.0 },
        }],
    );
    for mode in [LongNoteMode::Ln, LongNoteMode::Cn, LongNoteMode::Hcn, LongNoteMode::Hln] {
        let render = |clipped| {
            let plan = DrawPlan::from_scene_with_skin(
                &constant_long_scene(mode, clipped),
                &skin,
                &mut crate::skin::DynamicTimerRuntime::default(),
            );
            images_for_texture(&plan, TextureId(78))
        };
        let full = render(false);
        let clipped = render(true);
        assert_eq!(full.len(), 3);
        assert_eq!(clipped.len(), 2);
        assert_eq!(clipped[1], full[1]);
        assert!(approx_eq(clipped[1].height, 0.13));
        assert!(approx_eq(clipped[0].y, full[2].y));
        assert!(approx_eq(clipped[0].y + clipped[0].height, clipped[1].y));
    }
}

#[test]
fn play_plan_includes_lanes_notes_and_bar_lines() {
    let mut snapshot = RenderSnapshot::default();
    snapshot.visible_notes[Lane::Key1.index()].push(VisibleNote {
        lane: Lane::Key1,
        time: TimeUs(1_000),
        y: 0.5,
        alpha: 1.0,
        kind: NoteVisualKind::Tap,
        processed_judge: None,
        pms_miss_fall: None,
    });
    snapshot.bar_lines.push(VisibleBarLine {
        time: TimeUs(900),
        y: 0.25,
        alpha: 1.0,
        label: String::new(),
    });

    let plan = DrawPlan::from_scene(&AppSceneSnapshot::Play(snapshot));

    assert!(plan.commands.len() >= LANE_COUNT + 3);
    assert!(plan.commands.iter().any(|command| matches!(
        command,
        DrawCommand::Image { texture, tint, .. }
            if *texture == DEFAULT_NOTE_TEXTURE && *tint == skin_image_tint(Lane::Key1)
    )));
}

#[test]
fn play_plan_applies_constant_fade_alpha_to_notes() {
    let mut snapshot = RenderSnapshot::default();
    snapshot.visible_notes[Lane::Key1.index()].push(VisibleNote {
        lane: Lane::Key1,
        time: TimeUs(1_000),
        y: 0.5,
        alpha: 0.25,
        kind: NoteVisualKind::Tap,
        processed_judge: None,
        pms_miss_fall: None,
    });

    let plan = DrawPlan::from_scene(&AppSceneSnapshot::Play(snapshot));

    assert!(plan.commands.iter().any(|command| matches!(
        command,
        DrawCommand::Image { texture, tint, .. }
            if *texture == DEFAULT_NOTE_TEXTURE && approx_eq(tint.a, 0.25)
    )));
}

#[test]
fn play_plan_renders_judge_area_and_processed_note_fallback() {
    let mut snapshot = RenderSnapshot {
        judge_area: true,
        judge_area_key_y: [0.02, 0.04, 0.08, 0.12, 0.2],
        judge_area_scratch_y: [0.03, 0.06, 0.1, 0.15, 0.25],
        mark_processed_note: true,
        ..RenderSnapshot::default()
    };
    snapshot.visible_notes[Lane::Key1.index()].push(VisibleNote {
        lane: Lane::Key1,
        time: TimeUs(1_000),
        y: 0.5,
        alpha: 1.0,
        kind: NoteVisualKind::Tap,
        processed_judge: Some(Judge::PGreat),
        pms_miss_fall: None,
    });
    snapshot.visible_notes[Lane::Key1.index()].push(VisibleNote {
        lane: Lane::Key1,
        time: TimeUs(2_000),
        y: 0.6,
        alpha: 0.5,
        kind: NoteVisualKind::Invisible,
        processed_judge: None,
        pms_miss_fall: None,
    });

    let plan = DrawPlan::from_scene(&AppSceneSnapshot::Play(snapshot));

    assert!(plan.commands.iter().any(|command| matches!(
        command,
        DrawCommand::Rect { color, .. } if *color == Color::rgba(0.0, 0.0, 1.0, 0.125)
    )));
    assert!(plan.commands.iter().any(|command| matches!(
        command,
        DrawCommand::Rect { color, .. } if *color == Color::rgb(0.0, 1.0, 1.0)
    )));
    assert_eq!(
        plan.commands.iter().filter(|command| matches!(
            command,
            DrawCommand::Rect { color, .. } if *color == Color::rgba(1.0, 165.0 / 255.0, 0.0, 0.5)
        )).count(),
        4
    );
}

#[test]
fn play_plan_uses_note_textures_by_lane() {
    let mut snapshot = RenderSnapshot::default();
    snapshot.visible_notes[Lane::Scratch.index()].push(VisibleNote {
        lane: Lane::Scratch,
        time: TimeUs(1_000),
        y: 0.5,
        alpha: 1.0,
        kind: NoteVisualKind::Tap,
        processed_judge: None,
        pms_miss_fall: None,
    });
    snapshot.visible_notes[Lane::Key1.index()].push(VisibleNote {
        lane: Lane::Key1,
        time: TimeUs(1_000),
        y: 0.5,
        alpha: 1.0,
        kind: NoteVisualKind::Tap,
        processed_judge: None,
        pms_miss_fall: None,
    });
    snapshot.visible_notes[Lane::Key2.index()].push(VisibleNote {
        lane: Lane::Key2,
        time: TimeUs(1_000),
        y: 0.5,
        alpha: 1.0,
        kind: NoteVisualKind::Tap,
        processed_judge: None,
        pms_miss_fall: None,
    });

    let plan = DrawPlan::from_scene(&AppSceneSnapshot::Play(snapshot));

    assert!(plan.commands.iter().any(|command| matches!(
        command,
        DrawCommand::Image { texture, .. } if *texture == DEFAULT_SCRATCH_NOTE_TEXTURE
    )));
    assert!(plan.commands.iter().any(|command| matches!(
        command,
        DrawCommand::Image { texture, .. } if *texture == DEFAULT_NOTE_TEXTURE
    )));
    assert!(plan.commands.iter().any(|command| matches!(
        command,
        DrawCommand::Image { texture, .. } if *texture == DEFAULT_KEY_EVEN_NOTE_TEXTURE
    )));
}

#[test]
fn result_plan_uses_skin_document_for_result_and_course_result_types() {
    use crate::scene::ResultSnapshot;
    use crate::skin::SkinTextureId;
    use crate::snapshot::{FastSlowJudgeCounts, ResultGaugeGraphPoint, ResultGraphSnapshot};
    use bmz_core::clear::ClearType;

    for skin_type in [7, 15] {
        let json = r#"{
                "type": __TYPE__,
                "name": "test",
                "w": 100,
                "h": 100,
                "source": [{"id": 1, "path": "x.png"}],
                "image": [{"id": "logo", "src": 1, "x": 0, "y": 0, "w": 8, "h": 8}],
                "gaugegraph": [{"id": "graph"}],
                "destination": [
                    {"id": "logo", "dst": [{"x": 0, "y": 0, "w": 8, "h": 8}]},
                    {"id": "graph", "dst": [{"x": 0, "y": 8, "w": 100, "h": 80}]}
                ]
            }"#
        .replace("__TYPE__", &skin_type.to_string());
        let document: crate::skin::SkinDocument = serde_json::from_str(&json).unwrap();
        let manifest: SkinManifest = SkinManifest::default();
        let source_texture = crate::skin::SkinDocumentTexture {
            source_id: "1".to_string(),
            texture: SkinTextureId(99),
            source_size: crate::skin::SkinImageSize { width: 64.0, height: 64.0 },
        };
        let skin = SkinContext::from_manifest_and_document(manifest, document, [source_texture]);
        let snapshot = ResultSnapshot {
            chart_md5: None,
            chart_sha256: None,
            screen_size: [0, 0],
            last_played_at: None,
            lr2_progress: Default::default(),
            operating_time_ms: 0,
            player_name: String::new(),
            effective_target_name: None,
            target: Default::default(),
            current_fps: 0,
            skin_input: Default::default(),
            skin_attempt: Default::default(),
            skin_offsets: Default::default(),
            mouse_position: None,
            skin_cursor_hidden: false,
            hispeed_auto_adjust: false,
            assist_flags: [false; 7],
            assist_extra_note_depth: 0,
            assist_mine_mode: 0,
            assist_scroll_mode: 0,
            assist_long_note_mode: 0,
            auto_scratch: false,
            clear_type: ClearType::Normal,
            result_failed: false,
            autoplay: false,
            arrange: "NORMAL".to_string(),
            arrange_2p: "NORMAL".to_string(),
            double_option: "OFF".to_string(),
            lane_shuffle_pattern: Vec::new(),
            ex_score: 100,
            ex_score_rate: 0.5,
            max_combo: 50,
            bp: 0,
            cb: 0,
            gauge_value: 80.0,
            gauge_type: bmz_core::clear::GaugeType::Normal as i32,
            total_notes: 100,
            lane_scores: [None; bmz_core::lane::LANE_COUNT],
            duration_ms: 0,
            note_display_duration_ms: None,
            initial_bpm: 0.0,
            min_bpm: 0.0,
            max_bpm: 0.0,
            main_bpm: 0.0,
            total_gauge: 0.0,
            judge_rank: None,
            note_judge_window: None,

            has_long_notes: false,
            ln_mode_index: 0,
            rule_mode_index: 0,
            ln_score_policy_index: Some(0),
            result_gauge_graph_type: bmz_core::clear::GaugeType::Normal as i32,
            result_panel: 0,
            result_panel_changed_at_ms: None,
            favorite_chart: false,
            favorite_song: false,
            judge_counts: DisplayJudgeCounts::default(),
            fast_slow_counts: FastSlowJudgeCounts::default(),
            score_save_enabled: false,
            score_history_id: 0,
            replay_saved: false,
            replay_slots: [false; 4],
            saved_replay_slots: [false; 4],
            best_ex_score: None,
            best_clear_type: None,
            target_ex_score: None,
            best_max_combo: None,
            target_max_combo: None,
            best_bp: None,
            target_bp: None,
            previous_best_ex_score: None,
            previous_best_clear_type: None,
            previous_best_max_combo: None,
            previous_best_bp: None,
            target_clear_type: None,
            elapsed_time: TimeUs(1_500_000),
            fadeout_elapsed: None,
            title: String::new(),
            subtitle: String::new(),
            artist: String::new(),
            subartist: String::new(),
            genre: String::new(),
            difficulty_name: String::new(),
            play_level: String::new(),
            table_text_primary: String::new(),
            table_text_secondary: String::new(),
            table_text_fallback: String::new(),
            difficulty_tables: Default::default(),
            stagefile_background: false,
            stagefile_image_size: None,
            course_stage: None,
            course_titles: Default::default(),
            course_levels: [None; 10],
            battle_opponent: None,
            course_result: Default::default(),
            graph: std::sync::Arc::new(ResultGraphSnapshot {
                gauge_points: vec![
                    ResultGaugeGraphPoint {
                        value: 20.0,
                        max: 100.0,
                        border: 80.0,
                        gauge_type: bmz_core::clear::GaugeType::Normal as i32,
                        ..Default::default()
                    },
                    ResultGaugeGraphPoint {
                        value: 80.0,
                        max: 100.0,
                        border: 80.0,
                        gauge_type: bmz_core::clear::GaugeType::Normal as i32,
                        ..Default::default()
                    },
                ],
                ..Default::default()
            }),
            overlay: crate::snapshot::OverlaySnapshot::default(),
            ir: crate::scene::ResultIrSnapshot::default(),
            player_stats: crate::scene::PlayerStatsSnapshot::default(),
        };

        let plan = DrawPlan::from_scene_with_skin(
            &AppSceneSnapshot::Result(snapshot),
            &skin,
            &mut crate::skin::DynamicTimerRuntime::default(),
        );

        assert!(plan.commands.iter().any(|command| matches!(
            command,
            DrawCommand::Image { texture, .. } if *texture == TextureId(99)
        )));
        assert!(
            plan.commands
                .iter()
                .any(|command| matches!(command, DrawCommand::RectBatch { cache: Some(_), .. }))
        );
    }
}

#[test]
fn result_snapshot_custom_offset_adjusts_destination_geometry_and_alpha() {
    let document: SkinDocument = serde_json::from_str(
        r#"
            {
                "type": 7,
                "w": 100, "h": 100,
                "source": [{ "id": "src", "path": "a.png" }],
                "image": [{ "id": "img", "src": "src", "w": 10, "h": 10 }],
                "destination": [
                    { "id": "img", "offset": 42, "dst": [
                        { "time": 0, "x": 10, "y": 20, "w": 30, "h": 40, "a": 200 }
                    ]}
                ]
            }
            "#,
    )
    .unwrap();
    let skin = SkinContext::from_manifest_and_document(
        SkinManifest::default(),
        document,
        [SkinDocumentTexture {
            source_id: "src".to_string(),
            texture: SkinTextureId(99),
            source_size: SkinImageSize { width: 10.0, height: 10.0 },
        }],
    );
    let AppSceneSnapshot::Result(mut snapshot) = crate::sample::sample_result_scene() else {
        panic!()
    };
    snapshot
        .skin_offsets
        .set(42, crate::skin_offset::SkinOffsetValue { x: 6, y: 8, w: 10, h: 12, r: 0, a: -50 });

    let plan = DrawPlan::from_scene_with_skin(
        &AppSceneSnapshot::Result(snapshot),
        &skin,
        &mut crate::skin::DynamicTimerRuntime::default(),
    );

    let command = plan
            .commands
            .iter()
            .find(|command| {
                matches!(command, DrawCommand::Image { texture, .. } if *texture == TextureId(99))
            })
            .expect("custom result destination should render");
    let DrawCommand::Image { rect, tint, .. } = command else { unreachable!() };
    assert!((rect.x - 0.11).abs() < 0.0001);
    assert!((rect.y - 0.26).abs() < 0.0001);
    assert!((rect.width - 0.4).abs() < 0.0001);
    assert!((rect.height - 0.52).abs() < 0.0001);
    assert!((tint.a - 150.0 / 255.0).abs() < 0.0001);
}

#[test]
fn course_result_plan_supplies_course_titles_to_skin_document() {
    let document: SkinDocument = serde_json::from_str(
        r#"{
                "type": 15,
                "name": "test",
                "w": 100,
                "h": 100,
                "text": [{"id": "course1", "size": 10, "ref": 150}],
                "destination": [
                    {"id": "course1", "dst": [{"x": 0, "y": 0, "w": 100, "h": 10}]}
                ]
            }"#,
    )
    .unwrap();
    let skin = SkinContext::from_manifest_and_document(
        SkinManifest::default(),
        document,
        std::iter::empty(),
    );
    let AppSceneSnapshot::Result(mut snapshot) = crate::sample::sample_result_scene() else {
        panic!("sample result scene");
    };
    snapshot.course_titles[0] = "Stage One".to_string();

    let plan = DrawPlan::from_scene_with_skin(
        &AppSceneSnapshot::Result(snapshot),
        &skin,
        &mut crate::skin::DynamicTimerRuntime::default(),
    );

    assert!(
        plan.commands.iter().any(
            |command| matches!(command, DrawCommand::Text { text, .. } if text == "Stage One")
        )
    );
}

#[test]
fn result_plan_supplies_result_judge_graph_data_to_skin_document() {
    use crate::scene::ResultSnapshot;
    use crate::snapshot::{FastSlowJudgeCounts, ResultGraphSnapshot, ResultJudgeGraphBucket};
    use bmz_core::clear::ClearType;

    let document: crate::skin::SkinDocument = serde_json::from_str(
        r#"{
                "type": 7,
                "name": "test",
                "w": 100,
                "h": 100,
                "judgegraph": [{"id": "jg", "type": 1, "backTexOff": 1, "delay": 0, "noGap": 1}],
                "destination": [
                    {"id": "jg", "dst": [{"x": 0, "y": 0, "w": 100, "h": 50}]}
                ]
            }"#,
    )
    .unwrap();
    let skin = SkinContext::from_manifest_and_document(
        SkinManifest::default(),
        document,
        std::iter::empty(),
    );
    let snapshot = ResultSnapshot {
        chart_md5: None,
        chart_sha256: None,
        screen_size: [0, 0],
        last_played_at: None,
        lr2_progress: Default::default(),
        operating_time_ms: 0,
        player_name: String::new(),
        effective_target_name: None,
        target: Default::default(),
        current_fps: 0,
        skin_input: Default::default(),
        skin_attempt: Default::default(),
        skin_offsets: Default::default(),
        mouse_position: None,
        skin_cursor_hidden: false,
        hispeed_auto_adjust: false,
        assist_flags: [false; 7],
        assist_extra_note_depth: 0,
        assist_mine_mode: 0,
        assist_scroll_mode: 0,
        assist_long_note_mode: 0,
        auto_scratch: false,
        clear_type: ClearType::Normal,
        result_failed: false,
        autoplay: false,
        arrange: "NORMAL".to_string(),
        arrange_2p: "NORMAL".to_string(),
        double_option: "OFF".to_string(),
        lane_shuffle_pattern: Vec::new(),
        ex_score: 100,
        ex_score_rate: 0.5,
        max_combo: 50,
        bp: 0,
        cb: 0,
        gauge_value: 80.0,
        gauge_type: bmz_core::clear::GaugeType::Normal as i32,
        total_notes: 100,
        lane_scores: [None; bmz_core::lane::LANE_COUNT],
        duration_ms: 0,
        note_display_duration_ms: None,
        initial_bpm: 0.0,
        min_bpm: 0.0,
        max_bpm: 0.0,
        main_bpm: 0.0,
        total_gauge: 0.0,
        judge_rank: None,
        note_judge_window: None,

        has_long_notes: false,
        ln_mode_index: 0,
        rule_mode_index: 0,
        ln_score_policy_index: Some(0),
        result_gauge_graph_type: bmz_core::clear::GaugeType::Normal as i32,
        result_panel: 0,
        result_panel_changed_at_ms: None,
        favorite_chart: false,
        favorite_song: false,
        judge_counts: DisplayJudgeCounts::default(),
        fast_slow_counts: FastSlowJudgeCounts::default(),
        score_save_enabled: false,
        score_history_id: 0,
        replay_saved: false,
        replay_slots: [false; 4],
        saved_replay_slots: [false; 4],
        best_ex_score: None,
        best_clear_type: None,
        target_ex_score: None,
        best_max_combo: None,
        target_max_combo: None,
        best_bp: None,
        target_bp: None,
        previous_best_ex_score: None,
        previous_best_clear_type: None,
        previous_best_max_combo: None,
        previous_best_bp: None,
        target_clear_type: None,
        elapsed_time: TimeUs(0),
        fadeout_elapsed: None,
        title: String::new(),
        subtitle: String::new(),
        artist: String::new(),
        subartist: String::new(),
        genre: String::new(),
        difficulty_name: String::new(),
        play_level: String::new(),
        table_text_primary: String::new(),
        table_text_secondary: String::new(),
        table_text_fallback: String::new(),
        difficulty_tables: Default::default(),
        stagefile_background: false,
        stagefile_image_size: None,
        course_stage: None,
        course_titles: Default::default(),
        course_levels: [None; 10],
        battle_opponent: None,
        course_result: Default::default(),
        graph: std::sync::Arc::new(ResultGraphSnapshot {
            judge_graph_density: vec![1, 3, 2],
            judge_graph_buckets: vec![ResultJudgeGraphBucket { values: [0, 0, 1, 0, 0, 0] }],
            ..ResultGraphSnapshot::default()
        }),
        overlay: crate::snapshot::OverlaySnapshot::default(),
        ir: crate::scene::ResultIrSnapshot::default(),
        player_stats: crate::scene::PlayerStatsSnapshot::default(),
    };

    let plan = DrawPlan::from_scene_with_skin(
        &AppSceneSnapshot::Result(snapshot),
        &skin,
        &mut crate::skin::DynamicTimerRuntime::default(),
    );

    assert!(plan.commands.iter().any(|command| {
        draw_command_has_rect_color(command, |Color { r, g, b, .. }| {
            (*r - 0.0).abs() < 0.01 && (*g - 1.0).abs() < 0.01 && (*b - 0.53).abs() < 0.01
        })
    }));
}

#[test]
fn result_skin_state_sets_beatoraja_result_timers() {
    let AppSceneSnapshot::Result(mut snapshot) = crate::sample::sample_result_scene() else {
        panic!("sample result scene");
    };
    snapshot.elapsed_time = TimeUs(500_000);

    let pending = build_result_skin_draw_state(&snapshot, 1000);
    assert_eq!(pending.result_graph_begin_ms, Some(500));
    assert_eq!(pending.result_graph_end_ms, Some(500));
    assert_eq!(pending.result_update_score_ms, None);

    snapshot.elapsed_time = TimeUs(1_500_000);
    let active = build_result_skin_draw_state(&snapshot, 1000);
    assert_eq!(active.result_update_score_ms, Some(500));

    let immediate = build_result_skin_draw_state(&snapshot, 0);
    assert_eq!(immediate.result_update_score_ms, Some(1500));
}

#[test]
fn result_skin_state_maps_arrange_option() {
    let AppSceneSnapshot::Result(mut snapshot) = crate::sample::sample_result_scene() else {
        panic!("sample result scene");
    };
    snapshot.arrange = "S-RANDOM-EX".to_string();
    snapshot.arrange_2p = "MF-RANDOM".to_string();
    snapshot.double_option = "FLIP".to_string();

    let state = build_result_skin_draw_state(&snapshot, 0);

    assert_eq!(state.select_arrange_index, 9);
    assert_eq!(state.select_arrange_2p_index, 2);
    assert_eq!(state.select_double_option_index, 1);
    assert_eq!(state.result_arrange_index, 9);
    assert_eq!(state.result_arrange_2p_index, 2);
    assert_eq!(state.select_extended_arrange_index, 9);
    assert_eq!(state.select_extended_arrange_2p_index, 11);
    assert_eq!(state.result_extended_arrange_index, 9);
    assert_eq!(state.result_extended_arrange_2p_index, 11);
}

#[test]
fn result_skin_state_maps_favorites_as_two_state_indices() {
    let AppSceneSnapshot::Result(mut snapshot) = crate::sample::sample_result_scene() else {
        panic!("sample result scene");
    };

    let not_favorite = build_result_skin_draw_state(&snapshot, 0);
    assert_eq!(not_favorite.result_favorite_chart, Some(false));
    assert_eq!(not_favorite.result_favorite_song, Some(false));

    snapshot.favorite_chart = true;
    snapshot.favorite_song = true;
    let favorite = build_result_skin_draw_state(&snapshot, 0);
    assert_eq!(favorite.result_favorite_chart, Some(true));
    assert_eq!(favorite.result_favorite_song, Some(true));
}

#[test]
fn play_and_result_resolve_random_refs_at_the_time_the_lanes_are_shuffled() {
    use bmz_core::key_mode::{KeyTransformation, SourceKeyMode};
    use bmz_core::lane::{LEGACY_LANE_COUNT, Lane};

    // RANDOM-EX swaps scratch and key 1. 7→9 runs afterwards, so key 1
    // still refers to scratch (8), not key 9. Padded entries are not lanes.
    let mut pattern: Vec<u8> = (0..LEGACY_LANE_COUNT as u8).collect();
    pattern.swap(Lane::Scratch.index(), Lane::Key1.index());
    for (change, p2) in [
        (KeyTransformation::SevenToNine { keep_seven_key_rules: true }, 0),
        (KeyTransformation::SevenToNine { keep_seven_key_rules: false }, 0),
        (KeyTransformation::OpponentBattle, 0),
        (KeyTransformation::DoubleBattle { auto_scratch: false }, 1),
        (KeyTransformation::SpToDp, 1),
    ] {
        let modes = bmz_core::key_mode::PlayKeyModes::try_new(SourceKeyMode::K7, change).unwrap();
        let play = RenderSnapshot {
            skin_attempt: crate::snapshot::SkinAttemptState::resolved(modes),
            arrange: "RANDOM-EX".into(),
            arrange_2p: "RANDOM".into(),
            lane_shuffle_pattern: pattern.clone(),
            ..Default::default()
        };
        let AppSceneSnapshot::Result(mut result) = crate::sample::sample_result_scene() else {
            unreachable!()
        };
        result.skin_attempt = play.skin_attempt;
        result.arrange.clone_from(&play.arrange);
        result.arrange_2p.clone_from(&play.arrange_2p);
        result.lane_shuffle_pattern.clone_from(&play.lane_shuffle_pattern);
        let playing = play::build_play_skin_state(&play, &SkinContext::default(), 0);
        let finished = build_result_skin_draw_state(&result, 0);
        for refs in [playing.random_lane_refs, finished.random_lane_refs] {
            assert_eq!(
                [refs[0], refs[7], refs[8], refs[9], refs[10]],
                [8, 0, 0, 1, p2],
                "{change:?}"
            );
        }
    }
}

#[test]
fn result_skin_state_maps_random_lane_pattern() {
    let AppSceneSnapshot::Result(mut snapshot) = crate::sample::sample_result_scene() else {
        panic!("sample result scene");
    };
    let mut pattern = (0..bmz_core::lane::LANE_COUNT as u8).collect::<Vec<_>>();
    pattern[bmz_core::lane::Lane::Key1.index()] = bmz_core::lane::Lane::Key7.index() as u8;
    snapshot.arrange = "RANDOM".to_string();
    snapshot.lane_shuffle_pattern = pattern;

    let state = build_result_skin_draw_state(&snapshot, 0);

    assert_eq!(state.result_arrange_index, 2);
    assert_eq!(state.random_lane_refs[0], 7);
}

#[test]
fn result_skin_state_maps_effective_long_note_state() {
    let AppSceneSnapshot::Result(mut snapshot) = crate::sample::sample_result_scene() else {
        panic!("sample result scene");
    };
    snapshot.has_long_notes = true;
    snapshot.ln_mode_index = 2;
    snapshot.rule_mode_index = 1;
    snapshot.ln_score_policy_index = Some(5);
    let window = bmz_gameplay::judge::model::JudgeWindow::symmetric(
        8_333, 16_666, 58_333, 100_000, 500_000, 100_000,
    );
    snapshot.note_judge_window = Some(window);

    let state = build_result_skin_draw_state(&snapshot, 0);

    assert_eq!(state.chart_has_long_notes, Some(true));
    assert_eq!(state.result_ln_mode_index, Some(2));
    assert_eq!(state.rule_mode_index, 1);
    assert_eq!(state.ln_score_policy_index, Some(5));
    assert_eq!(state.note_judge_window, Some(window));
}

#[test]
fn course_result_skin_state_supplies_lr2_course_stage_levels() {
    let AppSceneSnapshot::Result(mut snapshot) = crate::sample::sample_result_scene() else {
        panic!("sample result scene");
    };
    snapshot.course_levels[0] = Some(12);
    let state = build_result_skin_draw_state(&snapshot, 0);
    assert_eq!(state.select_course_levels[..2], [Some(12), None]);
}
