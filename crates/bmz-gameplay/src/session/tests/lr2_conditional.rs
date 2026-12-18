//! A dynamic `#CONDITIONAL` on LR2's clock: the session of a chart that chooses a branch plays
//! like the session of the chart written statically with that branch (issue #290). Charts have
//! 20000 slots per measure (0.1 ms each at 120 BPM) so an evaluation can lie inside a millisecond.
use bmz_chart::import::{AssetLookup, BmsRandomSource};
use bmz_chart::model::NoteKind;
use bmz_core::clear::GaugeType;
use bmz_core::input::InputKind;
use bmz_core::lane::{KeyMode, Lane};
use bmz_core::time::TimeUs;

use super::legacy::{
    advance_at, assert_same_in_three_updates, judge_counts, legacy_battle_host_with,
    legacy_session, run_in_three_updates, score_counts,
};
use super::legacy_progression::press_on;
use super::legacy_replay::{drive, replay_of, update_modes as three_modes};
use super::*;

/// The slots of a measure.
pub(super) const SLOTS: usize = 20_000;

/// A channel line of `SLOTS` objects, with the `(slot, value)` objects set.
pub(super) fn line(bar: u32, channel: &str, objects: &[(usize, &str)]) -> String {
    let mut data = vec!["00"; SLOTS];
    for &(slot, value) in objects {
        data[slot] = value;
    }
    format!("#{bar:03}{channel}:{}", data.concat())
}

/// The slot of a millisecond (times in the first measures: 2000 ms a measure at 120 BPM).
pub(super) fn slot_of_ms(ms: f64) -> usize {
    (ms * 10.0).round() as usize
}

const HEAD: &str = "#BPM 120\n#WAV01 a.wav\n#WAV02 b.wav\n#WAV03 c.wav\n#BPM01 180\n#STOP01 96\n";

/// A chart of `body` read for LR2: the dynamic one keeps its program on OpenLR2's clock.
pub(super) fn lr2_chart(body: &str) -> PlayableChart {
    let text = format!("{HEAD}{body}\n");
    let path = std::path::Path::new("legacy.bms");
    let source = BmsRandomSource::Lr2Seed(1);
    let mut chart = bmz_chart::import::import_chart_bytes_with_assets(
        path,
        text.as_bytes(),
        source.clone(),
        AssetLookup::Declared,
    )
    .unwrap()
    .chart;
    bmz_chart::import::openlr2::apply_from_bytes(&mut chart, path, text.as_bytes(), &source, None)
        .unwrap();
    chart.metadata.key_mode = KeyMode::K7;
    chart
}

/// The body of the chart written statically with the branches `choices` select (`None` is DEFAULT).
pub(super) fn static_body(body: &str, choices: &[Option<usize>]) -> String {
    let default_of = |block: usize| {
        let (mut current, mut count) = (-1i64, 0usize);
        for line in body.lines() {
            let command =
                line.trim().trim_start_matches('#').split_whitespace().next().unwrap_or("");
            match command.to_ascii_uppercase().as_str() {
                "CONDITIONAL" => {
                    current += 1;
                    count = 0;
                }
                "WHEN" | "ELSEWHEN" if current == block as i64 => count += 1,
                "DEFAULT" if current == block as i64 => return count,
                _ => {}
            }
        }
        unreachable!()
    };
    let mut out = String::new();
    let (mut block, mut branch, mut inside, mut seen) = (-1i64, None::<usize>, false, 0usize);
    for line in body.lines() {
        let command = line.trim().trim_start_matches('#').split_whitespace().next().unwrap_or("");
        match command.to_ascii_uppercase().as_str() {
            "CONDITIONAL" => {
                block += 1;
                inside = true;
                branch = None;
                seen = 0;
            }
            "WHEN" | "ELSEWHEN" | "DEFAULT" => {
                branch = Some(seen);
                seen += 1;
            }
            "ENDCONDITIONAL" => {
                inside = false;
                branch = None;
            }
            _ if inside => {
                let wanted = choices
                    .get(block as usize)
                    .copied()
                    .flatten()
                    .unwrap_or_else(|| default_of(block as usize));
                if branch == Some(wanted) {
                    out.push_str(line);
                    out.push('\n');
                }
            }
            _ => {
                out.push_str(line);
                out.push('\n');
            }
        }
    }
    out
}

/// An LR2 session on a NORMAL gauge (it never closes the play) of `total` notes, with `input`.
pub(super) fn normal_session(
    chart: PlayableChart,
    total: u32,
    input: Vec<InputEvent>,
) -> GameSession {
    let mut session = legacy_session(chart);
    session.gauge = GaugeState::new(GaugeType::Normal, 160.0, total);
    session.gauge.set_initial_value(20.0);
    session.conditional.pending_inputs.extend(input);
    session
}

/// What a play left: the judgements, the mine hits and the potions' recoveries, in order.
#[derive(Debug, PartialEq)]
pub(super) struct Played {
    pub judgements: Vec<(Option<NoteId>, Judge, i64, i64)>,
    pub mine_hits: Vec<(Lane, i64)>,
}

/// Plays `session` through `updates` (µs), returns what it did and the session.
pub(super) fn play_updates(mut session: GameSession, updates: &[i64]) -> (Played, GameSession) {
    let mut audio = TestAudio::default();
    let mut played = Played { judgements: Vec::new(), mine_hits: Vec::new() };
    for &now in updates {
        let frame = advance_at(&mut session, &mut audio, now);
        played
            .judgements
            .extend(frame.judgements.iter().map(|e| (e.note_id, e.judge, e.delta.0, e.time.0)));
        played.mine_hits.extend(frame.mine_hits.iter().map(|m| (m.lane, m.time.0)));
    }
    (played, session)
}

/// The three ways to update to `end`: at once, per frame and per 0.4 ms.
pub(super) fn update_modes(end: i64) -> [Vec<i64>; 3] {
    [
        vec![end],
        (0..end).step_by(16_667).chain([end]).collect(),
        (0..end).step_by(400).chain([end]).collect(),
    ]
}

/// C2: a potion of the common part, at a time after the evaluation (1500.6 ms) in the evaluation's
/// millisecond, recovers once while the key is held through it.
#[test]
fn c2_a_potion_after_the_evaluation_in_its_millisecond_recovers_once() {
    let body = format!(
        "{}\n#CONDITIONAL 0.7503\n#WHEN SCORE>=0\n{}\n#DEFAULT\n{}\n#ENDCONDITIONAL\n{}",
        line(0, "F1", &[(slot_of_ms(1500.6), "0A")]),
        line(1, "11", &[(0, "01")]),
        line(1, "11", &[(0, "02")]),
        line(2, "11", &[(0, "01")]),
    );
    let chart = lr2_chart(&body);
    let program = chart.metadata.conditional.clone().unwrap();
    assert_eq!(chart.metadata.conditional_evaluation_times[0].0, 1_500_600);
    assert!(program.uses_openlr2_clock());
    let input = vec![
        press_on(Lane::Key1, InputKind::Press, 1_000_000),
        press_on(Lane::Key1, InputKind::Release, 2_000_000),
    ];
    let total = chart.total_notes;
    let static_chart = lr2_chart(&static_body(&body, &[Some(0)]));
    assert!(static_chart.metadata.conditional.is_none());
    for updates in update_modes(2_500_000) {
        let session = normal_session(static_chart.clone(), total, input.clone());
        let (_, expected) = play_updates(session, &updates);
        let session = normal_session(chart.clone(), total, input.clone());
        let (_, session) = play_updates(session, &updates);
        assert_eq!(session.conditional.decisions.len(), 1);
        let (value, expected) = (session.gauge.current().value, expected.gauge.current().value);
        assert!((value - expected).abs() < 1e-9, "{value} != {expected} ({updates:?})");
    }
}

/// C3: a mine of the common part after the evaluation, hit by a press before it, is not hit
/// again after the evaluation, while the key is held through the mine's time.
#[test]
fn c3_a_mine_hit_before_the_evaluation_is_not_hit_again() {
    let body = format!(
        "{}\n{}\n#CONDITIONAL 0.75\n#WHEN SCORE>=0\n{}\n#DEFAULT\n#ENDCONDITIONAL\n{}",
        line(0, "D1", &[(slot_of_ms(1520.0), "0A")]),
        line(0, "12", &[(slot_of_ms(100.0), "01")]),
        line(1, "11", &[(0, "01")]),
        line(2, "12", &[(0, "01")]),
    );
    let chart = lr2_chart(&body);
    let input = vec![
        press_on(Lane::Key1, InputKind::Press, 1_499_000),
        press_on(Lane::Key1, InputKind::Release, 3_000_000),
    ];
    let total = chart.total_notes;
    for updates in update_modes(3_500_000) {
        let session = normal_session(chart.clone(), total, input.clone());
        let (played, _) = play_updates(session, &updates);
        assert_eq!(played.mine_hits.len(), 1, "{:?} ({updates:?})", played.mine_hits);
    }
}

// ---------------------------------------------------------------------------------------------
// B: a dynamic chart's session equals the session of the static chart with the same branches.

/// The end of the mixed chart's plays (µs).
const MIXED_END: i64 = 4_000_000;

/// The index of the DEFAULT branch of `block` in `body`.
fn default_of(body: &str, block: usize) -> usize {
    let (mut current, mut count) = (-1i64, 0usize);
    for line in body.lines() {
        let command = line.trim().trim_start_matches('#').split_whitespace().next().unwrap_or("");
        match command.to_ascii_uppercase().as_str() {
            "CONDITIONAL" => {
                current += 1;
                count = 0;
            }
            "WHEN" | "ELSEWHEN" if current == block as i64 => count += 1,
            "DEFAULT" if current == block as i64 => return count,
            _ => {}
        }
    }
    unreachable!("no DEFAULT in block {block}")
}

/// The judgements (lane, judge, delta, time) of one update, and the gauge value after it.
type Frame = (Vec<(Lane, Judge, i64, i64)>, f32);

/// Plays `session` through `updates` and records each update's judgements and gauge.
fn frames(mut session: GameSession, updates: &[i64]) -> (Vec<Frame>, GameSession) {
    let mut audio = TestAudio::default();
    let mut out = Vec::new();
    for &now in updates {
        let frame = advance_at(&mut session, &mut audio, now);
        let judged =
            frame.judgements.iter().map(|e| (e.lane, e.judge, e.delta.0, e.time.0)).collect();
        out.push((judged, session.gauge.current().value));
    }
    (out, session)
}

/// The judgements of a run, in order.
fn judged(run: &[Frame]) -> Vec<(Lane, Judge, i64, i64)> {
    run.iter().flat_map(|f| f.0.clone()).collect()
}

/// Each judgement with the gauge after its update. The update that emits a judgement can differ
/// between the two charts (§5 compares the list of judgements and the gauge after each one).
fn events(run: &[Frame]) -> Vec<((Lane, Judge, i64, i64), f32)> {
    run.iter()
        .flat_map(|(judgements, gauge)| judgements.iter().map(move |j| (*j, *gauge)))
        .collect()
}

/// The dynamic chart of `body` and the static chart with the branches it chose must agree at every
/// update (judgements and gauge), and at the end (score, timing map, scored notes, end time). The
/// branch of each block is the one the dynamic session decided. Both sessions get the DEFAULT's
/// note count for the gauge (§3.10 2). Returns the dynamic run.
fn assert_static_session(
    body: &str,
    make: &dyn Fn(PlayableChart, u32) -> GameSession,
    updates: &[i64],
) -> (Vec<Frame>, GameSession) {
    let chart = lr2_chart(body);
    let total = chart.total_notes;
    let blocks = chart.metadata.conditional.as_ref().expect("a dynamic chart").blocks.len();
    let (dynamic_frames, dynamic) = frames(make(chart, total), updates);
    let chosen: Vec<Option<usize>> = (0..blocks)
        .map(|block| {
            let decided = dynamic
                .conditional
                .decisions
                .iter()
                .find(|d| d.block == block)
                .expect("every block is decided");
            (decided.branch != default_of(body, block)).then_some(decided.branch)
        })
        .collect();
    let fixed = lr2_chart(&static_body(body, &chosen));
    assert!(fixed.metadata.conditional.is_none());
    let (fixed_frames, fixed_session) = frames(make(fixed, total), updates);
    assert_eq!(events(&dynamic_frames), events(&fixed_frames), "choices {chosen:?}");
    assert_eq!(dynamic_frames.last().map(|f| f.1), fixed_frames.last().map(|f| f.1));
    assert_eq!(judge_counts(&dynamic), judge_counts(&fixed_session), "choices {chosen:?}");
    assert_eq!(dynamic.score.ex_score(), fixed_session.score.ex_score(), "choices {chosen:?}");
    assert_eq!(dynamic.score.bp(), fixed_session.score.bp(), "choices {chosen:?}");
    assert_eq!(dynamic.scored_total_notes, fixed_session.scored_total_notes);
    assert_eq!(dynamic.chart.end_time, fixed_session.chart.end_time);
    assert_eq!(format!("{:?}", dynamic.timing_map), format!("{:?}", fixed_session.timing_map));
    (dynamic_frames, dynamic)
}

/// A normal session with `total` notes and no input, AUTO on.
fn auto_session(chart: PlayableChart, total: u32) -> GameSession {
    let mut session = normal_session(chart, total, Vec::new());
    session.autoplay = Some(crate::autoplay::AutoplayController::default());
    session
}

/// The chart of B1 to B6: common notes in measure 0, a block at 1500.6 ms (`0.7503`). The branch with
/// `condition` adds a note and a BPM change (180) in measure 1; DEFAULT adds two other notes. The
/// common notes after the evaluation move with the branch's BPM change.
fn mixed_body(condition: &str) -> String {
    format!(
        "{}\n{}\n{}\n#CONDITIONAL 0.7503\n#WHEN {condition}\n{}\n{}\n#DEFAULT\n{}\n{}\n#ENDCONDITIONAL\n{}",
        line(0, "11", &[(3000, "01")]),
        line(0, "12", &[(7000, "01")]),
        line(0, "14", &[(12000, "01")]),
        line(1, "11", &[(0, "01")]),
        line(1, "03", &[(5000, "B4")]),
        line(1, "12", &[(0, "01")]),
        line(1, "13", &[(5000, "01")]),
        line(1, "14", &[(10000, "01")]),
    )
}

/// Presses for [`mixed_body`]: a PGREAT, a late GOOD-range press, a press on a note of the common
/// part, presses in the branch's measure, one press on a lane with no note (an empty POOR).
fn mixed_input() -> Vec<InputEvent> {
    vec![
        press_on(Lane::Key1, InputKind::Press, 300_000),
        press_on(Lane::Key2, InputKind::Press, 790_000),
        press_on(Lane::Key4, InputKind::Press, 1_200_000),
        press_on(Lane::Key1, InputKind::Press, 2_000_000),
        press_on(Lane::Key2, InputKind::Press, 2_000_000),
        press_on(Lane::Key3, InputKind::Press, 2_510_000),
        press_on(Lane::Key5, InputKind::Press, 2_700_000),
        press_on(Lane::Key4, InputKind::Press, 3_010_000),
    ]
}

/// The mixed chart's updates: at once, the evaluation's two sides, a split inside its millisecond,
/// and the two frame rates of the other tests.
fn mixed_update_modes() -> Vec<Vec<i64>> {
    let mut modes = vec![
        vec![MIXED_END],
        vec![0, 1_500_000, 1_500_600, MIXED_END],
        vec![0, 1_500_300, 1_500_700, 2_100_000, MIXED_END],
    ];
    modes.extend(three_modes(0, MIXED_END));
    modes
}

/// B1: manual input, with the branch chosen by a condition and with DEFAULT.
#[test]
fn b1_manual_input_matches_the_static_chart_for_each_branch() {
    for (condition, branch) in [("SCORE>=0", 0), ("SCORE>=99999", 1)] {
        let body = mixed_body(condition);
        let make = |chart: PlayableChart, total: u32| normal_session(chart, total, mixed_input());
        let (_, session) = assert_static_session(&body, &make, &[MIXED_END]);
        assert_eq!(session.conditional.decisions[0].branch, branch, "{condition}");
        let judged_notes: u32 = judge_counts(&session).iter().sum();
        assert!(judged_notes >= 3, "{condition}: {:?}", judge_counts(&session));
    }
}

/// B2: the same input, updated at once, split at the evaluation and inside its millisecond, and at
/// the two frame rates. Every update agrees with the static chart, and all give the same judgements.
#[test]
fn b2_every_way_of_updating_gives_the_same_result() {
    let body = mixed_body("SCORE>=0");
    let make = |chart: PlayableChart, total: u32| normal_session(chart, total, mixed_input());
    let mut reference: Option<Vec<(Lane, Judge, i64, i64)>> = None;
    for updates in mixed_update_modes() {
        let (run, _) = assert_static_session(&body, &make, &updates);
        let all = judged(&run);
        match &reference {
            None => reference = Some(all),
            Some(first) => assert_eq!(&all, first, "{updates:?}"),
        }
    }
}

/// B3: an input before the evaluation in its millisecond is judged by the common note, an input
/// after it by the branch's note (both in the millisecond 1500).
#[test]
fn b3_inputs_on_both_sides_of_the_evaluation_in_one_millisecond() {
    for condition in ["SCORE>=0", "SCORE>=99999"] {
        let body = format!(
            "{}\n#CONDITIONAL 0.7503\n#WHEN {condition}\n{}\n#DEFAULT\n#ENDCONDITIONAL",
            line(0, "11", &[(15001, "01")]),
            line(0, "12", &[(15009, "01")]),
        );
        let input = vec![
            press_on(Lane::Key1, InputKind::Press, 1_500_200),
            press_on(Lane::Key2, InputKind::Press, 1_500_700),
        ];
        let make = |chart: PlayableChart, total: u32| normal_session(chart, total, input.clone());
        for updates in [vec![1_600_000], vec![0, 1_500_300, 1_500_600, 1_500_650, 1_600_000]] {
            let (run, session) = assert_static_session(&body, &make, &updates);
            let first_note = judged(&run).into_iter().find(|j| j.0 == Lane::Key1);
            assert_eq!(first_note.map(|j| j.1), Some(Judge::PGreat), "{condition}");
            assert_eq!(session.conditional.decisions.len(), 1);
        }
    }
}

/// B4: AUTO on every lane. The branch is chosen by `AUTO==1`; every note is a PGREAT, no BP, and no
/// press is doubled or missed (the judgements are the static chart's notes, each once).
#[test]
fn b4_auto_matches_the_static_chart_and_judges_each_note_once() {
    let body = mixed_body("AUTO==1");
    let make = |chart: PlayableChart, total: u32| auto_session(chart, total);
    let static_notes = lr2_chart(&static_body(&body, &[Some(0)]))
        .lane_notes
        .iter()
        .flatten()
        .filter(|n| n.kind != NoteKind::Mine)
        .count();
    for updates in mixed_update_modes() {
        let (run, session) = assert_static_session(&body, &make, &updates);
        let all = judged(&run);
        assert_eq!(all.len(), static_notes, "{updates:?}: {all:?}");
        assert!(all.iter().all(|j| j.1 == Judge::PGreat), "{all:?}");
        assert_eq!(session.score.bp(), 0);
        assert_eq!(session.conditional.decisions[0].branch, 0);
    }
}

/// B5: a long note whose head is in the common part (before the evaluation) and whose end is in
/// the branch (after it), and the DEFAULT, where the head stays alone.
///
/// A tap before the evaluation is protected from the replacement (`docs/kaleid.md`), so a branch
/// whose `#LNOBJ` end would turn it into a long note leaves it a tap and drops that end, as with
/// the BMZ clock. This is one of the documented differences from the static chart
/// (`docs/legacy-judge.md`). The DEFAULT branch, which has no such end, is the static chart's.
#[test]
fn b5_a_long_note_held_across_the_evaluation() {
    let body = |condition: &str| {
        format!(
            "#LNOBJ ZZ\n{}\n#CONDITIONAL 0.7503\n#WHEN {condition}\n{}\n#DEFAULT\n{}\n#ENDCONDITIONAL\n{}",
            line(0, "11", &[(5000, "01")]),
            line(1, "11", &[(1000, "ZZ")]),
            line(1, "12", &[(0, "01")]),
            line(1, "14", &[(10000, "01")]),
        )
    };
    let input = vec![
        press_on(Lane::Key1, InputKind::Press, 500_000),
        press_on(Lane::Key1, InputKind::Release, 2_100_000),
        press_on(Lane::Key2, InputKind::Press, 2_000_000),
    ];
    let make = |chart: PlayableChart, total: u32| normal_session(chart, total, input.clone());
    for updates in mixed_update_modes() {
        assert_static_session(&body("SCORE>=99999"), &make, &updates);

        let chart = lr2_chart(&body("SCORE>=0"));
        let total = chart.total_notes;
        let (run, session) = frames(make(chart, total), &updates);
        assert_eq!(session.conditional.decisions[0].branch, 0, "{updates:?}");
        assert!(session.chart.long_notes.is_empty(), "{updates:?}");
        let key1: Vec<_> = judged(&run).into_iter().filter(|j| j.0 == Lane::Key1).collect();
        assert_eq!(key1.len(), 1, "{updates:?}");
        assert_eq!((key1[0].1, key1[0].3), (Judge::PGreat, 500_000), "{updates:?}");
    }
}

/// B6: after the evaluation, the timing map, the scored notes and the end time are the static
/// chart's (checked by `assert_static_session`), for both branches.
#[test]
fn b6_the_session_state_after_the_evaluation_is_the_static_one() {
    for condition in ["SCORE>=0", "SCORE>=99999"] {
        let body = mixed_body(condition);
        let make = |chart: PlayableChart, total: u32| normal_session(chart, total, mixed_input());
        let (_, session) = assert_static_session(&body, &make, &[MIXED_END]);
        assert!(session.scored_total_notes > 0);
        assert!(session.conditional.decisions[0].time.0 >= 1_500_600);
    }
}

/// The chart of B7: the first block's branch (`first`) puts a BPM change at the start of measure
/// 1, which moves the second block's evaluation (at measure 2, 50%).
fn two_block_body(first: &str) -> String {
    format!(
        "{}\n#CONDITIONAL 0.7503\n#WHEN {first}\n{}\n#DEFAULT\n#ENDCONDITIONAL\n{}\n#CONDITIONAL 2.5\n#WHEN SCORE>=0\n{}\n#DEFAULT\n{}\n#ENDCONDITIONAL\n{}",
        line(0, "11", &[(3000, "01")]),
        line(1, "03", &[(0, "B4")]),
        line(1, "12", &[(5000, "01")]),
        line(2, "13", &[(12000, "01")]),
        line(2, "13", &[(13000, "01")]),
        line(2, "14", &[(15000, "01")]),
    )
}

/// B7: the second block is evaluated at its new time, and the result is the static chart's.
#[test]
fn b7_a_branch_moves_the_next_evaluation_and_the_result_is_the_static_one() {
    const END: i64 = 8_000_000;
    let input = vec![
        press_on(Lane::Key1, InputKind::Press, 300_000),
        press_on(Lane::Key2, InputKind::Press, 2_400_000),
        press_on(Lane::Key3, InputKind::Press, 4_000_000),
        press_on(Lane::Key4, InputKind::Press, 6_000_000),
    ];
    let mut second_times = Vec::new();
    for first in ["SCORE>=0", "SCORE>=99999"] {
        let body = two_block_body(first);
        let make = |chart: PlayableChart, total: u32| normal_session(chart, total, input.clone());
        let (_, session) = assert_static_session(&body, &make, &[END]);
        assert_eq!(session.conditional.decisions.len(), 2, "{first}");
        second_times.push(session.conditional.decisions[1].time);
    }
    assert_ne!(second_times[0], second_times[1]);
}

/// B8: before the evaluation, the notes before `B` and the judgements so far do not change.
#[test]
fn b8_the_notes_and_judgements_before_the_evaluation_do_not_change() {
    let chart = lr2_chart(&mixed_body("SCORE>=0"));
    let total = chart.total_notes;
    let eval = chart.metadata.conditional_evaluation_times[0].0;
    let mut session = normal_session(chart, total, mixed_input());
    let mut audio = TestAudio::default();
    let before = |s: &GameSession| -> Vec<(NoteId, Lane, i64, NoteKind)> {
        s.chart
            .lane_notes
            .iter()
            .flatten()
            .filter(|n| n.time.0 < eval)
            .map(|n| (n.id, n.lane, n.time.0, n.kind))
            .collect()
    };
    let mut early = Vec::new();
    for now in [0, 700_000, 1_400_000] {
        let frame = advance_at(&mut session, &mut audio, now);
        early.extend(frame.judgements.iter().map(|e| (e.lane, e.judge, e.delta.0, e.time.0)));
    }
    let notes_before = before(&session);
    assert!(!notes_before.is_empty());
    assert!(session.conditional.decisions.is_empty());
    let mut all = early.clone();
    for now in [1_500_000, 1_500_600, 1_500_700, MIXED_END] {
        let frame = advance_at(&mut session, &mut audio, now);
        all.extend(frame.judgements.iter().map(|e| (e.lane, e.judge, e.delta.0, e.time.0)));
    }
    assert_eq!(session.conditional.decisions.len(), 1);
    assert_eq!(before(&session), notes_before);
    assert_eq!(&all[..early.len()], &early[..]);
}

/// B9: the G-BATTLE opponent that replays the mixed chart's play matches the play, and the static
/// chart's opponent.
#[test]
fn b9_the_battle_opponent_matches_the_play_and_the_static_chart() {
    let body = mixed_body("SCORE>=0");
    let chart = lr2_chart(&body);
    let total = chart.total_notes;
    let (_, played) = frames(normal_session(chart.clone(), total, mixed_input()), &[MIXED_END]);
    let events = played.replay_recorder.events.clone();
    let rival = |chart: PlayableChart| {
        let runs = run_in_three_updates(MIXED_END, || {
            legacy_battle_host_with(
                chart.clone(),
                Some(events.clone()),
                GaugeState::new(GaugeType::Normal, 160.0, total),
            )
        });
        assert_same_in_three_updates(&runs);
        let opponent = runs[0].1.opponent.independent.as_ref().expect("opponent");
        (score_counts(&opponent.score), opponent.score.ex_score(), opponent.gauge.current().value)
    };
    let dynamic = rival(chart);
    assert_eq!(dynamic.0, judge_counts(&played));
    assert_eq!(dynamic.1, played.score.ex_score());
    assert!((dynamic.2 - played.gauge.current().value).abs() < 1e-9);
    let fixed = rival(lr2_chart(&static_body(&body, &[Some(0)])));
    assert_eq!(dynamic.0, fixed.0);
    assert_eq!(dynamic.1, fixed.1);
}

/// B10: a rule comparison in the session does not change the primary's result or its branches.
#[test]
fn b10_a_rule_comparison_does_not_change_the_primary_result() {
    let body = mixed_body("SCORE>=0");
    let chart = lr2_chart(&body);
    let total = chart.total_notes;
    let (alone_frames, alone) =
        frames(normal_session(chart.clone(), total, mixed_input()), &[MIXED_END]);
    let mut primary = normal_session(chart.clone(), total, mixed_input());
    primary.comparisons.push(RuleComparison::new(normal_session(
        lr2_chart(&body),
        total,
        Vec::new(),
    )));
    let (compared_frames, compared) = frames(primary, &[MIXED_END]);
    assert_eq!(compared_frames, alone_frames);
    assert_eq!(judge_counts(&compared), judge_counts(&alone));
    assert_eq!(compared.conditional.decisions, alone.conditional.decisions);
    assert_eq!(compared.comparisons.len(), 1);
    assert_eq!(
        compared.comparisons[0].session.conditional.decisions,
        compared.conditional.decisions
    );
}

// ---------------------------------------------------------------------------------------------
// C: the cursors and the viewer seek.

/// C1: a potion before the evaluation in its millisecond (1500.2 < B = 1500.6), held through, recovers
/// once and matches the static chart.
#[test]
fn c1_a_potion_before_the_evaluation_in_its_millisecond_recovers_once() {
    let body = format!(
        "{}\n#CONDITIONAL 0.7503\n#WHEN SCORE>=0\n{}\n#DEFAULT\n{}\n#ENDCONDITIONAL\n{}",
        line(0, "F1", &[(slot_of_ms(1500.2), "0A")]),
        line(1, "11", &[(0, "01")]),
        line(1, "11", &[(0, "02")]),
        line(2, "11", &[(0, "01")]),
    );
    let input = vec![
        press_on(Lane::Key1, InputKind::Press, 1_000_000),
        press_on(Lane::Key1, InputKind::Release, 2_000_000),
    ];
    let make = |chart: PlayableChart, total: u32| normal_session(chart, total, input.clone());
    for updates in three_modes(0, 2_500_000) {
        let (_, session) = assert_static_session(&body, &make, &updates);
        assert_eq!(session.conditional.decisions.len(), 1);
    }
}

/// C4: a common note at 1500.5 (before B) and a branch note on the same lane at 1500.9 (after B,
/// an invisible note of key 1 in the branch). The common note is judged once in every update; the
/// invisible note is not judged, so this checks only the common note's side (see the report).
#[test]
fn c4_notes_of_one_lane_on_both_sides_of_the_evaluation_are_judged_once() {
    let body = format!(
        "{}\n#CONDITIONAL 0.7503\n#WHEN SCORE>=0\n{}\n#DEFAULT\n#ENDCONDITIONAL",
        line(0, "11", &[(15005, "01")]),
        line(0, "31", &[(15009, "01")]),
    );
    let input = vec![
        press_on(Lane::Key1, InputKind::Press, 1_500_300),
        press_on(Lane::Key1, InputKind::Release, 1_500_400),
        press_on(Lane::Key1, InputKind::Press, 1_500_900),
        press_on(Lane::Key1, InputKind::Release, 1_501_000),
    ];
    let make = |chart: PlayableChart, total: u32| normal_session(chart, total, input.clone());
    for updates in three_modes(0, 1_600_000) {
        let (run, session) = assert_static_session(&body, &make, &updates);
        let key1 = judged(&run).into_iter().filter(|j| j.0 == Lane::Key1).count();
        assert_eq!(key1, 1, "{updates:?}");
        assert_eq!(session.conditional.decisions[0].branch, 0);
    }
}

/// C5: a note of DEFAULT that is pressed early (before B) stays in its lane once, and the branch's
/// note at the same lane and time is not added. Judged once.
#[test]
fn c5_an_early_press_on_a_default_note_keeps_one_note_in_the_lane() {
    let body = format!(
        "#CONDITIONAL 0.7503\n#WHEN SCORE>=0\n{}\n#DEFAULT\n{}\n#ENDCONDITIONAL",
        line(0, "11", &[(15020, "01")]),
        line(0, "11", &[(15020, "01")]),
    );
    let input = vec![
        press_on(Lane::Key1, InputKind::Press, 1_500_000),
        press_on(Lane::Key1, InputKind::Release, 1_501_500),
    ];
    let make = |chart: PlayableChart, total: u32| normal_session(chart, total, input.clone());
    for updates in three_modes(0, 1_600_000) {
        let (run, session) = assert_static_session(&body, &make, &updates);
        let key1 = judged(&run).into_iter().filter(|j| j.0 == Lane::Key1).count();
        assert_eq!(key1, 1, "{updates:?}");
        assert_eq!(session.chart.lane_notes[Lane::Key1.index()].len(), 1);
    }
}

/// C6: a viewer seek (before the evaluation, inside its millisecond, just after it, and well after)
/// gives the judgements, the branch and the gauge of playing from the start. Replay and AUTO.
#[test]
fn c6_a_viewer_seek_gives_the_state_of_playing_from_the_start() {
    let body = mixed_body("SCORE>=0");
    let chart = lr2_chart(&body);
    let total = chart.total_notes;
    let (_, played) = frames(normal_session(chart.clone(), total, mixed_input()), &[MIXED_END]);
    let mut full = replay_of(&chart, &played);
    let full_judged = drive(&mut full, &[MIXED_END]);
    let (full_gauge, full_decisions) =
        (full.gauge.current().value, full.conditional.decisions.clone());
    let mut auto_full = auto_session(chart.clone(), total);
    let auto_judged = drive(&mut auto_full, &[MIXED_END]);
    for seek in [1_000_000, 1_500_300, 1_500_700, 1_501_200, 2_600_000] {
        let expected: Vec<_> = full_judged.iter().cloned().filter(|j| j.3 >= seek).collect();
        let expected_auto: Vec<_> = auto_judged.iter().cloned().filter(|j| j.3 >= seek).collect();
        assert!(!expected.is_empty(), "nothing after {seek}");
        for updates in three_modes(seek, MIXED_END) {
            let mut replay = replay_of(&chart, &played);
            prepare_viewer_seek(&mut replay, TimeUs(seek));
            let judgements = drive(&mut replay, &updates);
            assert_eq!(judgements, expected, "replay seek {seek} {updates:?}");
            assert_eq!(replay.gauge.current().value, full_gauge, "replay seek {seek}");
            assert_eq!(replay.conditional.decisions, full_decisions, "replay seek {seek}");

            let mut auto = auto_session(chart.clone(), total);
            prepare_viewer_seek(&mut auto, TimeUs(seek));
            let judgements = drive(&mut auto, &updates);
            assert_eq!(judgements, expected_auto, "AUTO seek {seek} {updates:?}");
        }
    }
}

/// C7: AUTO with a note before the evaluation in its millisecond (1500.3): after the evaluation AUTO
/// resumes at the first unjudged note and never presses the same note twice.
#[test]
fn c7_auto_after_the_evaluation_does_not_press_a_note_of_its_millisecond_twice() {
    let body = format!(
        "{}\n#CONDITIONAL 0.7503\n#WHEN AUTO==1\n{}\n#DEFAULT\n{}\n#ENDCONDITIONAL",
        line(0, "11", &[(15003, "01")]),
        line(1, "12", &[(0, "01")]),
        line(1, "13", &[(0, "01")]),
    );
    let make = |chart: PlayableChart, total: u32| auto_session(chart, total);
    let static_notes = lr2_chart(&static_body(&body, &[Some(0)])).total_notes as usize;
    for updates in three_modes(0, 3_000_000) {
        let (run, session) = assert_static_session(&body, &make, &updates);
        let all = judged(&run);
        let first = all.iter().filter(|j| j.0 == Lane::Key1).collect::<Vec<_>>();
        assert_eq!(first.len(), 1, "{updates:?}: {all:?}");
        assert_eq!(first[0].1, Judge::PGreat);
        assert_eq!(all.len(), static_notes, "{updates:?}: {all:?}");
        assert_eq!(session.conditional.decisions[0].branch, 0);
    }
}

// ---------------------------------------------------------------------------------------------
// F: the scope. The OpenLR2 clock turns on no lane buffer and no note cap.

/// F1: a dynamic chart on OpenLR2's clock has no lane buffer (`has_lane_buffer` is false, and so is
/// the public flag `legacy_read_past_lane_buffer`), before the evaluation and after it. Has_lane_buffer
/// itself is private to the judge engine; this checks the flag the session reads.
#[test]
fn f1_no_lane_buffer_before_or_after_the_evaluation() {
    let chart = lr2_chart(&mixed_body("SCORE>=0"));
    let total = chart.total_notes;
    let session = normal_session(chart, total, mixed_input());
    assert!(!session.judge.legacy_read_past_lane_buffer());
    let (_, session) = frames(session, &[1_400_000]);
    assert!(!session.judge.legacy_read_past_lane_buffer());
    let (_, session) = frames(session, &[MIXED_END]);
    assert!(!session.judge.legacy_read_past_lane_buffer());
    assert_eq!(session.conditional.decisions.len(), 1);
}

/// F2: a lane with only a mine before the evaluation, and a branch note on that lane after it. No
/// free-slot POOR comes (a judgement with no note ID), and the lane buffer stays off.
#[test]
fn f2_a_mine_only_lane_takes_no_free_slot_poor() {
    let body = format!(
        "{}\n{}\n#CONDITIONAL 0.7503\n#WHEN SCORE>=0\n{}\n#DEFAULT\n#ENDCONDITIONAL",
        line(0, "D1", &[(10000, "01")]),
        line(0, "12", &[(12000, "01")]),
        line(1, "11", &[(0, "01")]),
    );
    let input = vec![
        press_on(Lane::Key2, InputKind::Press, 1_200_000),
        press_on(Lane::Key1, InputKind::Press, 2_000_000),
    ];
    let make = |chart: PlayableChart, total: u32| normal_session(chart, total, input.clone());
    for updates in three_modes(0, MIXED_END) {
        let (run, session) = assert_static_session(&body, &make, &updates);
        let all = judged(&run);
        assert!(all.iter().all(|j| j.1 != Judge::Poor || j.0 != Lane::Key1), "{all:?}");
        assert!(!session.judge.legacy_read_past_lane_buffer());
    }
}

/// F3: the processed notes reach the total (1, the DEFAULT's count) before the branch's notes are
/// judged; the remaining notes are still judged, so the note cap does not apply.
#[test]
fn f3_the_notes_left_after_the_total_are_still_judged() {
    let body = format!(
        "{}\n#CONDITIONAL 0.7503\n#WHEN SCORE>=0\n{}\n{}\n#DEFAULT\n#ENDCONDITIONAL",
        line(0, "11", &[(3000, "01")]),
        line(1, "12", &[(0, "01")]),
        line(1, "13", &[(5000, "01")]),
    );
    let input = vec![
        press_on(Lane::Key1, InputKind::Press, 300_000),
        press_on(Lane::Key2, InputKind::Press, 2_000_000),
        press_on(Lane::Key3, InputKind::Press, 2_500_000),
    ];
    let make = |chart: PlayableChart, total: u32| normal_session(chart, total, input.clone());
    for updates in mixed_update_modes() {
        let (run, _) = assert_static_session(&body, &make, &updates);
        let all = judged(&run);
        assert_eq!(all.len(), 3, "{updates:?}: {all:?}");
        assert!(all.iter().all(|j| j.1 == Judge::PGreat), "{all:?}");
    }
}
