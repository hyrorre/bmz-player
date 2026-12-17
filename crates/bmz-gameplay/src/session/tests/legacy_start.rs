//! LR2 の開始前の入力（N1〜N3）の受け入れテスト。`docs/legacy-judge.md` の「N」。
//! 入力オフセットは -20ms。機器から渡す確認（オフセットを効かせる）は 1 回の更新で行い、
//! 保留入力で渡す確認（採点時刻をそのまま使う）は 3 通りの更新で行う。
//! 採点時刻が負の間も更新を区切るので、更新の列は -120ms から始める。
use bmz_core::clear::GaugeType;
use bmz_core::input::InputKind;
use bmz_core::lane::Lane;
use bmz_core::time::TimeUs;

use super::legacy::{advance_at, judge_counts, legacy_battle_host_with, taps_chart};
use super::legacy_progression::{backend_play, play, press_on, push_note};
use super::legacy_replay::{drive, replay_of, update_modes};
use super::*;

/// 全テストを進める終了時刻（µs）。N の譜面の最初の未入力のノート（3000）より前にする。
const END: i64 = 1_100_000;

/// 更新の列の始まり（採点時刻 -120ms）。
const START: i64 = -120_000;

/// 判定の列（ノート ID、判定、時刻差、イベント時刻）。
type Judgements = Vec<(Option<NoteId>, Judge, i64, i64)>;

/// N1 の譜面: KEY1 に地雷 500 とノート 3000。
fn n1_chart() -> PlayableChart {
    let mut chart = taps_chart(&[(Lane::Key1, 3_000_000)]);
    push_note(&mut chart, Lane::Key1, NoteKind::Mine, 500_000, 100, Some(10.0));
    chart
}

#[test]
fn ready_holds_survive_seek_without_reusing_a_different_replays_checkpoint() {
    let mut cache = ReplaySeekCache::with_layout(100_000, 2);
    let chart = Arc::new(n1_chart());
    for held in [true, false] {
        let mut session = super::legacy::legacy_session((*chart).clone());
        session.chart = chart.clone();
        let mut player = ReplayPlayer::default();
        if held {
            player.ready_holds.push(bmz_core::replay::ReplayReadyHold {
                alternate_scratch: false,
                lane: Lane::Key1,
                started_at: TimeUs(-100_000),
                scratch_direction: None,
            });
        }
        session.replay_player = Some(player);
        cache.prepare(&mut session, TimeUs(300_000));
        assert_eq!(session.lane_key_hold[Lane::Key1.index()].is_held(), held);
        let before = session.gauge.current().value;
        advance_at(&mut session, &mut TestAudio::default(), 600_000);
        assert_eq!(session.gauge.current().value < before, held);
    }
}

#[test]
fn opponent_ready_holds_are_independent_of_the_player() {
    let gauge = GaugeState::new(GaugeType::Normal, 160.0, 1);
    let mut session = legacy_battle_host_with(n1_chart(), Some(Vec::new()), gauge);
    let rival = session.opponent.independent.as_mut().unwrap();
    rival.replay_player.as_mut().unwrap().ready_holds.push(bmz_core::replay::ReplayReadyHold {
        alternate_scratch: false,
        lane: Lane::Key1,
        started_at: TimeUs(-100_000),
        scratch_direction: None,
    });
    let before = rival.gauge.current().value;
    advance_at(&mut session, &mut TestAudio::default(), 600_000);
    assert!(session.opponent.independent.unwrap().gauge.current().value < before);
    assert!(!session.lane_key_hold[Lane::Key1.index()].is_held());
}

/// N2 の譜面: KEY2 にノート 5。
fn n2_chart() -> PlayableChart {
    taps_chart(&[(Lane::Key2, 5_000)])
}

/// N3 の譜面: N1 と N2 の両方。
fn n3_chart() -> PlayableChart {
    let mut chart = taps_chart(&[(Lane::Key1, 3_000_000), (Lane::Key2, 5_000)]);
    push_note(&mut chart, Lane::Key1, NoteKind::Mine, 500_000, 100, Some(10.0));
    chart
}

/// N1 の入力（採点時刻）: KEY1 を READY の間から押し、-15 で離す。
fn n1_input() -> Vec<InputEvent> {
    vec![
        press_on(Lane::Key1, InputKind::Press, -100_000),
        press_on(Lane::Key1, InputKind::Release, -15_000),
    ]
}

/// N2 の入力（採点時刻）: KEY2 を -10 で押し、30 で離す。
fn n2_input() -> Vec<InputEvent> {
    vec![
        press_on(Lane::Key2, InputKind::Press, -10_000),
        press_on(Lane::Key2, InputKind::Release, 30_000),
    ]
}

fn judgements_of(frame: &SessionFrame) -> Judgements {
    frame.judgements.iter().map(|e| (e.note_id, e.judge, e.delta.0, e.time.0)).collect()
}

/// 判定の数（PGREAT, GREAT, GOOD, BAD, POOR, 空POOR）。G-BATTLE の相手の `ScoreState` 用。
fn score_judge_counts(score: &ScoreState) -> [u32; 6] {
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

/// N1: KEY1 を READY の間から押し続け、採点時刻 -15 で離す。0 のポーリングの後、KEY1 は離した状態で、
/// 地雷（500）に被弾しない（BP 0）。記録には、Release が時刻 -15 で `applied_after` なしに残る。
/// 保留入力の 3 通りの更新で判定の列・スコア・ゲージが一致する。
#[test]
fn n1_a_key_held_from_ready_and_released_at_minus_15_does_not_hit_the_mine() {
    let modes = update_modes(START, END);
    let runs: Vec<(Judgements, GameSession)> = modes
        .iter()
        .map(|updates| {
            let mut session = play(n1_chart(), n1_input());
            let judgements = drive(&mut session, updates);
            (judgements, session)
        })
        .collect();
    for (judgements, session) in &runs {
        assert_eq!(judgements, &runs[0].0);
        assert_eq!(judge_counts(session), judge_counts(&runs[0].1));
        assert_eq!(session.score.bp(), 0);
        assert_eq!(session.gauge.current().value, runs[0].1.gauge.current().value);
    }
    assert_eq!(judge_counts(&runs[0].1), [0, 0, 0, 0, 0, 0]);
}

/// N1（機器）: 入力オフセット -20ms。READY 中の機器の Press は表示にだけ使い、判定も記録もしない
/// （全ルール共通の `drain_pre_ready_visual_inputs`）。対応する -15 の Release も記録されない。
/// 地雷に被弾しない（BP 0）。
#[test]
fn n1_device_press_in_ready_is_only_displayed_and_never_hits_the_mine() {
    let (mut session, backend) = backend_play(n1_chart(), -20_000);
    let mut audio = TestAudio::default();
    backend.push("Z", InputKind::Press);
    super::super::input::drain_pre_ready_visual_inputs(&mut session, TimeUs(-100_000));
    assert!(session.replay_recorder.events.is_empty());
    advance_at(&mut session, &mut audio, -80_000);
    backend.push("Z", InputKind::Release);
    advance_at(&mut session, &mut audio, 5_000);
    advance_at(&mut session, &mut audio, 20_000);
    assert_eq!(session.score.bp(), 0);
    assert!(
        session.replay_recorder.events.iter().all(|e| e.kind != InputKind::Press),
        "{:?}",
        session.replay_recorder.events
    );
    advance_at(&mut session, &mut audio, END + 20_000);
    assert_eq!(session.score.bp(), 0);
    assert_eq!(judge_counts(&session), [0, 0, 0, 0, 0, 0]);
}

/// N1（機器、READY の後）: 入力オフセット -20ms。READY が終わった後、audio 5ms の機器の Press は
/// 採点時刻 -15ms になる。捨てずに、0 のポーリングで判定して記録する（`applied_after` なし）。
/// 3 通りの更新で一致する。
#[test]
fn n1_device_press_after_ready_with_a_negative_scoring_time_is_judged_at_the_zero_poll() {
    let modes: [Vec<i64>; 3] = [
        vec![5_000, 30_000, END + 20_000],
        [0, 5_000]
            .into_iter()
            .chain((1..).map(|i| i * 16_667 + 5_000).take_while(|&t| t < END))
            .chain([END + 20_000])
            .collect(),
        (0..=END + 20_000).step_by(500).collect(),
    ];
    let mut results = Vec::new();
    for updates in modes {
        let (mut session, backend) = backend_play(n2_chart(), -20_000);
        let mut audio = TestAudio::default();
        let mut judgements = Vec::new();
        for now in updates {
            if now == 5_000 {
                backend.push("X", InputKind::Press);
            }
            judgements.extend(judgements_of(&advance_at(&mut session, &mut audio, now)));
        }
        let press = session
            .replay_recorder
            .events
            .iter()
            .find(|e| e.kind == InputKind::Press)
            .expect("the press is recorded");
        assert_eq!((press.time, press.applied_after), (TimeUs(-15_000), None));
        results.push((judgements, judge_counts(&session)));
    }
    assert_eq!(results[0].0.len(), 1, "{:?}", results[0]);
    assert_eq!(results[0].0[0].0, Some(NoteId(1)));
    assert_eq!(results[0].0[0].3, -15_000);
    assert_eq!(results[1], results[0]);
    assert_eq!(results[2], results[0]);
}

/// N2: KEY2 にノート 5。KEY2 を -10 で押し、30 で離す。ノートは PGREAT（時刻差 -15）で、
/// 判定イベントの時刻は -10。3 通りの更新で一致する。
#[test]
fn n2_a_press_before_the_start_judges_the_note_at_its_input_time() {
    let modes = update_modes(START, END);
    let runs: Vec<(Judgements, GameSession)> = modes
        .iter()
        .map(|updates| {
            let mut session = play(n2_chart(), n2_input());
            let judgements = drive(&mut session, updates);
            (judgements, session)
        })
        .collect();
    for (judgements, session) in &runs {
        assert_eq!(judgements, &runs[0].0);
        assert_eq!(judge_counts(session), judge_counts(&runs[0].1));
    }
    assert_eq!(runs[0].0, vec![(Some(NoteId(1)), Judge::PGreat, -15_000, -10_000)]);
}

/// N2（機器）: 入力オフセット -20ms。機器の X を機器の時刻 10 で押し（採点時刻 -10）、機器の時刻 50 で離す。
#[test]
fn n2_device_press_with_offset_minus_20_is_judged_at_minus_10() {
    let (mut session, backend) = backend_play(n2_chart(), -20_000);
    let mut audio = TestAudio::default();
    let mut judgements = Vec::new();
    backend.push("X", InputKind::Press);
    judgements.extend(judgements_of(&advance_at(&mut session, &mut audio, 10_000)));
    backend.push("X", InputKind::Release);
    judgements.extend(judgements_of(&advance_at(&mut session, &mut audio, 50_000)));
    judgements.extend(judgements_of(&advance_at(&mut session, &mut audio, END + 20_000)));
    assert_eq!(judgements, vec![(Some(NoteId(1)), Judge::PGreat, -15_000, -10_000)]);
}

/// N3: N1 と N2 を Human で記録する。全レーンのリプレイは、記録時と判定の列・スコア・ゲージが一致する
/// （3 通りの更新）。G-BATTLE の相手のリプレイも、同じ判定の数・EX・BP・ゲージになる（3 通りの更新）。
#[test]
fn n3_the_recorded_start_inputs_replay_the_same_for_all_lanes_and_for_the_battle_opponent() {
    let input: Vec<InputEvent> = n1_input().into_iter().chain(n2_input()).collect();
    let mut played = play(n3_chart(), input.clone());
    let played_judgements = drive(&mut played, &[END]);
    let recorded = played.replay_recorder.events.clone();
    assert!(recorded.iter().all(|e| e.applied_after.is_none()));
    assert_eq!(judge_counts(&played), [1, 0, 0, 0, 0, 0]);
    assert_eq!(played.score.bp(), 0);

    for updates in update_modes(START, END) {
        let mut session = replay_of(&n3_chart(), &played);
        assert_eq!(drive(&mut session, &updates), played_judgements);
        assert_eq!(judge_counts(&session), judge_counts(&played));
        assert_eq!(session.score.ex_score(), played.score.ex_score());
        assert_eq!(session.score.bp(), played.score.bp());
        assert_eq!(session.gauge.current().value, played.gauge.current().value);
    }

    for updates in update_modes(START, END) {
        let mut host = legacy_battle_host_with(
            n3_chart(),
            Some(recorded.clone()),
            GaugeState::new(GaugeType::Hard, 160.0, n3_chart().total_notes),
        );
        let mut audio = TestAudio::default();
        for now in updates {
            advance_at(&mut host, &mut audio, now);
        }
        let rival = host.opponent.independent.as_ref().expect("opponent");
        assert_eq!(score_judge_counts(&rival.score), judge_counts(&played));
        assert_eq!(rival.score.ex_score(), played.score.ex_score());
        assert_eq!(rival.score.bp(), played.score.bp());
        assert_eq!(rival.gauge.current().value, played.gauge.current().value);
    }
}
