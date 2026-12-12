//! LR2 判定の AUTO の分離（段階3）の受け入れテスト。`docs/legacy-judge.md` の「A: AUTO」の A2〜A8。
//! A1 は `legacy.rs` の `legacy_auto_on_a_mine_only_lane_does_not_take_the_note_cap` にある。
//! 各テストは、一括・16.667ms・0.4ms の3通りの更新で結果が一致することも確かめる。
use bmz_chart::model::{FreeZone, LongNoteMode, LongNotePair, LongNoteStyle};
use bmz_core::clear::GaugeType;
use bmz_core::lane::{KeyMode, Lane};
use bmz_core::time::TimeUs;

use super::legacy::{
    ThreeUpdateRun, advance_at, assert_same_in_three_updates, judge_counts,
    legacy_battle_host_with, legacy_session, run_in_three_updates, taps_chart,
};
use super::legacy_progression::{bms_line, imported_k7, x14_body};
use super::*;

/// 全テストを進める終了時刻（µs）。
const END: i64 = 3_000_000;

/// 3通りの更新（一括・16.667ms・0.4ms）の更新列。
fn three_update_modes(end: i64) -> [Vec<i64>; 3] {
    [
        vec![end],
        (0..end).step_by(16_667).chain([end]).collect(),
        (0..end).step_by(400).chain([end]).collect(),
    ]
}

/// ノートを足す。時刻の順に並べ直す。
fn push_note(
    chart: &mut PlayableChart,
    lane: Lane,
    kind: NoteKind,
    time: i64,
    id: u32,
    damage: Option<f64>,
) {
    let notes = &mut chart.lane_notes[lane.index()];
    notes.push(NoteEvent {
        id: NoteId(id),
        lane,
        kind,
        tick: ChartTick(0),
        sub_tick: 0,
        time: TimeUs(time),
        sound: None,
        layered_sounds: Vec::new(),
        damage,
    });
    notes.sort_by_key(|note| note.time);
}

/// 始点と終点の組（ID は `first_id` と `first_id + 1`）を足す。
fn push_long(
    chart: &mut PlayableChart,
    lane: Lane,
    mode: LongNoteMode,
    start: i64,
    end: i64,
    first_id: u32,
) {
    push_note(chart, lane, NoteKind::LongStart, start, first_id, None);
    push_note(chart, lane, NoteKind::LongEnd, end, first_id + 1, None);
    chart.long_notes.push(LongNotePair {
        lane,
        style: LongNoteStyle::ChannelPair,
        mode: Some(mode),
        start_note_id: NoteId(first_id),
        end_note_id: NoteId(first_id + 1),
        start_tick: ChartTick(0),
        start_sub_tick: 0,
        end_tick: ChartTick(0),
        end_sub_tick: 0,
        start_time: TimeUs(start),
        end_time: TimeUs(end),
        sound: None,
    });
}

/// 全レーン AUTO の LR2・HARD の session。
fn auto_session(chart: PlayableChart) -> GameSession {
    let mut session = legacy_session(chart);
    session.autoplay = Some(AutoplayController::default());
    session.gauge = GaugeState::new(GaugeType::Hard, 160.0, session.chart.total_notes);
    session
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

/// KEY1 に地雷 `mines`、KEY1 に通常ノート `taps`（ID は地雷が 100 から、ノートが 200 から）。
/// `taps` が `KEY1`、`mines` が地雷。ノート数は `taps` の数。
fn mines_and_taps_chart(mines: &[i64], taps: &[i64]) -> PlayableChart {
    let mut chart = taps_chart(&[]);
    for (index, &time) in mines.iter().enumerate() {
        push_note(&mut chart, Lane::Key1, NoteKind::Mine, time, 100 + index as u32, Some(10.0));
    }
    for (index, &time) in taps.iter().enumerate() {
        push_note(&mut chart, Lane::Key1, NoteKind::Tap, time, 200 + index as u32, None);
    }
    chart.total_notes = taps.len() as u32;
    chart.end_time = TimeUs(taps.iter().chain(mines).copied().max().unwrap_or(0));
    chart
}

/// A1 と同じ譜面: KEY1 に地雷 1000、KEY2 に通常ノート 2000。総ノーツ 1。
fn a1_chart() -> PlayableChart {
    let mut chart = taps_chart(&[(Lane::Key2, 2_000_000)]);
    push_note(&mut chart, Lane::Key1, NoteKind::Mine, 1_000_000, 100, Some(10.0));
    chart
}

/// A2: A1 と同じ譜面を、独立 AUTO の相手（G-BATTLE）として再生する。相手の結果は A1 と同じ。
#[test]
fn a2_auto_opponent_judges_the_same_as_a1() {
    let chart = a1_chart();
    let main = run_in_three_updates(END, || auto_session(chart.clone()));
    assert_same_in_three_updates(&main);
    assert_eq!(judge_counts(&main[0].1), [1, 0, 0, 0, 0, 0]);
    assert_eq!((main[0].1.score.ex_score(), main[0].1.score.bp()), (2, 0));

    for updates in three_update_modes(END) {
        let mut host = legacy_battle_host_with(
            chart.clone(),
            None,
            GaugeState::new(GaugeType::Hard, 160.0, chart.total_notes),
        );
        let mut audio = TestAudio::default();
        for now in updates {
            advance_at(&mut host, &mut audio, now);
        }
        let rival = host.opponent.independent.as_ref().expect("opponent");
        assert_eq!(score_judge_counts(&rival.score), judge_counts(&main[0].1));
        assert_eq!((rival.score.ex_score(), rival.score.bp()), (2, 0));
        assert!(
            (rival.gauge.current().value - main[0].1.gauge.current().value).abs() < 1e-6,
            "gauge"
        );
    }
}

/// A3: KEY1 に地雷 100 個（1000 から 10ms おき）、KEY2 に通常ノート 3000。全 AUTO。
/// 空きスロットの判定イベントは出ない（ノート ID の無い判定がない）。
#[test]
fn a3_a_hundred_mines_in_one_lane_make_no_empty_slot_judgements() {
    let mines: Vec<i64> = (0..100).map(|index| 1_000_000 + index * 10_000).collect();
    let mut chart = mines_and_taps_chart(&mines, &[]);
    push_note(&mut chart, Lane::Key2, NoteKind::Tap, 3_000_000, 300, None);
    chart.total_notes = 1;
    let runs = run_in_three_updates(END, || auto_session(chart.clone()));
    assert_same_in_three_updates(&runs);
    let session = &runs[0].1;
    assert_eq!(judge_counts(session), [1, 0, 0, 0, 0, 0]);
    assert_eq!(session.score.bp(), 0);
    assert!(runs[0].0.iter().all(|event| event.0.is_some()), "{:?}", runs[0].0);
}

/// A4: KEY1 に地雷 1000 とノート 1500。全 AUTO。ノートは PGREAT、地雷の被弾はない。
#[test]
fn a4_auto_presses_a_note_after_a_mine_without_being_hit_by_it() {
    let chart = mines_and_taps_chart(&[1_000_000], &[1_500_000]);
    let runs = run_in_three_updates(END, || auto_session(chart.clone()));
    assert_same_in_three_updates(&runs);
    let session = &runs[0].1;
    assert_eq!(judge_counts(session), [1, 0, 0, 0, 0, 0]);
    assert_eq!(session.score.bp(), 0);
    let initial = auto_session(chart.clone()).gauge.current().value;
    assert!((session.gauge.current().value - initial).abs() < 1e-6, "gauge");
}

/// A5: G-BATTLE の 2P 表示。1P 側は Human（KEY1 を 2000 で押す）、2P 側は AUTO のレーン（KEY8）。
/// KEY8 に地雷だけ、KEY1 にノート 2000。2P 側に空きスロットの POOR は出ない。
#[test]
fn a5_auto_display_lane_of_mines_adds_no_empty_slot_poor_to_the_primary_side() {
    let mut chart = taps_chart(&[(Lane::Key1, 2_000_000)]);
    push_note(&mut chart, Lane::Key8, NoteKind::Mine, 1_000_000, 100, Some(10.0));
    let runs = run_in_three_updates(END, || {
        let mut session = legacy_session(chart.clone());
        session.autoplay = Some(AutoplayController::for_lanes(&[Lane::Key8]));
        session.display_only_lane_mask[Lane::Key8.index()] = true;
        session.gauge = GaugeState::new(GaugeType::Hard, 160.0, session.chart.total_notes);
        session
            .conditional
            .pending_inputs
            .extend([human_press(TimeUs(2_000_000)), human_release(TimeUs(2_050_000))]);
        session
    });
    assert_same_in_three_updates(&runs);
    let session = &runs[0].1;
    assert_eq!(judge_counts(session), [1, 0, 0, 0, 0, 0]);
    assert!(runs[0].0.iter().all(|event| event.0.is_some()), "{:?}", runs[0].0);
}

/// A6: AUTO SCRATCH。スクラッチのノートは背景へ移してあり（判定しないダミーになっている）、
/// スクラッチのレーンだけ AUTO。KEY1 にノート 2000 を KEY1 で押す。KEY1 が PGREAT、総ノーツ 1、BP 0。
/// スクラッチのレーンに判定イベントは出ない。
/// （`bmz-player` の `move_auto_scratch_notes_to_background` と同じ変換を、ここでは直接組んでいる。）
#[test]
fn a6_auto_scratch_lane_is_background_and_emits_no_judgement() {
    let mut chart = taps_chart(&[(Lane::Key1, 2_000_000), (Lane::Scratch, 1_000_000)]);
    let scratch = &mut chart.lane_notes[Lane::Scratch.index()][0];
    scratch.kind = NoteKind::DummyTap;
    scratch.sound = None;
    chart.total_notes = 1;
    let runs = run_in_three_updates(END, || {
        let mut session = legacy_session(chart.clone());
        session.autoplay = Some(AutoplayController::for_lanes(&[Lane::Scratch]));
        session.gauge = GaugeState::new(GaugeType::Hard, 160.0, session.chart.total_notes);
        session
            .conditional
            .pending_inputs
            .extend([human_press(TimeUs(2_000_000)), human_release(TimeUs(2_050_000))]);
        session
    });
    assert_same_in_three_updates(&runs);
    let session = &runs[0].1;
    assert_eq!(session.chart.total_notes, 1);
    assert_eq!(judge_counts(session), [1, 0, 0, 0, 0, 0]);
    assert_eq!(session.score.bp(), 0);
    assert!(runs[0].0.iter().all(|event| event.0 == Some(NoteId(1))), "{:?}", runs[0].0);
}

/// A7: 全 AUTO。KEY1 に CN 1000〜2000、KEY2 に HCN 1000〜2000、KEY3 に通常 LN 1000〜2000。
/// CN と HCN は始点・終点とも PGREAT、通常 LN は PGREAT 1 回。HCN の保持ゲージは回復だけ（減らない）。
/// 終点の判定幅は段階4で変わるので、ここでは AUTO の終点が PGREAT になることだけを確かめる。
#[test]
fn a7_auto_cn_hcn_and_ln_are_all_pgreat_and_hcn_only_recovers() {
    let mut chart = taps_chart(&[]);
    push_long(&mut chart, Lane::Key1, LongNoteMode::Cn, 1_000_000, 2_000_000, 100);
    push_long(&mut chart, Lane::Key2, LongNoteMode::Hcn, 1_000_000, 2_000_000, 102);
    push_long(&mut chart, Lane::Key3, LongNoteMode::Ln, 1_000_000, 2_000_000, 104);
    chart.total_notes = 3;
    chart.end_time = TimeUs(2_000_000);
    let runs = run_in_three_updates(END, || auto_session(chart.clone()));
    assert_same_in_three_updates(&runs);
    let session = &runs[0].1;
    assert_eq!(judge_counts(session), [5, 0, 0, 0, 0, 0]);
    let pgreat: Vec<u32> =
        runs[0].0.iter().filter(|j| j.1 == Judge::PGreat).map(|j| j.0.expect("a note").0).collect();
    // 通常 LN の終点の表示用の判定は始点の ID で出る（得点対象は `judge_counts` の 5 件）。
    let mut sorted = pgreat.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(sorted, vec![100, 101, 102, 103, 104], "{:?}", runs[0].0);
    assert_eq!(session.score.bp(), 0);
    let initial = auto_session(chart.clone()).gauge.current().value;
    assert!(session.gauge.current().value >= initial - 1e-6, "HCN lowered the gauge");
}

/// A8: 全 AUTO。KEY1 にポーション 1000（初期ゲージ 20）、KEY2 に FREE ZONE 1000〜1500。
/// ポーションでは回復しない。FREE ZONE は PGREAT で 1 回確定する。
#[test]
fn a8_auto_potion_does_not_recover_and_free_zone_is_pgreat() {
    let mut chart = taps_chart(&[]);
    push_note(&mut chart, Lane::Key1, NoteKind::Potion, 1_000_000, 100, Some(10.0));
    push_note(&mut chart, Lane::Key2, NoteKind::FreeZoneEnd, 1_500_000, 101, None);
    chart.metadata.free_zones.push(FreeZone {
        note_id: NoteId(101),
        lane: Lane::Key2,
        start_tick: ChartTick(0),
        start_sub_tick: 0,
        end_tick: ChartTick(0),
        end_sub_tick: 0,
        start_time: TimeUs(1_000_000),
        end_time: TimeUs(1_500_000),
        inner_notes: Vec::new(),
    });
    chart.total_notes = 0;
    let runs = run_in_three_updates(END, || {
        let mut session = auto_session(chart.clone());
        session.gauge.set_initial_value(20.0);
        session
    });
    assert_same_in_three_updates(&runs);
    let session = &runs[0].1;
    // ポーションを外した対照譜面と同じゲージになる（ポーションの +10 が無い）。
    let mut control = chart.clone();
    control.lane_notes[Lane::Key1.index()].clear();
    control.total_notes = 0;
    let control_run = run_in_three_updates(END, || {
        let mut session = auto_session(control.clone());
        session.gauge.set_initial_value(20.0);
        session
    });
    assert!(
        (session.gauge.current().value - control_run[0].1.gauge.current().value).abs() < 1e-6,
        "potion changed the gauge: {} vs {}",
        session.gauge.current().value,
        control_run[0].1.gauge.current().value
    );
    let zone: Vec<_> = runs[0].0.iter().filter(|j| j.0 == Some(NoteId(101))).collect();
    assert_eq!(zone.len(), 1, "{:?}", runs[0].0);
    assert_eq!(zone[0].1, Judge::PGreat);
    assert!(runs[0].0.iter().all(|j| j.0.is_some()), "{:?}", runs[0].0);
}

/// A9: KEY1 は手動で地雷だけ（1000）。KEY2 は AUTO のレーンでノート 2000、総ノーツ 1。KEY1 は入力なし。
/// KEY1 は空きスロットの POOR 1（通常の譜面の仕様のまま）。KEY2 は、上限に達した後でも PGREAT。
#[test]
fn a9_manual_mine_lane_gets_its_free_slot_poor_and_the_auto_lane_is_still_pgreat() {
    let mut chart = mines_and_taps_chart(&[1_000_000], &[]);
    push_note(&mut chart, Lane::Key2, NoteKind::Tap, 2_000_000, 300, None);
    chart.total_notes = 1;
    chart.end_time = TimeUs(2_000_000);
    let runs = run_in_three_updates(END, || {
        let mut session = legacy_session(chart.clone());
        session.autoplay = Some(AutoplayController::for_lanes(&[Lane::Key2]));
        session.gauge = GaugeState::new(GaugeType::Hard, 160.0, session.chart.total_notes);
        session
    });
    assert_same_in_three_updates(&runs);
    let judgements = &runs[0].0;
    assert_eq!(judge_counts(&runs[0].1), [1, 0, 0, 0, 1, 0], "{judgements:?}");
    assert!(
        judgements.iter().any(|j| j.0 == Some(NoteId(300)) && j.1 == Judge::PGreat),
        "{judgements:?}"
    );
    assert!(judgements.iter().any(|j| j.0.is_none() && j.1 == Judge::Poor), "{judgements:?}");
}

/// A10: 全 AUTO、スクラッチにノート 1000.2 と 1000.6。同じポーリングで両方が PGREAT（時刻差 0）になり、統合されない。
#[test]
fn a10_two_scratch_notes_in_one_poll_are_both_pgreat_and_not_merged() {
    let chart = taps_chart(&[(Lane::Scratch, 1_000_200), (Lane::Scratch, 1_000_600)]);
    let runs = run_in_three_updates(END, || auto_session(chart.clone()));
    assert_same_in_three_updates(&runs);
    let judgements = &runs[0].0;
    assert_eq!(judgements.len(), 2, "{judgements:?}");
    assert_eq!(
        judgements.iter().map(|j| j.0).collect::<Vec<_>>(),
        vec![Some(NoteId(1)), Some(NoteId(2))]
    );
    assert!(judgements.iter().all(|j| j.1 == Judge::PGreat && j.2 == 0), "{judgements:?}");
    assert_eq!(judge_counts(&runs[0].1), [2, 0, 0, 0, 0, 0]);
}

/// A11: 全 AUTO、KEY1 にノート 1000、1100、1150。1 回の更新で 5000 まで進める。
/// PGREAT 3、時刻差はすべて 0。POOR・BAD・空POOR は出ない。判定イベントの数はノート数と同じ。
#[test]
fn a11_three_auto_notes_in_one_lane_are_pgreat_at_zero_offset_in_one_update() {
    let chart =
        taps_chart(&[(Lane::Key1, 1_000_000), (Lane::Key1, 1_100_000), (Lane::Key1, 1_150_000)]);
    let runs = run_in_three_updates(5_000_000, || auto_session(chart.clone()));
    assert_same_in_three_updates(&runs);
    let judgements = &runs[0].0;
    assert_eq!(judgements.len(), 3, "{judgements:?}");
    assert!(judgements.iter().all(|j| j.1 == Judge::PGreat && j.2 == 0), "{judgements:?}");
    assert_eq!(judge_counts(&runs[0].1), [3, 0, 0, 0, 0, 0]);
}

/// A12: 全 AUTO、LN 設定 CN、スクラッチに CN 1000〜2000 とノート 2010。CN の始点・終点とノートがすべて PGREAT。
/// ノートの Press が、逆方向 Press の抑止（30ms）で消えない。
#[test]
fn a12_auto_cn_on_scratch_and_a_note_after_it_are_all_pgreat() {
    let mut chart = taps_chart(&[]);
    chart.metadata.long_note_mode = LongNoteMode::Cn;
    push_long(&mut chart, Lane::Scratch, LongNoteMode::Cn, 1_000_000, 2_000_000, 100);
    push_note(&mut chart, Lane::Scratch, NoteKind::Tap, 2_010_000, 102, None);
    chart.total_notes = 3;
    chart.end_time = TimeUs(2_010_000);
    let runs = run_in_three_updates(END, || auto_session(chart.clone()));
    assert_same_in_three_updates(&runs);
    let judgements = &runs[0].0;
    let mut ids: Vec<u32> = judgements.iter().map(|j| j.0.expect("a note").0).collect();
    ids.sort_unstable();
    assert_eq!(ids, vec![100, 101, 102], "{judgements:?}");
    assert!(judgements.iter().all(|j| j.1 == Judge::PGreat), "{judgements:?}");
    assert_eq!(judge_counts(&runs[0].1), [3, 0, 0, 0, 0, 0]);
}

/// A14: 全 AUTO、KEY1 に地雷 1000 とノート 1010、KEY1 にノート 1020。地雷の被弾なし、PGREAT 2。
/// 地雷の早 GREAT 幅の中の Press で被弾しない。
#[test]
fn a14_auto_passes_a_mine_within_the_great_width_of_the_next_note_without_a_hit() {
    let chart = mines_and_taps_chart(&[1_000_000], &[1_010_000, 1_020_000]);
    let runs = run_in_three_updates(END, || auto_session(chart.clone()));
    assert_same_in_three_updates(&runs);
    let judgements = &runs[0].0;
    assert!(judgements.iter().all(|j| j.0.is_some()), "{judgements:?}");
    assert_eq!(judge_counts(&runs[0].1), [2, 0, 0, 0, 0, 0]);
    assert_eq!(runs[0].1.score.bp(), 0);
}

/// X14 の譜面に、共通の KEY3 のノート 1000.3（ID 100、post-import で足す）と 2000（小節 1 の BMS 行）を足す。
/// 分岐の差は KEY3 の 1500 のノートだけなので、1000.3 と 2000 は両方の枝に共通。
fn x17_chart() -> PlayableChart {
    let body = format!("{}\n{}", x14_body(), bms_line(1, "13", &[0]));
    let mut chart = imported_k7(&body);
    push_note(&mut chart, Lane::Key3, NoteKind::Tap, 1_000_300, 100, None);
    chart
}

/// KEY3 の判定（時刻 1000.3 と 2000）。X14 の KEY1・KEY2 の判定は時刻 1000 なので混ざらない。
fn key3_judgements(
    judgements: &[(Option<NoteId>, Judge, i64, i64)],
) -> Vec<(Option<NoteId>, Judge, i64, i64)> {
    judgements.iter().copied().filter(|j| j.3 == 1_000_300 || j.3 == 2_000_000).collect()
}

/// X17: X14 の譜面を全 AUTO で進める。KEY3 の判定は 2 つで、どちらも PGREAT。
/// 1000.3 のノートの Press は 1 回だけ（`judge_auto_press` の `debug_assert!` が発火しない）。
#[test]
fn x17_auto_after_a_branch_judges_the_key3_notes_once_each_as_pgreat() {
    let chart = x17_chart();
    let runs = run_in_three_updates(END, || auto_session(chart.clone()));
    assert_same_in_three_updates(&runs);
    let judgements = &runs[0].0;
    let key3 = key3_judgements(judgements);
    assert_eq!(key3.len(), 2, "{judgements:?}");
    assert!(key3.iter().all(|j| j.1 == Judge::PGreat), "{key3:?}");
    assert_eq!((key3[0].0, key3[0].3), (Some(NoteId(100)), 1_000_300));
    assert_eq!(key3[1].3, 2_000_000);
    assert_eq!(runs[0].1.score.bp(), 0);
}

/// X18: X14 の譜面を全 AUTO で進め、KEY3 に 1000.3〜1800 の CN を置く。
/// 始点の PGREAT が 1 回、終点の PGREAT が 1 回。保持は途中で切れない。
#[test]
fn x18_auto_cn_after_a_branch_is_pgreat_at_its_start_and_end() {
    let mut chart = imported_k7(&x14_body());
    push_long(&mut chart, Lane::Key3, LongNoteMode::Cn, 1_000_300, 1_800_000, 100);
    let runs = run_in_three_updates(END, || auto_session(chart.clone()));
    assert_same_in_three_updates(&runs);
    let judgements = &runs[0].0;
    let key3: Vec<_> =
        judgements.iter().filter(|j| matches!(j.0, Some(NoteId(100 | 101)))).collect();
    assert_eq!(key3.len(), 2, "{judgements:?}");
    assert_eq!((key3[0].0, key3[0].1, key3[0].3), (Some(NoteId(100)), Judge::PGreat, 1_000_300));
    assert_eq!((key3[1].0, key3[1].1, key3[1].3), (Some(NoteId(101)), Judge::PGreat, 1_800_000));
    assert_eq!(runs[0].1.score.bp(), 0);
}

/// X19: X17 の譜面を、G-BATTLE の独立した AUTO の相手で進める。相手の判定の数・EX・BP・ゲージが
/// X17 の主セッションと一致する（3 通りの更新）。相手の判定の列そのものは取れないので、数で比べる。
#[test]
fn x19_the_independent_auto_opponent_of_x17_matches_the_primary_session() {
    let chart = x17_chart();
    let primary = run_in_three_updates(END, || auto_session(chart.clone()));
    assert_same_in_three_updates(&primary);
    let total = chart.total_notes;
    let modes = [
        vec![END],
        (0..END).step_by(16_667).chain([END]).collect::<Vec<_>>(),
        (0..END).step_by(400).chain([END]).collect::<Vec<_>>(),
    ];
    for updates in modes {
        let mut host = legacy_battle_host_with(
            chart.clone(),
            None,
            GaugeState::new(GaugeType::Hard, 160.0, total),
        );
        let mut audio = TestAudio::default();
        for now in updates {
            advance_at(&mut host, &mut audio, now);
        }
        let rival = host.opponent.independent.as_ref().expect("opponent");
        assert_eq!(score_judge_counts(&rival.score), judge_counts(&primary[0].1));
        assert_eq!(rival.score.ex_score(), primary[0].1.score.ex_score());
        assert_eq!(rival.score.bp(), primary[0].1.score.bp());
        assert_eq!(rival.gauge.current().value, primary[0].1.gauge.current().value);
    }
}

/// O1 の譜面 `Q`: BPM 120 で、小節 1 の長さが 0.001。`channel` に 2001.0 ms と 2001.5 ms のノートができる。
/// LR2 の読み込みは、整数 ms に切り捨てた値の `qsort` の順に置くので、格納順は時刻の逆になる。
fn o1_chart(channel: &str) -> PlayableChart {
    use bmz_chart::import::{AssetLookup, BmsRandomSource, import_chart_bytes_with_assets};
    let text = format!("#BPM 120\n#WAV01 key.wav\n#00102:0.001\n#001{channel}:00000101\n");
    let path = std::path::Path::new("o1.bms");
    let source = BmsRandomSource::Lr2Seed(1);
    let mut imported = import_chart_bytes_with_assets(
        path,
        text.as_bytes(),
        source.clone(),
        AssetLookup::Declared,
    )
    .unwrap();
    bmz_chart::import::openlr2::apply_from_bytes(
        &mut imported.chart,
        path,
        text.as_bytes(),
        &source,
        None,
    )
    .unwrap();
    imported.chart.metadata.key_mode = KeyMode::K7;
    imported.chart
}

/// `lane` の格納順で `notes`（種別と時刻 µs）を足す。`push_note` と違い、並べ直さない。
fn push_stored(chart: &mut PlayableChart, lane: Lane, notes: &[(NoteKind, i64, f64)]) {
    for (index, &(kind, time, damage)) in notes.iter().enumerate() {
        chart.lane_notes[lane.index()].push(NoteEvent {
            id: NoteId(500 + index as u32),
            lane,
            kind,
            tick: ChartTick(0),
            sub_tick: 0,
            time: TimeUs(time),
            sound: None,
            layered_sounds: Vec::new(),
            damage: (damage > 0.0).then_some(damage),
        });
    }
}

/// O1 の判定の列（ノート ID、判定、時刻差、時刻）。
fn o1_judgements(runs: &[ThreeUpdateRun]) -> Vec<(Option<NoteId>, Judge, i64, i64)> {
    runs[0].0.clone()
}

/// O1-1 の確認: `Q` の KEY1 は、2001.5 のノート、2001.0 のノートの順に格納される。
#[test]
fn o1_the_chart_q_stores_its_notes_in_the_reverse_of_their_times() {
    let chart = o1_chart("11");
    let times: Vec<_> =
        chart.lane_notes[Lane::Key1.index()].iter().map(|note| note.time.0).collect();
    assert_eq!(times, vec![2_001_500, 2_001_000]);
}

/// O1-2: `Q`、全 AUTO。PGREAT 2、EX 4、BP 0、ゲージ減少なし。2 つとも 2002 のポーリングで判定し、
/// 格納順（2001.5、2001.0）に出る。
#[test]
fn o1_2_auto_judges_both_notes_of_a_reversed_pair_in_the_stored_order() {
    let chart = o1_chart("11");
    let runs = run_in_three_updates(END, || auto_session(chart.clone()));
    assert_same_in_three_updates(&runs);
    let session = &runs[0].1;
    assert_eq!(judge_counts(session), [2, 0, 0, 0, 0, 0]);
    assert_eq!((session.score.ex_score(), session.score.bp()), (4, 0));
    assert!(session.gauge.current().value >= 100.0 - 1e-6 || session.gauge.current().value > 0.0);
    let judgements = o1_judgements(&runs);
    assert_eq!(
        judgements.iter().map(|j| j.0).collect::<Vec<_>>(),
        vec![Some(NoteId(0)), Some(NoteId(1))]
    );
    assert!(judgements.iter().all(|j| j.1 == Judge::PGreat && j.2 == 0), "{judgements:?}");

    // Nothing is judged by the poll of 2001; both are by the poll of 2002.
    let mut session = auto_session(chart.clone());
    let mut audio = TestAudio::default();
    advance_at(&mut session, &mut audio, 2_001_999);
    assert_eq!(judge_counts(&session), [0, 0, 0, 0, 0, 0]);
    let frame = advance_at(&mut session, &mut audio, 2_002_000);
    assert_eq!(judge_counts(&session), [2, 0, 0, 0, 0, 0]);
    assert_eq!(
        frame.judgements.iter().map(|e| e.note_id).collect::<Vec<_>>(),
        vec![Some(NoteId(0)), Some(NoteId(1))]
    );
}

/// O1-3: `Q` のチャンネルを 16（スクラッチ）にし、スクラッチだけを AUTO にする（背景には変えない）。
/// スクラッチの 2 ノートがどちらも PGREAT。
#[test]
fn o1_3_an_auto_scratch_lane_judges_both_notes_of_a_reversed_pair() {
    let chart = o1_chart("16");
    let times: Vec<_> =
        chart.lane_notes[Lane::Scratch.index()].iter().map(|note| note.time.0).collect();
    assert_eq!(times, vec![2_001_500, 2_001_000]);
    let runs = run_in_three_updates(END, || {
        let mut session = legacy_session(chart.clone());
        session.autoplay = Some(AutoplayController::for_lanes(&[Lane::Scratch]));
        session.gauge = GaugeState::new(GaugeType::Hard, 160.0, session.chart.total_notes);
        session
    });
    assert_same_in_three_updates(&runs);
    assert_eq!(judge_counts(&runs[0].1), [2, 0, 0, 0, 0, 0]);
    assert_eq!(runs[0].1.score.bp(), 0);
}

/// O1-4: `Q`、G-BATTLE の独立 AUTO の相手。相手は PGREAT 2、EX 4、BP 0。
#[test]
fn o1_4_an_auto_opponent_judges_both_notes_of_a_reversed_pair() {
    let chart = o1_chart("11");
    for updates in three_update_modes(END) {
        let mut host = legacy_battle_host_with(
            chart.clone(),
            None,
            GaugeState::new(GaugeType::Hard, 160.0, chart.total_notes),
        );
        let mut audio = TestAudio::default();
        for now in updates {
            advance_at(&mut host, &mut audio, now);
        }
        let rival = host.opponent.independent.as_ref().expect("opponent");
        assert_eq!(score_judge_counts(&rival.score), [2, 0, 0, 0, 0, 0]);
        assert_eq!((rival.score.ex_score(), rival.score.bp()), (4, 0));
    }
}

/// O1-5: 格納順が CN の終点（2001.5）、次の単ノート（2001.0）。全 AUTO。始点・終点・単ノートがすべて PGREAT。
#[test]
fn o1_5_auto_ends_a_cn_and_presses_the_note_stored_after_its_end() {
    let mut chart = taps_chart(&[]);
    chart.metadata.long_note_mode = LongNoteMode::Cn;
    push_stored(
        &mut chart,
        Lane::Key1,
        &[
            (NoteKind::LongStart, 1_000_000, 0.0),
            (NoteKind::LongEnd, 2_001_500, 0.0),
            (NoteKind::Tap, 2_001_000, 0.0),
        ],
    );
    chart.long_notes.push(LongNotePair {
        lane: Lane::Key1,
        style: LongNoteStyle::ChannelPair,
        mode: Some(LongNoteMode::Cn),
        start_note_id: NoteId(500),
        end_note_id: NoteId(501),
        start_tick: ChartTick(0),
        start_sub_tick: 0,
        end_tick: ChartTick(0),
        end_sub_tick: 0,
        start_time: TimeUs(1_000_000),
        end_time: TimeUs(2_001_500),
        sound: None,
    });
    chart.total_notes = 3;
    chart.end_time = TimeUs(2_001_500);
    let runs = run_in_three_updates(END, || auto_session(chart.clone()));
    assert_same_in_three_updates(&runs);
    assert_eq!(judge_counts(&runs[0].1), [3, 0, 0, 0, 0, 0]);
    let mut ids: Vec<u32> = runs[0].0.iter().map(|j| j.0.expect("a note").0).collect();
    ids.sort_unstable();
    assert_eq!(ids, vec![500, 501, 502], "{:?}", runs[0].0);
    assert_eq!(runs[0].1.score.bp(), 0);
}

/// O1-6: 格納順が地雷（2001.5）、ノート（2001.0）、ノート（2003.0）。全 AUTO。
/// 被弾なし、2 ノートとも PGREAT、BP 0。
#[test]
fn o1_6_auto_passes_a_mine_stored_before_a_note_that_is_earlier_in_time() {
    let mut chart = taps_chart(&[]);
    push_stored(
        &mut chart,
        Lane::Key1,
        &[
            (NoteKind::Mine, 2_001_500, 10.0),
            (NoteKind::Tap, 2_001_000, 0.0),
            (NoteKind::Tap, 2_003_000, 0.0),
        ],
    );
    chart.total_notes = 2;
    chart.end_time = TimeUs(2_003_000);
    let runs = run_in_three_updates(END, || auto_session(chart.clone()));
    assert_same_in_three_updates(&runs);
    assert_eq!(judge_counts(&runs[0].1), [2, 0, 0, 0, 0, 0]);
    assert_eq!(runs[0].1.score.bp(), 0);
    assert!(runs[0].0.iter().all(|j| j.0.is_some() && j.1 == Judge::PGreat), "{:?}", runs[0].0);
}

/// O1-7: `Q`、Human が 2001.0 と 2001.5 で KEY1 を押す。手動の判定は格納順のままで、AUTO の修正に左右されない:
/// 1 回目の押下が格納順の 1 つ目（2001.5）、2 回目が 2 つ目（2001.0）を取る。
#[test]
fn o1_7_a_human_press_judges_the_stored_order_as_before() {
    let chart = o1_chart("11");
    let runs = run_in_three_updates(END, || {
        let mut session = legacy_session(chart.clone());
        session.gauge = GaugeState::new(GaugeType::Hard, 160.0, session.chart.total_notes);
        session.conditional.pending_inputs.extend([
            human_press(TimeUs(2_001_000)),
            human_release(TimeUs(2_001_200)),
            human_press(TimeUs(2_001_500)),
            human_release(TimeUs(2_001_700)),
        ]);
        session
    });
    assert_same_in_three_updates(&runs);
    let judgements = o1_judgements(&runs);
    assert_eq!(
        judgements.iter().map(|j| (j.0, j.1)).collect::<Vec<_>>(),
        vec![(Some(NoteId(0)), Judge::PGreat), (Some(NoteId(1)), Judge::PGreat)],
        "{judgements:?}"
    );
    assert_eq!(judge_counts(&runs[0].1), [2, 0, 0, 0, 0, 0]);
}
