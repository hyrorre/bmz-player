//! A dynamic `#CONDITIONAL` on LR2's clock: the session of a chart that chooses a branch plays
//! like the session of the chart written statically with that branch (issue #290). Charts have
//! 20000 slots per measure (0.1 ms each at 120 BPM) so an evaluation can lie inside a millisecond.
use bmz_chart::import::{AssetLookup, BmsRandomSource};
use bmz_chart::model::{LongNoteMode, NoteKind};
use bmz_core::clear::GaugeType;
use bmz_core::input::InputKind;
use bmz_core::key_mode::RuleKeyMode;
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
    chart.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7);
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

#[test]
fn failed_lr2_opponent_stops_before_later_branches_and_does_not_delay_the_result() {
    let chart = lr2_chart(
        "#00011:0001\n#CONDITIONAL 1\n#WHEN SCORE>=0\n#00212:01\n#DEFAULT\n#00213:01\n#ENDCONDITIONAL",
    );
    let gauge = GaugeState::new(GaugeType::Hazard, 160.0, chart.total_notes);
    let mut host = legacy_battle_host_with(chart, Some(vec![]), gauge);
    let mut audio = TestAudio::default();
    advance_at(&mut host, &mut audio, 1_500_000);
    let rival = host.opponent.independent.as_ref().unwrap();
    assert!(rival.gauge.current_closes_play_on_zero());
    assert!(!rival.judge.has_hcn(&rival.chart));
    assert!(!rival.judge.is_exhausted(&rival.chart));
    assert!(rival.conditional.decisions.is_empty());
    let stopped_at = rival.replay_player.as_ref().unwrap().scored_until();
    assert_eq!(host.natural_result_settled_at, None);

    advance_at(&mut host, &mut audio, 4_500_000);
    assert_eq!(host.conditional.decisions.len(), 1);
    assert_eq!(host.natural_result_settled_at, Some(TimeUs(4_500_000)));
    let rival = host.opponent.independent.as_ref().unwrap();
    assert!(rival.conditional.decisions.is_empty());
    assert_eq!(rival.replay_player.as_ref().unwrap().scored_until(), stopped_at);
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

#[test]
fn lr2_comparison_polls_both_sides_of_the_primarys_fractional_branch() {
    // The key stays held over a potion in the evaluation's millisecond.
    // Its release in the next millisecond must not erase that recovery.
    let body = format!(
        "{}\n#CONDITIONAL 0.7503\n#WHEN SCORE>=0\n#00111:01\n#DEFAULT\n#00112:01\n#ENDCONDITIONAL",
        line(0, "F1", &[(slot_of_ms(1500.6), "0A")]),
    );
    let chart = lr2_chart(&body);
    let input = vec![
        press_on(Lane::Key1, InputKind::Press, 1_500_100),
        press_on(Lane::Key1, InputKind::Release, 1_501_000),
        press_on(Lane::Key1, InputKind::Press, 2_000_000),
    ];
    let (_, expected) =
        play_updates(normal_session(chart.clone(), chart.total_notes, input.clone()), &[2_500_000]);
    for replay in [false, true] {
        for updates in [&[2_500_000][..], &[1_500_200, 1_500_600, 1_501_000, 2_500_000]] {
            let mut other = normal_session(chart.clone(), chart.total_notes, vec![]);
            let mut primary = session_with_autoplay_chart(other.chart.clone());
            primary.autoplay = None;
            if replay {
                primary.replay_player =
                    Some(ReplayPlayer::new(expected.replay_recorder.events.clone()));
                other.replay_player = Some(ReplayPlayer::default());
            } else {
                primary.conditional.pending_inputs.extend(input.clone());
            }
            primary.comparisons.push(RuleComparison::new(other));
            drive(&mut primary, updates);
            let compared = &primary.comparisons[0].session;
            assert_eq!(compared.conditional.decisions, expected.conditional.decisions);
            assert_eq!(compared.result_judgements, expected.result_judgements);
            assert_eq!(compared.gauge, expected.gauge, "replay={replay} {updates:?}");
        }
    }
}

// ---------------------------------------------------------------------------------------------
// C: the cursors and the viewer seek.

#[test]
fn lr2_branch_holds_comparison_mines_until_the_next_input_is_delivered() {
    use super::legacy_progression::add_standard_comparison;

    for (offset, mine, release) in [(0, 1500.9, 1_500_700), (-5000, 1499.9, 1_499_700)] {
        let body = format!(
            "{}\n#CONDITIONAL 0.7503\n#WHEN SCORE>=0\n#00111:01\n#DEFAULT\n#00112:01\n#ENDCONDITIONAL",
            line(0, "D1", &[(slot_of_ms(mine), "0A")]),
        );
        let chart = lr2_chart(&body);
        let input = vec![press_on(Lane::Key1, InputKind::Press, 1_300_000)];
        let mut live = normal_session(chart.clone(), chart.total_notes, input);
        live.offsets.input_offset_us = offset;
        add_standard_comparison(&mut live);
        let start = live.comparisons[0].session.gauge.current().value;
        if offset < 0 {
            // The branch at 1500.6 ms only saw the poll at 1499 ms.
            live.conditional.pending_inputs.push(press_on(Lane::Key3, InputKind::Press, 1_499_100));
            drive(&mut live, &[1_504_100]);
            let position = live.conditional.evaluations[0].score_position.unwrap();
            assert_eq!((position.time, position.input_count), (TimeUs(1_499_000), 2));
        }
        live.conditional.pending_inputs.push(press_on(Lane::Key1, InputKind::Release, release));
        drive(&mut live, &[release - offset, 1_600_000]);
        assert_eq!(live.comparisons[0].session.gauge.current().value, start);
        for updates in [&[1_600_000][..], &[1_500_600, 1_600_000]] {
            let mut replay = replay_of(&chart, &live);
            add_standard_comparison(&mut replay);
            drive(&mut replay, updates);
            assert_eq!(
                replay.comparisons[0].session.gauge, live.comparisons[0].session.gauge,
                "{offset} {updates:?}"
            );
        }
    }
}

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

// ---------------------------------------------------------------------------------------------
// G: review 1 of #308.

/// The chart of G1: a scratch long note (1000 to 2002 ms) with a tap stored behind its end that is
/// earlier in time (2001.5 ms), under a block at `position`.
fn g1_body(position: &str) -> String {
    format!(
        "#00004:00\n#00056:0001\n#00102:0.001\n#00116:00000001\n#00202:0.001\n#00256:01\n\
         #00216:0001000000000000\n#00418:01\n#00316:01\n#CONDITIONAL {position}\n\
         #WHEN SCORE>=0\n#00512:01\n#DEFAULT\n#00512:01\n#ENDCONDITIONAL\n"
    )
}

/// The `(kind, time)` of the scratch lane of `chart`, in stored order.
fn scratch_lane(chart: &PlayableChart) -> Vec<(NoteKind, i64)> {
    chart.lane_notes[Lane::Scratch.index()].iter().map(|n| (n.kind, n.time.0)).collect()
}

/// The `(lane, start, end)` of the long notes of `chart`.
fn long_note_spans(chart: &PlayableChart) -> Vec<(Lane, i64, i64)> {
    chart.long_notes.iter().map(|p| (p.lane, p.start_time.0, p.end_time.0)).collect()
}

/// The long note mode a chart is read with: the chart and the charts of its branches.
fn with_long_note_mode(mut chart: PlayableChart, mode: LongNoteMode) -> PlayableChart {
    fn apply(chart: &mut PlayableChart, mode: LongNoteMode) {
        chart.metadata.long_note_mode = mode;
        for pair in &mut chart.long_notes {
            pair.mode = Some(mode);
        }
    }
    apply(&mut chart, mode);
    if let Some(program) = chart.metadata.conditional.take() {
        let mut program = (*program).clone();
        program.transform = Some(Arc::new(move |chart| apply(chart, mode)));
        chart.metadata.conditional = Some(Arc::new(program));
    }
    chart
}

/// G1: AUTO on a chart with a tap stored behind the end of a long note and earlier in time than it,
/// with the branch evaluated just before the tap (1.9, 2001.8 ms) and inside the long note (0.75,
/// 1500 ms). The notes, the judgements and the score are those of the static chart, and nothing
/// panics (the AUTO press of 2004 ms must name the next note of its lane). In LN and CN mode.
#[test]
fn g1_auto_with_a_tap_inside_a_long_note_matches_the_static_chart_at_each_evaluation() {
    for (mode, scored, ex) in [(LongNoteMode::Ln, 6, 12), (LongNoteMode::Cn, 7, 14)] {
        for (position, evaluation) in [("1.9", 2_001_800), ("0.75", 1_500_000)] {
            let body = g1_body(position);
            let chart = with_long_note_mode(lr2_chart(&body), mode);
            assert_eq!(chart.metadata.conditional_evaluation_times[0].0, evaluation);
            assert_eq!(
                scratch_lane(&chart).iter().map(|n| n.1).collect::<Vec<_>>(),
                [1_000_000, 2_002_000, 2_002_250, 2_001_500, 2_004_000],
                "{mode:?} {position}"
            );
            let total = chart.total_notes;
            let static_chart =
                with_long_note_mode(lr2_chart(&static_body(&body, &[Some(0)])), mode);
            assert!(static_chart.metadata.conditional.is_none());
            for updates in update_modes(7_000_000) {
                let tag = format!("{mode:?} {position} {} updates", updates.len());
                let (expected_run, expected) =
                    frames(auto_session(static_chart.clone(), total), &updates);
                let (run, session) = frames(auto_session(chart.clone(), total), &updates);
                assert_eq!(session.conditional.decisions.len(), 1, "{tag}");
                assert_eq!(session.conditional.decisions[0].branch, 0, "{tag}");
                assert_eq!(session.chart.metadata.long_note_mode, mode, "{tag}");
                assert_eq!(scratch_lane(&session.chart), scratch_lane(&expected.chart), "{tag}");
                assert!(
                    scratch_lane(&session.chart).iter().any(|n| n.1 == 2_001_500),
                    "{tag}: the tap is gone"
                );
                assert_eq!(
                    long_note_spans(&session.chart),
                    long_note_spans(&expected.chart),
                    "{tag}"
                );
                assert_eq!(session.scored_total_notes, expected.scored_total_notes, "{tag}");
                assert_eq!(session.chart.total_notes, expected.chart.total_notes, "{tag}");
                assert_eq!(judged(&run), judged(&expected_run), "{tag}");
                assert!(judged(&run).iter().all(|j| j.1 == Judge::PGreat), "{tag}");
                assert_eq!(session.score.bp(), 0, "{tag}");
                assert_eq!(judge_counts(&session), judge_counts(&expected), "{tag}");
                assert_eq!(session.score.ex_score(), expected.score.ex_score(), "{tag}");
                assert_eq!(judge_counts(&session)[0], scored, "{tag}");
                assert_eq!(session.score.ex_score(), ex, "{tag}");
            }
        }
    }
}

/// G2: the independent AUTO opponent of the G1 chart (`evaluate_opponent`) ends with the score of
/// the static chart's play at both evaluation positions.
#[test]
fn g2_auto_opponent_with_a_tap_inside_a_long_note_matches_the_static_chart() {
    for position in ["1.9", "0.75"] {
        let body = g1_body(position);
        let chart = lr2_chart(&body);
        let total = chart.total_notes;
        let (_, expected) =
            frames(auto_session(lr2_chart(&static_body(&body, &[Some(0)])), total), &[7_000_000]);
        let runs = run_in_three_updates(7_000_000, || {
            legacy_battle_host_with(
                chart.clone(),
                None,
                GaugeState::new(GaugeType::Normal, 160.0, total),
            )
        });
        assert_same_in_three_updates(&runs);
        let opponent = runs[0].1.opponent.independent.as_ref().expect("opponent");
        assert_eq!(opponent.conditional.decisions.len(), 1, "{position}");
        assert_eq!(score_counts(&opponent.score), judge_counts(&expected), "{position}");
        assert_eq!(opponent.score.ex_score(), 12, "{position}");
        assert_eq!(opponent.score.ex_score(), expected.score.ex_score(), "{position}");
    }
}

/// The chart of G3 to G6: a potion on key 1 at 1500.8 ms and a note on key 2 at the same time, a
/// block evaluated at 1500.6 ms whose branches differ only in key 1's first note.
fn potion_body() -> String {
    format!(
        "{}\n{}\n#CONDITIONAL 0.7503\n#WHEN SCORE>=0\n{}\n#DEFAULT\n{}\n#ENDCONDITIONAL\n{}",
        line(0, "F1", &[(slot_of_ms(1500.8), "0A")]),
        line(0, "12", &[(slot_of_ms(1500.8), "01")]),
        line(1, "11", &[(0, "01")]),
        line(1, "11", &[(0, "02")]),
        line(2, "11", &[(0, "01")]),
    )
}

/// The dynamic and the static session of [`potion_body`] with `input`, updated through `updates`:
/// both gauges after the play, and the dynamic session.
fn potion_gauges(input: &[InputEvent], updates: &[i64]) -> (f32, f32, GameSession) {
    let body = potion_body();
    let chart = lr2_chart(&body);
    assert_eq!(chart.metadata.conditional_evaluation_times[0].0, 1_500_600);
    assert_eq!(chart.total_notes, 3);
    assert!(chart.metadata.conditional.as_ref().unwrap().uses_openlr2_clock());
    let static_chart = lr2_chart(&static_body(&body, &[Some(0)]));
    let (_, expected) = play_updates(normal_session(static_chart, 3, input.to_vec()), updates);
    let (_, session) = play_updates(normal_session(chart, 3, input.to_vec()), updates);
    assert_eq!(session.conditional.decisions.len(), 1);
    (session.gauge.current().value, expected.gauge.current().value, session)
}

const KEY2_PRESSES: [i64; 3] = [1_500_100, 1_500_800, 1_501_100];

/// G3: a potion after the evaluation in its millisecond recovers with its key held through the
/// millisecond whatever another lane does: key 2's press before it, at its time and after it
/// gives the static chart's 83.33 %.
#[test]
fn g3_a_potion_after_the_evaluation_recovers_whatever_another_lane_does() {
    for key2 in KEY2_PRESSES {
        let input = vec![
            press_on(Lane::Key1, InputKind::Press, 1_000_000),
            press_on(Lane::Key1, InputKind::Release, 1_501_000),
            press_on(Lane::Key2, InputKind::Press, key2),
        ];
        for updates in update_modes(1_700_000) {
            let (value, expected, _) = potion_gauges(&input, &updates);
            let tag = format!("key 2 at {key2}, {} updates", updates.len());
            assert!((value - expected).abs() < 1e-4, "{tag}: {value} != {expected}");
            assert!((value - 83.3333).abs() < 1e-2, "{tag}: {value}");
        }
    }
}

/// G4: the key released before the potion's millisecond does not recover the potion, whatever
/// another lane does (73.33 %).
#[test]
fn g4_a_potion_after_the_evaluation_does_not_recover_when_its_key_is_up() {
    for key2 in KEY2_PRESSES {
        let input = vec![
            press_on(Lane::Key1, InputKind::Press, 1_000_000),
            press_on(Lane::Key1, InputKind::Release, 1_499_500),
            press_on(Lane::Key2, InputKind::Press, key2),
        ];
        for updates in update_modes(1_700_000) {
            let (value, expected, _) = potion_gauges(&input, &updates);
            let tag = format!("key 2 at {key2}, {} updates", updates.len());
            assert!((value - expected).abs() < 1e-4, "{tag}: {value} != {expected}");
            assert!((value - 73.3333).abs() < 1e-2, "{tag}: {value}");
        }
    }
}

/// G5: an input of the potion's own lane after the evaluation, in the potion's millisecond,
/// decides it: a press recovers, a release does not. As the static chart (updated at once).
#[test]
fn g5_an_input_of_the_potions_lane_after_the_evaluation_decides_it() {
    let gauge = |input: Vec<InputEvent>| {
        let (value, expected, _) = potion_gauges(&input, &[1_700_000]);
        assert!((value - expected).abs() < 1e-4, "{value} != {expected}");
        value
    };
    let pressed = gauge(vec![
        press_on(Lane::Key1, InputKind::Press, 1_500_700),
        press_on(Lane::Key1, InputKind::Release, 1_600_000),
        press_on(Lane::Key2, InputKind::Press, 1_500_100),
    ]);
    let released = gauge(vec![
        press_on(Lane::Key1, InputKind::Press, 1_000_000),
        press_on(Lane::Key1, InputKind::Release, 1_500_700),
        press_on(Lane::Key2, InputKind::Press, 1_500_100),
    ]);
    // The release before the evaluation, in the potion's millisecond.
    let early = gauge(vec![
        press_on(Lane::Key1, InputKind::Press, 1_000_000),
        press_on(Lane::Key1, InputKind::Release, 1_500_200),
        press_on(Lane::Key2, InputKind::Press, 1_500_100),
    ]);
    // The press at 1500.7 is an empty POOR (-2) that the potion's +10 outweighs.
    assert!((pressed - released - 8.0).abs() < 1e-3, "{pressed} {released}");
    assert!((early - released).abs() < 1e-4, "{early} {released}");
}

/// G6: the replay opponent of the G3 play passes the potion like the primary.
///
/// The key 2 presses are after the evaluation (1500.6 ms): a replay built from its events alone
/// has no recorded score position, and a press before the evaluation in its millisecond is not
/// delivered to the opponent before the evaluation then (as for the static chart's opponent
/// only through its own polls; not part of the potion rule).
#[test]
fn g6_the_battle_opponent_passes_the_potion_like_the_primary() {
    for key2 in [1_500_800, 1_501_100, 1_502_000] {
        let input = vec![
            press_on(Lane::Key1, InputKind::Press, 1_000_000),
            press_on(Lane::Key1, InputKind::Release, 1_501_000),
            press_on(Lane::Key2, InputKind::Press, key2),
        ];
        let (_, expected, played) = potion_gauges(&input, &[4_000_000]);
        let events = played.replay_recorder.events.clone();
        let chart = lr2_chart(&potion_body());
        let runs = run_in_three_updates(4_000_000, || {
            legacy_battle_host_with(
                chart.clone(),
                Some(events.clone()),
                GaugeState::new(GaugeType::Normal, 160.0, 3),
            )
        });
        assert_same_in_three_updates(&runs);
        let opponent = runs[0].1.opponent.independent.as_ref().expect("opponent");
        assert_eq!(score_counts(&opponent.score), judge_counts(&played), "key 2 at {key2}");
        let value = opponent.gauge.current().value;
        assert!((value - expected).abs() < 1e-4, "key 2 at {key2}: {value} != {expected}");
    }
}

/// The chart of G8 to G10: two ordinary notes (key 1 at 500 and 3000 ms), `blocks` empty blocks
/// evaluated at 200 ms, and with `late` a block evaluated at 6000 ms.
fn many_blocks_body(blocks: usize, late: bool) -> String {
    let mut body = format!(
        "{}\n{}\n",
        line(0, "11", &[(slot_of_ms(500.0), "01")]),
        line(1, "11", &[(slot_of_ms(1000.0), "01")]),
    );
    for _ in 0..blocks {
        body.push_str("#CONDITIONAL 0.1\n#WHEN SCORE>=0\n#DEFAULT\n#ENDCONDITIONAL\n");
    }
    if late {
        body.push_str("#CONDITIONAL 3\n#WHEN SCORE>=0\n#DEFAULT\n#ENDCONDITIONAL\n");
    }
    body
}

fn next_evaluation_scans() -> u64 {
    super::super::conditional::NEXT_EVALUATION_SCANS.with(|scans| scans.get())
}

/// Advances `steps` times by 100 ms from `from` and returns how many scans for the next
/// evaluation they ran.
fn scans_while_advancing(
    session: &mut GameSession,
    audio: &mut TestAudio,
    from: i64,
    steps: i64,
) -> u64 {
    let before = next_evaluation_scans();
    for step in 1..=steps {
        advance_at(session, audio, from + step * 100_000);
    }
    next_evaluation_scans() - before
}

/// G8: once every block is decided, a poll does not search for the next evaluation again.
#[test]
fn g8_decided_branches_are_not_searched_again_each_poll() {
    let chart = lr2_chart(&many_blocks_body(256, false));
    let total = chart.total_notes;
    let mut session = normal_session(chart, total, Vec::new());
    let mut audio = TestAudio::default();
    advance_at(&mut session, &mut audio, 900_000);
    assert_eq!(session.conditional.decisions.len(), 256);
    assert!(super::super::conditional::next_evaluation(&session).is_none());
    assert_eq!(scans_while_advancing(&mut session, &mut audio, 900_000, 7), 0);
    assert_eq!(session.conditional.decisions.len(), 256);
}

/// G9: with a branch still pending the search runs once, not for every lane and poll, and again
/// only when a block has been decided.
#[test]
fn g9_a_pending_branch_is_searched_once_not_each_poll() {
    let chart = lr2_chart(&many_blocks_body(256, true));
    let total = chart.total_notes;
    let mut session = normal_session(chart, total, Vec::new());
    let mut audio = TestAudio::default();
    advance_at(&mut session, &mut audio, 900_000);
    assert_eq!(session.conditional.decisions.len(), 256);
    assert_eq!(super::super::conditional::next_evaluation(&session), Some(TimeUs(6_000_000)));
    assert_eq!(scans_while_advancing(&mut session, &mut audio, 900_000, 7), 0);
    advance_at(&mut session, &mut audio, 6_100_000);
    assert_eq!(session.conditional.decisions.len(), 257);
    assert!(super::super::conditional::next_evaluation(&session).is_none());
}

/// G10: the G-BATTLE opponent's runtime does not search either.
#[test]
fn g10_the_opponent_does_not_search_decided_branches_each_poll() {
    let chart = lr2_chart(&many_blocks_body(256, false));
    let total = chart.total_notes;
    let mut session =
        legacy_battle_host_with(chart, None, GaugeState::new(GaugeType::Normal, 160.0, total));
    let mut audio = TestAudio::default();
    advance_at(&mut session, &mut audio, 900_000);
    assert_eq!(session.conditional.decisions.len(), 256);
    let opponent = session.opponent.independent.as_ref().expect("opponent");
    assert_eq!(opponent.conditional.decisions.len(), 256);
    assert_eq!(scans_while_advancing(&mut session, &mut audio, 900_000, 7), 0);
}

/// The chart of [`potion_body`] with a second, empty block evaluated at `second`.
fn two_evaluation_potion_body(second: &str) -> String {
    two_evaluation_potion_body_when(second, "SCORE>=0")
}

/// [`two_evaluation_potion_body`] with the second block's condition `when`.
fn two_evaluation_potion_body_when(second: &str, when: &str) -> String {
    format!(
        "{}\n{}\n#CONDITIONAL 0.7503\n#WHEN SCORE>=0\n{}\n#DEFAULT\n{}\n#ENDCONDITIONAL\n#CONDITIONAL {second}\n#WHEN {when}\n{}\n#DEFAULT\n{}\n#ENDCONDITIONAL\n{}",
        line(0, "F1", &[(slot_of_ms(1500.8), "0A")]),
        line(0, "12", &[(slot_of_ms(1500.8), "01")]),
        line(1, "11", &[(0, "01")]),
        line(1, "11", &[(0, "02")]),
        line(1, "13", &[(0, "01")]),
        line(1, "13", &[(0, "02")]),
        line(2, "11", &[(0, "01")]),
    )
}

/// G11: a second evaluation in the potion's millisecond does not pass the potion before that
/// millisecond's later inputs (key 1 released after it), and one in the next millisecond does
/// not drop it (key 1 held). Both as the static chart, updated at once.
#[test]
fn g11_a_second_evaluation_neither_passes_the_potion_early_nor_drops_it() {
    for (second, release, evaluated) in
        [("0.75045", 1_500_950, 1_500), ("0.7505", 1_502_000, 1_501)]
    {
        let body = two_evaluation_potion_body(second);
        let chart = lr2_chart(&body);
        let times = &chart.metadata.conditional_evaluation_times;
        assert_eq!(times[0].0, 1_500_600, "{second}");
        assert_eq!(times[1].0.div_euclid(1000), evaluated, "{second}: {:?}", times[1]);
        let total = chart.total_notes;
        let static_chart = lr2_chart(&static_body(&body, &[Some(0), Some(0)]));
        let input = vec![
            press_on(Lane::Key1, InputKind::Press, 1_000_000),
            press_on(Lane::Key1, InputKind::Release, release),
            press_on(Lane::Key2, InputKind::Press, 1_501_100),
        ];
        let (_, expected) =
            play_updates(normal_session(static_chart, total, input.clone()), &[1_700_000]);
        let (_, session) = play_updates(normal_session(chart, total, input), &[1_700_000]);
        assert_eq!(session.conditional.decisions.len(), 2, "{second}");
        let (value, expected) = (session.gauge.current().value, expected.gauge.current().value);
        assert!((value - expected).abs() < 1e-4, "{second}: {value} != {expected}");
    }
}

/// G12: with key 1 held from 1000 ms to 1500.95 ms, an input of another lane between the two
/// evaluations of the potion's millisecond (1500.6 and 1500.899 ms) does not pass key 1's potion
/// (1500.8 ms) before the release: the gauge is the static chart's (60 %) whether key 2 is pressed
/// before the first evaluation or between them, and the second block (`GAUGE>=65`) chooses
/// DEFAULT in both. Played and replayed, updated at once and split.
#[test]
fn g12_an_input_between_two_evaluations_of_a_millisecond_does_not_pass_the_potion() {
    for when in ["SCORE>=0", "GAUGE>=65"] {
        let body = two_evaluation_potion_body_when("0.75045", when);
        let chart = lr2_chart(&body);
        let times = &chart.metadata.conditional_evaluation_times;
        assert_eq!((times[0].0, times[1].0), (1_500_600, 1_500_899), "{when}");
        let total = chart.total_notes;
        let wanted = if when == "SCORE>=0" { 0 } else { default_of(&body, 1) };
        let static_chart = lr2_chart(&static_body(&body, &[Some(0), Some(wanted)]));
        for key2 in [1_500_100, 1_500_700] {
            let input = vec![
                press_on(Lane::Key1, InputKind::Press, 1_000_000),
                press_on(Lane::Key1, InputKind::Release, 1_500_950),
                press_on(Lane::Key2, InputKind::Press, key2),
            ];
            // The gauge of a play with the release in the potion's millisecond depends on the
            // update that polls it before the release arrives (the static chart's too), so it is
            // compared updated at once; the branches and judgements in every way of updating.
            for updates in update_modes(1_700_000) {
                let tag = format!("{when} key 2 at {key2}, {} updates", updates.len());
                let (run, session) =
                    frames(normal_session(chart.clone(), total, input.clone()), &updates);
                let branches: Vec<_> =
                    session.conditional.decisions.iter().map(|d| d.branch).collect();
                let gauge_decides = when != "SCORE>=0" && updates.len() != 1;
                if !gauge_decides {
                    assert_eq!(branches, [0, wanted], "{tag}");
                }
                let mut replay = replay_of(&chart, &session);
                let replayed = drive(&mut replay, &updates);
                let branches: Vec<_> =
                    replay.conditional.decisions.iter().map(|d| d.branch).collect();
                if !gauge_decides {
                    assert_eq!(branches, [0, wanted], "{tag} replay");
                }
                let (value, replay_value) =
                    (session.gauge.current().value, replay.gauge.current().value);
                if updates.len() == 1 {
                    let (expected_run, expected) = frames(
                        normal_session(static_chart.clone(), total, input.clone()),
                        &updates,
                    );
                    let mut expected_replay = replay_of(&static_chart, &expected);
                    drive(&mut expected_replay, &updates);
                    let (target, replay_target) =
                        (expected.gauge.current().value, expected_replay.gauge.current().value);
                    assert!((value - target).abs() < 1e-4, "{tag}: {value} != {target}");
                    assert!((value - 60.0).abs() < 1e-2, "{tag}: {value}");
                    assert!(
                        (replay_value - replay_target).abs() < 1e-4,
                        "{tag} replay: {replay_value} != {replay_target}"
                    );
                    assert_eq!(judged(&run), judged(&expected_run), "{tag}");
                    assert_eq!(judge_counts(&session), judge_counts(&expected), "{tag}");
                }
                assert_eq!(judge_counts(&session)[0], 1, "{tag}");
                assert_eq!(judge_counts(&session)[4], 0, "{tag}");
                assert!(replayed.iter().all(|j| j.1 == Judge::PGreat), "{tag}: {replayed:?}");
            }
        }
    }
}

/// The chart of H1: a long note on key 1 (1000 to 3000 ms) and a tap at 3500 ms that a BPM change of
/// the branch (240 from measure 1) moves to 2750 ms, inside the long note, under a block at 1500 ms.
const H1_BODY: &str = "#00051:0001\n#00151:0001\n#00111:00000001\n#00418:01\n\
    #CONDITIONAL 0.75\n#WHEN SCORE>=0\n#00103:F0\n#DEFAULT\n#ENDCONDITIONAL\n";

/// An AUTO session of `chart` under `rule`.
fn auto_session_for_rule(chart: PlayableChart, total: u32, rule: RuleMode) -> GameSession {
    let mut session = auto_session(chart, total);
    if rule != RuleMode::Lr2 {
        let windows =
            crate::judge::window::judge_windows_for_keymode_and_rule_mode(RuleKeyMode::K7, rule);
        session.rule_mode = rule;
        session.base_judge_windows = windows;
        session.base_judge_window = windows.note;
        session.judge = JudgeEngine::new_with_window_set(windows, rule)
            .with_chart_index(Arc::clone(&session.chart));
    }
    session
}

/// H1: a tap the branch's BPM change moves into the interval of a started long note (3500 to
/// 2750 ms in 1000 to 3000 ms) is removed, as one the branch adds there: AUTO scores the long
/// note and the tap that stays outside it, with no miss, under each rule and update step.
#[test]
fn h1_a_tap_moved_into_a_started_long_note_by_the_branch_is_removed() {
    for rule in [RuleMode::Lr2, RuleMode::Beatoraja, RuleMode::Lr2Oraja, RuleMode::Dx] {
        let chart = lr2_chart(H1_BODY);
        assert_eq!(chart.metadata.conditional_evaluation_times[0].0, 1_500_000);
        let total = chart.total_notes;
        for step in [1_000, 16_667] {
            let updates: Vec<i64> = (0..6_000_000).step_by(step).chain([6_000_000]).collect();
            let tag = format!("{rule:?} {step}");
            let (_, session) = frames(auto_session_for_rule(chart.clone(), total, rule), &updates);
            assert_eq!(session.conditional.decisions.len(), 1, "{tag}");
            assert_eq!(
                long_note_spans(&session.chart),
                [(Lane::Key1, 1_000_000, 3_000_000)],
                "{tag}"
            );
            let taps: Vec<_> = session.chart.lane_notes[Lane::Key1.index()]
                .iter()
                .filter(|n| n.time.0 > 1_000_000 && n.time.0 < 3_000_000)
                .map(|n| n.time.0)
                .collect();
            assert!(taps.is_empty(), "{tag}: {taps:?}");
            assert_eq!(session.scored_total_notes, 2, "{tag}");
            assert_eq!(judge_counts(&session), [2, 0, 0, 0, 0, 0], "{tag}");
            assert_eq!(session.score.bp(), 0, "{tag}");
        }
    }
}

/// G13: the evaluations of a played chart and of its recorded replay agree when the updates split
/// the potion's millisecond between the two evaluations (key 2 pressed at 1500.7 ms, between
/// them, and key 1 released after the potion): the `GAUGE` each evaluation saw, its calculated
/// branch and the gauge after the update, all NORMAL (20 %), and the replay reports no mismatch.
#[test]
fn g13_a_replay_split_between_two_evaluations_of_a_millisecond_agrees_with_the_play() {
    let body = two_evaluation_potion_body_when("0.75045", "GAUGE>=65");
    let chart = lr2_chart(&body);
    let total = chart.total_notes;
    let input = vec![
        press_on(Lane::Key1, InputKind::Press, 1_000_000),
        press_on(Lane::Key1, InputKind::Release, 1_500_950),
        press_on(Lane::Key2, InputKind::Press, 1_500_700),
    ];
    let split = (0..1_700_000).step_by(400).chain([1_700_000]).collect::<Vec<i64>>();
    for updates in [vec![1_700_000], split, vec![1_500_800, 1_700_000]] {
        let tag = format!("{} updates", updates.len());
        let (_, played) = frames(normal_session(chart.clone(), total, input.clone()), &updates);
        assert_eq!(played.conditional.evaluations.len(), 2, "{tag}");
        let mut replay = replay_of(&chart, &played);
        replay.gauge = GaugeState::new(GaugeType::Normal, 160.0, total);
        replay.gauge.set_initial_value(20.0);
        drive(&mut replay, &updates);
        let evaluations = |session: &GameSession| {
            session
                .conditional
                .evaluations
                .iter()
                .map(|e| (format!("{:?}", e.values), e.calculated_branch, e.decision.branch))
                .collect::<Vec<_>>()
        };
        assert_eq!(evaluations(&replay), evaluations(&played), "{tag}");
        assert_eq!(replay.gauge.current().value, played.gauge.current().value, "{tag}");
        assert!(
            replay.chart.metadata.kaleid.diagnostics.iter().all(|d| !d.contains("一致しません")),
            "{tag}: {:?}",
            replay.chart.metadata.kaleid.diagnostics
        );
        assert!(
            replay.conditional.evaluations.iter().all(|e| e.calculated_branch == e.decision.branch),
            "{tag}"
        );
    }
}

/// The `(sound, note ID)` pairs AUTO's keysounds scheduled while `session` was updated at `updates`
/// (sorted).
fn scheduled_keysounds(mut session: GameSession, updates: &[i64]) -> Vec<(u32, u32)> {
    let mut audio = TestAudio::default();
    for &now in updates {
        advance_at(&mut session, &mut audio, now);
    }
    let mut sounds: Vec<_> =
        audio.scheduled.iter().map(|s| (s.sound_id.0, s.note_id.map_or(0, |id| id.0))).collect();
    sounds.sort_unstable();
    sounds
}

/// G14: the scratch notes AUTO's keysounds are scheduled for after a branch just before a tap that
/// is stored behind a later note (1.9: 2001.8 ms, G1's chart) are the static chart's, whatever the
/// update.
#[test]
fn g14_the_keysounds_of_a_lane_stored_out_of_time_order_are_scheduled_after_a_branch() {
    for position in ["1.9", "0.75"] {
        let body = g1_body(position);
        let chart = lr2_chart(&body);
        let total = chart.total_notes;
        let static_chart = lr2_chart(&static_body(&body, &[Some(0)]));
        for updates in update_modes(7_000_000) {
            let tag = format!("{position} {} updates", updates.len());
            let expected = scheduled_keysounds(auto_session(static_chart.clone(), total), &updates);
            let sounds = scheduled_keysounds(auto_session(chart.clone(), total), &updates);
            assert!(!expected.is_empty(), "{tag}");
            let sound_ids = |v: &[(u32, u32)]| v.iter().map(|s| s.0).collect::<Vec<_>>();
            assert_eq!(sound_ids(&sounds), sound_ids(&expected), "{tag}: {sounds:?} {expected:?}");
        }
    }
}

/// The body of G15: a potion on key 1 at `potion_ms`, a block `first` (a position, or `None`) that
/// decides nothing, and a block at `second` whose `WHEN` needs `GAUGE>=25`, then one note on key 1.
fn integer_boundary_body(potion_ms: f64, first: Option<&str>, second: &str) -> String {
    let empty = first.map_or(String::new(), |position| {
        format!("#CONDITIONAL {position}\n#WHEN SCORE>=0\n#DEFAULT\n#ENDCONDITIONAL\n")
    });
    format!(
        "{}\n{}\n{empty}#CONDITIONAL {second}\n#WHEN GAUGE>=25\n#DEFAULT\n#ENDCONDITIONAL\n",
        line(0, "F1", &[(slot_of_ms(potion_ms), "0A")]),
        line(1, "11", &[(0, "01")]),
    )
}

/// G15: a block at an integer millisecond (1500.0 ms, or 0 ms) has no potion of its millisecond
/// to hold back, because that millisecond is polled for the first time with the replacing chart.
/// A potion before the next block (a note at 1500.2 ms) recovers, so the next block sees the
/// same gauge and chooses the same branch with or without the block before it.
#[test]
fn g15_a_block_at_an_integer_millisecond_does_not_hold_back_the_potion_before_the_next_block() {
    // (potion, blocks before, the second block, the key 1 press)
    for (potion_ms, positions, second, press) in
        [(1500.2, ["0.75", "0.74995"], "0.7503", 1_000_000), (0.2, ["0", "0"], "0.0003", -100_000)]
    {
        let input = vec![
            press_on(Lane::Key1, InputKind::Press, press),
            press_on(Lane::Key1, InputKind::Release, 2_000_000),
        ];
        let seen = |first: Option<&str>, updates: &[i64]| {
            let chart = lr2_chart(&integer_boundary_body(potion_ms, first, second));
            let total = chart.total_notes;
            let (_, session) = frames(normal_session(chart, total, input.clone()), updates);
            let last = session.conditional.evaluations.last().expect("the second block");
            (format!("{:?}", last.values), last.decision.branch)
        };
        for updates in update_modes(2_500_000) {
            let tag = format!("{potion_ms} {} updates", updates.len());
            let baseline = seen(None, &updates);
            assert_eq!(baseline.1, 0, "{tag}: {baseline:?}");
            assert!(baseline.0.contains("30"), "{tag}: {baseline:?}");
            for position in positions {
                assert_eq!(seen(Some(position), &updates), baseline, "{tag} block at {position}");
            }
        }
    }
}

/// The scratch lane of `body` after AUTO has played it through the branch (kind, µs).
fn scratch_after_branch(
    body: &str,
    evaluation: i64,
) -> (Vec<(NoteKind, i64)>, Vec<(NoteKind, i64)>) {
    let chart = lr2_chart(body);
    assert_eq!(chart.metadata.conditional_evaluation_times[0].0, evaluation);
    let initial = scratch_lane(&chart);
    let total = chart.total_notes;
    let mut session = auto_session(chart, total);
    let mut audio = TestAudio::default();
    for now in (0..4_500_000).step_by(1000) {
        advance_at(&mut session, &mut audio, now);
    }
    assert_eq!(session.conditional.decisions.len(), 1);
    (initial, scratch_lane(&session.chart))
}

/// G16a: a branch with a STOP moves an inner tap (2100 ms) of a started FREE ZONE behind a new tap
/// (3040 ms): the lane stays in the time order of the notes the zone protects (the inner tap, the
/// end of the zone, then the new tap).
#[test]
fn g16a_a_protected_note_moved_behind_a_later_note_by_the_branch_keeps_its_time_order() {
    let moved = format!(
        "#000SG:0001\n#001SG:0001\n{}\n#CONDITIONAL 0.9\n#WHEN SCORE>=0\n#00109:01\n{}\n\
         #DEFAULT\n#ENDCONDITIONAL\n",
        line(1, "16", &[(slot_of_ms(100.0), "01")]),
        line(1, "16", &[(slot_of_ms(40.0), "01")]),
    );
    let (initial, after) = scratch_after_branch(&moved, 1_800_000);
    assert_eq!(initial, [(NoteKind::Tap, 2_100_000), (NoteKind::FreeZoneEnd, 3_000_000)]);
    assert_eq!(
        after,
        [
            (NoteKind::Tap, 2_100_000),
            (NoteKind::FreeZoneEnd, 3_000_000),
            (NoteKind::Tap, 3_040_000)
        ]
    );
}

/// G16b: two inner taps of a started FREE ZONE stored in an order less than a millisecond reversed
/// (2002.25 then 2001.5 ms) that the branch removes keep that order.
#[test]
fn g16b_protected_notes_the_branch_removes_keep_their_relative_order() {
    let removed = "#00418:01\n#00004:00\n#00102:0.001\n#00202:0.001\n#001SG:01\n#003SG:01\n\
         #00316:01\n#CONDITIONAL 1.2\n#WHEN SCORE>=0\n#00512:01\n#DEFAULT\n#00116:00000001\n\
         #00216:0001000000000000\n#ENDCONDITIONAL\n";
    let (initial, after) = scratch_after_branch(removed, 2_000_400);
    assert_eq!(
        initial,
        [
            (NoteKind::Tap, 2_002_250),
            (NoteKind::Tap, 2_001_500),
            (NoteKind::Tap, 2_004_000),
            (NoteKind::FreeZoneEnd, 2_004_000)
        ]
    );
    assert_eq!(after, initial);
}

/// A scratch edge of `kind` at `time` µs in `direction`.
fn scratch_edge(kind: InputKind, time: i64, direction: ScratchDirection) -> InputEvent {
    InputEvent { scratch_direction: Some(direction), ..press_on(Lane::Scratch, kind, time) }
}

/// The chart of G17: a FREE ZONE (1000 to 3000 ms) on the scratch lane with a common tap at 2900
/// ms (`common`, or the same line in DEFAULT), and a branch at 1800 ms with a BPM change (240 from
/// 2000 ms) that adds a tap at 2600 ms.
fn g17_body(common: bool) -> String {
    let tap = "#00116:0000000000000000000100000000000000000000\n";
    format!(
        "#000SG:0001\n#001SG:0001\n{}#CONDITIONAL 0.9\n#WHEN SCORE>=0\n#00103:F0\n\
         #00116:0000000200\n#DEFAULT\n{}#ENDCONDITIONAL\n#00411:01\n",
        if common { tap } else { "" },
        if common { "" } else { tap },
    )
}

/// G17: a branch's BPM rise moves an added tap (2600 ms) before a protected tap of the common part
/// (2900 ms) that follows it in the new chart: the stored order is the time order, and a play by
/// hand judges both taps (no miss), whether the tap is in the common part or in DEFAULT.
#[test]
fn g17_an_added_tap_moved_before_a_protected_tap_by_the_branch_keeps_the_time_order() {
    let mut orders = Vec::new();
    for common in [true, false] {
        let body = g17_body(common);
        let chart = lr2_chart(&body);
        assert_eq!(chart.metadata.conditional_evaluation_times[0].0, 1_800_000, "{common}");
        let total = chart.total_notes;
        let input = vec![
            scratch_edge(InputKind::Press, 2_600_000, ScratchDirection::Up),
            scratch_edge(InputKind::Release, 2_650_000, ScratchDirection::Up),
            scratch_edge(InputKind::Press, 2_900_000, ScratchDirection::Down),
            scratch_edge(InputKind::Release, 2_950_000, ScratchDirection::Down),
        ];
        let updates: Vec<i64> = (0..4_500_000).step_by(1000).collect();
        let (_, session) = frames(normal_session(chart, total, input), &updates);
        let lane = scratch_lane(&session.chart);
        let times: Vec<i64> = lane.iter().map(|n| n.1).collect();
        assert!(times.windows(2).all(|w| w[0] <= w[1]), "{common}: {lane:?}");
        assert_eq!(times.len(), 3, "{common}: {lane:?}");
        assert_eq!(judge_counts(&session), [2, 0, 0, 0, 0, 0], "{common}");
        assert_eq!(session.score.ex_score(), 4, "{common}");
        orders.push(lane);
    }
    assert_eq!(orders[0], orders[1]);
}

/// The scratch lane and the scratch keysounds AUTO scheduled for the chart of `body`, played
/// through the branch with 1 ms updates.
fn scratch_and_sounds(body: &str) -> (Vec<(NoteKind, i64)>, Vec<u32>) {
    let chart = lr2_chart(body);
    let sounds: std::collections::HashSet<u32> = chart.lane_notes[Lane::Scratch.index()]
        .iter()
        .filter_map(|n| n.sound.map(|s| s.0))
        .collect();
    let total = chart.total_notes;
    let mut session = auto_session(chart, total);
    let mut audio = TestAudio::default();
    for now in (0..4_500_000).step_by(1000) {
        advance_at(&mut session, &mut audio, now);
    }
    let scheduled = audio.scheduled.iter().map(|s| s.sound_id.0).filter(|s| sounds.contains(s));
    (scratch_lane(&session.chart), scheduled.collect())
}

/// G18: of two protected taps stored a fraction of a millisecond reversed (2002.25, then 2001.5
/// ms), one in the common part (kept in the new chart) and one in DEFAULT (put back), the order of
/// the stored lane and of AUTO's keysounds (two different sounds) is the order before the branch,
/// whichever of the two is in the common part.
#[test]
fn g18_protected_notes_the_new_chart_has_and_has_not_keep_one_relative_order() {
    let head = "#00418:01\n#00004:00\n#00102:0.001\n#00202:0.001\n#001SG:01\n#003SG:01\n\
                #00316:01\n";
    let (first, second) = ("#00116:00000002\n", "#00216:0001000000000000\n");
    let block = |inside: &str| {
        format!("#CONDITIONAL 1.2\n#WHEN SCORE>=0\n#00512:03\n#DEFAULT\n{inside}#ENDCONDITIONAL\n")
    };
    let all_default = format!("{head}{}", block(&format!("{first}{second}")));
    let (expected_lane, expected_sounds) = scratch_and_sounds(&all_default);
    assert_eq!(expected_sounds.len(), 4, "{expected_sounds:?}");
    assert_ne!(expected_sounds[0], expected_sounds[1]);
    for (common, inside) in [(first, second), (second, first)] {
        let body = format!("{head}{common}{}", block(inside));
        let (lane, sounds) = scratch_and_sounds(&body);
        assert_eq!(lane, expected_lane, "{common}");
        assert_eq!(sounds, expected_sounds, "{common}");
    }
}

/// G19: a branch whose extended BPM is 0 puts the notes behind it at the end of time; the merge of
/// the protected notes does not overflow or reverse the order (key 1's note at 1000 ms stays
/// before it), and a press at 1000 ms plays through the branch without a panic.
#[test]
fn g19_a_branch_with_bpm_zero_does_not_overflow_the_merge_of_the_lane() {
    let body = "#BPM03 0\n#00011:0001\n#CONDITIONAL 0.75\n#WHEN SCORE>=0\n#00108:03\n#00311:01\n\
                #DEFAULT\n#00311:01\n#ENDCONDITIONAL\n#00412:01\n";
    let chart = lr2_chart(body);
    let total = chart.total_notes;
    let input = vec![press_on(Lane::Key1, InputKind::Press, 1_000_000)];
    let updates: Vec<i64> = (0..1_800_000).step_by(1000).collect();
    let (_, session) = frames(normal_session(chart, total, input), &updates);
    assert_eq!(session.conditional.decisions.len(), 1);
    let times: Vec<i64> =
        session.chart.lane_notes[Lane::Key1.index()].iter().map(|n| n.time.0).collect();
    assert!(times.windows(2).all(|w| w[0] <= w[1]), "{times:?}");
    assert_eq!(times.first(), Some(&1_000_000));
}

/// The chart of G20 (the protected tap at 2003.125 ms in the common part, or in DEFAULT).
fn g20_body(common: bool) -> String {
    let tap = "#00116:0000000000000000000000000000000000000000000000000001000000000000\n";
    format!(
        "#00418:01\n#00004:00\n#000SG:0001\n#00102:0.002\n#00202:0.002\n#003SG:01\n#00316:01\n{}\
         #CONDITIONAL 0.75\n#WHEN SCORE>=0\n#00103:F0\n#00116:00000002\n\
         #00216:00000300000000000000000000000000\n#DEFAULT\n{}#ENDCONDITIONAL\n",
        if common { tap } else { "" },
        if common { "" } else { tap },
    )
}

/// G20: three taps of a started FREE ZONE within 1.625 ms of each other (2003.125 protected, then
/// 2002.25 and 2001.5 of the branch) are stored in one order and judged alike whether the
/// protected tap is in the common part or in DEFAULT: no pair a millisecond or more apart is
/// reversed.
#[test]
fn g20_three_close_taps_are_merged_in_one_order_whatever_the_protected_one_is_written_in() {
    let mut orders = Vec::new();
    for common in [true, false] {
        let chart = lr2_chart(&g20_body(common));
        let total = chart.total_notes;
        let input = vec![
            scratch_edge(InputKind::Press, 1_984_000, ScratchDirection::Up),
            scratch_edge(InputKind::Press, 1_994_000, ScratchDirection::Down),
            scratch_edge(InputKind::Press, 2_004_000, ScratchDirection::Up),
            scratch_edge(InputKind::Press, 2_014_000, ScratchDirection::Down),
        ];
        let updates: Vec<i64> = (0..4_500_000).step_by(1000).collect();
        let (_, session) = frames(normal_session(chart, total, input), &updates);
        let lane = scratch_lane(&session.chart);
        for (i, a) in lane.iter().enumerate() {
            for b in &lane[i + 1..] {
                assert!(a.1 - b.1 < 1000, "{common}: {lane:?}");
            }
        }
        assert_eq!(judge_counts(&session)[..4], [3, 0, 0, 0], "{common}: {lane:?}");
        assert_eq!(session.score.ex_score(), 6, "{common}");
        orders.push(lane);
    }
    assert_eq!(orders[0], orders[1]);
}

/// The chart of G21: a FREE ZONE on the scratch lane from 0 ms (to the 4 ms measure 3), taps at the
/// 64-slot positions `common` of measure 1 (4 ms long), a block at 1500 ms whose WHEN adds taps
/// at `added` (measure 1) and `added2` (measure 2) and the BPM change `extra`. `in_default`: the
/// `common` taps are written in DEFAULT instead of the common part.
fn g21_body(
    common: &[usize],
    added: &[usize],
    added2: &[usize],
    extra: &str,
    in_default: bool,
) -> String {
    let taps = |bar: u32, at: &[usize], value: &str| {
        if at.is_empty() {
            return String::new();
        }
        let mut data = vec!["00"; 64];
        for &slot in at {
            data[slot] = value;
        }
        format!("#{bar:03}16:{}\n", data.concat())
    };
    let common_line = taps(1, common, "01");
    let (outside, inside) =
        if in_default { (String::new(), common_line) } else { (common_line, String::new()) };
    format!(
        "#00418:01\n#00004:00\n#000SG:0001\n#00102:0.002\n#00202:0.002\n#003SG:01\n#00316:01\n\
         {outside}#CONDITIONAL 0.75\n#WHEN SCORE>=0\n{extra}{}{}#DEFAULT\n{inside}#ENDCONDITIONAL\n",
        taps(1, added, "02"),
        taps(2, added2, "02"),
    )
}

/// G21: protected FREE ZONE taps in the common part and the taps a branch adds (a BPM of 60 puts
/// them in a different order than the notes of the zone): no two notes of the scratch lane a
/// millisecond or more apart are reversed after the branch, and the judgements and the EX score of
/// AUTO are the same with the protected taps written in the common part or in DEFAULT.
#[test]
fn g21_protected_free_zone_taps_and_a_slow_branch_keep_the_time_order() {
    let mut cases: Vec<(Vec<usize>, Vec<usize>, Vec<usize>)> = vec![
        (vec![49, 60], vec![9, 26, 36], vec![11, 23]),
        (vec![9, 40, 54], vec![17, 29, 53], vec![3, 22]),
        (vec![40], vec![29], vec![]),
        (vec![9, 40], vec![17, 29], vec![]),
    ];
    let mut seed = 987_654_321u64;
    let mut rand = |n: u64| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        ((seed >> 33) % n) as usize
    };
    for _ in 0..30 {
        let mut pick = |count: usize| {
            let mut slots: Vec<usize> = (0..count).map(|_| rand(64)).collect();
            slots.sort_unstable();
            slots.dedup();
            slots
        };
        let (common, added, added2) = (pick(3), pick(3), pick(2));
        if !added.iter().any(|slot| common.contains(slot)) {
            cases.push((common, added, added2));
        }
    }
    for (common, added, added2) in cases {
        let tag = format!("{common:?}/{added:?}/{added2:?}");
        let mut results = Vec::new();
        for in_default in [false, true] {
            let chart = lr2_chart(&g21_body(&common, &added, &added2, "#00103:3C\n", in_default));
            let total = chart.total_notes;
            let mut session = auto_session(chart, total);
            let mut audio = TestAudio::default();
            for now in (0..3_000_000).step_by(1000) {
                advance_at(&mut session, &mut audio, now);
            }
            assert_eq!(session.conditional.decisions.len(), 1, "{tag}");
            let lane = scratch_lane(&session.chart);
            for (i, a) in lane.iter().enumerate() {
                for b in &lane[i + 1..] {
                    assert!(a.1 - b.1 < 1000, "{tag} in DEFAULT {in_default}: {lane:?}");
                }
            }
            results.push((judge_counts(&session), session.score.ex_score(), lane));
        }
        assert_eq!(results[0].0, results[1].0, "{tag}");
        assert_eq!(results[0].1, results[1].1, "{tag}");
    }
}

/// The `(id, time µs)` of the scratch lane of `chart`, in stored order.
fn scratch_ids(chart: &PlayableChart) -> Vec<(u32, i64)> {
    chart.lane_notes[Lane::Scratch.index()].iter().map(|n| (n.id.0, n.time.0)).collect()
}

/// G22: a sweep of FREE ZONE charts with taps in the common part (protected) and in a branch that
/// raises or lowers the BPM or adds a STOP: after the branch, (1) no two notes of the scratch lane
/// a millisecond or more apart are reversed, (2) the protected notes (those of the chart before
/// the branch) keep their order from it, (3) the other notes keep the order of the replacing
/// chart.
#[test]
fn g22_a_sweep_keeps_the_time_order_and_the_order_of_each_kind_of_note() {
    let mut seed = 20_241_219u64;
    let mut rand = |n: u64| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        ((seed >> 33) % n) as usize
    };
    let extras = ["#00103:F0\n", "#00103:3C\n", "#00109:01\n", "#00103:78\n#00109:02\n"];
    let mut tried = 0;
    let mut checked = 0;
    for i in 0..400 {
        let mut pick = |count: usize| {
            let mut slots: Vec<usize> = (0..count).map(|_| rand(64)).collect();
            slots.sort_unstable();
            slots.dedup();
            slots
        };
        let (common, added, added2) = (pick(1 + i % 4), pick(1 + i % 3), pick(i % 3));
        if added.iter().any(|slot| common.contains(slot)) {
            continue;
        }
        let extra = extras[i % extras.len()];
        let in_default = i % 2 == 0;
        let body = g21_body(&common, &added, &added2, extra, in_default);
        let tag = format!("{common:?}/{added:?}/{added2:?} {extra:?} default {in_default}");
        let chart = lr2_chart(&body);
        if chart.metadata.conditional.is_none() {
            continue;
        }
        tried += 1;
        let before = scratch_ids(&chart);
        let total = chart.total_notes;
        let mut session = auto_session(chart, total);
        let mut audio = TestAudio::default();
        for now in (0..1_700_000).step_by(1000) {
            advance_at(&mut session, &mut audio, now);
        }
        assert_eq!(session.conditional.decisions.len(), 1, "{tag}");
        let after = scratch_ids(&session.chart);
        let replacing = lr2_chart(&static_body(&body, &[Some(0)]));
        let consistent = |lane: &[(u32, i64)]| {
            lane.iter().enumerate().all(|(n, a)| lane[n + 1..].iter().all(|b| a.1 - b.1 < 1000))
        };
        // The merge can only keep the order when both lists are in order to begin with (a chart
        // that a STOP and a BPM change put out of order is out of order as a static chart too).
        if consistent(&before) && consistent(&scratch_ids(&replacing)) {
            checked += 1;
            assert!(consistent(&after), "{tag}: {after:?} before {before:?}");
        }
        let old_ids: Vec<u32> = before.iter().map(|n| n.0).collect();
        let kept: Vec<u32> = after.iter().map(|n| n.0).filter(|id| old_ids.contains(id)).collect();
        assert_eq!(kept, old_ids, "{tag}: protected order {after:?}");
        let replacing = lr2_chart(&static_body(&body, &[Some(0)]));
        // Ids are per chart, so the notes that stay are compared by time.
        let got: Vec<i64> = after.iter().filter(|n| !old_ids.contains(&n.0)).map(|n| n.1).collect();
        let expected: Vec<i64> =
            scratch_ids(&replacing).iter().map(|n| n.1).filter(|time| got.contains(time)).collect();
        assert_eq!(got, expected, "{tag}: the notes that stay {after:?}");
    }
    assert!(tried > 100 && checked > 100, "{tried} {checked}");
}

/// The inputs AUTO makes over the whole chart of `text` read for LR2 with `#RANDOM` of `seed`.
fn auto_inputs_of(text: &str, seed: u32) -> usize {
    let path = std::path::Path::new("legacy.bms");
    let source = BmsRandomSource::Lr2Seed(seed);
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
    crate::autoplay::AutoplayController::default()
        .poll_edges_until(&chart, TimeUs(i64::MAX / 2))
        .len()
}

/// H1: a dropped `#CONDITIONAL` block that spans `#IF` branches (review of #335): in the key mode
/// scan `#IF` and `#ENDIF` keep their pairing, so the lanes of the four notes stay enabled and AUTO
/// makes the inputs of the static chart for both choices of `#RANDOM`.
#[test]
fn h1_auto_on_a_dropped_block_spanning_if_branches_matches_the_static_chart() {
    let text = "#BPM 120\n#WAV01 a.wav\n#00111:01\n#RANDOM 2\n#IF 1\n#CONDITIONAL 1.9\n\
        #WHEN SCORE>=0\n#00111:01\n#ENDIF\n#IF 2\n#CONDITIONAL 1.9\n#WHEN SCORE>=0\n#00112:01\n\
        #ENDIF\n#ENDRANDOM\n#DEFAULT\n#00212:01\n#ENDCONDITIONAL\n#00318:01\n#00421:01\n";
    let fixed = "#BPM 120\n#WAV01 a.wav\n#00111:01\n#00212:01\n#00318:01\n#00421:01\n";
    for variant in [text.to_string(), text.replace('\n', "\r\n"), format!("\u{feff}{text}")] {
        for seed in [0, 1] {
            assert_eq!(auto_inputs_of(fixed, seed), 4);
            assert_eq!(auto_inputs_of(&variant, seed), 4, "seed {seed} {variant:?}");
        }
    }
}

/// The chart of `bytes` read for LR2 with `#RANDOM` of `seed`, as the play loader reads it.
fn lr2_reread_of(bytes: &[u8], seed: u32) -> PlayableChart {
    let path = std::path::Path::new("legacy.bms");
    let source = BmsRandomSource::Lr2Seed(seed);
    let mut chart = bmz_chart::import::import_chart_bytes_with_assets(
        path,
        bytes,
        source.clone(),
        AssetLookup::Declared,
    )
    .unwrap()
    .chart;
    bmz_chart::import::openlr2::apply_from_bytes(&mut chart, path, bytes, &source, None).unwrap();
    chart
}

/// H2: a dropped `#CONDITIONAL` on the first line of a chart with a UTF-8 BOM and a CP932
/// full-width indent (review of #335): the branch stays out of the re-read, so AUTO plays the two
/// notes of the import (and the static chart) with no POOR and no BP, and the rank and total of the
/// branch do not leak into the judge.
#[test]
fn h2_auto_on_a_bom_hidden_dropped_program_with_a_full_width_indent_matches_the_static_chart() {
    let mut bytes = vec![0xEF, 0xBB, 0xBF, 0x81, 0x40];
    bytes.extend_from_slice(
        b"#CONDITIONAL 1.9\n#WHEN SCORE>=0\n#00121:01\n#RANK 0\n#TOTAL 999\n#DEFAULT\n\
          #00212:01\n#ENDCONDITIONAL\n#BPM 120\n#WAV01 a.wav\n#00318:01\n",
    );
    let fixed = "#BPM 120\n#WAV01 a.wav\n#00212:01\n#00318:01\n";
    for seed in [0, 1] {
        let fixed_chart = lr2_reread_of(fixed.as_bytes(), seed);
        let chart = lr2_reread_of(&bytes, seed);
        assert_eq!(chart.total_notes, 2, "seed {seed}");
        assert_eq!(chart.metadata.lr2_rank, fixed_chart.metadata.lr2_rank, "seed {seed}");
        assert_eq!(chart.metadata.total, fixed_chart.metadata.total, "seed {seed}");
        let inputs = |chart: &PlayableChart| {
            crate::autoplay::AutoplayController::default()
                .poll_edges_until(chart, TimeUs(i64::MAX / 2))
                .len()
        };
        assert_eq!(inputs(&chart), inputs(&fixed_chart), "seed {seed}");
        let total = chart.total_notes;
        let updates: Vec<i64> = (0..6_000_000).step_by(16_667).chain([6_000_000]).collect();
        let (_, session) = frames(auto_session(chart, total), &updates);
        assert_eq!(judge_counts(&session), [2, 0, 0, 0, 0, 0], "seed {seed}");
        assert_eq!(session.score.bp(), 0, "seed {seed}");
    }
}

/// H3: the owner's chart of the second review of #335: `#SWITCH` / `#CASE` / `#ENDSW` around the 2P
/// note of the dropped `#WHEN` of the `#IF 1` block. The resolver skips those lines without moving
/// its `#IF` state, so the note stays out of the re-read: AUTO makes the three inputs of the static
/// chart for both choices of `#RANDOM`, and the key mode is 7K.
#[test]
fn h3_auto_on_a_dropped_branch_wrapped_in_a_switch_matches_the_static_chart() {
    let text = "#BPM 120\n#WAV01 a.wav\n#00111:01\n#RANDOM 2\n#IF 1\n#CONDITIONAL 1.9\n\
        #WHEN SCORE>=0\n#SWITCH 1\n#CASE 1\n#00121:01\n#ENDSW\n#DEFAULT\n#00212:01\n\
        #ENDCONDITIONAL\n#ENDIF\n#IF 2\n#CONDITIONAL 1.9\n#WHEN SCORE>=0\n#00111:01\n#DEFAULT\n\
        #00212:01\n#ENDCONDITIONAL\n#ENDIF\n#ENDRANDOM\n#00318:01\n";
    let fixed = "#BPM 120\n#WAV01 a.wav\n#00111:01\n#00212:01\n#00318:01\n";
    for variant in [text.to_string(), text.replace('\n', "\r\n"), format!("\u{feff}{text}")] {
        for seed in [0, 1] {
            assert_eq!(auto_inputs_of(fixed, seed), 3);
            assert_eq!(auto_inputs_of(&variant, seed), 3, "seed {seed} {variant:?}");
            let chart = lr2_reread_of(variant.as_bytes(), seed);
            assert_eq!(chart.layout_key_mode().raw(), KeyMode::K7, "seed {seed} {variant:?}");
            assert_eq!(chart.total_notes, 3, "seed {seed} {variant:?}");
        }
    }
}
