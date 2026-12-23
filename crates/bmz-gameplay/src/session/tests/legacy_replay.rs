//! LR2 判定のリプレイ、G-BATTLE、途中閉店（段階5）の受け入れテスト。`docs/legacy-judge.md` の「R」。
//! 譜面は S と、T1〜T5、T7、T8 の拡張を 1 つずつ足した譜面（`legacy_progression` の組み立てを流用）。
//! 入力は基本の入力 I。
use bmz_chart::model::{FreeZone, LongNoteMode};
use bmz_core::clear::GaugeType;
use bmz_core::input::InputKind;
use bmz_core::lane::Lane;
use bmz_core::time::TimeUs;

use super::super::frame::prepare_viewer_seek;
use super::legacy::{
    advance_at, assert_same_in_three_updates, judge_counts, legacy_battle_host_with,
    legacy_session, run_in_three_updates,
};
use super::legacy_progression::{
    base_chart, basic_input, bms_base_body, bms_line, imported_k7, play, press_on, push_long_note,
    push_note, reflect_at, replay_session, replay_with_branches, with_extension,
};
use super::*;

/// 全テストを進める終了時刻（µs）。
const END: i64 = 11_000_000;

/// 判定の列（ノート ID、判定、時刻差、イベント時刻）。
type Judgements = Vec<(Option<NoteId>, Judge, i64, i64)>;

/// R の譜面: S、T1、T2、T3、T4、T5、T7、T8。
fn replay_charts() -> Vec<(&'static str, PlayableChart)> {
    let t2 = with_extension(|c| {
        push_note(c, Lane::Key6, NoteKind::FreeZoneEnd, 4_500_000, 100, None);
        c.metadata.free_zones.push(FreeZone {
            note_id: NoteId(100),
            lane: Lane::Key6,
            start_tick: ChartTick(0),
            start_sub_tick: 0,
            end_tick: ChartTick(0),
            end_sub_tick: 0,
            start_time: TimeUs(4_000_000),
            end_time: TimeUs(4_500_000),
            inner_notes: Vec::new(),
        });
    });
    let t7 = {
        let branch = bms_line(4, "13", &[0]);
        let body = format!(
            "{}\n#CONDITIONAL 3.5\n#WHEN AUTO==1\n{branch}\n#DEFAULT\n{branch}\n#ENDCONDITIONAL",
            bms_base_body()
        );
        imported_k7(&body)
    };
    let mut t8 = base_chart();
    reflect_at(&mut t8, 10_000_000);
    vec![
        ("S", base_chart()),
        (
            "T1",
            with_extension(|c| {
                push_note(c, Lane::Key7, NoteKind::Potion, 1_200_000, 100, Some(10.0))
            }),
        ),
        ("T2", t2),
        (
            "T3",
            with_extension(|c| {
                push_long_note(c, Lane::Key5, LongNoteMode::Cn, 5_000_000, 6_000_000, 100)
            }),
        ),
        (
            "T4",
            with_extension(|c| {
                push_long_note(c, Lane::Key5, LongNoteMode::Hcn, 5_000_000, 6_000_000, 100)
            }),
        ),
        (
            "T5",
            with_extension(|c| {
                push_long_note(c, Lane::Key4, LongNoteMode::Hln, 5_000_000, 6_000_000, 100)
            }),
        ),
        ("T7", t7),
        ("T8", t8),
    ]
}

/// 更新の仕方 3 通り（一括、16.667ms、0.4ms）。`start` から `end` まで。
pub(super) fn update_modes(start: i64, end: i64) -> [Vec<i64>; 3] {
    [
        vec![end],
        (start..end).step_by(16_667).chain([end]).collect(),
        (start..end).step_by(400).chain([end]).collect(),
    ]
}

/// 更新の列を進めて、出た判定を集める。
pub(super) fn drive(session: &mut GameSession, updates: &[i64]) -> Judgements {
    let mut audio = TestAudio::default();
    let mut judgements = Vec::new();
    for &now in updates {
        let frame = advance_at(session, &mut audio, now);
        judgements
            .extend(frame.judgements.iter().map(|e| (e.note_id, e.judge, e.delta.0, e.time.0)));
    }
    judgements
}

/// `played`（記録した Human のプレイ）のリプレイ session。分岐があれば分岐の評価も使う。
pub(super) fn replay_of(chart: &PlayableChart, played: &GameSession) -> GameSession {
    let events = played.replay_recorder.events.clone();
    let player = if played.conditional.evaluations.is_empty() {
        ReplayPlayer { events, ..Default::default() }
    } else {
        replay_with_branches(
            events,
            played.conditional.evaluations.clone(),
            played.conditional.decisions.clone(),
        )
    };
    replay_session(chart.clone(), player)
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

/// R1: Human で記録し、同じ譜面でリプレイを再生する。判定の列・スコア・ゲージが一致し、
/// 記録した入力（`applied_after` を含む）は 3 通りの更新で同じになる。
#[test]
fn r1_a_recorded_play_replays_the_same_judgements_score_and_gauge() {
    for (name, chart) in replay_charts() {
        let played = run_in_three_updates(END, || play(chart.clone(), basic_input()));
        assert_same_in_three_updates(&played);
        let recorded = &played[0].1.replay_recorder.events;
        assert!(!recorded.is_empty(), "{name}: nothing recorded");
        for run in &played[1..] {
            assert_eq!(run.1.replay_recorder.events, *recorded, "{name}: recorded input");
        }
        for updates in update_modes(0, END) {
            let mut replay = replay_of(&chart, &played[0].1);
            let judgements = drive(&mut replay, &updates);
            assert_eq!(judgements, played[0].0, "{name}: judgements");
            assert_eq!(judge_counts(&replay), judge_counts(&played[0].1), "{name}: counts");
            assert_eq!(replay.score.ex_score(), played[0].1.score.ex_score(), "{name}: EX");
            assert_eq!(replay.score.bp(), played[0].1.score.bp(), "{name}: BP");
            assert_eq!(
                replay.gauge.current().value,
                played[0].1.gauge.current().value,
                "{name}: gauge"
            );
        }
    }
}

/// R2: R1 のリプレイを、途中（2500）で終了した記録として再生する。2500 の ms までの入力は
/// すべて処理し、それ以降は処理しない（2500 より後の判定が出ない）。
#[test]
fn r2_a_replay_ended_at_2500_processes_the_inputs_up_to_2500_and_no_later() {
    for (name, chart) in replay_charts() {
        let played = run_in_three_updates(END, || play(chart.clone(), basic_input()));
        assert!(played[0].0.iter().any(|j| j.3 > 2_500_000), "{name}: no later judgement");
        let expected: Judgements =
            played[0].0.iter().filter(|j| j.3 <= 2_500_000).cloned().collect();
        for updates in update_modes(0, 2_500_000) {
            let mut replay = replay_of(&chart, &played[0].1);
            let judgements = drive(&mut replay, &updates);
            assert_eq!(judgements, expected, "{name}");
        }
    }
}

/// R3: R1 のリプレイを 1000.5 へシークしてから再生する。先頭から再生した判定のうち、
/// 1000.5 以降のものと一致する。
#[test]
fn r3_a_replay_seeked_to_1000_5_judges_like_the_full_replay_after_that_time() {
    let start = 1_000_500;
    for (name, chart) in replay_charts() {
        let played = run_in_three_updates(END, || play(chart.clone(), basic_input()));
        let full = drive(&mut replay_of(&chart, &played[0].1), &[END]);
        let expected: Judgements = full.iter().cloned().filter(|j| j.3 >= start).collect();
        assert!(!expected.is_empty(), "{name}: nothing after the seek");
        for updates in update_modes(start, END) {
            let mut replay = replay_of(&chart, &played[0].1);
            prepare_viewer_seek(&mut replay, TimeUs(start));
            let judgements = drive(&mut replay, &updates);
            assert_eq!(judgements, expected, "{name}");
        }
    }
}

/// R4: G-BATTLE の相手に R1 のリプレイを使う（`legacy_battle_host_with`）。相手のスコアとゲージは、
/// R1 の主セッションの結果と一致する。
#[test]
fn r4_the_battle_opponent_with_the_recorded_replay_matches_the_primary_result() {
    for (name, chart) in replay_charts() {
        let played = run_in_three_updates(END, || play(chart.clone(), basic_input()));
        let events = played[0].1.replay_recorder.events.clone();
        let runs = run_in_three_updates(END, || {
            legacy_battle_host_with(
                chart.clone(),
                Some(events.clone()),
                GaugeState::new(GaugeType::Hard, 160.0, chart.total_notes),
            )
        });
        assert_same_in_three_updates(&runs);
        for (_, host) in &runs {
            let rival = host.opponent.independent.as_ref().expect("opponent");
            assert_eq!(score_judge_counts(&rival.score), judge_counts(&played[0].1), "{name}");
            assert_eq!(rival.score.ex_score(), played[0].1.score.ex_score(), "{name}: EX");
            assert_eq!(rival.score.bp(), played[0].1.score.bp(), "{name}: BP");
            assert_eq!(
                rival.gauge.current().value,
                played[0].1.gauge.current().value,
                "{name}: gauge"
            );
        }
    }
}

/// R5: HAZARD ゲージで、KEY2 の BAD（1650）で閉店する。1650 のポーリングでは全レーンを処理してから閉店する
/// （同じポーリングの KEY1 のノート 1650 は判定する）。以降の入力は判定しない。主セッションと相手で同じ。
#[test]
fn r5_hazard_closes_at_1650_after_all_lanes_and_judges_nothing_later() {
    let chart = with_extension(|c| push_note(c, Lane::Key1, NoteKind::Tap, 1_650_000, 100, None));
    let mut input = basic_input();
    input.push(press_on(Lane::Key1, InputKind::Press, 1_650_000));
    input.push(press_on(Lane::Key1, InputKind::Release, 1_690_000));
    input.sort_by_key(|event| event.time.0);
    let runs = run_in_three_updates(END, || {
        let mut session = play(chart.clone(), input.clone());
        session.gauge = GaugeState::new(GaugeType::Hazard, 160.0, session.chart.total_notes);
        session
    });
    assert_same_in_three_updates(&runs);
    let session = &runs[0].1;
    assert_eq!(session.state, PlayState::Failed);
    let mut ids: Vec<Option<u32>> = runs[0].0.iter().map(|j| j.0.map(|id| id.0)).collect();
    ids.sort();
    assert_eq!(ids, vec![Some(1), Some(2), Some(100)], "{:?}", runs[0].0);
    assert!(runs[0].0.iter().all(|j| j.3 <= 1_650_000), "{:?}", runs[0].0);

    let events = session.replay_recorder.events.clone();
    let rivals = run_in_three_updates(END, || {
        legacy_battle_host_with(
            chart.clone(),
            Some(events.clone()),
            GaugeState::new(GaugeType::Hazard, 160.0, chart.total_notes),
        )
    });
    for (_, host) in &rivals {
        let rival = host.opponent.independent.as_ref().expect("opponent");
        assert_eq!(score_judge_counts(&rival.score), judge_counts(session));
        assert_eq!(rival.gauge.current().value, session.gauge.current().value);
    }
}

/// R6: 全 AUTO で、全ノートが PGREAT、BP 0、ゲージは減らない。拡張の AUTO は仕様の A の扱いに従う
/// （ポーションは回復せず、FREE ZONE は PGREAT、CN / HCN / HLN の終点も PGREAT）。
#[test]
fn r6_full_auto_judges_every_note_pgreat_with_no_bp_and_no_gauge_loss() {
    for (name, chart) in replay_charts() {
        let initial = GaugeState::new(GaugeType::Hard, 160.0, chart.total_notes).current().value;
        let runs = run_in_three_updates(END, || {
            let mut session = legacy_session(chart.clone());
            session.autoplay = Some(AutoplayController::default());
            session.gauge = GaugeState::new(GaugeType::Hard, 160.0, session.chart.total_notes);
            session
        });
        assert_same_in_three_updates(&runs);
        let (judgements, session) = &runs[0];
        assert!(!judgements.is_empty(), "{name}");
        assert!(judgements.iter().all(|j| j.1 == Judge::PGreat), "{name}: {judgements:?}");
        assert_eq!(session.score.bp(), 0, "{name}");
        assert!(session.gauge.current().value >= initial - 1e-6, "{name}: gauge lost");
    }
}

/// S1 の譜面: KEY1 に 1000 / 2000 / 3000 / 4000（ID 1〜4）。`display` のときは、KEY8 に同じ時刻の表示用の
/// 複製（ID 5〜8）を足す。`total_notes` は、1P 側の 4（`auto_2p` のときは 2P 側の AUTO の分も足して 8）。
fn s1_chart(display: bool, total_notes: u32) -> PlayableChart {
    let times = [1_000_000, 2_000_000, 3_000_000, 4_000_000];
    let mut chart = super::legacy::taps_chart(&times.map(|time| (Lane::Key1, time)));
    if display {
        // A battle screen's chart is the double mode, so its second side's lanes are active.
        chart.metadata.key_modes =
            bmz_core::key_mode::PlayKeyModes::from_import(bmz_core::lane::KeyMode::K14);
        for (index, time) in times.into_iter().enumerate() {
            push_note(&mut chart, Lane::Key8, NoteKind::Tap, time, 5 + index as u32, None);
        }
    }
    chart.total_notes = total_notes;
    chart
}

/// S1 の session。`display` のとき KEY8 を 2P 側の表示用レーンにし、`auto` のとき KEY8 を AUTO にする。
fn s1_session(display: bool, auto: bool, total_notes: u32, input: &[InputEvent]) -> GameSession {
    let mut session = play(s1_chart(display, total_notes), input.to_vec());
    if display {
        session.display_only_lane_mask[Lane::Key8.index()] = true;
    }
    if auto {
        session.autoplay = Some(crate::autoplay::AutoplayController::for_lanes(&[Lane::Key8]));
    }
    session
}

/// S1 の入力: KEY1 を各ノートの時刻で押す。`warmup` のとき、先に KEY2（ノートのないレーン）を押す。
fn s1_input(warmup: bool) -> Vec<InputEvent> {
    let mut input = Vec::new();
    if warmup {
        for time in [500_000, 600_000, 700_000, 800_000] {
            input.push(press_on(Lane::Key2, InputKind::Press, time));
            input.push(press_on(Lane::Key2, InputKind::Release, time + 20_000));
        }
    }
    for time in [1_000_000, 2_000_000, 3_000_000, 4_000_000] {
        input.push(press_on(Lane::Key1, InputKind::Press, time));
        input.push(press_on(Lane::Key1, InputKind::Release, time + 20_000));
    }
    input
}

/// 1P 側の判定の列（表示用の KEY8 の複製の判定は除く）。
fn first_player_judgements(judgements: &Judgements) -> Judgements {
    judgements.iter().filter(|j| j.0.is_none_or(|id| id.0 <= 4)).cloned().collect()
}

/// S1-1: 2P 側に表示用のノートがあっても、1P 側の 4 ノートがすべて PGREAT になる（総ノーツ上限は
/// プレイヤーごと）。S1-2: 表示用レーンのないセッションと、1P 側の判定の列・スコア・ゲージが同じ。
#[test]
fn s1_1_and_s1_2_the_display_lanes_do_not_use_the_first_players_note_cap() {
    let input = s1_input(false);
    let with_display = run_in_three_updates(END, || s1_session(true, false, 4, &input));
    assert_same_in_three_updates(&with_display);
    let session = &with_display[0].1;
    assert_eq!(judge_counts(session), [4, 0, 0, 0, 0, 0]);
    let alone = run_in_three_updates(END, || s1_session(false, false, 4, &input));
    assert_same_in_three_updates(&alone);
    assert_eq!(judge_counts(&alone[0].1), [4, 0, 0, 0, 0, 0]);
    assert_eq!(first_player_judgements(&with_display[0].0), first_player_judgements(&alone[0].0));
    assert_eq!(session.score.ex_score(), alone[0].1.score.ex_score());
    assert_eq!(session.gauge.current().value, alone[0].1.gauge.current().value);
}

/// S1-3 / S1-4: 2P 側が AUTO（`total_notes` が 2 倍）でも、1P 側の結果は同じで、2P 側の AUTO は
/// 4 ノートとも PGREAT。S1-4 は、1P 側が先にノートのないレーンを押しても同じ。
#[test]
fn s1_3_and_s1_4_an_auto_second_player_counts_apart_from_the_first_player() {
    for warmup in [false, true] {
        let input = s1_input(warmup);
        let runs = run_in_three_updates(END, || s1_session(true, true, 8, &input));
        assert_same_in_three_updates(&runs);
        let alone = run_in_three_updates(END, || s1_session(false, false, 4, &input));
        assert_eq!(
            first_player_judgements(&runs[0].0),
            first_player_judgements(&alone[0].0),
            "warmup {warmup}"
        );
        let auto: Vec<_> = runs[0].0.iter().filter(|j| j.0.is_some_and(|id| id.0 >= 5)).collect();
        assert_eq!(auto.len(), 4, "warmup {warmup}: {:?}", runs[0].0);
        assert!(auto.iter().all(|j| j.1 == Judge::PGreat), "warmup {warmup}: {auto:?}");
        assert_eq!(runs[0].1.score.ex_score(), alone[0].1.score.ex_score(), "warmup {warmup}");
    }
}
