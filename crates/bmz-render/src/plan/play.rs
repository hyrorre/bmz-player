use super::*;
use crate::snapshot::{VisibleMine, VisibleNote};
use bmz_core::judge::{Judge, TimingSide};

mod default;
mod document;
mod state;

use default::push_default_playfield;
use document::push_document_playfield;
pub(super) use state::build_play_skin_state;
use state::{build_play_skin_text, play_elapsed_ms};

#[derive(Clone, Copy)]
struct PlayfieldLayout<'a> {
    board: Rect,
    lane_width: f32,
    active_lanes: &'a [Lane],
}

enum LaneObject<'a> {
    Note(&'a VisibleNote),
    Mine { note: &'a VisibleMine, potion: bool },
}

/// Keep the normal note pass followed by the mine pass. A hidden marker must
/// follow mines at its timestamp, while later mines still draw over that marker.
fn lane_objects(snapshot: &RenderSnapshot, lane: Lane) -> impl Iterator<Item = LaneObject<'_>> {
    let index = lane.index();
    let mut notes = snapshot.visible_notes[index].iter().peekable();
    let mut mines = snapshot.visible_mines[index].iter().peekable();
    let mut potions = snapshot.visible_potions[index].iter().peekable();
    std::iter::from_fn(move || {
        let through = match notes.peek() {
            Some(note) => match note.kind {
                NoteVisualKind::Invisible => note.time,
                // Press markers come after all chart objects, including coincident mines.
                NoteVisualKind::ReplayInput(_) => TimeUs(i64::MAX),
                _ => return notes.next().map(LaneObject::Note),
            },
            None => TimeUs(i64::MAX),
        };
        if let Some(note) = mines.next_if(|mine| mine.time <= through) {
            return Some(LaneObject::Mine { note, potion: false });
        }
        if let Some(note) = potions.next_if(|potion| potion.time <= through) {
            return Some(LaneObject::Mine { note, potion: true });
        }
        notes.next().map(LaneObject::Note)
    })
}

fn replay_input_outline(judgement: Option<(Judge, TimingSide)>) -> Color {
    match judgement {
        Some((Judge::PGreat, _)) => Color::rgb(0.0, 1.0, 0.0),
        Some((_, TimingSide::Fast)) => Color::rgb(0.0, 0.35, 1.0),
        Some((_, TimingSide::Slow)) => Color::rgb(1.0, 0.0, 0.0),
        None => Color::rgb(1.0, 1.0, 1.0),
    }
}

fn play_judge_region_count(snapshot: &RenderSnapshot, skin: &SkinContext) -> usize {
    // Battle presentation keeps both players even when a normal SP skin is used.
    // Reserve the opponent's region independently of the skin's visible judges.
    // Ordinary DP may intentionally share one region and keeps the skin's layout.
    if snapshot.skin_attempt.keys.modes().is_some_and(|modes| modes.has_display_only_opponent()) {
        2
    } else {
        skin.judge_region_count
    }
}

/// The playfield of the built-in layout, used without a skin.
const DEFAULT_BOARD: Rect = Rect { x: 0.18, y: 0.05, width: 0.64, height: 0.9 };

/// The x range of the lanes of this play (scratch included), 0..1 of the skin
/// canvas, or of the screen without a skin. `None` if the skin gives no lanes.
pub fn play_lane_x_extent(snapshot: &RenderSnapshot, skin: &SkinContext) -> Option<(f32, f32)> {
    let key_mode = snapshot.layout_key_mode();
    if skin.document().is_none() {
        return Some((DEFAULT_BOARD.x, DEFAULT_BOARD.x + DEFAULT_BOARD.width));
    }
    let state = build_play_skin_state(snapshot, skin, play_elapsed_ms(snapshot));
    let notes = skin.prepare_note_layout(key_mode, &state);
    let mut extent: Option<(f32, f32)> = None;
    for &lane in key_mode.active_lanes() {
        let height = notes.note_height(lane).unwrap_or(NOTE_HEIGHT);
        let Some(rect) = notes.note_rect(lane, 0.0, height) else {
            continue;
        };
        let item = skin.apply_play_skin_global_offset_to_item(
            SkinRenderItem::Rect {
                rect,
                color: Color::rgb(0.0, 0.0, 0.0),
                blend: BlendMode::Normal,
            },
            &state,
        );
        let SkinRenderItem::Rect { rect, .. } = item else {
            continue;
        };
        let (x0, x1) = (rect.x, rect.x + rect.width);
        extent = Some(extent.map_or((x0, x1), |(a, b)| (a.min(x0), b.max(x1))));
    }
    extent
}

pub(super) fn plan_play(
    snapshot: &RenderSnapshot,
    skin: &SkinContext,
    dynamic_timers: &mut crate::skin::DynamicTimerRuntime,
) -> DrawPlan {
    let text = TextRenderer;
    let skin_manifest = skin.manifest();
    let has_document = skin.document().is_some();
    let mut commands = Vec::with_capacity(play_command_capacity(snapshot, has_document));
    if !has_document {
        push_fallback_bga_background(&mut commands, snapshot);
    }
    let key_mode = snapshot.layout_key_mode();
    let active_lanes = key_mode.active_lanes();
    let active_lane_count = active_lanes.len();
    let board = DEFAULT_BOARD;
    let lane_width = board.width / active_lane_count as f32;
    let layout = PlayfieldLayout { board, lane_width, active_lanes };

    let play_elapsed_ms = play_elapsed_ms(snapshot);
    let mut skin_state = build_play_skin_state(snapshot, skin, play_elapsed_ms);
    let skin_input_ms = skin.document().map_or(0, |document| document.input);
    skin_state.start_input_ms = if snapshot.seamless_play_entry {
        crate::skin::skin_start_input_elapsed_ms(play_elapsed_ms, skin_input_ms)
    } else {
        dynamic_timers.start_input_elapsed_ms(play_elapsed_ms, skin_input_ms)
    };
    if skin.has_lua_draw_runtime() {
        dynamic_timers.enable_lua_key_log(key_mode, snapshot.play_elapsed_time.0);
    }
    dynamic_timers.ingest_skin_events(
        skin.document(),
        &snapshot.skin_events,
        key_mode,
        snapshot.time.0,
    );
    let judge_region_count = play_judge_region_count(snapshot, skin);
    dynamic_timers.ingest_judge_lane_state(
        &snapshot.recent_judgements,
        &snapshot.battle_ghost_lanes,
        key_mode,
        judge_region_count,
        snapshot.time.0,
    );
    advance_skin_dynamic_timers(skin, dynamic_timers, &mut skin_state, play_elapsed_ms);
    let skin_text = build_play_skin_text(snapshot);
    // `{"id":"notes"}` マーカーと `timer: 3` (FAILED) で3分割。
    // 描画順: 背面skin → ロング/ノーツ → 前面skin → 暗転/閉店オーバーレイ
    let (behind_notes_items, front_notes_items, failed_overlay_items) = skin
        .static_document_play_items_split_for_state_and_text(
            &skin_state,
            &skin_text,
            &snapshot.judge_graph_density,
            &snapshot.bpm_graph_segments,
            &snapshot.play_note_graphs,
        );
    let behind_notes_items = skin.apply_play_skin_global_offset(behind_notes_items, &skin_state);
    append_skin_render_items(&mut commands, &behind_notes_items);

    if !has_document {
        push_default_playfield(&mut commands, snapshot, skin, &skin_state, layout);
    } else {
        push_document_playfield(&mut commands, snapshot, skin, &skin_state, &skin_text, layout);
    }

    // ノーツより前面の skin 要素（レーンカバー・枠・スコア等）をノーツの上に重ねる
    let front_notes_items = skin.apply_play_skin_global_offset(front_notes_items, &skin_state);
    append_skin_render_items(&mut commands, &front_notes_items);

    // 閉店の暗転 (`black` の a:0→255) 等、timer:3 を最前面に描画
    let failed_overlay_items =
        skin.apply_play_skin_global_offset(failed_overlay_items, &skin_state);
    append_skin_render_items(&mut commands, &failed_overlay_items);

    if !has_document {
        push_combo_panel(skin_manifest, &mut commands, snapshot.combo);
        push_default_play_skin(skin, &mut commands, snapshot);
        push_play_text(&text, &mut commands, snapshot);
        push_lane_text(&text, &mut commands, board, lane_width, active_lanes);
        push_judgement_history(&text, &mut commands, snapshot);
        // READY/GO オーバーレイはデフォルトスキン専用。
        // JSON skin 等は skin 側の演出を使うため描画しない。
        push_start_overlay(&text, &mut commands, snapshot);
        push_default_failed_overlay(&text, &mut commands, snapshot);
    }
    push_play_entry_fade(
        &mut commands,
        snapshot,
        skin.document().map_or(0, |document| document.bmz_play_fadein),
    );
    let exit_fade_ms = skin.document().map_or(0, |document| document.bmz_play_fadeout);
    if let Some(elapsed_ms) = snapshot.failed_elapsed_ms
        && exit_fade_ms > 0
        && !skin.has_timer_destination(3)
    {
        push_play_fadeout_overlay(&mut commands, elapsed_ms, exit_fade_ms);
    } else if let Some(elapsed_ms) = snapshot.fadeout_elapsed_ms
        && !skin.has_timer_destination(2)
    {
        let duration_ms = if exit_fade_ms > 0 {
            exit_fade_ms
        } else {
            crate::snapshot::DEFAULT_PLAY_FADEOUT_DURATION_MS
        };
        push_play_fadeout_overlay(&mut commands, elapsed_ms, duration_ms);
    }
    DrawPlan { clear: Color::rgb(0.0, 0.0, 0.0), commands }
}

pub(super) fn judge_starts_bomb(judge_index: Option<usize>, judge_timer_limit: usize) -> bool {
    judge_index.is_some_and(|judge| judge <= judge_timer_limit)
}

pub(super) fn play_command_capacity(snapshot: &RenderSnapshot, has_document: bool) -> usize {
    let visible_note_count: usize = snapshot.visible_notes.iter().map(Vec::len).sum();
    let visible_mine_count: usize = snapshot.visible_mines.iter().map(Vec::len).sum();
    let long_note_command_count = snapshot.visible_long_notes.len().saturating_mul(3);
    let skin_command_floor: usize = if has_document { 192 } else { 96 };
    skin_command_floor
        .saturating_add(snapshot.bar_lines.len())
        .saturating_add(visible_note_count)
        .saturating_add(visible_mine_count)
        .saturating_add(long_note_command_count)
}
