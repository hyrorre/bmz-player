//! Legacy skins often draw just one player's score. Keep both sides readable
//! in output coordinates, with a skin opt-out for dedicated battle layouts.
use super::*;
use std::cmp::Ordering;

const LEFT: Color = Color::rgb(0.38, 0.89, 1.0);
const RIGHT: Color = Color::rgb(1.0, 0.68, 0.34);
const WHITE: Color = Color::rgb(0.96, 0.98, 1.0);
const DIM: Color = Color::rgb(0.72, 0.78, 0.86);
const PANEL: Color = Color::rgba(0.025, 0.04, 0.075, 0.96);

fn block(commands: &mut Vec<DrawCommand>, rect: Rect, color: Color) {
    commands.push(DrawCommand::OverlayRect { rect, color, radius: 0.0 });
}

fn label(commands: &mut Vec<DrawCommand>, rect: Rect, color: Color, text: impl Into<String>) {
    push_output_text(
        commands,
        text,
        Point { x: rect.x, y: rect.y },
        TextStyle {
            size: rect.height,
            color,
            layer: TextLayer::Overlay,
            max_width: rect.width,
            overflow: TextOverflow::ShrinkUniform,
            wrapping: false,
            outline: None,
            ..SYSTEM_MESSAGE_TEXT
        },
    );
}

pub(super) fn push_panel(
    commands: &mut Vec<DrawCommand>,
    scene: &AppSceneSnapshot,
    full_result: bool,
) {
    match scene {
        AppSceneSnapshot::Select(s) if !s.in_settings => {
            let Some(player) = s.local_battle.as_deref() else { return };
            block(commands, Rect { x: 0.016, y: 0.93, width: 0.968, height: 0.064 }, PANEL);
            for (side, color) in [LEFT, RIGHT].into_iter().enumerate() {
                label(
                    commands,
                    Rect { x: 0.03 + side as f32 * 0.48, y: 0.966, width: 0.46, height: 0.019 },
                    color,
                    format!(
                        "{}P   {}",
                        side + 1,
                        player.comparison_line(side, &s.player_name, None)
                    ),
                );
            }
            block(commands, Rect { x: 0.016, y: 0.93, width: 0.003, height: 0.048 }, RIGHT);
            label(
                commands,
                Rect { x: 0.03, y: 0.94, width: 0.13, height: 0.023 },
                RIGHT,
                if s.auto_scratch { "LOCAL BATTLE   ·   1P AS" } else { "LOCAL BATTLE" },
            );
            label(
                commands,
                Rect { x: 0.165, y: 0.94, width: 0.195, height: 0.023 },
                WHITE,
                format!("2P   {}", player.name),
            );
            label(
                commands,
                Rect { x: 0.375, y: 0.94, width: 0.31, height: 0.023 },
                DIM,
                format!(
                    "{}   ·   {}   ·   HS FIX {}{}",
                    s.arrange_2p,
                    player.skin_text(20710).unwrap_or_default(),
                    player.skin_text(20712).unwrap_or_default(),
                    if player.auto_scratch { "   ·   2P AS" } else { "" }
                ),
            );
        }
        AppSceneSnapshot::Result(s)
            if s.result_panel == 0 && (full_result || s.fadeout_elapsed.is_none()) =>
        {
            let Some(other) = s.battle_opponent.as_ref() else { return };
            let Some(player) = other.local.as_deref() else { return };
            let verdict = match other.local_outcome(s.ex_score, s.total_notes) {
                Some(Ordering::Greater) => ["WIN", "LOSE"],
                Some(Ordering::Less) => ["LOSE", "WIN"],
                Some(Ordering::Equal) => ["DRAW"; 2],
                None if player.aborted => ["NO CONTEST"; 2],
                None => ["EXHIBITION"; 2],
            };
            let end_ms =
                s.duration_ms.max(s.graph.gauge_points.last().map_or(0, |p| p.time_ms)).max(
                    player
                        .graph
                        .as_ref()
                        .and_then(|g| g.gauge_points.last())
                        .map_or(0, |p| p.time_ms),
                );
            if full_result {
                commands.clear();
                block(
                    commands,
                    Rect { x: 0.0, y: 0.0, width: 1.0, height: 1.0 },
                    Color::rgb(0.014, 0.024, 0.047),
                );
                label(
                    commands,
                    Rect { x: 0.045, y: 0.042, width: 0.32, height: 0.027 },
                    DIM,
                    "LOCAL BATTLE   /   RESULT",
                );
                label(
                    commands,
                    Rect { x: 0.045, y: 0.09, width: 0.68, height: 0.055 },
                    WHITE,
                    format!("{} {}", s.title, s.subtitle).trim(),
                );
                label(
                    commands,
                    Rect { x: 0.045, y: 0.164, width: 0.68, height: 0.028 },
                    DIM,
                    &s.artist,
                );
                label(
                    commands,
                    Rect { x: 0.76, y: 0.112, width: 0.195, height: 0.034 },
                    WHITE,
                    format!("{}   LV {}", s.difficulty_name, s.play_level),
                );
            }
            for (side, outcome) in verdict.into_iter().enumerate() {
                let (x, color, name, ex, count, combo, clear, judges, gauge, kind, graph) =
                    if side == 0 {
                        (
                            0.03,
                            LEFT,
                            &s.player_name,
                            s.ex_score,
                            s.total_notes,
                            s.max_combo,
                            s.clear_type.as_str(),
                            s.judge_counts,
                            s.gauge_value,
                            s.gauge_type,
                            Some(s.graph.as_ref()),
                        )
                    } else {
                        (
                            0.505,
                            RIGHT,
                            &player.name,
                            other.ex_score,
                            other.total_notes,
                            other.max_combo,
                            player.clear.map_or("-", |lamp| lamp.as_str()),
                            other.judge_counts,
                            other.gauge,
                            other.gauge_type,
                            player.graph.as_deref(),
                        )
                    };
                let gauge_name = crate::snapshot::LocalBattleSnapshot::GAUGE_LABELS
                    .get(kind as usize)
                    .copied()
                    .unwrap_or("-");
                let clear = match clear_type_label(clear) {
                    "" => "-",
                    label => label,
                };
                let comparison = player.comparison_line(
                    side,
                    &s.player_name,
                    Some([s.ex_score, other.ex_score]),
                );
                if full_result {
                    let area = |offset, y, width, height| Rect { x: x + offset, y, width, height };
                    block(commands, area(0.0, 0.235, 0.465, 0.69), Color::rgb(0.045, 0.064, 0.097));
                    block(commands, area(0.0, 0.235, 0.465, 0.005), color);
                    label(
                        commands,
                        area(0.02, 0.268, 0.28, 0.04),
                        color,
                        format!("{}P    {name}", side + 1),
                    );
                    label(commands, area(0.309, 0.262, 0.136, 0.052), WHITE, outcome);
                    label(commands, area(0.02, 0.354, 0.205, 0.026), DIM, "EX SCORE");
                    label(
                        commands,
                        area(0.02, 0.397, 0.242, 0.068),
                        WHITE,
                        format!("{ex} / {}", count.saturating_mul(2)),
                    );
                    label(commands, area(0.286, 0.354, 0.16, 0.026), DIM, "MAX COMBO");
                    label(commands, area(0.286, 0.397, 0.16, 0.068), WHITE, combo.to_string());
                    label(commands, area(0.02, 0.479, 0.425, 0.025), color, comparison);
                    for (index, (heading, value)) in [
                        ("PGREAT", judges.pgreat),
                        ("GREAT", judges.great),
                        ("GOOD", judges.good),
                        ("BAD", judges.bad),
                        ("POOR", judges.poor),
                        ("EMPTY", judges.empty_poor),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        let offset = 0.02 + index as f32 * 0.072;
                        label(commands, area(offset, 0.524, 0.067, 0.022), DIM, heading);
                        label(
                            commands,
                            area(offset, 0.561, 0.067, 0.041),
                            WHITE,
                            value.to_string(),
                        );
                    }
                    block(commands, area(0.02, 0.643, 0.425, 0.002), Color::rgb(0.14, 0.19, 0.26));
                    label(
                        commands,
                        area(0.02, 0.668, 0.20, 0.031),
                        color,
                        format!("LAMP   {clear}"),
                    );
                    label(
                        commands,
                        area(0.286, 0.668, 0.16, 0.029),
                        WHITE,
                        format!("GAUGE   {gauge_name}   {gauge:.1}%"),
                    );
                    if let Some(graph) = graph {
                        gauge_history(
                            commands,
                            area(0.02, 0.731, 0.425, 0.125),
                            graph,
                            kind,
                            color,
                            end_ms,
                        );
                    }
                    let (arrange, auto_scratch) = if side == 0 {
                        (&s.arrange, s.auto_scratch)
                    } else {
                        (&s.arrange_2p, player.auto_scratch)
                    };
                    let assist = if auto_scratch { "    ·    AUTO SCRATCH" } else { "" };
                    label(
                        commands,
                        area(0.02, 0.872, 0.425, 0.023),
                        DIM,
                        format!("{arrange}{assist}    ·    {count} NOTES"),
                    );
                    continue;
                }
                block(commands, Rect { x, y: 0.777, width: 0.465, height: 0.21 }, PANEL);
                block(commands, Rect { x, y: 0.777, width: 0.465, height: 0.004 }, color);
                let x = x + 0.014;
                let area = |offset, y, width, height| Rect { x: x + offset, y, width, height };
                label(
                    commands,
                    area(0.0, 0.795, 0.285, 0.029),
                    color,
                    format!("{}P   {name}", side + 1),
                );
                label(commands, area(0.0, 0.953, 0.436, 0.021), color, comparison);
                label(commands, area(0.316, 0.795, 0.12, 0.031), WHITE, outcome);
                label(
                    commands,
                    area(0.0, 0.841, 0.183, 0.032),
                    WHITE,
                    format!("EX   {ex} / {}", count.saturating_mul(2)),
                );
                label(
                    commands,
                    area(0.19, 0.845, 0.24, 0.024),
                    DIM,
                    format!("{clear}   ·   MAX COMBO  {combo}"),
                );
                label(
                    commands,
                    area(0.0, 0.888, 0.27, 0.021),
                    DIM,
                    format!(
                        "PG {}    GR {}    GD {}    BD {}    PR {}",
                        judges.pgreat,
                        judges.great,
                        judges.good,
                        judges.bad,
                        judges.poor + judges.empty_poor
                    ),
                );
                label(
                    commands,
                    area(0.0, 0.919, 0.27, 0.021),
                    color,
                    format!("GAUGE   {gauge_name}   {gauge:.1}%"),
                );
                if let Some(graph) = graph {
                    gauge_history(
                        commands,
                        area(0.28, 0.891, 0.155, 0.049),
                        graph,
                        kind,
                        color,
                        end_ms,
                    );
                }
            }
        }
        _ => {}
    }
}

// Bound the number of commands even for very long charts with every GAS curve.
fn gauge_history(
    commands: &mut Vec<DrawCommand>,
    area: Rect,
    graph: &ResultGraphSnapshot,
    kind: i32,
    color: Color,
    end_ms: i32,
) {
    const BARS: usize = 96;
    let mut values = [None; BARS];
    if graph.gauge_points.is_empty() {
        return;
    }
    for point in graph.gauge_points.iter().filter(|p| p.gauge_type == kind) {
        let index =
            ((point.time_ms.max(0) as f32 / end_ms.max(1) as f32) * (BARS - 1) as f32) as usize;
        values[index.min(BARS - 1)] = Some((point.value / point.max.max(1.0)).clamp(0.0, 1.0));
    }
    block(commands, area, Color::rgb(0.095, 0.125, 0.18));
    let width = area.width / BARS as f32;
    let mut value = 0.0;
    for (i, next) in values.into_iter().enumerate() {
        value = next.unwrap_or(value);
        let height = value * area.height;
        if height > 0.0 {
            block(
                commands,
                Rect {
                    x: area.x + i as f32 * width,
                    y: area.y + area.height - height,
                    width,
                    height,
                },
                color,
            );
        }
    }
}

#[test]
fn local_battle_result_compares_ex_independently_of_clear_lamps_in_both_layouts() {
    use crate::snapshot::{LocalBattleSnapshot, OpponentRenderSnapshot};
    use bmz_core::clear::{ClearType, GaugeType};

    for (ex, notes, aborted, outcomes) in [
        (5, 4, false, ["WIN", "LOSE"]),
        (7, 4, false, ["LOSE", "WIN"]),
        (6, 4, false, ["DRAW"; 2]),
        (5, 3, false, ["EXHIBITION"; 2]),
        (5, 4, true, ["NO CONTEST"; 2]),
        (5, 3, true, ["NO CONTEST"; 2]),
    ] {
        let mut scene = crate::sample::sample_result_scene();
        let AppSceneSnapshot::Result(result) = &mut scene else { unreachable!() };
        result.total_notes = 4;
        result.ex_score = 6;
        result.clear_type = ClearType::Failed;
        result.gauge_type = GaugeType::Hazard as i32;
        result.gauge_value = 0.0;
        let mut other = OpponentRenderSnapshot::for_local_player(LocalBattleSnapshot {
            aborted,
            primary_failed: true,
            gauge_type: GaugeType::Hard as i32,
            clear: Some(ClearType::Hard),
            ..Default::default()
        });
        other.ex_score = ex;
        other.total_notes = notes;
        other.gauge = 72.0;
        result.battle_opponent = Some(other);
        for full in [false, true] {
            let mut commands = Vec::new();
            push_panel(&mut commands, &scene, full);
            let labels: Vec<_> = commands
                .iter()
                .filter_map(|command| match command {
                    DrawCommand::Text { text, .. } => Some(text.as_str()),
                    _ => None,
                })
                .collect();
            let verdicts: Vec<_> = labels
                .iter()
                .copied()
                .filter(|text| {
                    matches!(*text, "WIN" | "LOSE" | "DRAW" | "EXHIBITION" | "NO CONTEST")
                })
                .collect();
            assert_eq!(verdicts, outcomes);
            assert_eq!(
                labels.iter().filter(|s| s.starts_with("MY BEST  ---    TARGET")).count(),
                2
            );
            assert!(labels.contains(&"GAUGE   HAZARD   0.0%"));
            assert!(labels.contains(&"GAUGE   HARD   72.0%"));
            if full {
                assert!(labels.contains(&"LAMP   FAILED"));
                assert!(labels.contains(&"LAMP   HARD"));
            }
        }
    }
}
