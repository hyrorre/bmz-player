use super::*;
use crate::skin::{PreparedNoteLayout, SkinImageScale, TextureRegion};
use crate::snapshot::VisibleNote;

pub(super) fn push_document_playfield(
    commands: &mut Vec<DrawCommand>,
    snapshot: &RenderSnapshot,
    skin: &SkinContext,
    skin_state: &crate::skin::SkinDrawState,
    skin_text: &SkinTextState<'_>,
    layout: PlayfieldLayout<'_>,
) {
    let destination_clip = skin.document_playfield_clip(skin_state, skin_text);
    let lane_clip = skin.document().filter(|document| document.lr2).and_then(|document| {
        let note = document.note.as_ref().filter(|note| !note.lr2_horizontal)?;
        let top = note.lr2_lane_top.filter(|&top| top > 0)?;
        let y = (top as f32 / document.h.max(1) as f32).min(1.0);
        Some(Rect { x: 0.0, y, width: 1.0, height: 1.0 - y })
    });
    let clips = [destination_clip, lane_clip];
    let first_command = commands.len();
    for rect in clips.into_iter().flatten() {
        append_document_item(commands, skin, skin_state, SkinRenderItem::PushClip { rect });
    }
    let notes = skin.prepare_note_layout(snapshot.layout_key_mode(), skin_state);
    // Older LR2 battle skins predate SRC_HIDDEN. Clip note sprites rather
    // than painting over the skin's background, beams or judgment line.
    let mut hidden_clips = [None; LANE_COUNT];
    if let Some(player) = skin_state.local_player()
        && skin.document().is_some_and(|doc| {
            doc.lr2 && doc.hidden_cover.iter().all(|c| c.id.contains("lr2-liftcover"))
        })
    {
        for &lane in layout.active_lanes {
            let (enabled, amount) = if snapshot.layout_key_mode().is_second_player(lane) {
                (player.hidden_enabled, player.hidden)
            } else {
                (snapshot.hidden_enabled, snapshot.hidden_cover)
            };
            if enabled
                && amount > 0.0
                && let Some(band) = notes.judge_area_rect(lane, 0.0, amount)
            {
                let clip = if skin_state.lr2_horizontal {
                    let x = band.x + band.width;
                    Rect { x, y: 0.0, width: (1.0 - x).max(0.0), height: 1.0 }
                } else {
                    Rect { x: 0.0, y: 0.0, width: 1.0, height: band.y.max(0.0) }
                };
                hidden_clips[lane.index()] = Some(clip);
            }
        }
    }
    for zone in &snapshot.visible_free_zones {
        if let Some(rect) = notes.body_rect(zone.lane, zone.head_y, zone.tail_y) {
            with_note_clip(
                commands,
                skin,
                skin_state,
                hidden_clips[zone.lane.index()],
                |commands| {
                    append_document_item(
                        commands,
                        skin,
                        skin_state,
                        SkinRenderItem::Rect {
                            rect,
                            color: Color::rgba(59.0 / 255.0, 8.0 / 255.0, 8.0 / 255.0, zone.alpha),
                            blend: BlendMode::Normal,
                        },
                    );
                },
            );
        }
    }
    for bar in &snapshot.bar_lines {
        push_play_bar_line(
            commands,
            skin,
            skin_state,
            snapshot.layout_key_mode(),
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
        snapshot.layout_key_mode(),
        layout.board,
        snapshot.lift,
        &snapshot.skin_offsets,
    );
    if let Some(player) = snapshot.opponent.as_ref().and_then(|o| o.local.as_deref()) {
        let mut second = skin_state.clone();
        second.second_guide_lines = true;
        second.lift = player.lift;
        second.offset_lift_px = second.second_offsets_px[0];
        for bar in &player.bar_lines {
            push_play_bar_line(
                commands,
                skin,
                &second,
                snapshot.layout_key_mode(),
                layout.board,
                player.lift,
                bar,
                &snapshot.skin_offsets,
            );
        }
        push_play_aux_lines(
            commands,
            skin,
            &second,
            snapshot,
            snapshot.layout_key_mode(),
            layout.board,
            player.lift,
            &snapshot.skin_offsets,
        );
    }
    push_document_judge_area(commands, snapshot, skin, skin_state, &notes, layout.active_lanes);
    if let Some(lanes) = notes.ordered_lanes(layout.active_lanes) {
        for &lane in &lanes[..layout.active_lanes.len()] {
            push_document_long_notes(
                commands,
                snapshot,
                skin,
                skin_state,
                &notes,
                &hidden_clips,
                Some(lane),
            );
            with_note_clip(commands, skin, skin_state, hidden_clips[lane.index()], |commands| {
                push_document_lane(commands, snapshot, skin, skin_state, lane, &notes);
            });
        }
    } else {
        push_document_long_notes(commands, snapshot, skin, skin_state, &notes, &hidden_clips, None);
        for &lane in layout.active_lanes {
            with_note_clip(commands, skin, skin_state, hidden_clips[lane.index()], |commands| {
                push_document_lane(commands, snapshot, skin, skin_state, lane, &notes);
            });
        }
    }
    let clip_count = clips.into_iter().flatten().count();
    if commands.len() == first_command + clip_count {
        commands.truncate(first_command);
    } else {
        for _ in 0..clip_count {
            append_document_item(commands, skin, skin_state, SkinRenderItem::PopClip);
        }
    }
}

/// 外部スキンの JUDGE AREA。内蔵レイアウトの盤面ではなく、ノーツと同じ
/// `PreparedNoteLayout` のレーン座標・判定位置・LIFT で描く。
/// レーンの描画情報が無いレーンは描かない。
fn push_document_judge_area(
    commands: &mut Vec<DrawCommand>,
    snapshot: &RenderSnapshot,
    skin: &SkinContext,
    skin_state: &crate::skin::SkinDrawState,
    notes: &PreparedNoteLayout<'_>,
    active_lanes: &[Lane],
) {
    if !snapshot.judge_area {
        return;
    }
    for &lane in active_lanes {
        let mut inner = 0.0;
        for (edge, color) in judge_area_edges(snapshot, lane).into_iter().zip(JUDGE_AREA_COLORS) {
            if let Some(rect) = notes.judge_area_rect(lane, inner, edge) {
                append_document_item(
                    commands,
                    skin,
                    skin_state,
                    SkinRenderItem::Rect { rect, color, blend: BlendMode::Normal },
                );
            }
            inner = edge;
        }
    }
}

fn with_note_clip(
    commands: &mut Vec<DrawCommand>,
    skin: &SkinContext,
    state: &crate::skin::SkinDrawState,
    clip: Option<Rect>,
    draw: impl FnOnce(&mut Vec<DrawCommand>),
) {
    let Some(rect) = clip else { return draw(commands) };
    if rect.width <= 0.0 || rect.height <= 0.0 {
        return;
    }
    let start = commands.len();
    append_document_item(commands, skin, state, SkinRenderItem::PushClip { rect });
    draw(commands);
    if commands.len() == start + 1 {
        commands.truncate(start);
    } else {
        append_document_item(commands, skin, state, SkinRenderItem::PopClip);
    }
}

fn push_document_long_notes(
    commands: &mut Vec<DrawCommand>,
    snapshot: &RenderSnapshot,
    skin: &SkinContext,
    skin_state: &crate::skin::SkinDrawState,
    notes: &PreparedNoteLayout<'_>,
    hidden_clips: &[Option<Rect>; LANE_COUNT],
    lane: Option<Lane>,
) {
    for body in &snapshot.visible_long_notes {
        if lane.is_some_and(|lane| body.lane != lane) {
            continue;
        }
        with_note_clip(commands, skin, skin_state, hidden_clips[body.lane.index()], |commands| {
            let start = commands.len();
            if let Some(rect) = notes.long_body_rect(body)
                && let Some(item) = notes.body_item(body.lane, rect, body.mode, body.body_state)
            {
                append_document_item(commands, skin, skin_state, item);
            }

            let note_height = notes.note_height(body.lane).unwrap_or(NOTE_HEIGHT);
            if notes.show_front_cap(body.lane, body.body_state.is_processing())
                && let Some(rect) = notes.note_rect(body.lane, body.head_y, note_height)
                && let Some(item) =
                    notes.cap_item_for_state(body.lane, rect, body.mode, false, body.body_state)
            {
                append_document_item(commands, skin, skin_state, item);
            }
            if body.show_tail_cap(
                snapshot.show_ln_tail_cap || notes.has_independent_tail_cap(body.lane),
            ) && let Some(rect) = notes.note_rect(body.lane, body.tail_y, note_height)
                && let Some(item) =
                    notes.cap_item_for_state(body.lane, rect, body.mode, true, body.body_state)
            {
                append_document_item(commands, skin, skin_state, item);
            }
            apply_draw_command_alpha_offset(&mut commands[start..], notes.alpha_offset());
            apply_draw_command_alpha(&mut commands[start..], body.alpha);
        });
    }
}

fn push_document_lane(
    commands: &mut Vec<DrawCommand>,
    snapshot: &RenderSnapshot,
    skin: &SkinContext,
    skin_state: &crate::skin::SkinDrawState,
    lane: Lane,
    notes: &PreparedNoteLayout<'_>,
) {
    let note_height = notes.note_height(lane).unwrap_or(NOTE_HEIGHT);
    for object in lane_objects(snapshot, lane) {
        let start = commands.len();
        let alpha = match object {
            LaneObject::Note(note) => {
                if hidden_by_missed_note_target(notes, note) {
                    continue;
                }
                let Some(mut rect) = document_note_rect(notes, lane, note, note_height) else {
                    continue;
                };
                if snapshot.layout_key_mode() == bmz_core::key_mode::LayoutKeyMode::K9
                    && note.kind != NoteVisualKind::Invisible
                {
                    apply_note_expansion(&mut rect, skin.document_note_expansion_scale(skin_state));
                }
                // beatoraja は見逃しノーツを markprocessednote によらず通常画像で描く。
                let processed = snapshot.mark_processed_note
                    && note.processed_judge.is_some()
                    && note.pms_miss_fall.is_none();
                let item = match note.kind {
                    NoteVisualKind::LnStart => notes.cap_item(lane, rect, LongNoteMode::Ln, false),
                    NoteVisualKind::LnEnd => notes.cap_item(lane, rect, LongNoteMode::Ln, true),
                    NoteVisualKind::Tap => notes.tap_item(lane, rect, processed),
                    NoteVisualKind::Invisible | NoteVisualKind::ReplayInput(_) => None,
                };
                if let Some(item) = item {
                    append_document_item(commands, skin, skin_state, item);
                } else {
                    let color = match note.kind {
                        NoteVisualKind::Invisible => HIDDEN_NOTE_OUTLINE,
                        NoteVisualKind::ReplayInput(judgement) => replay_input_outline(judgement),
                        _ if processed => PROCESSED_NOTE_OUTLINE,
                        _ => continue,
                    };
                    for rect in note_outline_borders(rect) {
                        append_document_item(
                            commands,
                            skin,
                            skin_state,
                            SkinRenderItem::Rect { rect, color, blend: BlendMode::Normal },
                        );
                    }
                }
                note.alpha
            }
            LaneObject::Mine { note, potion } => {
                let Some(rect) = notes.note_rect(lane, note.y, note_height) else { continue };
                let item = if potion {
                    notes.potion_item(lane, rect)
                } else {
                    notes.mine_item(lane, rect)
                };
                append_document_item(
                    commands,
                    skin,
                    skin_state,
                    item.unwrap_or(SkinRenderItem::Image {
                        rect,
                        uv: TextureRegion { x: 0.0, y: 0.0, width: 1.0, height: 1.0 },
                        source_size: None,
                        texture: SkinTextureId(DEFAULT_MINE_NOTE_TEXTURE.0),
                        tint: Color::rgb(1.0, 1.0, 1.0),
                        blend: if potion { BlendMode::InvertRgb } else { BlendMode::Normal },
                        scale: SkinImageScale::Stretch,
                        border: None,
                        sampling: crate::plan::ImageSampling::Nearest,
                    }),
                );
                note.alpha
            }
        };
        apply_draw_command_alpha_offset(&mut commands[start..], notes.alpha_offset());
        apply_draw_command_alpha(&mut commands[start..], alpha);
    }
}

/// beatoraja LaneRenderer は `DST_NOTE2` がある skin で、判定時刻前でも
/// PG/GR/GD のノーツをその場で消す (BAD/POOR は残す)。
fn hidden_by_missed_note_target(notes: &PreparedNoteLayout<'_>, note: &VisibleNote) -> bool {
    note.kind == NoteVisualKind::Tap
        && note.pms_miss_fall.is_none()
        && notes.has_missed_note_target()
        && matches!(note.processed_judge, Some(Judge::PGreat | Judge::Great | Judge::Good))
}

fn document_note_rect(
    notes: &PreparedNoteLayout<'_>,
    lane: Lane,
    note: &VisibleNote,
    note_height: f32,
) -> Option<Rect> {
    if note.kind == NoteVisualKind::Invisible {
        return notes.hidden_note_rect(lane, note.y, note_height);
    }
    match note.pms_miss_fall {
        Some(fall) => notes.missed_rect(lane, fall, note_height),
        None => notes.note_rect(lane, note.y, note_height),
    }
}

fn apply_note_expansion(rect: &mut Rect, (scale_x, scale_y): (f32, f32)) {
    let center_x = rect.x + rect.width / 2.0;
    let center_y = rect.y + rect.height / 2.0;
    rect.width *= scale_x;
    rect.height *= scale_y;
    rect.x = center_x - rect.width / 2.0;
    rect.y = center_y - rect.height / 2.0;
}

fn append_document_item(
    commands: &mut Vec<DrawCommand>,
    skin: &SkinContext,
    skin_state: &crate::skin::SkinDrawState,
    item: SkinRenderItem,
) {
    let item = skin.apply_play_skin_global_offset_to_item(item, skin_state);
    append_skin_render_item(commands, &item);
}
