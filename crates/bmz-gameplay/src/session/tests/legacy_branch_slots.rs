//! LR2 の動的分岐と空きスロット（段階 B）の受け入れテスト。`docs/legacy-judge.md` の「B」。
//! 譜面は 1 小節 2000 スロット（1 目盛 1ms）の BMS。評価時刻 1500 の `#CONDITIONAL` で、
//! 選ばれる枝が KEY1 に 2000 のノートを足す。NORMAL ゲージ（閉店しない）。
use bmz_core::clear::GaugeType;
use bmz_core::input::InputKind;
use bmz_core::lane::Lane;

use super::legacy::{
    assert_same_in_three_updates, judge_counts, legacy_battle_host_with, legacy_session,
    run_in_three_updates,
};
use super::legacy_progression::{bms_line_n, imported_k7, press_on};
use super::legacy_replay::{drive, replay_of, update_modes};
use super::*;

/// 全テストを進める終了時刻（µs）。
const END: i64 = 4_000_000;

/// 1 小節の目盛の数（1 目盛 1ms）。
const SLOTS: usize = 2000;

fn line(bar: u32, channel: &str, slots: &[usize]) -> String {
    bms_line_n(bar, channel, SLOTS, slots)
}

/// 評価時刻 1500（0.75 小節）の分岐。`condition` が成り立つ枝だけ KEY1 に 2000 のノートを足す。
/// DEFAULT の枝は空。
fn branch(condition: &str) -> String {
    format!(
        "#CONDITIONAL 0.75\n#WHEN {condition}\n{}\n#DEFAULT\n#ENDCONDITIONAL",
        line(1, "11", &[0])
    )
}

/// B1 の譜面（分岐の条件は `condition`）: KEY1 に地雷 1000、KEY2 に共通のノート 3000、分岐。
fn b1_chart(condition: &str) -> PlayableChart {
    let body =
        format!("{}\n{}\n{}", line(0, "D1", &[1000]), line(1, "12", &[1000]), branch(condition));
    imported_k7(&body)
}

/// NORMAL ゲージの Human の session。`input` は保留入力として渡す。
fn normal_play(chart: PlayableChart, input: Vec<InputEvent>) -> GameSession {
    let mut session = legacy_session(chart);
    session.gauge = GaugeState::new(GaugeType::Normal, 160.0, session.chart.total_notes);
    session.conditional.pending_inputs.extend(input);
    session
}

/// B1 の入力: KEY1 を 2000、KEY2 を 3000 で Press（KEY1 は 1000 の前後で押さない）。
fn b1_input() -> Vec<InputEvent> {
    vec![
        press_on(Lane::Key1, InputKind::Press, 2_000_000),
        press_on(Lane::Key2, InputKind::Press, 3_000_000),
    ]
}

/// B1: 枝が選ばれ、KEY1 に 2000 のノートが足される。PGREAT 2 / POOR 0 / EX 4 / BP 0。
/// 採点ノーツ数は 2。ノート ID のない判定イベントは出ない。`legacy_read_past_lane_buffer` は false。
#[test]
fn b1_a_branch_note_and_a_mine_only_lane_give_no_idless_judgements() {
    let runs = run_in_three_updates(END, || normal_play(b1_chart("SCORE>=0"), b1_input()));
    assert_same_in_three_updates(&runs);
    let session = &runs[0].1;
    let judgements = &runs[0].0;
    assert_eq!(judge_counts(session), [2, 0, 0, 0, 0, 0], "{judgements:?}");
    assert_eq!(session.score.ex_score(), 4);
    assert_eq!(session.score.bp(), 0);
    assert_eq!(session.scored_total_notes, 2);
    assert!(judgements.iter().all(|j| j.0.is_some()), "{judgements:?}");
    assert!(!session.judge.legacy_read_past_lane_buffer());
}

/// B2: B1 を記録し、全レーンのリプレイとして 3 通りの更新で再生する。判定の列は B1 と同じ。
#[test]
fn b2_the_recorded_branch_play_replays_the_same_judgements_in_every_update() {
    let played = run_in_three_updates(END, || normal_play(b1_chart("SCORE>=0"), b1_input()));
    assert_same_in_three_updates(&played);
    let chart = b1_chart("SCORE>=0");
    for updates in update_modes(0, END) {
        let mut replay = replay_of(&chart, &played[0].1);
        let judgements = drive(&mut replay, &updates);
        assert_eq!(judgements, played[0].0);
    }
}

/// B3: B1 のリプレイを、G-BATTLE の独立したリプレイの相手として再生する。相手の判定・スコア・ゲージは B1 と一致。
#[test]
fn b3_the_battle_opponent_with_the_b1_replay_matches_b1() {
    let played = run_in_three_updates(END, || normal_play(b1_chart("SCORE>=0"), b1_input()));
    let events = played[0].1.replay_recorder.events.clone();
    let runs = run_in_three_updates(END, || {
        legacy_battle_host_with(
            b1_chart("SCORE>=0"),
            Some(events.clone()),
            GaugeState::new(GaugeType::Normal, 160.0, b1_chart("SCORE>=0").total_notes),
        )
    });
    assert_same_in_three_updates(&runs);
    let primary = &played[0].1;
    for (_, host) in &runs {
        let rival = host.opponent.independent.as_ref().expect("opponent");
        assert_eq!(judge_counts_of(&rival.score), judge_counts(primary));
        assert_eq!(rival.score.ex_score(), primary.score.ex_score());
        assert_eq!(rival.score.bp(), primary.score.bp());
        assert_eq!(rival.gauge.current().value, primary.gauge.current().value);
    }
}

/// 判定の数（PGREAT, GREAT, GOOD, BAD, POOR, 空POOR）。G-BATTLE の相手の `ScoreState` 用。
fn judge_counts_of(score: &ScoreState) -> [u32; 6] {
    let judges = &score.judges;
    [
        judges.fast_pgreat + judges.slow_pgreat,
        judges.fast_great + judges.slow_great,
        judges.fast_good + judges.slow_good,
        judges.fast_bad + judges.slow_bad,
        judges.fast_poor + judges.slow_poor,
        judges.fast_empty_poor + judges.slow_empty_poor,
    ]
}

/// B4: KEY1 にノート 10（分岐前の最後のオブジェクト）、KEY2 に共通のノート 3000、分岐は B1 と同じ。
/// KEY1 を 160、2000、KEY2 を 3000 で Press（160 の Press は 10 のノートから +150ms で BAD）。
/// 10 のノートが BAD 1 回、2000 と 3000 のノートが PGREAT。BAD は空きスロットへ連鎖しない。ノート ID のない判定は出ない。
#[test]
fn b4_a_bad_before_the_branch_does_not_chain_into_a_free_slot() {
    let body =
        format!("{}\n{}\n{}", line(0, "11", &[10]), line(1, "12", &[1000]), branch("SCORE>=0"));
    let chart = imported_k7(&body);
    let input = vec![
        press_on(Lane::Key1, InputKind::Press, 160_000),
        press_on(Lane::Key1, InputKind::Release, 200_000),
        press_on(Lane::Key1, InputKind::Press, 2_000_000),
        press_on(Lane::Key2, InputKind::Press, 3_000_000),
    ];
    let runs = run_in_three_updates(END, || normal_play(chart.clone(), input.clone()));
    assert_same_in_three_updates(&runs);
    let judgements = &runs[0].0;
    assert_eq!(judge_counts(&runs[0].1), [2, 0, 0, 1, 0, 0], "{judgements:?}");
    assert!(judgements.iter().all(|j| j.0.is_some()), "{judgements:?}");
    assert!(judgements.iter().any(|j| j.1 == Judge::Bad && j.2 == 150_000), "{judgements:?}");
}

/// B5: B1 の譜面で DEFAULT の枝が選ばれる（KEY1 にノートが足されない）。KEY2 を 3000 で Press。
/// PGREAT 1 / POOR 0 / BP 0。KEY1 に判定イベントが出ない。
#[test]
fn b5_the_default_branch_adds_no_key1_note_and_judges_nothing_on_key1() {
    let input = vec![press_on(Lane::Key2, InputKind::Press, 3_000_000)];
    let runs = run_in_three_updates(END, || normal_play(b1_chart("SCORE>=99999"), input.clone()));
    assert_same_in_three_updates(&runs);
    let session = &runs[0].1;
    let judgements = &runs[0].0;
    assert_eq!(judge_counts(session), [1, 0, 0, 0, 0, 0], "{judgements:?}");
    assert_eq!(session.score.bp(), 0);
    assert!(judgements.iter().all(|j| j.0.is_some()), "{judgements:?}");
    assert_eq!(judgements.len(), 1, "KEY1 judged: {judgements:?}");
}

/// B6: B1 から `#CONDITIONAL` を除いた通常の譜面（KEY1 に地雷だけ、KEY2 にノート 3000、総ノーツ 1）。
/// KEY2 を 3000 で Press。従来どおり、1002 のポーリングで空きスロットの POOR 1。上限に達し、KEY2 のノートは判定しない。
#[test]
fn b6_without_the_conditional_the_mine_lane_takes_a_free_slot_poor_at_1002() {
    let body = format!("{}\n{}", line(0, "D1", &[1000]), line(1, "12", &[1000]));
    let chart = imported_k7(&body);
    assert_eq!(chart.total_notes, 1);
    let input = vec![press_on(Lane::Key2, InputKind::Press, 3_000_000)];
    let runs = run_in_three_updates(END, || normal_play(chart.clone(), input.clone()));
    assert_same_in_three_updates(&runs);
    let judgements = &runs[0].0;
    assert_eq!(judge_counts(&runs[0].1), [0, 0, 0, 0, 1, 0], "{judgements:?}");
    assert_eq!(judgements.len(), 1, "{judgements:?}");
    assert!(judgements[0].0.is_none(), "{judgements:?}");
    assert_eq!(judgements[0].3, 1_002_000, "{judgements:?}");
}

/// O6-C2: the X6 chart (a branch evaluated at 1000.5 ms; branch A has a KEY1 note at 1001 ms),
/// played with KEY1 pressed at 1000.2 and 1000.7 ms (each released 0.2 ms later).
fn c2_chart() -> PlayableChart {
    let branch = bms_line_n(0, "11", 2_000, &[1_001]);
    let body = format!("#CONDITIONAL 0.50025\n#WHEN AUTO==0\n{branch}\n#DEFAULT\n#ENDCONDITIONAL");
    imported_k7(&body)
}

fn c2_input() -> Vec<InputEvent> {
    vec![
        press_on(Lane::Key1, InputKind::Press, 1_000_200),
        press_on(Lane::Key1, InputKind::Release, 1_000_400),
        press_on(Lane::Key1, InputKind::Press, 1_000_700),
        press_on(Lane::Key1, InputKind::Release, 1_000_900),
    ]
}

/// The recorded play of the C2 chart, as a replay player with or without the evaluation's
/// position.
fn c2_player(with_position: bool) -> crate::replay::ReplayPlayer {
    let mut played = super::legacy_progression::play(c2_chart(), c2_input());
    super::legacy::advance_at(&mut played, &mut TestAudio::default(), 1_100_000);
    let mut evaluations = played.conditional.evaluations.clone();
    if !with_position {
        for evaluation in &mut evaluations {
            evaluation.score_position = None;
        }
    }
    super::legacy_progression::replay_with_branches(
        played.replay_recorder.events.clone(),
        evaluations,
        played.conditional.decisions.clone(),
    )
}

/// The judgement counts of a main session and of a G-BATTLE opponent playing `player`, each in
/// the updates all at once, every 16.667 ms and every 1 ms.
fn c2_counts(player: &crate::replay::ReplayPlayer) -> ([u32; 6], [u32; 6]) {
    let modes: [Vec<i64>; 3] = [
        vec![1_100_000],
        (0..1_100_000).step_by(16_667).chain([1_100_000]).collect(),
        (0..1_100_000).step_by(1_000).chain([1_100_000]).collect(),
    ];
    let mut main_counts = None;
    let mut opponent_counts = None;
    for updates in modes {
        let mut main = super::legacy_progression::replay_session(c2_chart(), player.clone());
        let mut audio = TestAudio::default();
        for &now in &updates {
            super::legacy::advance_at(&mut main, &mut audio, now);
        }
        let mut host = legacy_battle_host_with(
            c2_chart(),
            Some(player.events.clone()),
            GaugeState::new(GaugeType::Normal, 160.0, 1),
        );
        let rival = host.opponent.independent.as_mut().expect("opponent");
        rival.replay_player = Some(player.clone());
        rival.conditional = super::super::conditional::ConditionalRuntime::from_player(
            rival.replay_player.as_ref(),
        );
        let mut audio = TestAudio::default();
        for &now in &updates {
            super::legacy::advance_at(&mut host, &mut audio, now);
        }
        let rival = host.opponent.independent.as_ref().expect("opponent");
        let (main_now, opponent_now) = (judge_counts(&main), judge_counts_of(&rival.score));
        assert_eq!(*main_counts.get_or_insert(main_now), main_now, "main {}", updates.len());
        assert_eq!(
            *opponent_counts.get_or_insert(opponent_now),
            opponent_now,
            "opponent {}",
            updates.len()
        );
    }
    (main_counts.unwrap(), opponent_counts.unwrap())
}

/// O6-C2a/b: a replay without the evaluation's position stops before the evaluation: the press at
/// 1000.7 ms is judged on the chart of branch A by a main session and by an opponent alike.
#[test]
fn o6_c2ab_a_replay_without_a_position_stops_before_the_evaluation_for_both() {
    let (main, opponent) = c2_counts(&c2_player(false));
    assert_eq!(main, [1, 0, 0, 0, 0, 0], "main");
    assert_eq!(opponent, main, "opponent");
}

/// O6-C2c: with the position recorded the opponent plays as before: as the main session.
#[test]
fn o6_c2c_a_replay_with_a_position_plays_the_same_for_both() {
    let (main, opponent) = c2_counts(&c2_player(true));
    assert_eq!(opponent, main);
}

/// The X14 chart (branch evaluated at 1000.5 ms; KEY1 pressed at 1000.2, KEY2 at 1000.7), recorded
/// as a replay player with or without the evaluation's position.
fn x14_player(with_position: bool) -> crate::replay::ReplayPlayer {
    let mut played = super::legacy_progression::play(
        super::legacy_progression::imported_k7(&super::legacy_progression::x14_body()),
        super::legacy_progression::x14_input(),
    );
    super::legacy::advance_at(&mut played, &mut TestAudio::default(), 1_100_000);
    let mut evaluations = played.conditional.evaluations.clone();
    if !with_position {
        for evaluation in &mut evaluations {
            evaluation.score_position = None;
        }
    }
    super::legacy_progression::replay_with_branches(
        played.replay_recorder.events.clone(),
        evaluations,
        played.conditional.decisions.clone(),
    )
}

/// The judgement counts of a main session and of a G-BATTLE opponent playing
/// `player` on the X14 chart, each in every update mode (which must agree).
fn x14_runs(player: &crate::replay::ReplayPlayer) -> ([u32; 6], [u32; 6]) {
    let chart = super::legacy_progression::imported_k7(&super::legacy_progression::x14_body());
    let modes: [Vec<i64>; 3] = [
        vec![1_100_000],
        (0..1_100_000).step_by(16_667).chain([1_100_000]).collect(),
        (0..1_100_000).step_by(400).chain([1_100_000]).collect(),
    ];
    let (mut main_out, mut opponent_out) = (None, None);
    for updates in modes {
        let mut main = super::legacy_progression::replay_session(chart.clone(), player.clone());
        let mut audio = TestAudio::default();
        for &now in &updates {
            super::legacy::advance_at(&mut main, &mut audio, now);
        }
        let mut host = legacy_battle_host_with(
            chart.clone(),
            Some(player.events.clone()),
            GaugeState::new(GaugeType::Normal, 160.0, 2),
        );
        let rival = host.opponent.independent.as_mut().expect("opponent");
        rival.replay_player = Some(player.clone());
        rival.conditional = super::super::conditional::ConditionalRuntime::from_player(
            rival.replay_player.as_ref(),
        );
        let mut audio = TestAudio::default();
        for &now in &updates {
            super::legacy::advance_at(&mut host, &mut audio, now);
        }
        let rival = host.opponent.independent.as_ref().expect("opponent");
        let (main_now, opponent_now) = (judge_counts(&main), judge_counts_of(&rival.score));
        assert_eq!(*main_out.get_or_insert(main_now), main_now, "main {}", updates.len());
        assert_eq!(
            *opponent_out.get_or_insert(opponent_now),
            opponent_now,
            "opponent {} (position recorded: {})",
            updates.len(),
            player.kaleid.as_ref().unwrap().evaluations.iter().all(|e| e.score_position.is_some())
        );
    }
    (main_out.unwrap(), opponent_out.unwrap())
}

/// A press before the evaluation in the evaluation's own millisecond (KEY1 at 1000.2 ms, B =
/// 1000.5 ms) is judged on the old chart by a replay without a recorded position, as with one:
/// both the main session and the G-BATTLE opponent give the same judgements.
#[test]
fn o6_x14_a_replay_without_a_position_keeps_the_press_before_the_evaluation() {
    let (main, opponent) = x14_runs(&x14_player(true));
    assert_eq!(main, [2, 0, 0, 0, 0, 0], "main with position");
    assert_eq!(opponent, main, "opponent with position");
    let (main_none, opponent_none) = x14_runs(&x14_player(false));
    assert_eq!(main_none, main, "main without position");
    assert_eq!(opponent_none, main, "opponent without position");
}
