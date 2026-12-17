//! LR2 ルールで、同じレーンの LN が重なる譜面を AUTO・リプレイ・独立した相手で進める。
//! 判定・EX・BP・ゲージは更新の分け方（一度に、16.667ms ごと、0.4ms ごと）で変わらないこと、
//! キーの押下表示（`lane_key_hold` と keyon / keyoff）は結果とともに標準出力へ書く。
use crate::replay::ReplayPlayer;
use bmz_chart::model::LongNoteMode;
use bmz_core::clear::GaugeType;
use bmz_core::input::InputKind;
use bmz_core::lane::Lane;
use bmz_core::replay::ReplayEvent;
use bmz_core::time::TimeUs;

use super::legacy::{
    advance_at, legacy_battle_host_with, legacy_replay_session, replay_event, taps_chart,
};
use super::legacy_progression::{push_long_note, push_note};
use super::*;

const END: i64 = 6_000_000;

/// (名前, LN の (開始, 終了)、通常ノートの時刻、リプレイの (ms, 押す?))。時刻は ms。
type Case = (&'static str, Vec<(i64, i64)>, Vec<i64>, Vec<(i64, bool)>);

fn cases() -> Vec<Case> {
    vec![
        // 前の LN の終点より前に次の LN の始点がある。リプレイは 1 本目の終点で離し、2 本目を押し直す。
        (
            "overlap",
            vec![(1000, 3000), (2000, 4000)],
            vec![],
            vec![(1000, true), (3000, false), (3010, true), (4000, false)],
        ),
        // 終点と次の始点が同時刻。
        (
            "touch",
            vec![(1000, 2000), (2000, 3000)],
            vec![],
            vec![(1000, true), (2000, false), (2005, true), (3000, false)],
        ),
        // LN の本体中に通常ノートがある。
        ("tap_in_body", vec![(1000, 3000)], vec![2000], vec![(1000, true), (3000, false)]),
        // 終点と通常ノートが同時刻。
        (
            "tap_at_end",
            vec![(1000, 2000)],
            vec![2000],
            vec![(1000, true), (2000, false), (2003, true), (2050, false)],
        ),
        // 入れ子。
        ("nested", vec![(1000, 4000), (2000, 3000)], vec![], vec![(1000, true), (4000, false)]),
        // 3 本が連なって重なる。
        (
            "chain",
            vec![(1000, 2500), (2000, 3500), (3000, 4500)],
            vec![],
            vec![
                (1000, true),
                (2500, false),
                (2505, true),
                (3500, false),
                (3505, true),
                (4500, false),
            ],
        ),
    ]
}

fn chart_of(lane: Lane, lns: &[(i64, i64)], taps: &[i64]) -> PlayableChart {
    let mut chart = taps_chart(&[]);
    chart.metadata.long_note_mode = LongNoteMode::Ln;
    let mut id = 1;
    for &(start, end) in lns {
        push_long_note(&mut chart, lane, LongNoteMode::Ln, start * 1_000, end * 1_000, id);
        id += 2;
    }
    for &time in taps {
        push_note(&mut chart, lane, NoteKind::Tap, time * 1_000, id, None);
        id += 1;
    }
    chart.total_notes = (lns.len() + taps.len()) as u32;
    chart.end_time =
        TimeUs(lns.iter().map(|l| l.1).chain(taps.iter().copied()).max().unwrap_or(0) * 1_000);
    chart
}

fn events(lane: Lane, presses: &[(i64, bool)]) -> Vec<ReplayEvent> {
    presses
        .iter()
        .map(|&(ms, press)| {
            let kind = if press { InputKind::Press } else { InputKind::Release };
            replay_event(lane, kind, ms, None)
        })
        .collect()
}

#[derive(Default, Debug, PartialEq)]
struct Outcome {
    judgements: Vec<(Option<NoteId>, Judge, i64, i64)>,
    ex: u32,
    bp: u32,
    gauge: String,
    counts: [u32; 6],
}

type KeyTrace = Vec<(i64, bool, Option<i64>, Option<i64>)>;

/// 3 通りの更新で進める。(結果, 押下表示の履歴) を返す。
fn run(
    end: i64,
    lane: Lane,
    make: &dyn Fn() -> GameSession,
    opponent: bool,
) -> Vec<(Outcome, KeyTrace)> {
    let modes: [Vec<i64>; 3] = [
        vec![end],
        (0..end).step_by(16_667).chain([end]).collect(),
        (0..end).step_by(400).chain([end]).collect(),
    ];
    modes
        .into_iter()
        .map(|updates| {
            let mut session = make();
            let mut audio = TestAudio::default();
            let mut outcome = Outcome::default();
            let mut trace: KeyTrace = Vec::new();
            for now in updates {
                let frame = advance_at(&mut session, &mut audio, now);
                if !opponent {
                    outcome.judgements.extend(
                        frame.judgements.iter().map(|e| (e.note_id, e.judge, e.delta.0, e.time.0)),
                    );
                }
                let (held, on, off) = if opponent {
                    let o = session.opponent.independent.as_ref().unwrap();
                    (
                        o.lane_key_hold[lane.index()].is_held(),
                        o.lane_keyon_started_at[lane.index()].map(|t| t.0),
                        None,
                    )
                } else {
                    (
                        session.lane_key_hold[lane.index()].is_held(),
                        session.lane_keyon_started_at[lane.index()].map(|t| t.0),
                        session.lane_keyoff_started_at[lane.index()].map(|t| t.0),
                    )
                };
                let entry = (now / 1_000, held, on, off);
                if trace.last().is_none_or(|last| (last.1, last.2, last.3) != (held, on, off)) {
                    trace.push(entry);
                }
            }
            if opponent {
                let o = session.opponent.independent.as_ref().unwrap();
                outcome.ex = o.score.ex_score();
                outcome.bp = o.score.bp();
                outcome.gauge = format!("{:.4}", o.gauge.current().value);
                let j = &o.score.judges;
                outcome.counts = [
                    j.fast_pgreat + j.slow_pgreat,
                    j.fast_great + j.slow_great,
                    j.fast_good + j.slow_good,
                    j.fast_bad + j.slow_bad,
                    j.fast_poor + j.slow_poor,
                    j.fast_empty_poor + j.slow_empty_poor,
                ];
            } else {
                outcome.ex = session.score.ex_score();
                outcome.bp = session.score.bp();
                outcome.gauge = format!("{:.4}", session.gauge.current().value);
                outcome.counts = super::legacy::judge_counts(&session);
            }
            (outcome, trace)
        })
        .collect()
}

fn report(label: &str, runs: &[(Outcome, KeyTrace)], failures: &mut Vec<String>) {
    let (o, trace) = &runs[0];
    println!(
        "OVERLAP {label} | {:?} ex={} bp={} gauge={} judgements={:?}",
        o.counts, o.ex, o.bp, o.gauge, o.judgements
    );
    println!("OVERLAP {label} | keys(one update)={trace:?}");
    println!("OVERLAP {label} | keys(16.667ms)={:?}", runs[1].1);
    println!("OVERLAP {label} | keys(0.4ms)={:?}", runs[2].1);
    for (i, (other, other_trace)) in runs.iter().enumerate().skip(1) {
        if other != o {
            failures.push(format!("{label}: update split {i} differs: {other:?} vs {o:?}"));
        }
        // The key ends in the same state however the updates are split.
        if other_trace.last().map(|e| (e.1, e.2, e.3)) != trace.last().map(|e| (e.1, e.2, e.3)) {
            failures.push(format!("{label}: update split {i} ends with another key state"));
        }
    }
}

fn host_gauge(chart: &PlayableChart) -> GaugeState {
    GaugeState::new(GaugeType::Hard, 160.0, chart.total_notes)
}

#[test]
fn lr2_overlapping_long_notes_judge_and_display_in_every_update() {
    let mut failures = Vec::new();
    for (name, lns, taps, presses) in cases() {
        for lane in [Lane::Key1, Lane::Scratch] {
            let chart = chart_of(lane, &lns, &taps);
            let tag = format!("{name}/{lane:?}");

            // 全 AUTO。
            let make = || {
                let mut s = legacy_replay_session(chart.clone(), Vec::new());
                s.replay_player = None;
                s.autoplay = Some(crate::autoplay::AutoplayController::default());
                s
            };
            report(&format!("{tag}/auto-all"), &run(END, lane, &make, false), &mut failures);

            // そのレーンだけ AUTO。
            let make = || {
                let mut s = legacy_replay_session(chart.clone(), Vec::new());
                s.replay_player = None;
                s.autoplay = Some(crate::autoplay::AutoplayController::for_lanes(&[lane]));
                s
            };
            report(&format!("{tag}/auto-lane"), &run(END, lane, &make, false), &mut failures);

            // 手動のリプレイ。
            let make = || legacy_replay_session(chart.clone(), events(lane, &presses));
            report(&format!("{tag}/replay"), &run(END, lane, &make, false), &mut failures);

            // 独立したリプレイの相手。
            let make = || {
                let mut s = legacy_battle_host_with(
                    chart.clone(),
                    Some(events(lane, &presses)),
                    host_gauge(&chart),
                );
                s.replay_player = Some(ReplayPlayer::default());
                s
            };
            report(&format!("{tag}/opponent-replay"), &run(END, lane, &make, true), &mut failures);

            // 独立した AUTO の相手。
            let make = || legacy_battle_host_with(chart.clone(), None, host_gauge(&chart));
            report(&format!("{tag}/opponent-auto"), &run(END, lane, &make, true), &mut failures);
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}
