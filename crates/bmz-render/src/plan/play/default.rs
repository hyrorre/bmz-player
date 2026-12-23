use super::*;
use crate::snapshot::VisibleNote;

pub(super) fn push_default_playfield(
    commands: &mut Vec<DrawCommand>,
    snapshot: &RenderSnapshot,
    skin: &SkinContext,
    skin_state: &crate::skin::SkinDrawState,
    layout: PlayfieldLayout<'_>,
) {
    push_board(commands, layout.board);
    // 不透明なレーン背景の上、キー入力エフェクトとノーツの下に JUDGE AREA を重ねる。
    for (display_index, &lane) in layout.active_lanes.iter().enumerate() {
        push_lane_background(commands, snapshot, layout, display_index, lane);
    }
    push_judge_area(
        commands,
        snapshot,
        layout.board,
        snapshot.lift,
        layout.lane_width,
        layout.active_lanes,
    );
    for (display_index, &lane) in layout.active_lanes.iter().enumerate() {
        push_lane(commands, snapshot, skin.manifest(), layout, display_index, lane);
    }

    push_receptors(
        skin.manifest(),
        commands,
        layout.board,
        snapshot.lift,
        layout.lane_width,
        layout.active_lanes,
    );
    for bar in &snapshot.bar_lines {
        push_play_bar_line(
            commands,
            skin,
            skin_state,
            snapshot.layout_key_mode().raw(),
            layout.board,
            snapshot.lift,
            bar,
            &snapshot.skin_offsets,
        );
    }
    push_play_aux_lines(
        commands,
        skin,
        skin_state,
        snapshot,
        snapshot.layout_key_mode().raw(),
        layout.board,
        snapshot.lift,
        &snapshot.skin_offsets,
    );
    push_judge_line(skin.manifest(), commands, layout.board, snapshot.lift);
    push_lane_cover(commands, snapshot, layout.board);
}

fn push_board(commands: &mut Vec<DrawCommand>, board: Rect) {
    commands.push(DrawCommand::Rect { rect: board, color: Color::rgb(0.025, 0.025, 0.028) });
    for x in [board.x - 0.006, board.x + board.width] {
        commands.push(DrawCommand::Rect {
            rect: Rect { x, y: board.y, width: 0.006, height: board.height },
            color: Color::rgb(0.18, 0.2, 0.21),
        });
    }
}

/// レーン背景とフリーゾーン。
fn push_lane_background(
    commands: &mut Vec<DrawCommand>,
    snapshot: &RenderSnapshot,
    layout: PlayfieldLayout<'_>,
    display_index: usize,
    lane: Lane,
) {
    let x = layout.board.x + display_index as f32 * layout.lane_width;
    let color = if display_index.is_multiple_of(2) {
        Color::rgb(0.07, 0.075, 0.08)
    } else {
        Color::rgb(0.045, 0.05, 0.055)
    };
    commands.push(DrawCommand::Rect {
        rect: Rect { x, y: layout.board.y, width: layout.lane_width, height: layout.board.height },
        color,
    });
    for zone in snapshot.visible_free_zones.iter().filter(|zone| zone.lane == lane) {
        let top = play_object_y(layout.board, snapshot.lift, zone.tail_y);
        let bottom = play_object_y(layout.board, snapshot.lift, zone.head_y);
        commands.push(DrawCommand::Rect {
            rect: Rect { x, y: top, width: layout.lane_width, height: (bottom - top).max(0.0) },
            color: Color::rgba(59.0 / 255.0, 8.0 / 255.0, 8.0 / 255.0, zone.alpha),
        });
    }
}

/// キー入力エフェクトとノーツ。
fn push_lane(
    commands: &mut Vec<DrawCommand>,
    snapshot: &RenderSnapshot,
    manifest: &SkinManifest,
    layout: PlayfieldLayout<'_>,
    display_index: usize,
    lane: Lane,
) {
    let x = layout.board.x + display_index as f32 * layout.lane_width;
    if let Some(color) = lane_flash_color(snapshot, lane) {
        commands.push(DrawCommand::Rect {
            rect: Rect {
                x: x + layout.lane_width * 0.04,
                y: layout.board.y + layout.board.height * 0.76,
                width: layout.lane_width * 0.92,
                height: layout.board.height * 0.18,
            },
            color,
        });
    }

    push_long_notes(commands, snapshot, manifest, layout, x, lane);
    for object in lane_objects(snapshot, lane) {
        match object {
            LaneObject::Note(note) => {
                let Some(rect) = visible_note_rect(layout, snapshot.lift, x, note) else {
                    continue;
                };
                let start = commands.len();
                match note.kind {
                    NoteVisualKind::LnStart => push_ln_start_skin(manifest, commands, lane, rect),
                    NoteVisualKind::LnEnd => push_ln_end_skin(manifest, commands, lane, rect),
                    NoteVisualKind::Invisible => {
                        push_note_outline(commands, rect, HIDDEN_NOTE_OUTLINE)
                    }
                    NoteVisualKind::ReplayInput(judgement) => {
                        push_note_outline(commands, rect, replay_input_outline(judgement))
                    }
                    NoteVisualKind::Tap => {
                        if snapshot.mark_processed_note
                            && note.processed_judge.is_some()
                            && note.pms_miss_fall.is_none()
                        {
                            push_note_outline(commands, rect, PROCESSED_NOTE_OUTLINE);
                        } else {
                            push_default_note_skin(manifest, commands, lane, rect);
                        }
                    }
                }
                apply_draw_command_alpha(&mut commands[start..], note.alpha);
            }
            LaneObject::Mine { note, potion } => commands.push(DrawCommand::Image {
                rect: note_rect(layout, snapshot.lift, x, note.y),
                uv: UvRect { x: 0.0, y: 0.0, width: 1.0, height: 1.0 },
                source_size: None,
                texture: DEFAULT_MINE_NOTE_TEXTURE,
                tint: Color::rgba(1.0, 1.0, 1.0, note.alpha),
                blend: if potion { BlendMode::InvertRgb } else { BlendMode::Normal },
                sampling: crate::plan::ImageSampling::Nearest,
            }),
        }
    }
}

fn push_long_notes(
    commands: &mut Vec<DrawCommand>,
    snapshot: &RenderSnapshot,
    manifest: &SkinManifest,
    layout: PlayfieldLayout<'_>,
    x: f32,
    lane: Lane,
) {
    for body in snapshot.visible_long_notes.iter().filter(|body| body.lane == lane) {
        let start = commands.len();
        let top = if body.tail_clipped && body.tail_y < 1.0 {
            note_rect_y(layout.board, snapshot.lift, body.tail_y)
        } else {
            play_object_y(layout.board, snapshot.lift, body.tail_y)
        };
        let bottom = play_object_y(layout.board, snapshot.lift, body.head_y);
        commands.push(DrawCommand::Rect {
            rect: Rect {
                x: x + layout.lane_width * 0.18,
                y: top,
                width: layout.lane_width * 0.64,
                height: (bottom - top).max(0.0),
            },
            color: long_note_body_color(body.mode),
        });

        // キャップは胴体の上に重ね、head は押下中も判定ラインに留める。
        push_ln_start_skin(
            manifest,
            commands,
            lane,
            note_rect(layout, snapshot.lift, x, body.head_y),
        );
        if body.show_tail_cap(snapshot.show_ln_tail_cap) {
            push_ln_end_skin(
                manifest,
                commands,
                lane,
                note_rect(layout, snapshot.lift, x, body.tail_y),
            );
        }
        apply_draw_command_alpha(&mut commands[start..], body.alpha);
    }
}

fn note_rect(layout: PlayfieldLayout<'_>, lift: f32, x: f32, progress: f32) -> Rect {
    Rect {
        x: x + layout.lane_width * 0.08,
        y: note_rect_y(layout.board, lift, progress),
        width: layout.lane_width * 0.84,
        height: NOTE_HEIGHT,
    }
}

fn visible_note_rect(
    layout: PlayfieldLayout<'_>,
    lift: f32,
    x: f32,
    note: &VisibleNote,
) -> Option<Rect> {
    let mut rect = note_rect(layout, lift, x, note.y);
    if let Some(fall) = note.pms_miss_fall {
        let fall = fall.max(0.0);
        let judge = judge_line_y(layout.board, lift);
        let lane_height = judge - layout.board.y;
        let bottom = judge + fall * lane_height;
        // 内蔵skinはレーン下端で消す。LIFTで奥行きが0なら待機終了時に消す。
        if bottom > layout.board.y + layout.board.height
            || (lane_height <= f32::EPSILON && fall > 0.0)
        {
            return None;
        }
        rect.y = bottom - rect.height;
    }
    Some(rect)
}

fn push_lane_cover(commands: &mut Vec<DrawCommand>, snapshot: &RenderSnapshot, board: Rect) {
    if snapshot.lane_cover <= 0.0 {
        return;
    }
    let cover_bottom = play_object_y(
        board,
        snapshot.lift,
        lane_cover_bottom_progress(snapshot.lane_cover, snapshot.lift),
    );
    let cover_height = (cover_bottom - board.y).max(0.0);
    commands.push(DrawCommand::Rect {
        rect: Rect { x: board.x, y: board.y, width: board.width, height: cover_height },
        color: Color::rgba(0.0, 0.0, 0.0, 1.0),
    });

    let line_height = 0.004_f32.min(cover_height);
    if line_height > 0.0 {
        commands.push(DrawCommand::Rect {
            rect: Rect {
                x: board.x,
                y: cover_bottom - line_height,
                width: board.width,
                height: line_height,
            },
            color: Color::rgb(0.95, 0.65, 0.25),
        });
    }
}
