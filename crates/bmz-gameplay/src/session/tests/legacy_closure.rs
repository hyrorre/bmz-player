//! LR2 のポーリング途中の閉店（D1〜D7）の受け入れテスト。`docs/legacy-judge.md` の「D」。
//! HARD ゲージを BAD 1 回で閉店する値（1.0）にして始める。主セッション（手動）は一括の更新で確かめ、
//! リプレイと G-BATTLE の相手は 3 通りの更新で確かめる。
use bmz_chart::model::LongNoteMode;
use bmz_core::clear::GaugeType;
use bmz_core::input::InputKind;
use bmz_core::lane::Lane;
use bmz_core::replay::ReplayEvent;

use super::legacy::{advance_at, judge_counts, legacy_battle_host_with, taps_chart};
use super::legacy_progression::{
    add_standard_comparison, backend_play, play, press_on, push_long_note, push_note,
};
use super::legacy_replay::{drive, replay_of, update_modes};
use super::*;

/// 全テストを進める終了時刻（µs）。D5 の KEY1 の判定（1200）より後まで進める。
const END: i64 = 2_100_000;

/// 閉店の値（BAD 1 回でゲージが 0 になる）。
const INITIAL: f32 = 1.0;

#[test]
fn an_lr2_manual_stop_only_settles_the_recorded_scoring_prefix() {
    for (last, stop) in [(1_000_000, 1_000_100), (1_000_500, 1_000_600), (1_199_000, 1_202_000)] {
        let mut chart = taps_chart(&[(Lane::Key1, 1_000_000)]);
        let mut inputs = vec![];
        if last < 1_001_000 {
            push_note(&mut chart, Lane::Key2, NoteKind::Mine, 1_000_250, 2, Some(5.0));
            inputs.push(press_on(Lane::Key2, InputKind::Press, 900_000));
        }
        let mut live = play(chart.clone(), inputs);
        add_standard_comparison(&mut live);
        drive(&mut live, &[last]);
        live.play_end.request(PlayEndRequest::ManualStop);
        drive(&mut live, &[stop]);
        let evidence = bmz_chart::kaleid::KaleidPlayEvidence {
            manually_stopped: live.manually_stopped,
            scored_through: live.replay_stop_scored_through(),
            ended_at: live.result_settled_at().unwrap(),
            ..Default::default()
        };
        assert_eq!(evidence.scored_through, Some(TimeUs(last / 1000 * 1000)));
        assert_eq!(evidence.ended_at, TimeUs(stop));
        let mut replay = play(chart, vec![]);
        replay.replay_player = Some(ReplayPlayer {
            kaleid: Some(evidence),
            ..ReplayPlayer::new(live.replay_recorder.events.clone())
        });
        add_standard_comparison(&mut replay);
        drive(&mut replay, &[last, stop]);
        assert!(replay.manually_stopped);
        let reference = &live.comparisons[0];
        assert!(reference.interrupted && replay.comparisons[0].interrupted);
        let other = &replay.comparisons[0].session;
        assert_eq!(other.gauge.current().value, reference.session.gauge.current().value);
        assert_eq!(judge_counts(other), judge_counts(&reference.session));
    }
}

#[test]
fn comparison_settlement_uses_the_closing_poll_with_input_delay_applied_once() {
    for (offset, close, last, interrupted) in
        [(0, 1_110_000, 1_500_000, true), (-50_000, 1_253_500, 1_254_500, false)]
    {
        for updates in [&[last][..], &[close, last]] {
            let chart = taps_chart(&[(Lane::Key1, 1_000_000)]);
            let mut primary = closing_play(chart, vec![], INITIAL);
            primary.offsets.input_offset_us = offset;
            if offset == 0 {
                primary.conditional.pending_inputs.push(press_on(
                    Lane::Key1,
                    InputKind::Press,
                    close,
                ));
            }
            add_standard_comparison(&mut primary);
            drive(&mut primary, updates);
            assert_eq!(primary.state, PlayState::Failed);
            assert_eq!(primary.comparisons[0].interrupted, interrupted, "{updates:?}");
        }
    }
}

#[test]
fn stopping_replay_flushes_the_last_partial_lr2_comparison_poll() {
    use super::legacy::{legacy_replay_session, replay_event};
    let chart = taps_chart(&[(Lane::Key1, 1_000_000), (Lane::Key2, 2_000_000)]);
    let mut primary = session_with_autoplay(chart.clone());
    primary.autoplay = None;
    primary.replay_player =
        Some(ReplayPlayer::new(vec![replay_event(Lane::Key1, InputKind::Press, 1000, None)]));
    primary.comparisons.push(RuleComparison::new(legacy_replay_session(chart, vec![])));
    drive(&mut primary, &[1_000_000]);
    assert_eq!(primary.comparisons[0].inputs.len(), 1);
    assert!(primary.request_manual_stop());
    drive(&mut primary, &[1_000_500]);
    assert!(primary.comparisons[0].inputs.is_empty());
    assert_eq!(primary.comparisons[0].session.score.past_notes, 1);
    assert!(primary.comparisons[0].interrupted);
}

#[test]
fn explicit_finish_drains_lr2_misses_and_interleaved_mines_one_poll_at_a_time() {
    for taps in [1, 2] {
        let notes = [(Lane::Key1, 1_000_250), (Lane::Key1, 1_000_750)];
        let mut chart = taps_chart(&notes[..taps]);
        push_note(&mut chart, Lane::Key1, NoteKind::Mine, 1_000_500, 3, Some(5.0));
        let run = |finish: bool| {
            let mut primary = session_with_autoplay(chart.clone());
            primary.autoplay = None;
            primary.conditional.pending_inputs.push(press_on(
                Lane::Key1,
                InputKind::Press,
                200_000,
            ));
            primary.comparisons.push(RuleComparison::new(play(chart.clone(), vec![])));
            drive(&mut primary, &[1_190_000]);
            assert!(primary.judge.is_exhausted(&primary.chart));
            if finish {
                assert!(primary.request_finish());
                drive(&mut primary, &[1_191_000]);
            } else {
                drive(&mut primary, &[2_500_000]);
            }
            primary.comparisons.pop().unwrap().session
        };
        let early = run(true);
        let natural = run(false);
        assert_eq!(early.score.past_notes as usize, taps);
        assert_eq!(early.state, PlayState::Finished);
        assert_eq!(early.gauge, natural.gauge);
        assert_eq!(early.result_judgements, natural.result_judgements);
    }
}

#[test]
fn finishing_with_an_unreachable_lr2_miss_stops_at_the_reflection() {
    let mut chart = taps_chart(&[(Lane::Key1, 1_000_000)]);
    // After the ordinary miss, but before LR2's 200 ms miss window expires.
    super::legacy_progression::reflect_at(&mut chart, 1_150_000);
    let mut primary = session_with_autoplay(chart.clone());
    primary.autoplay = None;
    primary.comparisons.push(RuleComparison::new(play(chart, vec![])));
    drive(&mut primary, &[1_160_000]);
    assert!(primary.judge.is_exhausted(&primary.chart));
    assert!(primary.request_finish());
    drive(&mut primary, &[1_161_000]);
    let other = &primary.comparisons[0].session;
    assert_eq!(other.score.past_notes, 0);
    assert_eq!(other.state, PlayState::Failed);
    assert_eq!(other.gauge.current().value, 0.0);
}

#[test]
fn finishing_before_a_distant_held_mine_preserves_its_damage() {
    let mut chart = taps_chart(&[(Lane::Key1, 1_000_000)]);
    // A long STOP separates the last tap and an inline mine.
    push_note(&mut chart, Lane::Key1, NoteKind::Mine, 1_000_000_000_000, 2, Some(5.0));
    let mut primary = session_with_autoplay(chart.clone());
    primary.autoplay = None;
    primary.conditional.pending_inputs.push(press_on(Lane::Key1, InputKind::Press, 1_000_000));
    primary.comparisons.push(RuleComparison::new(play(chart, vec![])));
    drive(&mut primary, &[1_010_000]);
    assert!(primary.judge.is_exhausted(&primary.chart));
    assert!(primary.request_finish());
    drive(&mut primary, &[1_011_000]);
    let other = &primary.comparisons[0].session;
    assert_eq!(other.state, PlayState::Finished);
    assert_eq!(other.gauge.current().value, 95.0);
}

/// 判定の列（ノート ID、判定、時刻差、イベント時刻）。
type Judgements = Vec<(Option<NoteId>, Judge, i64, i64)>;

/// 判定の列を、イベント時刻を除いて比べる形にする（ノート ID、判定、時刻差）。
fn short(judgements: &Judgements) -> Vec<(Option<NoteId>, Judge, i64)> {
    judgements.iter().map(|j| (j.0, j.1, j.2)).collect()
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

/// 閉店の値を入れた HARD の手動プレイ（入力は保留入力）。
fn closing_play(chart: PlayableChart, input: Vec<InputEvent>, initial: f32) -> GameSession {
    let mut session = play(chart, input);
    session.gauge.set_initial_value(initial);
    session
}

/// `played` の記録をリプレイする HARD の session（閉店の値を入れる）。
fn closing_replay(chart: &PlayableChart, played: &GameSession, initial: f32) -> GameSession {
    let mut replay = replay_of(chart, played);
    replay.gauge.set_initial_value(initial);
    replay
}

/// 閉店の値を入れた G-BATTLE の相手（リプレイで再生）の host。
fn closing_battle(chart: &PlayableChart, events: Vec<ReplayEvent>, initial: f32) -> GameSession {
    let mut gauge = GaugeState::new(GaugeType::Hard, 160.0, chart.total_notes);
    gauge.set_initial_value(initial);
    legacy_battle_host_with(chart.clone(), Some(events), gauge)
}

/// 手動プレイ（一括の更新）の結果を、リプレイ（3 通りの更新）と G-BATTLE の相手（3 通りの更新）で確かめる。
fn assert_replay_and_battle_match_play(chart: &PlayableChart, played: &GameSession, initial: f32) {
    let events = played.replay_recorder.events.clone();
    let counts = judge_counts(played);
    for updates in update_modes(0, END) {
        let mut replay = closing_replay(chart, played, initial);
        drive(&mut replay, &updates);
        assert_eq!(judge_counts(&replay), counts, "replay counts");
        assert_eq!(replay.score.ex_score(), played.score.ex_score(), "replay EX");
        assert_eq!(replay.score.bp(), played.score.bp(), "replay BP");
        assert_eq!(replay.gauge.current().value, played.gauge.current().value, "replay gauge");
        assert_eq!(replay.state, played.state, "replay state");

        let mut host = closing_battle(chart, events.clone(), initial);
        let mut audio = TestAudio::default();
        for &now in &updates {
            advance_at(&mut host, &mut audio, now);
        }
        let rival = host.opponent.independent.as_ref().expect("opponent");
        assert_eq!(score_judge_counts(&rival.score), counts, "battle counts");
        assert_eq!(rival.score.ex_score(), played.score.ex_score(), "battle EX");
        assert_eq!(rival.score.bp(), played.score.bp(), "battle BP");
        assert_eq!(rival.gauge.current().value, played.gauge.current().value, "battle gauge");
    }
}

/// D1 の譜面: KEY1 にノート 1150、KEY2 にノート 1000、KEY4 にノート 1001、KEY7 に `long` の 3000〜4000。
fn d1_chart(long: Option<LongNoteMode>) -> PlayableChart {
    let mut chart =
        taps_chart(&[(Lane::Key1, 1_150_000), (Lane::Key2, 1_000_000), (Lane::Key4, 1_001_000)]);
    if let Some(mode) = long {
        push_long_note(&mut chart, Lane::Key7, mode, 3_000_000, 4_000_000, 10);
    }
    chart
}

/// D1 の入力: KEY1 を 1000.1 で押し（BAD で閉店）、KEY2 を 1000.4、KEY4 を 1001 で押す。
fn d1_input() -> Vec<InputEvent> {
    vec![
        press_on(Lane::Key1, InputKind::Press, 1_000_100),
        press_on(Lane::Key2, InputKind::Press, 1_000_400),
        press_on(Lane::Key4, InputKind::Press, 1_001_000),
    ]
}

#[test]
fn a_comparison_receives_the_entire_closing_lr2_poll_and_no_later_presses() {
    let mut chart = d1_chart(None);
    // KEY3 stays held, but this mine is after the last delivered press (1000.4).
    push_note(&mut chart, Lane::Key3, NoteKind::Mine, 1_000_600, 100, Some(5.0));
    let mut input = d1_input();
    input.insert(0, press_on(Lane::Key3, InputKind::Press, 900_000));
    let mut live = closing_play(chart.clone(), input, INITIAL);
    add_standard_comparison(&mut live);
    drive(&mut live, &[END]);
    let reference = &live.comparisons[0];
    assert!(reference.interrupted);
    assert_eq!(live.replay_recorder.events.len(), 3);
    // KEY1 is outside this judge's 120 ms BAD window. Both presses of
    // the closing poll reach it, but only KEY2 consumes a note.
    let held = |lane: Lane| reference.session.lane_key_hold[lane.index()].is_held();
    assert!(held(Lane::Key1) && held(Lane::Key2) && !held(Lane::Key4));
    assert_eq!(reference.session.score.past_notes, 1);
    assert_eq!(judge_counts(&reference.session)[0], 1);
    assert_eq!(reference.session.scoring_closed_at, Some(TimeUs(1_000_000)));
    for updates in [&[END][..], &[1_000_000, 1_000_400, 1_000_999, END]] {
        let mut replay = closing_replay(&chart, &live, INITIAL);
        add_standard_comparison(&mut replay);
        drive(&mut replay, updates);
        let compared = &replay.comparisons[0];
        assert!(compared.interrupted);
        assert_eq!(compared.session.result_judgements, reference.session.result_judgements);
        assert_eq!(compared.session.gauge, reference.session.gauge);
        assert_eq!(compared.session.scoring_closed_at, reference.session.scoring_closed_at);
    }
}

#[test]
fn lr2_comparison_finishes_a_partial_replay_poll_at_the_primary_stop() {
    use super::legacy::{legacy_replay_session, replay_event};

    let chart = taps_chart(&[(Lane::Key1, 1_000_000), (Lane::Key2, 1_000_000)]);
    let press = |lane, time| ReplayEvent {
        time: TimeUs(time),
        ..replay_event(lane, InputKind::Press, 1000, None)
    };
    for (stop, hits) in [(1_000_399, 0), (1_000_400, 1), (1_000_700, 2)] {
        let mut primary = session_with_autoplay(chart.clone());
        primary.autoplay = None;
        primary.replay_player = Some(ReplayPlayer {
            kaleid: Some(bmz_chart::kaleid::KaleidPlayEvidence {
                manually_stopped: true,
                scored_through: Some(TimeUs(stop)),
                ended_at: TimeUs(1_050_000),
                ..Default::default()
            }),
            ..ReplayPlayer::new(vec![press(Lane::Key1, 1_000_400), press(Lane::Key2, 1_000_700)])
        });
        let other = legacy_replay_session(chart.clone(), vec![]);
        primary.comparisons.push(RuleComparison::new(other));
        drive(&mut primary, &[1_000_000, stop, 1_050_000]);
        let comparison = &primary.comparisons[0];
        assert!(comparison.interrupted);
        assert_eq!(judge_counts(&comparison.session), [hits, 0, 0, 0, 0, 0]);
        assert_eq!(comparison.session.conditional.processed_time, Some(TimeUs(1_000_000)));
    }
}

#[test]
fn a_failed_lr2_comparison_freezes_while_the_primary_keeps_playing() {
    let chart = d1_chart(None);
    let mut primary = session_with_autoplay(chart.clone());
    primary.autoplay = None;
    primary.conditional.pending_inputs.extend(d1_input());
    primary.comparisons.push(RuleComparison::new(closing_play(chart, vec![], INITIAL)));
    drive(&mut primary, &[1_001_000, END]);
    assert_eq!(primary.score.past_notes, 3);
    assert_ne!(primary.state, PlayState::Failed);
    let comparison = &primary.comparisons[0];
    assert!(!comparison.interrupted);
    assert_eq!(comparison.session.scoring_closed_at, Some(TimeUs(1_000_000)));
    assert_eq!(judge_counts(&comparison.session), [1, 0, 0, 1, 0, 0]);
}

/// D1 の期待: BAD 1 / PGREAT 1。KEY4 のノートは判定しない。1000 のポーリングの後に閉店。
/// 手動の入力は一括の更新で確かめ、リプレイと相手は 3 通りの更新で確かめる。
fn check_d1_shape(long: Option<LongNoteMode>) {
    let chart = d1_chart(long);
    let mut played = closing_play(chart.clone(), d1_input(), INITIAL);
    let judgements = drive(&mut played, &[END]);
    assert_eq!(
        short(&judgements),
        vec![(Some(NoteId(1)), Judge::Bad, -150_000), (Some(NoteId(2)), Judge::PGreat, 0)],
        "{judgements:?}"
    );
    assert_eq!(judge_counts(&played), [1, 0, 0, 1, 0, 0]);
    assert_eq!(played.state, PlayState::Failed);
    assert_replay_and_battle_match_play(&chart, &played, INITIAL);
}

/// D1: KEY7 に HCN 3000〜4000 を置いた場合。
#[test]
fn d1_a_bad_that_empties_the_gauge_closes_after_the_1000_poll_for_the_hcn_chart() {
    check_d1_shape(Some(LongNoteMode::Hcn));
}

/// D2: D1 の HCN を HLN に替える。D1 と同じ。
#[test]
fn d2_with_an_hln_in_place_of_the_hcn_the_result_is_the_same_as_d1() {
    check_d1_shape(Some(LongNoteMode::Hln));
}

/// D3: D1 の HCN と HLN を除く。D1 と同じ。
#[test]
fn d3_without_the_long_note_the_result_is_the_same_as_d1() {
    check_d1_shape(None);
}

/// D4: KEY1 にノート 1150 と 1160、KEY7 に HCN 3000〜4000。KEY1 を 1000 で押す。
/// 閉店の後も BAD の連鎖を処理するので、BAD は 2 回。主セッションと相手で同じ。
#[test]
fn d4_bad_chain_after_the_closing_poll_is_still_judged() {
    let mut chart = taps_chart(&[(Lane::Key1, 1_150_000), (Lane::Key1, 1_160_000)]);
    push_long_note(&mut chart, Lane::Key7, LongNoteMode::Hcn, 3_000_000, 4_000_000, 10);
    let input = vec![press_on(Lane::Key1, InputKind::Press, 1_000_000)];
    let mut played = closing_play(chart.clone(), input, INITIAL);
    let judgements = drive(&mut played, &[END]);
    assert_eq!(judge_counts(&played), [0, 0, 0, 2, 0, 0], "{judgements:?}");
    assert!(judgements.iter().all(|j| j.1 == Judge::Bad), "{judgements:?}");
    assert_eq!(played.state, PlayState::Failed);
    assert_replay_and_battle_match_play(&chart, &played, INITIAL);
}

/// D5: KEY5 に HCN 999.5〜2000、KEY1 にノート 1350、KEY6 にノート 1200。KEY5 を 999.5 から保持し、
/// KEY1 を 1200.0 で押す（BAD で閉店）、KEY6 を 1200.9 で押す。保持のゲージのイベント（1200.001）は、
/// 閉店の後、KEY6 の判定の前に 1 回処理する。KEY6 は PGREAT。ゲージは 0 のまま。主セッションと相手で同じ。
#[test]
fn d5_the_hold_tick_after_the_closing_poll_is_processed_once_before_a_later_judgement() {
    let mut chart = taps_chart(&[(Lane::Key1, 1_350_000), (Lane::Key6, 1_200_000)]);
    push_long_note(&mut chart, Lane::Key5, LongNoteMode::Hcn, 999_500, 2_000_000, 10);
    let input = vec![
        press_on(Lane::Key5, InputKind::Press, 999_500),
        press_on(Lane::Key1, InputKind::Press, 1_200_000),
        press_on(Lane::Key6, InputKind::Press, 1_200_900),
    ];
    let mut played = closing_play(chart.clone(), input, INITIAL);
    let judgements = drive(&mut played, &[END]);
    assert_eq!(
        short(&judgements),
        vec![
            (Some(NoteId(10)), Judge::PGreat, 0),
            (Some(NoteId(1)), Judge::Bad, -150_000),
            (Some(NoteId(2)), Judge::PGreat, 0),
        ],
        "{judgements:?}"
    );
    assert_eq!(judge_counts(&played), [2, 0, 0, 1, 0, 0]);
    assert_eq!(played.gauge.current().value, 0.0);
    assert_eq!(played.state, PlayState::Failed);
    assert_replay_and_battle_match_play(&chart, &played, INITIAL);
}

/// D6: X13 の配置（KEY1 に地雷 1000、KEY2 にポーション 1001、KEY1 と KEY2 は 900 から保持）を、
/// G-BATTLE の相手のリプレイで再生する。相手も、地雷でゲージが 0 になった後のポーションで回復せず、
/// 1001 のポーリングの後に閉店する。ゲージの初期値は X13 と同じ 2.0。
#[test]
fn d6_the_battle_opponent_of_the_x13_layout_does_not_recover_after_the_mine() {
    const X13_INITIAL: f32 = 2.0;
    let mut chart = taps_chart(&[(Lane::Key1, 3_000_000), (Lane::Key2, 3_000_000)]);
    push_note(&mut chart, Lane::Key1, NoteKind::Mine, 1_000_000, 100, Some(10.0));
    push_note(&mut chart, Lane::Key2, NoteKind::Potion, 1_001_000, 101, Some(10.0));
    let input = vec![
        press_on(Lane::Key1, InputKind::Press, 900_000),
        press_on(Lane::Key2, InputKind::Press, 900_000),
    ];
    let mut played = closing_play(chart.clone(), input, X13_INITIAL);
    drive(&mut played, &[END]);
    assert_eq!(played.state, PlayState::Failed);
    assert_eq!(played.gauge.current().value, 0.0);
    assert_replay_and_battle_match_play(&chart, &played, X13_INITIAL);
    let mut host = closing_battle(&chart, played.replay_recorder.events.clone(), X13_INITIAL);
    let mut audio = TestAudio::default();
    advance_at(&mut host, &mut audio, END);
    let rival = host.opponent.independent.as_ref().expect("opponent");
    assert_eq!(rival.gauge.current().value, 0.0);
    assert!(rival.gauge.current_closes_play_on_zero());
}

/// D7: 手動のプレイで、1000 のポーリングで閉店した後、同じ ms（1000.5）の入力が後の更新で届いても、
/// 判定せず、記録にも入らない。リプレイは、プレイの判定の数・EX・BP・ゲージと一致する。
/// 譜面: KEY1 に地雷 1000（KEY1 は 900 から保持）、KEY2 にノート 1000。
#[test]
fn d7_a_same_ms_input_after_the_closing_poll_is_not_judged_recorded_or_replayed() {
    let mut chart = taps_chart(&[(Lane::Key2, 1_000_000)]);
    push_note(&mut chart, Lane::Key1, NoteKind::Mine, 1_000_000, 100, Some(10.0));
    let (mut session, backend) = backend_play(chart.clone(), 0);
    session.gauge.set_initial_value(INITIAL);
    let mut audio = TestAudio::default();
    let mut played_judgements = Vec::new();
    backend.push("Z", InputKind::Press);
    played_judgements.extend(judgements_of(&advance_at(&mut session, &mut audio, 900_000)));
    // 保持している地雷は、地雷の時刻の後の最初のポーリング（1001）で当たって閉店する。
    played_judgements.extend(judgements_of(&advance_at(&mut session, &mut audio, 1_001_000)));
    assert_eq!(session.state, PlayState::Failed);
    backend.push("X", InputKind::Press);
    let later = advance_at(&mut session, &mut audio, 1_001_500);
    assert!(later.judgements.is_empty(), "{:?}", later.judgements);
    played_judgements.extend(judgements_of(&later));
    played_judgements.extend(judgements_of(&advance_at(&mut session, &mut audio, END)));

    assert_eq!(judge_counts(&session), [0, 0, 0, 0, 0, 1], "{played_judgements:?}");
    let events = &session.replay_recorder.events;
    assert!(events.iter().all(|e| e.lane != Lane::Key2), "{events:?}");
    assert!(events.iter().all(|e| e.time.0 <= 1_000_000), "{events:?}");
    assert_replay_and_battle_match_play(&chart, &session, INITIAL);
}

/// O6-C3: a G-BATTLE host and its opponent (AUTO, or the replay that presses KEY2 on its note) on
/// the chart with a KEY2 note at `opponent_ms` and, when `host_press` is set, a KEY7 note 150 ms
/// after it; the host presses KEY7 then (an early BAD that empties the HARD gauge, which starts at 1),
/// else it misses `miss_ms`.
fn c3_host(opponent_ms: i64, replay: bool, host_press: Option<i64>, miss_ms: i64) -> GameSession {
    let mut taps = vec![(Lane::Key2, opponent_ms * 1_000)];
    taps.extend(host_press.map(|press| (Lane::Key7, press + 150_000)));
    if host_press.is_none() {
        taps.push((Lane::Key1, miss_ms * 1_000));
    }
    let chart = taps_chart(&taps);
    let total = chart.total_notes;
    let events = replay.then(|| {
        vec![
            super::legacy::replay_event(Lane::Key2, InputKind::Press, opponent_ms, None),
            super::legacy::replay_event(Lane::Key2, InputKind::Release, opponent_ms + 20, None),
        ]
    });
    let mut host =
        legacy_battle_host_with(chart, events, GaugeState::new(GaugeType::Hard, 160.0, total));
    if let Some(press) = host_press {
        let mut input = super::human_press(TimeUs(press));
        input.lane = Lane::Key7;
        host.conditional.pending_inputs.push(input);
    }
    host.gauge = GaugeState::new(GaugeType::Hard, 160.0, total);
    host.gauge.set_initial_value(INITIAL);
    host
}

fn c3_opponent_counts(host: &GameSession) -> [u32; 6] {
    super::legacy::score_counts(&host.opponent.independent.as_ref().expect("opponent").score)
}

fn c3_run(mut host: GameSession, updates: &[i64]) -> GameSession {
    let mut audio = TestAudio::default();
    for &now in updates {
        advance_at(&mut host, &mut audio, now);
    }
    host
}

/// O6-C3a/b: the host's BAD at 1000.2 ms closes the 1000 ms poll. The opponent's KEY2 note at
/// 1005 ms is not scored, however the updates reach 1010 ms and whether the opponent is AUTO or a
/// replay.
#[test]
fn o6_c3ab_the_opponent_stops_at_the_poll_that_closed_the_host() {
    for replay in [false, true] {
        for updates in [&[1_010_000][..], &[1_000_500, 1_010_000], &[500_000, 1_000_500, 1_010_000]]
        {
            let host = c3_host(1_005, replay, Some(1_000_200), 0);
            let host = c3_run(host, updates);
            assert_eq!(host.state, PlayState::Failed, "replay {replay} {updates:?}");
            assert_eq!(judge_counts(&host), [0, 0, 0, 1, 0, 0], "replay {replay} {updates:?}");
            assert_eq!(host.scoring_closed_at, Some(TimeUs(1_000_000)), "{replay} {updates:?}");
            assert_eq!(c3_opponent_counts(&host), [0; 6], "replay {replay} {updates:?}");
        }
    }
}

/// O6-C3c: with the opponent's note at 1000 ms the opponent is scored through the closing poll,
/// split or whole.
#[test]
fn o6_c3c_the_opponent_is_scored_through_the_closing_poll() {
    for replay in [false, true] {
        for updates in [&[1_010_000][..], &[1_000_500, 1_010_000]] {
            let host = c3_run(c3_host(1_000, replay, Some(1_000_200), 0), updates);
            assert_eq!(c3_opponent_counts(&host), [1, 0, 0, 0, 0, 0], "{replay} {updates:?}");
        }
    }
}

/// O6-C3d: the host (HARD at 1) closes on a missed POOR; the opponent's note 5 ms after the
/// closing millisecond is not scored, split or whole.
#[test]
fn o6_c3d_a_poor_closing_stops_the_opponent_at_its_millisecond() {
    let probe = c3_run(c3_host(5_000, false, None, 1_000), &[1_500_000]);
    assert_eq!(probe.state, PlayState::Failed);
    let closed = probe.scoring_closed_at.expect("closed").0;
    assert_eq!(closed % 1_000, 0);
    let note = closed / 1_000 + 5;
    let end = closed + 100_000;
    for replay in [false, true] {
        for updates in [vec![end], vec![closed + 500, end], vec![closed - 1_000, closed + 500, end]]
        {
            let host = c3_run(c3_host(note, replay, None, 1_000), &updates);
            assert_eq!(host.scoring_closed_at, Some(TimeUs(closed)), "{replay} {updates:?}");
            // The opponent plays the host's missed KEY1 note too (AUTO hits it, the replay misses
            // it); the KEY2 note after the closing millisecond is judged by neither.
            let expected = if replay { [0, 0, 0, 0, 1, 0] } else { [1, 0, 0, 0, 0, 0] };
            assert_eq!(c3_opponent_counts(&host), expected, "{replay} {updates:?}");
        }
    }
}

#[test]
fn a_reflection_blocking_the_last_miss_cannot_force_polling_a_distant_mine() {
    use crate::session::legacy_poll::LEGACY_POLL_COUNT;
    let run = |end| {
        let mut chart = taps_chart(&[(Lane::Key1, 1_000_000)]);
        super::legacy_progression::reflect_at(&mut chart, 1_150_000);
        push_note(&mut chart, Lane::Key2, NoteKind::Mine, end, 2, Some(5.0));
        chart.end_time = TimeUs(end);
        let mut primary = session_with_autoplay(chart.clone());
        primary.autoplay = None;
        primary.comparisons.push(RuleComparison::new(play(chart, vec![])));
        drive(&mut primary, &[1_160_000]);
        assert!(primary.judge.is_exhausted(&primary.chart));
        assert!(primary.request_finish());
        LEGACY_POLL_COUNT.set(0);
        drive(&mut primary, &[1_161_000]);
        let other = &primary.comparisons[0].session;
        assert_eq!(other.score.past_notes, 0);
        assert_eq!(other.state, PlayState::Failed);
        assert_eq!(other.gauge.current().value, 0.0);
        LEGACY_POLL_COUNT.get()
    };
    assert_eq!(run(3_000_000), run(8_000_000));
}
