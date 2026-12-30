use super::*;
use bmz_core::key_mode::LayoutKeyMode;

pub(super) fn skin_lane_height_px(
    skin: &SkinContext,
    key_mode: LayoutKeyMode,
    fallback_canvas_h: f32,
) -> f32 {
    skin.document()
        .and_then(|document| {
            let enabled_options = document.enabled_options();
            document.note_lane_area(Lane::Key1, key_mode, &enabled_options).map(|area| {
                if document.note.as_ref().is_some_and(|note| note.lr2_horizontal) {
                    (1.0 - area.x).max(0.0) * document.w.max(1) as f32
                } else {
                    area.height * fallback_canvas_h
                }
            })
        })
        .unwrap_or(fallback_canvas_h)
}

pub(super) fn skin_lift_offset_px(lift: f32, lane_h: f32) -> i32 {
    (lift * lane_h).round() as i32
}

pub(super) fn skin_lanecover_offset_px(lane_cover: f32, _lift: f32, lane_h: f32) -> i32 {
    (-(lane_h * lane_cover.clamp(0.0, 1.0))).round() as i32
}

pub(super) fn lane_cover_bottom_progress(lane_cover: f32, lift: f32) -> f32 {
    let lift = lift.clamp(0.0, 1.0);
    let visible = (1.0 - lift).max(f32::EPSILON);
    ((visible - lane_cover.clamp(0.0, visible)) / visible).clamp(0.0, 1.0)
}

pub(super) fn skin_hidden_cover_offset_px(lift: f32, hidden_cover: f32, lane_h: f32) -> i32 {
    ((1.0 - lift) * hidden_cover * lane_h).round() as i32
}

pub(super) fn push_judge_line(
    skin_manifest: &SkinManifest,
    commands: &mut Vec<DrawCommand>,
    board: Rect,
    lift: f32,
) {
    let image = skin_manifest.play_judge_line_image();
    let line_y = judge_line_y(board, lift);
    append_skin_render_items(
        commands,
        &[SkinRenderItem::Image {
            texture: SkinTextureId(image.texture),
            rect: Rect { x: board.x, y: line_y, width: board.width, height: 0.006 },
            uv: image.uv,
            tint: skin_image_tint(Lane::Key1),
            blend: BlendMode::Normal,
            scale: image.scale,
            border: image.border,
            source_size: image.source_size,
            sampling: crate::plan::ImageSampling::Nearest,
        }],
    );
}

pub(super) fn note_rect_y(board: Rect, lift: f32, progress_to_hit: f32) -> f32 {
    play_object_y(board, lift, progress_to_hit) - NOTE_HEIGHT
}

pub(super) fn play_object_y(board: Rect, lift: f32, progress_to_hit: f32) -> f32 {
    let judge_y = judge_line_y(board, lift);
    judge_y - progress_to_hit.clamp(0.0, 1.0) * (judge_y - board.y)
}

pub(super) fn push_play_bar_line(
    commands: &mut Vec<DrawCommand>,
    skin: &SkinContext,
    skin_state: &crate::skin::SkinDrawState,
    key_mode: LayoutKeyMode,
    board: Rect,
    lift: f32,
    bar: &crate::snapshot::VisibleBarLine,
    skin_offsets: &SkinOffsetValues,
) {
    let start = commands.len();
    let items = skin.document_bar_line_items(bar.y, key_mode, skin_state);
    if items.is_empty() {
        if skin.document().is_none() {
            push_bar_line_rect_geometry(commands, board, lift, bar.y, skin_offsets);
        }
    } else {
        let items = skin.apply_play_skin_global_offset(items, skin_state);
        append_skin_render_items(commands, &items);
    }
    apply_bar_line_alpha_offset(&mut commands[start..], skin_offsets);
    apply_draw_command_alpha(&mut commands[start..], bar.alpha);
}

pub(super) fn push_play_aux_lines(
    commands: &mut Vec<DrawCommand>,
    skin: &SkinContext,
    skin_state: &crate::skin::SkinDrawState,
    snapshot: &RenderSnapshot,
    mut board: Rect,
    notes: Option<&crate::skin::PreparedNoteLayout<'_>>,
) {
    let key_mode = snapshot.layout_key_mode();
    let skin_offsets = &snapshot.skin_offsets;
    let player = snapshot.opponent.as_ref().and_then(|o| o.local.as_deref());
    let second = player.filter(|_| skin_state.second_guide_lines);
    if snapshot.practice_preview {
        for line in second.map_or(&snapshot.time_lines, |p| &p.time_lines) {
            push_play_aux_line(commands, skin, skin_state, line, skin_offsets, |skin, y| {
                skin.document_time_line_items(y, key_mode, skin_state)
            });
        }
    }
    let show_timing_guides =
        snapshot.practice_preview || (snapshot.bpm_guide && !snapshot.practice_mode);
    if show_timing_guides {
        let area = player.and_then(|_| notes?.guide_area(skin_state.second_guide_lines));
        if let Some(area) = area {
            board = area;
        } else {
            if player.is_some() {
                board.width *= 0.5;
                if skin_state.second_guide_lines {
                    board.x += board.width;
                }
            }
            let lift = second.map_or(snapshot.lift, |p| p.lift);
            board.height = judge_line_y(board, lift) - board.y;
        }
        let layout = area.map(|_| (skin, skin_state));
        for line in second.map_or(&snapshot.bpm_lines, |p| &p.bpm_lines) {
            push_play_aux_line(commands, skin, skin_state, line, skin_offsets, |skin, y| {
                skin.document_bpm_line_items(y, key_mode, skin_state)
            });
            push_bpm_guide_label(commands, board, layout, line, Color::rgb(0.0, 0.75, 0.0));
        }
        for line in second.map_or(&snapshot.stop_lines, |p| &p.stop_lines) {
            push_play_aux_line(commands, skin, skin_state, line, skin_offsets, |skin, y| {
                skin.document_stop_line_items(y, key_mode, skin_state)
            });
            push_bpm_guide_label(commands, board, layout, line, Color::rgb(0.75, 0.75, 0.0));
        }
    }
}

fn push_bpm_guide_label(
    commands: &mut Vec<DrawCommand>,
    board: Rect,
    layout: Option<(&SkinContext, &crate::skin::SkinDrawState)>,
    line: &crate::snapshot::VisibleBarLine,
    color: Color,
) {
    if line.label.is_empty() {
        return;
    }
    let progress = line.y.clamp(0.0, 1.0);
    let origin = if layout.is_some_and(|(_, state)| state.lr2_horizontal) {
        Point { x: board.x + progress * board.width + 0.004, y: board.y + 0.003 }
    } else {
        Point { x: board.x + 0.004, y: board.y + (1.0 - progress) * board.height - 0.003 }
    };
    let item = SkinRenderItem::Text {
        blend: BlendMode::Normal,
        origin,
        text: line.label.clone(),
        style: TextStyle {
            gradient: None,
            font_id: None,
            size: 0.018,
            bitmap_size: None,
            color,
            layer: TextLayer::Skin,
            align: TextAlign::Left,
            max_width: board.width,
            // This is BMZ fallback UI rather than skin text, so preserve its
            // existing uniform-shrink presentation.
            overflow: TextOverflow::ShrinkUniform,
            wrapping: false,
            outline: Some(TextOutline { color: Color::rgba(0.0, 0.0, 0.0, 0.9), width: 1.0 }),
            shadow: None,
        },
        caret: None,
        post_scale: Point { x: 1.0, y: 1.0 },
    };
    let item = match layout {
        Some((skin, state)) => skin.apply_play_skin_global_offset_to_item(item, state),
        None => item,
    };
    append_skin_render_item(commands, &item);
    let start = commands.len() - 1;
    apply_draw_command_alpha(&mut commands[start..], line.alpha);
}

/// beatoraja `JudgeAreaOverlay` の帯の色。内側（PGREAT）から外側（POOR）の順。
pub(super) const JUDGE_AREA_COLORS: [Color; 5] = [
    Color::rgba(0.0, 0.0, 1.0, 0.125),
    Color::rgba(0.0, 1.0, 0.0, 0.125),
    Color::rgba(1.0, 1.0, 0.0, 0.125),
    Color::rgba(1.0, 0.5, 0.0, 0.125),
    Color::rgba(1.0, 0.0, 0.0, 0.125),
];

/// レーンの判定範囲の外側の端（進捗、0=判定ライン）。スクラッチは別の判定幅を使う。
pub(super) fn judge_area_edges(snapshot: &RenderSnapshot, lane: Lane) -> [f32; 5] {
    if lane.index() >= Lane::Key8.index()
        && let Some(local) = snapshot.opponent.as_ref().and_then(|o| o.local.as_deref())
    {
        return if lane == Lane::Scratch2 {
            local.judge_area_scratch_y
        } else {
            local.judge_area_key_y
        };
    }
    if matches!(lane, Lane::Scratch | Lane::Scratch2) {
        snapshot.judge_area_scratch_y
    } else {
        snapshot.judge_area_key_y
    }
}

/// 内蔵フォールバック描画の JUDGE AREA。内蔵レイアウトの盤面座標を使う。
/// 外部スキンでは `push_document_judge_area` がスキンのレーン座標で描く。
pub(super) fn push_judge_area(
    commands: &mut Vec<DrawCommand>,
    snapshot: &RenderSnapshot,
    board: Rect,
    lift: f32,
    lane_width: f32,
    active_lanes: &[Lane],
) {
    if !snapshot.judge_area {
        return;
    }
    for (display_index, &lane) in active_lanes.iter().enumerate() {
        let mut inner = judge_line_y(board, lift);
        for (edge, color) in judge_area_edges(snapshot, lane).into_iter().zip(JUDGE_AREA_COLORS) {
            let outer = play_object_y(board, lift, edge);
            commands.push(DrawCommand::Rect {
                rect: Rect {
                    x: board.x + display_index as f32 * lane_width,
                    y: outer,
                    width: lane_width,
                    height: (inner - outer).max(0.0),
                },
                color,
            });
            inner = outer;
        }
    }
}

pub(super) const HIDDEN_NOTE_OUTLINE: Color = Color::rgb(1.0, 165.0 / 255.0, 0.0);
pub(super) const PROCESSED_NOTE_OUTLINE: Color = Color::rgb(0.0, 1.0, 1.0);

/// beatoraja `SkinNote` が生成する 32×8 の枠をノーツ矩形に合わせる。
pub(super) fn push_note_outline(commands: &mut Vec<DrawCommand>, rect: Rect, color: Color) {
    commands.extend(note_outline_borders(rect).map(|rect| DrawCommand::Rect { rect, color }));
}

pub(super) fn note_outline_borders(rect: Rect) -> [Rect; 4] {
    let border_x = (rect.width / 16.0).min(rect.width * 0.5);
    let border_y = (rect.height / 4.0).min(rect.height * 0.5);
    let horizontal =
        Rect { x: rect.x + border_x, width: rect.width - 2.0 * border_x, height: border_y, ..rect };
    [
        Rect { width: border_x, ..rect },
        Rect { x: rect.x + rect.width - border_x, width: border_x, ..rect },
        horizontal,
        Rect { y: rect.y + rect.height - border_y, ..horizontal },
    ]
}

pub(super) fn push_play_aux_line(
    commands: &mut Vec<DrawCommand>,
    skin: &SkinContext,
    skin_state: &crate::skin::SkinDrawState,
    line: &crate::snapshot::VisibleBarLine,
    skin_offsets: &SkinOffsetValues,
    render: impl FnOnce(&SkinContext, f32) -> Vec<crate::skin::SkinRenderItem>,
) {
    let start = commands.len();
    let items = skin.apply_play_skin_global_offset(render(skin, line.y), skin_state);
    append_skin_render_items(commands, &items);
    apply_bar_line_alpha_offset(&mut commands[start..], skin_offsets);
    apply_draw_command_alpha(&mut commands[start..], line.alpha);
}

pub(super) fn apply_draw_command_alpha(commands: &mut [DrawCommand], alpha: f32) {
    let alpha = alpha.clamp(0.0, 1.0);
    for command in commands {
        match command {
            DrawCommand::PushClip { .. } | DrawCommand::PopClip => {}
            DrawCommand::Ambient { layers, .. } => apply_draw_command_alpha(layers, alpha),
            DrawCommand::Image { tint, .. } | DrawCommand::RotatedImage { tint, .. } => {
                tint.a *= alpha;
            }
            DrawCommand::Rect { color, .. } | DrawCommand::OverlayRect { color, .. } => {
                color.a *= alpha;
            }
            DrawCommand::RectBatch { rects, .. } => {
                for rect in Arc::make_mut(rects) {
                    rect.color.a *= alpha;
                }
            }
            DrawCommand::Text { style, caret, .. } => {
                style.color.a *= alpha;
                if let Some(outline) = &mut style.outline {
                    outline.color.a *= alpha;
                }
                if let Some(shadow) = &mut style.shadow {
                    shadow.color.a *= alpha;
                }
                if let Some(gradient) = &mut style.gradient {
                    gradient.multiply_alpha(alpha);
                }
                if let Some(caret) = caret {
                    caret.color.a *= alpha;
                }
            }
        }
    }
}

/// beatoraja `SkinObject.prepareColor` 相当。小節線コマンド列に alpha offset を加算する。
pub(super) fn apply_bar_line_alpha_offset(
    commands: &mut [DrawCommand],
    skin_offsets: &SkinOffsetValues,
) {
    let offset = skin_offsets.get(SKIN_OFFSET_BAR_LINE).unwrap_or_default();
    apply_draw_command_alpha_offset(commands, offset.a);
}

pub(super) fn apply_draw_command_alpha_offset(commands: &mut [DrawCommand], alpha_offset: i32) {
    if alpha_offset == 0 {
        return;
    }
    let alpha_delta = alpha_offset as f32 / 255.0;
    for command in commands {
        match command {
            DrawCommand::PushClip { .. } | DrawCommand::PopClip => {}
            DrawCommand::Ambient { layers, .. } => {
                apply_draw_command_alpha_offset(layers, alpha_offset)
            }
            DrawCommand::Image { tint, .. } | DrawCommand::RotatedImage { tint, .. } => {
                tint.a = (tint.a + alpha_delta).clamp(0.0, 1.0);
            }
            DrawCommand::Rect { color, .. } | DrawCommand::OverlayRect { color, .. } => {
                color.a = (color.a + alpha_delta).clamp(0.0, 1.0);
            }
            DrawCommand::RectBatch { rects, .. } => {
                for rect in Arc::make_mut(rects) {
                    rect.color.a = (rect.color.a + alpha_delta).clamp(0.0, 1.0);
                }
            }
            DrawCommand::Text { .. } => {}
        }
    }
}

pub(super) fn push_bar_line_rect_geometry(
    commands: &mut Vec<DrawCommand>,
    board: Rect,
    lift: f32,
    bar_y: f32,
    skin_offsets: &SkinOffsetValues,
) {
    let y = play_object_y(board, lift, bar_y);
    let offset = skin_offsets.get(SKIN_OFFSET_BAR_LINE).unwrap_or_default();
    let height = (0.004 + offset.h as f32 / 1080.0).max(0.0);
    commands.push(DrawCommand::Rect {
        rect: Rect { x: board.x, y, width: board.width, height },
        color: Color::rgba(0.45, 0.48, 0.5, 1.0),
    });
}

pub(super) fn judge_line_y(board: Rect, lift: f32) -> f32 {
    let lift_offset = lift.clamp(0.0, 1.0) * board.height;
    let raw = board.y + board.height * JUDGE_LINE_Y_RATIO - lift_offset;
    raw.max(board.y)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_global_fade_multiplies_each_resolved_alpha_once() {
        let a = 128.0 / 255.0;
        let mut commands = vec![DrawCommand::Text {
            blend: BlendMode::Normal,
            origin: crate::plan::Point { x: 0.0, y: 0.0 },
            text: "TEXT".into(),
            style: crate::plan::TextStyle {
                gradient: None,
                color: Color::rgba(1.0, 1.0, 1.0, a),
                outline: Some(crate::plan::TextOutline {
                    color: Color::rgba(1.0, 0.0, 0.0, 0.5 * a),
                    width: 0.01,
                }),
                shadow: Some(crate::plan::TextShadow {
                    color: Color::rgba(0.0, 1.0, 0.0, 0.25 * a),
                    offset: crate::plan::Point { x: 0.01, y: 0.02 },
                }),
                font_id: None,
                size: 0.1,
                bitmap_size: None,
                layer: crate::plan::TextLayer::Skin,
                align: crate::plan::TextAlign::Left,
                max_width: 0.0,
                overflow: crate::plan::TextOverflow::Overflow,
                wrapping: false,
            },
            caret: Some(crate::plan::TextCaret {
                byte_index: 1,
                color: Color::rgba(1.0, 1.0, 1.0, a),
            }),
            post_scale: crate::plan::Point { x: 1.0, y: 1.0 },
        }];
        apply_draw_command_alpha(&mut commands, 0.4);
        let DrawCommand::Text { style, caret, .. } = &commands[0] else { panic!("text") };
        assert_eq!(style.color.a, a * 0.4);
        assert_eq!(style.outline.unwrap().color.a, 0.5 * a * 0.4);
        assert_eq!(style.shadow.unwrap().color.a, 0.25 * a * 0.4);
        assert_eq!(caret.unwrap().color.a, a * 0.4);
    }

    fn bpm_snapshot(
        practice_mode: bool,
        practice_preview: bool,
        bpm_guide: bool,
    ) -> RenderSnapshot {
        RenderSnapshot {
            practice_mode,
            practice_preview,
            bpm_guide,
            bpm_lines: vec![crate::snapshot::VisibleBarLine {
                time: bmz_core::time::TimeUs(1_000_000),
                y: 0.5,
                alpha: 1.0,
                label: "BPM180".to_string(),
            }],
            ..Default::default()
        }
    }

    fn aux_line_commands(snapshot: &RenderSnapshot) -> Vec<DrawCommand> {
        let mut commands = Vec::new();
        push_play_aux_lines(
            &mut commands,
            &SkinContext::default(),
            &crate::skin::SkinDrawState::default(),
            snapshot,
            Rect { x: 0.0, y: 0.0, width: 1.0, height: 1.0 },
            None,
        );
        commands
    }

    #[test]
    fn practice_guides_are_hidden_during_the_round() {
        assert!(aux_line_commands(&bpm_snapshot(true, false, false)).is_empty());
        assert!(aux_line_commands(&bpm_snapshot(true, false, true)).is_empty());
        assert!(!aux_line_commands(&bpm_snapshot(true, true, false)).is_empty());
        assert!(!aux_line_commands(&bpm_snapshot(false, false, true)).is_empty());
    }
}
