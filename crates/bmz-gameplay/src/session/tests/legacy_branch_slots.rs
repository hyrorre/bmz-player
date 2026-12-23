//! LR2 の動的分岐と空きスロット（段階 B）の受け入れテスト。`docs/legacy-judge.md` の「B」。
//! 譜面は 1 小節 2000 スロット（1 目盛 1ms）の BMS。評価時刻 1500 の `#CONDITIONAL` で、
//! 選ばれる枝が KEY1 に 2000 のノートを足す。NORMAL ゲージ（閉店しない）。
use bmz_core::clear::GaugeType;
use bmz_core::input::InputKind;
use bmz_core::key_mode::RuleKeyMode;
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

/// The update sequences every test below compares: all at once, split once at `split`, every
/// 16.667 ms and every 1 ms, each ending at `end`.
fn split_modes(split: i64, end: i64) -> [Vec<i64>; 4] {
    [
        vec![end],
        vec![split, end],
        (0..end).step_by(16_667).chain([end]).collect(),
        (0..end).step_by(1_000).chain([end]).collect(),
    ]
}

/// The C2 chart (branch at 1000.5 ms) with a KEY7 note at 1150 ms in both branches.
fn closing_chart() -> PlayableChart {
    let branch = bms_line_n(0, "11", 2_000, &[1_001]);
    let body = format!(
        "{}\n#CONDITIONAL 0.50025\n#WHEN AUTO==0\n{branch}\n#DEFAULT\n#ENDCONDITIONAL",
        bms_line_n(0, "19", 2_000, &[1_150])
    );
    imported_k7(&body)
}

/// The recording of the C2 inputs on the closing chart, without its evaluation position (the
/// repoll boundaries stay), as the opponent's replay.
fn closing_player() -> crate::replay::ReplayPlayer {
    let mut played = super::legacy_progression::play(closing_chart(), c2_input());
    super::legacy::advance_at(&mut played, &mut TestAudio::default(), 1_100_000);
    let mut evaluations = played.conditional.evaluations.clone();
    for evaluation in &mut evaluations {
        evaluation.score_position = None;
    }
    super::legacy_progression::replay_with_branches(
        played.replay_recorder.events.clone(),
        evaluations,
        played.conditional.decisions.clone(),
    )
}

/// A G-BATTLE host whose HARD gauge (1 %) closes at the 1000 ms poll (an early KEY7 BAD at
/// 1000.2 ms), with `player` as the opponent, advanced through `updates`: the opponent's judgement
/// counts.
fn closing_host_opponent(player: &crate::replay::ReplayPlayer, updates: &[i64]) -> [u32; 6] {
    closing_host_opponent_on(closing_chart(), player, updates).0
}

/// `closing_host_opponent` on `chart`, with the opponent's EX score too.
fn closing_host_opponent_on(
    chart: PlayableChart,
    player: &crate::replay::ReplayPlayer,
    updates: &[i64],
) -> ([u32; 6], u32) {
    let total = chart.total_notes;
    let mut host = legacy_battle_host_with(
        chart,
        Some(player.events.clone()),
        GaugeState::new(GaugeType::Hard, 160.0, total),
    );
    let mut press = super::human_press(TimeUs(1_000_200));
    press.lane = Lane::Key7;
    host.conditional.pending_inputs.push(press);
    host.gauge = GaugeState::new(GaugeType::Hard, 160.0, total);
    host.gauge.set_initial_value(1.0);
    let rival = host.opponent.independent.as_mut().expect("opponent");
    rival.replay_player = Some(player.clone());
    rival.conditional =
        super::super::conditional::ConditionalRuntime::from_player(rival.replay_player.as_ref());
    let mut audio = TestAudio::default();
    for &now in updates {
        super::legacy::advance_at(&mut host, &mut audio, now);
    }
    assert_eq!(host.state, PlayState::Failed, "{updates:?}");
    assert_eq!(host.scoring_closed_at, Some(TimeUs(1_000_000)), "{updates:?}");
    let score = &host.opponent.independent.as_ref().expect("opponent").score;
    (judge_counts_of(score), score.ex_score())
}

/// An opponent replay without a position that is scored through a closing at the evaluation's
/// own millisecond (the host's closing poll, or the opponent's manual stop) keeps the edges
/// after the evaluation for the chart of the branch: the press at 1000.7 ms judges the KEY1 note
/// of branch A, as when the update is split at 1000 ms.
#[test]
fn o6_c2d_a_closing_at_the_evaluation_millisecond_keeps_the_edges_after_it_for_the_new_chart() {
    let player = closing_player();
    for updates in split_modes(1_000_000, 1_100_000) {
        assert_eq!(
            closing_host_opponent(&player, &updates),
            [1, 0, 0, 0, 0, 0],
            "host {updates:?}"
        );
    }
    let mut stopped = player.clone();
    let evidence = stopped.kaleid.as_mut().expect("evidence");
    evidence.manually_stopped = true;
    evidence.scored_through = Some(TimeUs(1_000_000));
    evidence.ended_at = TimeUs(1_000_950);
    let chart = closing_chart();
    for updates in split_modes(1_000_000, 1_100_000) {
        let mut host = legacy_battle_host_with(
            chart.clone(),
            Some(stopped.events.clone()),
            GaugeState::new(GaugeType::Normal, 160.0, chart.total_notes),
        );
        let rival = host.opponent.independent.as_mut().expect("opponent");
        rival.replay_player = Some(stopped.clone());
        rival.conditional = super::super::conditional::ConditionalRuntime::from_player(
            rival.replay_player.as_ref(),
        );
        let mut audio = TestAudio::default();
        for &now in &updates {
            super::legacy::advance_at(&mut host, &mut audio, now);
        }
        let rival = host.opponent.independent.as_ref().expect("opponent");
        assert_eq!(judge_counts_of(&rival.score), [1, 0, 0, 0, 0, 0], "stop {updates:?}");
    }
}

/// #312: BPM 120, a branch evaluated at 1500.6 ms (`#CONDITIONAL 0.7503`), a KEY2 note at
/// 1500.8 ms in both branches and KEY1 notes at 2000 and 4000 ms in the branch.
fn issue_312_chart() -> PlayableChart {
    let body = format!(
        "{}\n#CONDITIONAL 0.7503\n#WHEN SCORE>=0\n{}\n{}\n#DEFAULT\n#ENDCONDITIONAL",
        bms_line_n(0, "12", 20_000, &[15_008]),
        bms_line_n(1, "11", 1, &[0]),
        bms_line_n(2, "11", 1, &[0]),
    );
    imported_k7(&body)
}

/// A replay of a KEY2 press at `press_us` (released 100 us later) on the #312 chart, with the
/// branch decision but neither the evaluation's position nor any repoll boundary: as a replay of
/// an old or an external record.
fn issue_312_player(press_us: i64) -> crate::replay::ReplayPlayer {
    let input = vec![
        press_on(Lane::Key2, InputKind::Press, press_us),
        press_on(Lane::Key2, InputKind::Release, press_us + 100),
    ];
    let mut played = super::legacy_progression::play(issue_312_chart(), input);
    super::legacy::advance_at(&mut played, &mut TestAudio::default(), 1_900_000);
    let mut events = played.replay_recorder.events.clone();
    assert_eq!(events.len(), 2, "{events:?}");
    for event in &mut events {
        event.applied_after = None;
    }
    crate::replay::ReplayPlayer {
        events,
        kaleid: Some(bmz_chart::kaleid::KaleidPlayEvidence {
            ended_at: TimeUs(4_100_000),
            ..Default::default()
        }),
        branch_decisions: Some(played.conditional.decisions.clone()),
        ..Default::default()
    }
}

/// Judgement counts, EX and gauge of a main session and of a G-BATTLE opponent playing `player`
/// on the #312 chart at 1900 ms, for every update sequence (which must agree).
fn issue_312_runs(player: &crate::replay::ReplayPlayer) -> ([u32; 6], u32, f32) {
    let chart = issue_312_chart();
    let total = chart.total_notes;
    let mut outcome = None;
    for updates in split_modes(1_501_000, 1_900_000) {
        let mut main = super::legacy_progression::replay_session(chart.clone(), player.clone());
        main.gauge = GaugeState::new(GaugeType::Normal, 160.0, total);
        let mut audio = TestAudio::default();
        for &now in &updates {
            super::legacy::advance_at(&mut main, &mut audio, now);
        }
        let mut host = legacy_battle_host_with(
            chart.clone(),
            Some(player.events.clone()),
            GaugeState::new(GaugeType::Normal, 160.0, total),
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
        let main_now = (judge_counts(&main), main.score.ex_score(), main.gauge.current().value);
        let rival_now =
            (judge_counts_of(&rival.score), rival.score.ex_score(), rival.gauge.current().value);
        assert_eq!(rival_now, main_now, "opponent {updates:?}");
        assert_eq!(*outcome.get_or_insert(main_now), main_now, "main {updates:?}");
    }
    outcome.unwrap()
}

/// #312: with neither a position nor a repoll boundary, a KEY2 press at the evaluation (1500.6 ms)
/// or after it in its millisecond (1500.9 ms) judges the note of 1500.8 ms once (PGREAT) on the
/// chart of the branch, for a main session and an opponent, in every update.
#[test]
fn issue_312_edges_at_and_after_the_evaluation_are_judged_once_without_any_record() {
    for press in [1_500_600, 1_500_900] {
        let (counts, ex, gauge) = issue_312_runs(&issue_312_player(press));
        assert_eq!(counts, [1, 0, 0, 0, 0, 0], "press {press}");
        assert_eq!(ex, 2, "press {press}");
        assert!(gauge > 50.0, "press {press}: {gauge}");
    }
}

/// The closing chart with a KEY2 note at 1000 ms in both branches, which the KEY2 press at
/// 1000.2 ms (before the evaluation, in its millisecond) judges. The KEY1 press at 1000.7 ms
/// (after it) judges the note of branch A at 1001 ms.
fn pressed_chart() -> PlayableChart {
    let branch = bms_line_n(0, "11", 2_000, &[1_001]);
    let body = format!(
        "{}\n{}\n#CONDITIONAL 0.50025\n#WHEN AUTO==0\n{branch}\n#DEFAULT\n#ENDCONDITIONAL",
        bms_line_n(0, "12", 2_000, &[1_000]),
        bms_line_n(0, "19", 2_000, &[1_150])
    );
    imported_k7(&body)
}

/// The recording of KEY2 at 1000.2 ms and KEY1 at 1000.7 ms on `pressed_chart`, as the opponent's
/// replay with or without the evaluation's position (the repoll boundaries stay).
fn pressed_player(with_position: bool) -> crate::replay::ReplayPlayer {
    let input = vec![
        press_on(Lane::Key2, InputKind::Press, 1_000_200),
        press_on(Lane::Key2, InputKind::Release, 1_000_400),
        press_on(Lane::Key1, InputKind::Press, 1_000_700),
        press_on(Lane::Key1, InputKind::Release, 1_000_900),
    ];
    let mut played = super::legacy_progression::play(pressed_chart(), input);
    super::legacy::advance_at(&mut played, &mut TestAudio::default(), 1_100_000);
    assert_eq!(judge_counts(&played), [2, 0, 0, 0, 0, 0]);
    let mut evaluations = played.conditional.evaluations.clone();
    for evaluation in &mut evaluations {
        if !with_position {
            evaluation.score_position = None;
        }
    }
    super::legacy_progression::replay_with_branches(
        played.replay_recorder.events.clone(),
        evaluations,
        played.conditional.decisions.clone(),
    )
}

/// An edge before the evaluation in the millisecond a play ends in is judged on the old chart,
/// one after it on the new chart, once each: PGREAT 2, EX 4, for a main session and an opponent
/// of a recorded manual stop (`scored_through` 1000 ms) and for an opponent of a host that closes
/// at the 1000 ms poll, at once or split.
#[test]
fn o6_c2e_a_closing_at_the_evaluation_millisecond_judges_each_edge_on_its_own_chart() {
    for with_position in [true, false] {
        let player = pressed_player(with_position);
        let mut stopped = player.clone();
        let evidence = stopped.kaleid.as_mut().expect("evidence");
        evidence.manually_stopped = true;
        evidence.scored_through = Some(TimeUs(1_000_000));
        evidence.ended_at = TimeUs(1_000_950);
        let chart = pressed_chart();
        for updates in split_modes(1_000_000, 1_100_000) {
            let mut main =
                super::legacy_progression::replay_session(chart.clone(), stopped.clone());
            let mut audio = TestAudio::default();
            for &now in &updates {
                super::legacy::advance_at(&mut main, &mut audio, now);
            }
            let label = format!("position {with_position} {updates:?}");
            assert_eq!(judge_counts(&main), [2, 0, 0, 0, 0, 0], "stopped main {label}");
            assert_eq!(main.score.ex_score(), 4, "stopped main {label}");
            let mut host = legacy_battle_host_with(
                chart.clone(),
                Some(stopped.events.clone()),
                GaugeState::new(GaugeType::Normal, 160.0, chart.total_notes),
            );
            let rival = host.opponent.independent.as_mut().expect("opponent");
            rival.replay_player = Some(stopped.clone());
            rival.conditional = super::super::conditional::ConditionalRuntime::from_player(
                rival.replay_player.as_ref(),
            );
            let mut audio = TestAudio::default();
            for &now in &updates {
                super::legacy::advance_at(&mut host, &mut audio, now);
            }
            let score = &host.opponent.independent.as_ref().expect("opponent").score;
            assert_eq!(judge_counts_of(score), [2, 0, 0, 0, 0, 0], "stopped opponent {label}");
            assert_eq!(score.ex_score(), 4, "stopped opponent {label}");
            let (counts, ex) = closing_host_opponent_on(pressed_chart(), &player, &updates);
            assert_eq!((counts, ex), ([2, 0, 0, 0, 0, 0], 4), "closed host {label}");
        }
    }
}

/// The host closes at 1000.2 ms and the opponent's branch is evaluated at 1000.5 ms, in the
/// closing millisecond: however the first update splits that span, the opponent is scored through
/// the closing poll, branch included, and judges the press of 1000.7 ms on the new chart (PGREAT 1).
#[test]
fn o6_c2f_splitting_between_the_closing_and_the_evaluation_does_not_change_the_opponent() {
    for with_position in [true, false] {
        let mut player = closing_player();
        if !with_position {
            // `closing_player` already drops the position.
        } else {
            let chart = closing_chart();
            let mut played = super::legacy_progression::play(chart, c2_input());
            super::legacy::advance_at(&mut played, &mut TestAudio::default(), 1_100_000);
            player = super::legacy_progression::replay_with_branches(
                played.replay_recorder.events.clone(),
                played.conditional.evaluations.clone(),
                played.conditional.decisions.clone(),
            );
            assert!(player.kaleid.as_ref().unwrap().evaluations[0].score_position.is_some());
        }
        for first in [1_000_000, 1_000_199, 1_000_200, 1_000_300, 1_000_499, 1_000_500] {
            assert_eq!(
                closing_host_opponent(&player, &[first, 1_100_000]),
                [1, 0, 0, 0, 0, 0],
                "position {with_position}, first update {first}"
            );
        }
        assert_eq!(closing_host_opponent(&player, &[1_100_000]), [1, 0, 0, 0, 0, 0]);
    }
}

/// A beatoraja chart (BPM 120, `#RANK 2`, `#TOTAL 160`) with a KEY1 HCN from 1,000 to 60,000 ms,
/// a KEY2 note at 11,300 ms in both branches, and a branch evaluated at 11,300.5 ms
/// (`#CONDITIONAL 5.65025`) that adds a KEY1 note at 12,000 ms.
fn beatoraja_closing_chart() -> PlayableChart {
    let branch = bms_line_n(6, "11", 2_000, &[0]);
    let body = format!(
        "#RANK 2\n#TOTAL 160\n#HCNOBJ YY\n{}\n#03011:YY\n{}\n#CONDITIONAL 5.65025\n#WHEN SCORE>=0\n{branch}\n#DEFAULT\n#ENDCONDITIONAL",
        bms_line_n(0, "11", 2_000, &[1_000]),
        bms_line_n(5, "12", 2_000, &[1_300]),
    );
    imported_k7(&body)
}

/// A beatoraja G-BATTLE host (HARD at 1 %, no input) whose opponent replays a KEY2 press at
/// `press_us` with the evaluation's position recorded (11,300.499 ms, one input). Returns the
/// updates' result: the host, after advancing through `updates`.
fn beatoraja_closing_host(press_us: i64, updates: &[i64]) -> GameSession {
    let chart = beatoraja_closing_chart();
    let total = chart.total_notes;
    let input = vec![
        press_on(Lane::Key2, InputKind::Press, press_us),
        press_on(Lane::Key2, InputKind::Release, press_us + 100),
    ];
    let mut played = super::session_with_autoplay(chart.clone());
    played.autoplay = None;
    played.conditional.pending_inputs.extend(input);
    super::legacy::advance_at(&mut played, &mut TestAudio::default(), 12_500_000);
    let mut evaluations = played.conditional.evaluations.clone();
    assert_eq!(evaluations.len(), 1);
    evaluations[0].score_position =
        Some(bmz_core::replay::ReplayScorePosition { time: TimeUs(11_300_499), input_count: 1 });
    let player = super::legacy_progression::replay_with_branches(
        played.replay_recorder.events.clone(),
        evaluations,
        played.conditional.decisions.clone(),
    );
    let mut host = super::session_with_autoplay(chart.clone());
    host.autoplay = None;
    host.gauge = GaugeState::new(GaugeType::Hard, 160.0, total);
    host.conditional.pending_inputs.extend([
        press_on(Lane::Key1, InputKind::Press, 1_000_000),
        press_on(Lane::Key1, InputKind::Release, 1_050_000),
    ]);
    let windows = crate::judge::window::judge_windows_for_keymode_and_rule_mode(
        RuleKeyMode::K7,
        RuleMode::Beatoraja,
    );
    host.opponent.independent = Some(BattleOpponentSession {
        ghost: None,
        conditional: super::super::conditional::ConditionalRuntime::from_player(Some(&player)),
        chart: Arc::clone(&host.chart),
        scored_total_notes: host.scored_total_notes,
        judge: JudgeEngine::new_with_window_set(windows, RuleMode::Beatoraja)
            .with_chart_index(Arc::clone(&host.chart)),
        base_judge_windows: windows,
        rule_mode: RuleMode::Beatoraja,
        score: ScoreState::default(),
        gauge: GaugeState::new(GaugeType::Normal, 160.0, total),
        replay_judge_rate_percent: 100,
        replay_player: Some(player),
        autoplay: None,
        display_uses_primary_arrangement: false,
        publish_display_judgements: true,
        gauge_increase_started_at: None,
        gauge_max_started_at: None,
        full_combo_started_at: None,
        lane_keyon_started_at: std::array::from_fn(|_| None),
        lane_key_hold: std::array::from_fn(|_| Default::default()),
        lane_hcn_timer: std::array::from_fn(|_| None),
        last_hcn_gauge_at: None,
        lane_hcn_gauge_at: std::array::from_fn(|_| None),
    });
    let mut audio = TestAudio::default();
    for &now in updates {
        super::legacy::advance_at(&mut host, &mut audio, now);
    }
    host
}

/// Under beatoraja judgement the host's closing ends the opponent's scoring at the closing time,
/// not at the end of its millisecond: a press at 11,300.000 ms (before the closing) scores
/// (EX 2), one at 11,300.200 ms (after it) does not (EX 0), and the opponent is scored no further
/// than the closing, though its recorded evaluation (11,300.5 ms, position 11,300.499 ms) lies
/// in the closing's millisecond.
#[test]
fn beatoraja_closing_stops_the_opponent_at_the_closing_time_not_the_end_of_its_millisecond() {
    // The host closes at 11,300.001 ms, in the update that reaches 11,300.1 ms (or later).
    for updates in [
        &[11_299_000, 11_300_100][..],
        &[11_300_100],
        &[12_000_000],
        &[11_299_000, 11_300_100, 11_300_300],
    ] {
        for (press, ex) in [(11_300_000, 2), (11_300_200, 0)] {
            let host = beatoraja_closing_host(press, updates);
            let label = format!("press {press} {updates:?}");
            let closed = host.scoring_closed_at.expect("closed");
            assert_eq!(host.state, PlayState::Failed, "{label}");
            let rival = host.opponent.independent.as_ref().expect("opponent");
            assert_eq!(rival.score.ex_score(), ex, "{label}");
            assert!(rival.conditional.processed_time.is_none_or(|time| time <= closed), "{label}");
        }
    }
}
