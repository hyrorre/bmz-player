//! LR2 判定の時間進行の統一（段階2）の受け入れテスト。`docs/legacy-judge.md` の「T」と「X」。
//!
//! 譜面 S と入力 I は [`base_chart`] と [`basic_input`] で作る。拡張を足した譜面は、
//! S のノートの判定の列（ノート・判定・時刻差・イベント時刻）が S 単独と一致することを、
//! 一括・16.667ms・0.4ms の3通りの更新で確かめる。
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use bmz_chart::model::{
    FreeZone, LongNoteMode, LongNotePair, LongNoteStyle, TimingEvent, TimingEventKind,
};
use bmz_core::clear::GaugeType;
use bmz_core::input::InputKind;
use bmz_core::lane::{KeyMode, Lane};
use bmz_core::time::TimeUs;

use super::conditional::imported;
use super::legacy::{
    advance_at, assert_same_in_three_updates, judge_counts, legacy_battle_host_with,
    legacy_session, run_in_three_updates, taps_chart,
};
use super::*;
use crate::input::backend::{
    DeviceId, DeviceInputEvent, DeviceTimestamp, InputBackend, PhysicalControl,
};
use crate::input::binding::{BindingEntry, LaneBinding};

/// 判定の列の1要素: (ノート ID, 判定, 時刻差, イベント時刻)。
type Judgements = Vec<(Option<NoteId>, Judge, i64, i64)>;

/// 全テストを進める終了時刻（µs）。
const END: i64 = 11_000_000;

/// 譜面 S: KEY1 に 1000 / 2000 / 3000、KEY2 に 1500、スクラッチに 2500 のノート（ID は 1〜5）。
pub(super) fn base_chart() -> PlayableChart {
    taps_chart(&[
        (Lane::Key1, 1_000_000),
        (Lane::Key2, 1_500_000),
        (Lane::Key1, 2_000_000),
        (Lane::Scratch, 2_500_000),
        (Lane::Key1, 3_000_000),
    ])
}

pub(super) fn press_on(lane: Lane, kind: InputKind, time: i64) -> InputEvent {
    InputEvent { lane, kind, ..human_press(TimeUs(time)) }
}

/// 入力 I（表の行どおり。スクラッチは入力なし）。
pub(super) fn basic_input() -> Vec<InputEvent> {
    vec![
        press_on(Lane::Key1, InputKind::Press, 1_010_000),
        press_on(Lane::Key1, InputKind::Release, 1_050_000),
        press_on(Lane::Key2, InputKind::Press, 1_650_000),
        press_on(Lane::Key2, InputKind::Release, 1_700_000),
        press_on(Lane::Key1, InputKind::Press, 2_030_000),
        press_on(Lane::Key1, InputKind::Release, 2_070_000),
        press_on(Lane::Key1, InputKind::Press, 3_090_000),
        press_on(Lane::Key1, InputKind::Release, 3_130_000),
    ]
}

/// LR2・HARD の session。`input` は保留入力として渡す。
pub(super) fn play(chart: PlayableChart, input: Vec<InputEvent>) -> GameSession {
    let mut session = legacy_session(chart);
    session.gauge = GaugeState::new(GaugeType::Hard, 160.0, session.chart.total_notes);
    session.conditional.pending_inputs.extend(input);
    session
}

/// ゲージの回復を見やすくするため、初期値を 20 にした session。
fn play_low_gauge(chart: PlayableChart, input: Vec<InputEvent>) -> GameSession {
    let mut session = play(chart, input);
    session.gauge.set_initial_value(20.0);
    session
}

/// ノートを足す。`time` の順に並べ直す。
pub(super) fn push_note(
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
pub(super) fn push_long_note(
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

/// 譜面 S に `f` で拡張を足す。足すノートの ID は 100 以降にする。
pub(super) fn with_extension(f: impl FnOnce(&mut PlayableChart)) -> PlayableChart {
    let mut chart = base_chart();
    f(&mut chart);
    chart
}

/// BPM 反転（[`TimingEventKind::BpmReflection`]）を `time` µs に置く。
pub(super) fn reflect_at(chart: &mut PlayableChart, time: i64) {
    chart.timing_events.push(TimingEvent {
        tick: ChartTick(1_920),
        sub_tick: 0,
        time: TimeUs(time),
        kind: TimingEventKind::BpmReflection,
    });
}

/// `(レーン番号, 時刻)` ごとのノート ID。拡張の ID が S と違っても、ノートの位置で対応づける。
fn note_positions(chart: &PlayableChart) -> Vec<(NoteId, usize, i64)> {
    chart
        .lane_notes
        .iter()
        .enumerate()
        .flat_map(|(lane, notes)| notes.iter().map(move |note| (note.id, lane, note.time.0)))
        .collect()
}

/// `extended` の判定のうち base のノートにあたるものを、base のノート ID に直して返す。
/// 足した側のノートの判定は除く。
fn judgements_of_base_notes(
    run: &Judgements,
    base: &PlayableChart,
    extended: &PlayableChart,
) -> Judgements {
    let base_at: HashMap<(usize, i64), NoteId> =
        note_positions(base).into_iter().map(|(id, lane, time)| ((lane, time), id)).collect();
    let ext_at: HashMap<NoteId, (usize, i64)> =
        note_positions(extended).into_iter().map(|(id, lane, time)| (id, (lane, time))).collect();
    run.iter()
        .filter_map(|&(id, judge, delta, time)| match id {
            None => Some((None, judge, delta, time)),
            Some(id) => {
                let base_id = base_at.get(ext_at.get(&id)?)?;
                Some((Some(*base_id), judge, delta, time))
            }
        })
        .collect()
}

/// `base` の判定の列（3通りの更新で一致）と、`extended` のうち `base` のノートの判定の列が
/// 一致することを確かめる。どちらも基本の入力 I で進める。
fn assert_base_notes_keep_their_judgements(base: PlayableChart, extended: PlayableChart) {
    let base_runs = run_in_three_updates(END, || play(base.clone(), basic_input()));
    assert_same_in_three_updates(&base_runs);
    let ext_runs = run_in_three_updates(END, || play(extended.clone(), basic_input()));
    assert_same_in_three_updates(&ext_runs);
    let kept = judgements_of_base_notes(&ext_runs[0].0, &base, &extended);
    assert_eq!(kept, base_runs[0].0);
}

/// 基本の譜面 S と入力 I の期待値（表と「期待する判定」の行）。
#[test]
fn basic_chart_and_input_give_the_spec_judgements() {
    let runs = run_in_three_updates(END, || play(base_chart(), basic_input()));
    assert_same_in_three_updates(&runs);
    let session = &runs[0].1;
    let judges: Vec<(u32, Judge)> =
        runs[0].0.iter().map(|j| (j.0.expect("a note").0, j.1)).collect();
    assert_eq!(
        judges,
        vec![
            (1, Judge::PGreat),
            (2, Judge::Bad),
            (3, Judge::Great),
            (4, Judge::Poor),
            (5, Judge::Good),
        ]
    );
    assert_eq!(judge_counts(session), [1, 1, 1, 1, 1, 0]);
    assert_eq!(session.score.ex_score(), 3);
    assert_eq!(session.score.bp(), 2);
}

/// T1: KEY7 にポーション（1200）。
#[test]
fn t1_potion_leaves_the_base_judgements_unchanged() {
    let chart =
        with_extension(|c| push_note(c, Lane::Key7, NoteKind::Potion, 1_200_000, 100, Some(10.0)));
    assert_base_notes_keep_their_judgements(base_chart(), chart);
}

/// T2: KEY6 に FREE ZONE（4000〜4500）。
#[test]
fn t2_free_zone_leaves_the_base_judgements_unchanged() {
    let chart = with_extension(|c| {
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
    assert_base_notes_keep_their_judgements(base_chart(), chart);
}

/// T3: KEY5 に CN（5000〜6000）。
#[test]
fn t3_cn_leaves_the_base_judgements_unchanged() {
    let chart = with_extension(|c| {
        push_long_note(c, Lane::Key5, LongNoteMode::Cn, 5_000_000, 6_000_000, 100)
    });
    assert_base_notes_keep_their_judgements(base_chart(), chart);
}

/// T4: KEY5 に HCN（5000〜6000）。
#[test]
fn t4_hcn_leaves_the_base_judgements_unchanged() {
    let chart = with_extension(|c| {
        push_long_note(c, Lane::Key5, LongNoteMode::Hcn, 5_000_000, 6_000_000, 100)
    });
    assert_base_notes_keep_their_judgements(base_chart(), chart);
}

/// T5: KEY4 に HLN（5000〜6000）。
#[test]
fn t5_hln_leaves_the_base_judgements_unchanged() {
    let chart = with_extension(|c| {
        push_long_note(c, Lane::Key4, LongNoteMode::Hln, 5_000_000, 6_000_000, 100)
    });
    assert_base_notes_keep_their_judgements(base_chart(), chart);
}

/// T6: KEY7 にダミーノート（1000）と不可視ノート（2000）。
#[test]
fn t6_dummy_and_invisible_notes_leave_the_base_judgements_unchanged() {
    let chart = with_extension(|c| {
        push_note(c, Lane::Key7, NoteKind::DummyTap, 1_000_000, 100, None);
        push_note(c, Lane::Key7, NoteKind::Invisible, 2_000_000, 101, None);
    });
    assert_base_notes_keep_their_judgements(base_chart(), chart);
}

/// T7: `#CONDITIONAL`（評価時刻 7000。どちらの分岐も KEY3 に 8000 のノート1つ）。
/// S は BMS の表記で作る（小節は 2000ms。1小節 20 分割で 100ms 単位）。
#[test]
fn t7_conditional_leaves_the_base_judgements_unchanged() {
    let base_body = bms_base_body();
    let branch = bms_line(4, "13", &[0]);
    let body = format!(
        "{base_body}\n#CONDITIONAL 3.5\n#WHEN AUTO==1\n{branch}\n#DEFAULT\n{branch}\n#ENDCONDITIONAL"
    );
    let extended = imported_k7(&body);
    let program = extended.metadata.conditional.as_ref().expect("conditional");
    assert_eq!(program.evaluation_time(0, &extended), TimeUs(7_000_000));
    assert_base_notes_keep_their_judgements(imported_k7(&base_body), extended);
}

/// T8: BPM 反転（10000。S のノートより後）。
#[test]
fn t8_bpm_reflection_after_the_notes_leaves_the_base_judgements_unchanged() {
    let mut chart = base_chart();
    reflect_at(&mut chart, 10_000_000);
    assert_base_notes_keep_their_judgements(base_chart(), chart);
}

/// BMS の 1 小節の分割数。2000ms の小節を 20 分割するので、1 目盛は 100ms。
const BMS_SLOTS: usize = 20;

/// 指定した小節・チャンネルに、目盛 `slots` のノートを1つずつ置く BMS の1行。
pub(super) fn bms_line(bar: u32, channel: &str, slots: &[usize]) -> String {
    let mut data = vec!["00"; BMS_SLOTS];
    for &slot in slots {
        data[slot] = "01";
    }
    format!("#{bar:03}{channel}:{}", data.concat())
}

/// S の BMS 表記。KEY1 に 1000 / 2000 / 3000、KEY2 に 1500、スクラッチに 2500。
pub(super) fn bms_base_body() -> String {
    [
        bms_line(0, "11", &[10]),
        bms_line(0, "12", &[15]),
        bms_line(1, "11", &[0, 10]),
        bms_line(1, "16", &[5]),
    ]
    .join("\n")
}

pub(super) fn imported_k7(body: &str) -> PlayableChart {
    let mut chart = imported(body);
    chart.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7);
    chart
}

/// 入力 `early` を保留して始め、`steps` の各更新の直前に、その更新と同じ要素の入力を届けて進める。
/// 返すのは、更新ごとに出た判定の列と最後の session。
fn play_steps(
    chart: PlayableChart,
    early: Vec<InputEvent>,
    steps: &[(i64, Vec<InputEvent>)],
) -> (Judgements, GameSession) {
    let mut session = play_low_gauge(chart, early);
    let mut audio = TestAudio::default();
    let mut judgements = Vec::new();
    for (now, late) in steps {
        session.conditional.pending_inputs.extend(late.clone());
        let frame = advance_at(&mut session, &mut audio, *now);
        judgements
            .extend(frame.judgements.iter().map(|e| (e.note_id, e.judge, e.delta.0, e.time.0)));
    }
    (judgements, session)
}

/// `late` の入力を、`first` の更新の後、`late_at` の更新で届ける再生（その後 `end` まで進める）が、
/// すべての入力を最初から保留した1回の更新（`end`）と同じ判定・ゲージ・状態になることを確かめる。
/// 届くのが遅れた入力の処理（同じ ms の再ポーリング）の確認。返すのは届けた再生の session。
fn late_input_matches_single_update(
    chart: PlayableChart,
    early: Vec<InputEvent>,
    late: Vec<InputEvent>,
    first: i64,
    late_at: i64,
    end: i64,
) -> GameSession {
    let mut all = early.clone();
    all.extend(late.clone());
    let (single, single_session) = play_steps(chart.clone(), all, &[(end, Vec::new())]);
    let mut steps = vec![(first, Vec::new()), (late_at, late)];
    if end > late_at {
        steps.push((end, Vec::new()));
    }
    let (split, split_session) = play_steps(chart, early, &steps);
    assert_eq!(split, single, "judgements differ from the single update");
    assert_eq!(judge_counts(&split_session), judge_counts(&single_session));
    assert!(
        (split_session.gauge.current().value - single_session.gauge.current().value).abs() < 1e-6,
        "gauge differs from the single update"
    );
    assert_eq!(split_session.state, single_session.state);
    split_session
}

/// 単独のノートと、同じ時刻のポーション（KEY1）を持つ譜面。ノート ID は 1 と 100。
fn key2_tap_with_potion_on_key1(potion_lane: Lane) -> PlayableChart {
    let mut chart = taps_chart(&[(Lane::Key2, 1_000_000)]);
    push_note(&mut chart, potion_lane, NoteKind::Potion, 1_000_000, 100, Some(10.0));
    chart
}

/// X1: KEY1 にポーション 1000、KEY2 にノート 1000。KEY1 を 900 から押し続け、KEY2 を 1000.2 で押す。
#[test]
fn x1_potion_and_a_press_in_the_same_millisecond_recover_once_and_judge_the_note() {
    let early = [press_on(Lane::Key1, InputKind::Press, 900_000)];
    let late = vec![press_on(Lane::Key2, InputKind::Press, 1_000_200)];
    let all: Vec<InputEvent> = early.iter().chain(&late).copied().collect();
    let (judgements, session) =
        play_steps(key2_tap_with_potion_on_key1(Lane::Key1), all.clone(), &[(1_100_000, vec![])]);
    let judged: Vec<(Option<NoteId>, Judge, i64)> =
        judgements.iter().map(|j| (j.0, j.1, j.2)).collect();
    assert_eq!(judged, vec![(Some(NoteId(1)), Judge::PGreat, 0)]);
    // 回復は1回だけ（ポーションを KEY7 に置いた譜面との差が回復量 10）。
    let (_, reference) =
        play_steps(key2_tap_with_potion_on_key1(Lane::Key7), all, &[(1_100_000, vec![])]);
    let recovered = session.gauge.current().value - reference.gauge.current().value;
    assert!((recovered - 10.0).abs() < 1e-4, "recovered {recovered}");
}

pub(super) fn add_standard_comparison(primary: &mut GameSession) {
    let mut other = session_with_autoplay_chart(primary.chart.clone());
    other.autoplay = None;
    other.replay_player = primary.replay_player.as_ref().map(|_| ReplayPlayer::default());
    primary.comparisons.push(RuleComparison::new(other));
}

#[test]
fn lr2_repoll_preserves_the_comparison_release_order_around_a_mine() {
    use super::legacy_replay::{drive, replay_of};

    // The release follows the mine, arrives late after a different lane
    // took scoring past it, or precedes it on the second repoll of one ms.
    for (mine, first, release, boundary, hit) in [
        (1_000_250, None, 1_000_500, 1_000_000, true),
        (1_000_500, Some(1_000_700), 1_000_300, 1_000_000, true),
        (1_000_001, Some(1_000_000), 1_000_000, 1_000_001, false),
    ] {
        let mut chart = taps_chart(&[(Lane::Key1, 2_000_000)]);
        push_note(&mut chart, Lane::Key2, NoteKind::Mine, mine, 2, Some(5.0));
        let press = press_on(Lane::Key2, InputKind::Press, 900_000);
        let mut live = play(chart.clone(), vec![press]);
        let mut single = session_with_autoplay(chart.clone());
        single.autoplay = None;
        single.conditional.pending_inputs.push(press);
        add_standard_comparison(&mut live);
        let start = live.comparisons[0].session.gauge.current().value;
        for session in [&mut live, &mut single] {
            if first.is_none_or(|t| t == 1_000_000) {
                drive(session, &[1_000_000]);
            }
            if let Some(time) = first {
                session.conditional.pending_inputs.push(press_on(
                    Lane::Key3,
                    InputKind::Press,
                    time,
                ));
                drive(session, &[time]);
            }
            session.conditional.pending_inputs.push(press_on(
                Lane::Key2,
                InputKind::Release,
                release,
            ));
            drive(session, &[first.unwrap_or(release).max(release), 1_002_000]);
        }
        assert_eq!(
            live.replay_recorder.events.last().unwrap().applied_after,
            Some(TimeUs(boundary))
        );
        let reference = &live.comparisons[0].session.gauge;
        assert_eq!(reference, &single.gauge);
        assert_eq!(reference.current().value, if hit { start - 5.0 } else { start });
        for updates in [&[1_002_000][..], &[1_000_000, 1_000_500, 1_001_000, 1_002_000]] {
            let mut replay = replay_of(&chart, &live);
            add_standard_comparison(&mut replay);
            drive(&mut replay, updates);
            assert_eq!(&replay.comparisons[0].session.gauge, reference, "{mine} {updates:?}");
        }
    }
}

#[test]
fn lr2_comparison_repolls_a_recorded_branch_split_before_its_evaluation_time() {
    use super::legacy_replay::drive;
    let chart = imported_k7(&x14_body());
    let mut live = session_with_autoplay(chart.clone());
    live.autoplay = None;
    live.offsets.input_offset_us = -1_000;
    live.comparisons.push(RuleComparison::new(play(chart.clone(), vec![])));
    for (lane, time) in [(Lane::Key1, 1_000_100), (Lane::Key2, 1_000_400)] {
        live.conditional.pending_inputs.push(press_on(lane, InputKind::Press, time));
        drive(&mut live, &[time + 1_000]);
    }
    let position = live.conditional.evaluations[0].score_position.unwrap();
    assert_eq!((position.time, position.input_count), (TimeUs(1_000_100), 1));
    drive(&mut live, &[2_500_000]);
    let expected = [2, 0, 0, 0, 1, 0];
    assert_eq!(judge_counts(&live.comparisons[0].session), expected);
    let mut player = replay_with_branches(
        live.replay_recorder.events.clone(),
        live.conditional.evaluations.clone(),
        live.conditional.decisions.clone(),
    );
    player.kaleid.as_mut().unwrap().ended_at = TimeUs(2_500_000);
    for updates in [
        &[2_500_000][..],
        &[1_000_999, 2_500_000],
        &[1_001_000, 2_500_000],
        &[1_001_999, 2_500_000],
    ] {
        let mut primary = session_with_autoplay(chart.clone());
        primary.autoplay = None;
        primary.conditional =
            super::super::conditional::ConditionalRuntime::from_player(Some(&player));
        primary.replay_player = Some(player.clone());
        let mut other = play(chart.clone(), vec![]);
        other.replay_player = Some(ReplayPlayer::default());
        primary.comparisons.push(RuleComparison::new(other));
        drive(&mut primary, updates);
        assert_eq!(judge_counts(&primary.comparisons[0].session), expected, "{updates:?}");
    }
}

/// X2: X1 と同じ譜面。更新を 1000.0、1000.5 の順に行い、2 回目の更新で KEY2 の Press（1000.2）を届ける。
#[test]
fn x2_a_late_press_in_a_repolled_millisecond_recovers_the_potion_once() {
    let early = vec![press_on(Lane::Key1, InputKind::Press, 900_000)];
    let late = vec![press_on(Lane::Key2, InputKind::Press, 1_000_200)];
    let split = late_input_matches_single_update(
        key2_tap_with_potion_on_key1(Lane::Key1),
        early.clone(),
        late.clone(),
        1_000_000,
        1_000_500,
        1_000_500,
    );
    let (judgements, reference) = {
        let mut all = early;
        all.extend(late);
        play_steps(key2_tap_with_potion_on_key1(Lane::Key7), all, &[(1_000_500, vec![])])
    };
    assert_eq!(judgements.len(), 1);
    assert_eq!(judgements[0].1, Judge::PGreat);
    let recovered = split.gauge.current().value - reference.gauge.current().value;
    assert!((recovered - 10.0).abs() < 1e-4, "recovered {recovered}");
}

/// X3: KEY1 に HCN 1000〜2000、KEY2 にノート 1200。KEY1 を 1000 から保持。
/// 更新を 1200.0、1200.4 の順に行い、2 回目で KEY2 の Press（1200.1）を届ける。
#[test]
fn x3_a_late_press_beside_a_held_hcn_keeps_one_recovery_and_judges_the_note() {
    let mut chart = taps_chart(&[(Lane::Key2, 1_200_000)]);
    push_long_note(&mut chart, Lane::Key1, LongNoteMode::Hcn, 1_000_000, 2_000_000, 100);
    let early = vec![press_on(Lane::Key1, InputKind::Press, 1_000_000)];
    let late = vec![press_on(Lane::Key2, InputKind::Press, 1_200_100)];
    let session =
        late_input_matches_single_update(chart, early, late, 1_200_000, 1_200_400, 1_200_400);
    // HCN の始点とノートの2つ。譜面の `total_notes` は1のままだが、総ノーツ上限には
    // HCN の終点も1ノーツとして数えるので、ノートは上限で止められない。
    assert_eq!(session.score.judges.fast_pgreat + session.score.judges.slow_pgreat, 2);
}

/// X4: KEY1 に地雷 1000、KEY2 にノート 1000。KEY1 を 900 から保持。X2 と同じ更新。
#[test]
fn x4_a_held_mine_is_hit_once_when_a_late_press_arrives() {
    let mut chart = taps_chart(&[(Lane::Key2, 1_000_000)]);
    push_note(&mut chart, Lane::Key1, NoteKind::Mine, 1_000_000, 100, Some(10.0));
    let early = vec![press_on(Lane::Key1, InputKind::Press, 900_000)];
    let late = vec![press_on(Lane::Key2, InputKind::Press, 1_000_200)];
    // 地雷の被弾は、押下の保持で地雷の時刻より後のポーリングに起きるので、1.1 秒まで進める。
    let session =
        late_input_matches_single_update(chart, early, late, 1_000_000, 1_000_500, 1_100_000);
    // 地雷の被弾は POOR 1 として数える（BP 1、既存の legacy_mine_hit_counts_as_poor と同じ）。
    assert_eq!(session.score.bp(), 1);
    assert_eq!(judge_counts(&session), [1, 0, 0, 0, 0, 1]);
}

/// X5: KEY1 に FREE ZONE 1000〜1500、内側に KEY1 のノート 1200。KEY1 を 1200 で押し、
/// KEY2 のノート 1200 を 1200.3 で押す（遅れて届ける）。
#[test]
fn x5_a_late_press_inside_a_free_zone_confirms_the_zone_once() {
    let mut chart = taps_chart(&[(Lane::Key2, 1_200_000)]);
    push_note(&mut chart, Lane::Key1, NoteKind::Tap, 1_200_000, 2, None);
    push_note(&mut chart, Lane::Key1, NoteKind::FreeZoneEnd, 1_500_000, 3, None);
    chart.metadata.free_zones.push(FreeZone {
        note_id: NoteId(3),
        lane: Lane::Key1,
        start_tick: ChartTick(0),
        start_sub_tick: 0,
        end_tick: ChartTick(0),
        end_sub_tick: 0,
        start_time: TimeUs(1_000_000),
        end_time: TimeUs(1_500_000),
        inner_notes: vec![NoteId(2)],
    });
    let early = vec![press_on(Lane::Key1, InputKind::Press, 1_200_000)];
    let late = vec![press_on(Lane::Key2, InputKind::Press, 1_200_300)];
    // 区間の確定は終端 1500 のあとに起きるので、1.6 秒まで進める。
    let session =
        late_input_matches_single_update(chart, early, late, 1_200_000, 1_200_500, 1_600_000);
    // KEY2 の PGREAT 1 と、区間の確定 1（内側のノートを含め PGREAT として 1 回）。
    assert_eq!(judge_counts(&session), [2, 0, 0, 0, 0, 0]);
    assert!(session.result_judgements.contains_key(&NoteId(3)));
}

/// X7: BPM 反転 1000、KEY1 にノート 980。KEY1 を 1025 で押す。
/// 折り返した時刻 975 で判定して PGREAT（-5ms）。イベント時刻は 1025。
#[test]
fn x7_a_reflected_press_is_judged_at_the_mirrored_time_in_every_update() {
    let mut chart = taps_chart(&[(Lane::Key1, 980_000)]);
    reflect_at(&mut chart, 1_000_000);
    let runs = run_in_three_updates(1_100_000, || {
        play(chart.clone(), vec![press_on(Lane::Key1, InputKind::Press, 1_025_000)])
    });
    assert_same_in_three_updates(&runs);
    let judged = runs[0].0.iter().find(|j| j.0 == Some(NoteId(1))).expect("judged");
    assert_eq!((judged.1, judged.2, judged.3), (Judge::PGreat, -5_000, 1_025_000));
}

/// 機器の入力を渡すバックエンド。取り出すときの音声時計の時刻が、入力の基準時刻になる。
#[derive(Clone, Default)]
pub(super) struct ScriptedBackend(Arc<Mutex<Vec<DeviceInputEvent>>>);

impl ScriptedBackend {
    pub(super) fn push(&self, key: &str, kind: InputKind) {
        self.0.lock().unwrap().push(DeviceInputEvent {
            device: DeviceId(1),
            control: PhysicalControl::KeyboardKey(key.to_string()),
            kind,
            timestamp: DeviceTimestamp::Unknown,
            bounce_policy: Default::default(),
        });
    }
}

impl InputBackend for ScriptedBackend {
    fn drain_events(&mut self) -> Vec<DeviceInputEvent> {
        std::mem::take(&mut *self.0.lock().unwrap())
    }
}

/// 機器のキー Z を KEY1、X を KEY2 に割り当てた LR2・HARD の session。入力は機器から渡す。
pub(super) fn backend_play(
    chart: PlayableChart,
    input_offset_us: i64,
) -> (GameSession, ScriptedBackend) {
    let mut session = play(chart, Vec::new());
    let backend = ScriptedBackend::default();
    session.input_system = InputSystem {
        backend: Box::new(backend.clone()),
        translator: Box::new(DefaultInputTranslator {
            binding: LaneBinding {
                entries: [("Z", Lane::Key1), ("X", Lane::Key2)]
                    .into_iter()
                    .map(|(key, lane)| BindingEntry {
                        device: None,
                        control: PhysicalControl::KeyboardKey(key.to_string()),
                        lane,
                        scratch_direction: None,
                    })
                    .collect(),
            },
        }),
        bounce_filter: Default::default(),
    };
    session.offsets.input_offset_us = input_offset_us;
    (session, backend)
}

/// X8: 入力オフセットを -20ms にする。オフセット 0 で入力時刻を 20ms 早めた場合と同じ判定になる。
/// S と、T1〜T5 の譜面で確かめる。
#[test]
fn x8_input_offset_judges_like_the_input_moved_by_the_offset() {
    let charts = [
        base_chart(),
        with_extension(|c| push_note(c, Lane::Key7, NoteKind::Potion, 1_200_000, 100, Some(10.0))),
        with_extension(|c| {
            push_long_note(c, Lane::Key5, LongNoteMode::Cn, 5_000_000, 6_000_000, 100)
        }),
        with_extension(|c| {
            push_long_note(c, Lane::Key5, LongNoteMode::Hcn, 5_000_000, 6_000_000, 100)
        }),
        with_extension(|c| {
            push_long_note(c, Lane::Key4, LongNoteMode::Hln, 5_000_000, 6_000_000, 100)
        }),
    ];
    // 参照は、入力を 20ms 早めた保留入力（オフセット 0）。
    let shifted: Vec<InputEvent> = basic_input()
        .into_iter()
        .map(|mut input| {
            input.time = TimeUs(input.time.0 - 20_000);
            input
        })
        .collect();
    // オフセットは機器の入力を変換する段階で加わる。各入力は、その入力時刻の更新で機器から渡す。
    let device_events = [
        (1_010_000, "Z", InputKind::Press),
        (1_050_000, "Z", InputKind::Release),
        (1_650_000, "X", InputKind::Press),
        (1_700_000, "X", InputKind::Release),
        (2_030_000, "Z", InputKind::Press),
        (2_070_000, "Z", InputKind::Release),
        (3_090_000, "Z", InputKind::Press),
        (3_130_000, "Z", InputKind::Release),
    ];
    for chart in charts {
        let reference = run_in_three_updates(END, || play(chart.clone(), shifted.clone()));
        assert_same_in_three_updates(&reference);

        let (mut session, backend) = backend_play(chart.clone(), -20_000);
        let mut audio = TestAudio::default();
        let mut judgements = Vec::new();
        for (time, key, kind) in device_events {
            backend.push(key, kind);
            let frame = advance_at(&mut session, &mut audio, time);
            judgements
                .extend(frame.judgements.iter().map(|e| (e.note_id, e.judge, e.delta.0, e.time.0)));
        }
        let frame = advance_at(&mut session, &mut audio, END);
        judgements
            .extend(frame.judgements.iter().map(|e| (e.note_id, e.judge, e.delta.0, e.time.0)));
        assert_eq!(judgements, reference[0].0);
        assert_eq!(judge_counts(&session), judge_counts(&reference[0].1));
    }
}

/// X9 の補足: ポーション（KEY1、1000.5）を KEY1 の Press（1000.7）で保持する。
/// 分割更新では、Human で記録したリプレイを再生してプレイ時と一致することを確かめる。
#[test]
fn x9_recorded_potion_recovery_replays_the_same_in_every_update() {
    let potion = |lane: Lane| {
        let mut chart = taps_chart(&[(Lane::Key2, 5_000_000)]);
        push_note(&mut chart, lane, NoteKind::Potion, 1_000_500, 100, Some(10.0));
        chart
    };
    let press = vec![press_on(Lane::Key1, InputKind::Press, 1_000_700)];
    let mut played = play_low_gauge(potion(Lane::Key1), press.clone());
    advance_at(&mut played, &mut TestAudio::default(), 1_100_000);
    let recorded = played.replay_recorder.events.clone();
    assert!(!recorded.is_empty(), "the play recorded no input");
    let mut reference = play_low_gauge(potion(Lane::Key7), press);
    advance_at(&mut reference, &mut TestAudio::default(), 1_100_000);
    assert!((played.gauge.current().value - reference.gauge.current().value - 10.0).abs() < 1e-4);
    assert_replay_matches_play(potion(Lane::Key1), recorded, &played);
}

/// X10 の補足: ポーション（KEY1、1000）を、KEY1 を 900 から押して 1000.3 で離す。
/// 回復しない。分割更新でも、記録したリプレイがプレイ時と一致することを確かめる。
#[test]
fn x10_recorded_release_after_a_potion_replays_the_same_in_every_update() {
    let potion = |lane: Lane| {
        let mut chart = taps_chart(&[(Lane::Key2, 5_000_000)]);
        push_note(&mut chart, lane, NoteKind::Potion, 1_000_000, 100, Some(10.0));
        chart
    };
    let input = vec![
        press_on(Lane::Key1, InputKind::Press, 900_000),
        press_on(Lane::Key1, InputKind::Release, 1_000_300),
    ];
    let mut played = play_low_gauge(potion(Lane::Key1), input.clone());
    advance_at(&mut played, &mut TestAudio::default(), 1_100_000);
    let recorded = played.replay_recorder.events.clone();
    assert!(!recorded.is_empty(), "the play recorded no input");
    let mut reference = play_low_gauge(potion(Lane::Key7), input);
    advance_at(&mut reference, &mut TestAudio::default(), 1_100_000);
    assert!((played.gauge.current().value - reference.gauge.current().value).abs() < 1e-4);
    assert_replay_matches_play(potion(Lane::Key1), recorded, &played);
}

/// 記録したリプレイを、一括・16.667ms・0.4ms の3通りの更新で再生し、プレイ時と判定・ゲージが一致することを確かめる。
fn assert_replay_matches_play(
    chart: PlayableChart,
    recorded: Vec<bmz_core::replay::ReplayEvent>,
    played: &GameSession,
) {
    let end = 1_100_000;
    let modes: [Vec<i64>; 3] = [
        vec![end],
        (0..end).step_by(16_667).chain([end]).collect(),
        (0..end).step_by(400).chain([end]).collect(),
    ];
    for updates in modes {
        let mut replay = play_low_gauge(chart.clone(), Vec::new());
        replay.conditional.pending_inputs.clear();
        replay.replay_player =
            Some(ReplayPlayer { events: recorded.clone(), ..Default::default() });
        replay.replay_judge_rate_percent = 100;
        let mut audio = TestAudio::default();
        for now in updates {
            advance_at(&mut replay, &mut audio, now);
        }
        assert_eq!(judge_counts(&replay), judge_counts(played));
        assert!(
            (replay.gauge.current().value - played.gauge.current().value).abs() < 1e-6,
            "gauge"
        );
    }
}

/// X11: KEY1 にポーション 1000、地雷 1005、ノート 3000。KEY1 を 980 で押して保持し、2000 で離す。
/// 980 のポーリングで地雷に被弾（BP 1）、1000 のポーリングでポーションが回復（1回）。
/// KEY1 に後続のノート 3000 を置き、地雷だけのレーンの空きスロットの判定を比較に混ぜない。
#[test]
fn x11_potion_before_a_mine_is_not_lost_and_recovers_once() {
    let input = vec![
        press_on(Lane::Key1, InputKind::Press, 980_000),
        press_on(Lane::Key1, InputKind::Release, 2_000_000),
    ];
    let mine_only = {
        let mut chart = taps_chart(&[(Lane::Key1, 3_000_000)]);
        push_note(&mut chart, Lane::Key1, NoteKind::Mine, 1_005_000, 100, Some(10.0));
        chart
    };
    let mut with_potion = mine_only.clone();
    push_note(&mut with_potion, Lane::Key1, NoteKind::Potion, 1_000_000, 101, Some(10.0));
    let mut reference = play_low_gauge(mine_only, input.clone());
    advance_at(&mut reference, &mut TestAudio::default(), 2_100_000);
    let mut session = play_low_gauge(with_potion, input);
    advance_at(&mut session, &mut TestAudio::default(), 2_100_000);
    assert_eq!(session.score.bp(), 1);
    let recovered = session.gauge.current().value - reference.gauge.current().value;
    assert!((recovered - 10.0).abs() < 1e-4, "recovered {recovered}");
}

/// X12: KEY1 にポーション 1000 と ノート 1000。KEY1 を 1000 で押して保持。
/// ノートは PGREAT、ポーションは回復する。
#[test]
fn x12_note_and_potion_in_the_same_millisecond_both_apply() {
    let input = vec![press_on(Lane::Key1, InputKind::Press, 1_000_000)];
    let note_only = taps_chart(&[(Lane::Key1, 1_000_000)]);
    let mut with_potion = note_only.clone();
    push_note(&mut with_potion, Lane::Key1, NoteKind::Potion, 1_000_000, 100, Some(10.0));
    let mut reference = play_low_gauge(note_only, input.clone());
    advance_at(&mut reference, &mut TestAudio::default(), 1_100_000);
    let mut session = play_low_gauge(with_potion, input);
    advance_at(&mut session, &mut TestAudio::default(), 1_100_000);
    assert_eq!(judge_counts(&session), [1, 0, 0, 0, 0, 0]);
    let recovered = session.gauge.current().value - reference.gauge.current().value;
    assert!((recovered - 10.0).abs() < 1e-4, "recovered {recovered}");
}

/// X13: HARD ゲージを残り 2 にし、KEY1 に地雷 1000（ゲージを 0 にする量）、KEY2 にポーション 1001。
/// KEY1 と KEY2 に後続のノート 3000。両方を 900 から保持する。
/// 保持中の地雷は、地雷の時刻より後の最初のポーリング（1001）で被弾する。1001 のポーリングで地雷が先に
/// ゲージを 0 にし、ポーションでは回復せず、そのポーリングの後に閉店する。
#[test]
fn x13_a_mine_that_empties_the_gauge_closes_before_a_potion_in_the_same_poll() {
    let mut chart = taps_chart(&[(Lane::Key1, 3_000_000), (Lane::Key2, 3_000_000)]);
    push_note(&mut chart, Lane::Key1, NoteKind::Mine, 1_000_000, 100, Some(10.0));
    push_note(&mut chart, Lane::Key2, NoteKind::Potion, 1_001_000, 101, Some(10.0));
    let input = vec![
        press_on(Lane::Key1, InputKind::Press, 900_000),
        press_on(Lane::Key2, InputKind::Press, 900_000),
    ];
    let mut session = play(chart, input);
    session.gauge.set_initial_value(2.0);
    advance_at(&mut session, &mut TestAudio::default(), 1_001_000);
    assert_eq!(session.gauge.current().value, 0.0);
    assert_eq!(session.state, PlayState::Failed);
}

/// コースの GAS では、ポーリングの終わりに 2 未満のゲージは脱落し、後のポーリングの地雷で戻らない。
#[test]
fn lr2_course_gauge_that_dies_under_auto_shift_stays_dead_after_a_later_mine() {
    use crate::gauge::{
        GaugeAutoShiftMode, GaugeCarryValue, GaugeProperty, GaugeRules, GaugeState,
        LegacyCourseType,
    };
    use crate::rule::RuleMode;
    use bmz_core::key_mode::RuleKeyMode;

    let mut chart = taps_chart(&[(Lane::Key1, 1_000_000), (Lane::Key1, 10_000_000)]);
    push_note(&mut chart, Lane::Key1, NoteKind::Mine, 2_000_000, 100, Some(1.0));
    let mut session = play(chart, vec![press_on(Lane::Key1, InputKind::Press, 1_500_000)]);
    session.gauge = GaugeState::for_play(
        GaugeType::Normal,
        GaugeAutoShiftMode::Continue,
        300.0,
        500,
        GaugeRules {
            property: GaugeProperty::Lr2,
            rule_mode: RuleMode::Lr2,
            key_mode: RuleKeyMode::K7,
            legacy_beatoraja_gauge: false,
            assist_easy_equal_damage: false,
            legacy_course: Some(LegacyCourseType::Other),
        },
    );
    session.gauge.set_initial_values(&[GaugeCarryValue {
        gauge_type: GaugeType::Normal,
        value: 3.0,
        legacy_hp: Some(3.0),
    }]);
    advance_at(&mut session, &mut TestAudio::default(), 2_100_000);
    assert_eq!(session.score.bp(), 2, "the miss and the mine");
    assert_eq!(session.gauge.current().legacy_hp, Some(0.0));
    assert_eq!(session.state, PlayState::Playing);
}

/// 評価時刻 1000.5 ms の `#CONDITIONAL` の位置（小節 0 の 0.50025。2000ms の小節なので 1000.5ms）。
const EVAL_1000_5_MS: &str = "0.50025";

/// `n` 個の目盛りの小節 `bar` のチャンネル行。目盛り `slots` にノートを置く。
pub(super) fn bms_line_n(bar: u32, channel: &str, n: usize, slots: &[usize]) -> String {
    let mut data = vec!["00"; n];
    for &slot in slots {
        data[slot] = "01";
    }
    format!("#{bar:03}{channel}:{}", data.concat())
}

/// 3通りの更新（一括・16.667ms・0.4ms）の終了時刻までの更新列。
fn three_update_modes(end: i64) -> [Vec<i64>; 3] {
    [
        vec![end],
        (0..end).step_by(16_667).chain([end]).collect(),
        (0..end).step_by(400).chain([end]).collect(),
    ]
}

/// X6: 評価時刻 1000.5 の分岐。条件 `AUTO==0` で分岐 A を選ぶ。分岐 A だけが、ノートを 1 つ持つ。
/// 仕様は KEY1 の 1000 のノートだが、評価位置より前の分岐差は取り込みで拒否される
/// （`bmz-chart/src/conditional.rs` の「branch changes an event before its evaluation position」）。
/// そのため、ノートを 1000 より後の 1001 に置いた。1000.2 の入力は旧譜面（ノートなし）、
/// 1000.7 の入力は新譜面で判定される。
#[test]
fn x6_a_press_before_the_branch_evaluation_uses_the_old_chart() {
    let branch = bms_line_n(0, "11", 2_000, &[1_001]);
    let body = format!(
        "#CONDITIONAL {EVAL_1000_5_MS}\n#WHEN AUTO==0\n{branch}\n#DEFAULT\n#ENDCONDITIONAL"
    );
    let chart = imported_k7(&body);
    let program = chart.metadata.conditional.as_ref().expect("conditional");
    assert_eq!(program.evaluation_time(0, &chart), TimeUs(1_000_500));
    let input = vec![
        press_on(Lane::Key1, InputKind::Press, 1_000_200),
        press_on(Lane::Key1, InputKind::Release, 1_000_400),
        press_on(Lane::Key1, InputKind::Press, 1_000_700),
        press_on(Lane::Key1, InputKind::Release, 1_000_900),
    ];
    let runs = run_in_three_updates(1_100_000, || play(chart.clone(), input.clone()));
    assert_same_in_three_updates(&runs);
    let noted: Vec<_> = runs[0].0.iter().filter(|j| j.0.is_some()).collect();
    assert_eq!(noted.len(), 1, "{:?}", runs[0].0);
    assert_eq!((noted[0].1, noted[0].3), (Judge::PGreat, 1_000_700));
}

/// X14 と X16 の譜面。両分岐とも KEY1 と KEY2 に 1000 のノートを持つ（評価位置より前なので共通の部分に置く）。
/// 分岐の差は KEY3 の 1500 のノートだけ（条件 `AUTO==0`、分岐 A）。評価時刻は 1000.5 ms。
pub(super) fn x14_body() -> String {
    format!(
        "{}\n{}\n#CONDITIONAL {EVAL_1000_5_MS}\n#WHEN AUTO==0\n{}\n#DEFAULT\n#ENDCONDITIONAL",
        bms_line(0, "11", &[10]),
        bms_line(0, "12", &[10]),
        bms_line(0, "13", &[15]),
    )
}

/// X14 の入力: KEY1 を 1000.2 で押し、KEY2 を 1000.7 で押す（どちらも 1050 で離す）。
pub(super) fn x14_input() -> Vec<InputEvent> {
    vec![
        press_on(Lane::Key1, InputKind::Press, 1_000_200),
        press_on(Lane::Key2, InputKind::Press, 1_000_700),
        press_on(Lane::Key1, InputKind::Release, 1_050_000),
        press_on(Lane::Key2, InputKind::Release, 1_050_000),
    ]
}

/// 記録したリプレイ（イベントと分岐の評価）で、分岐を含むリプレイの session を作る。
pub(super) fn replay_with_branches(
    events: Vec<bmz_core::replay::ReplayEvent>,
    evaluations: Vec<bmz_core::replay::BranchEvaluation>,
    decisions: Vec<bmz_core::replay::BranchDecision>,
) -> ReplayPlayer {
    ReplayPlayer {
        events,
        kaleid: Some(bmz_chart::kaleid::KaleidPlayEvidence {
            evaluations,
            ended_at: TimeUs(1_100_000),
            ..Default::default()
        }),
        branch_decisions: Some(decisions),
        ..Default::default()
    }
}

/// `player` を再生する LR2・HARD の session（分岐の状態も再生から作る）。
pub(super) fn replay_session(chart: PlayableChart, player: ReplayPlayer) -> GameSession {
    let mut session = play(chart, Vec::new());
    session.conditional = super::super::conditional::ConditionalRuntime::from_player(Some(&player));
    session.replay_player = Some(player);
    session.replay_judge_rate_percent = 100;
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

/// X14: 評価時刻 1000.5 の分岐を Human で記録し、全レーンのリプレイとして 3 通りの更新で再生する。
/// 記録の `score_position` は時刻 1000ms・入力数 1（KEY1 の Press まで）。KEY2 の Press は `applied_after` 付き。
#[test]
fn x14_recorded_branch_replays_the_same_in_every_update() {
    let chart = imported_k7(&x14_body());
    let program = chart.metadata.conditional.as_ref().expect("conditional");
    assert_eq!(program.evaluation_time(0, &chart), TimeUs(1_000_500));

    let played_runs = run_in_three_updates(1_100_000, || play(chart.clone(), x14_input()));
    assert_same_in_three_updates(&played_runs);
    assert_eq!(judge_counts(&played_runs[0].1), [2, 0, 0, 0, 0, 0]);

    let mut played = play(chart.clone(), x14_input());
    advance_at(&mut played, &mut TestAudio::default(), 1_100_000);
    let recorded = played.replay_recorder.events.clone();
    let evaluations = played.conditional.evaluations.clone();
    assert_eq!(evaluations.len(), 1);
    assert_eq!(
        evaluations[0].score_position,
        Some(bmz_core::replay::ReplayScorePosition { time: TimeUs(1_000_000), input_count: 1 })
    );
    let press = |lane: Lane| {
        recorded
            .iter()
            .find(|e| e.lane == lane && e.kind == InputKind::Press)
            .expect("recorded press")
            .applied_after
    };
    assert_eq!(press(Lane::Key1), None);
    assert_eq!(press(Lane::Key2), Some(TimeUs(1_000_000)));

    let player =
        replay_with_branches(recorded, evaluations.clone(), played.conditional.decisions.clone());
    let replay_runs =
        run_in_three_updates(1_100_000, || replay_session(chart.clone(), player.clone()));
    assert_same_in_three_updates(&replay_runs);
    assert_eq!(replay_runs[0].0, played_runs[0].0);
    assert_eq!(replay_runs[0].1.conditional.evaluations.len(), 1);
    assert_eq!(
        replay_runs[0].1.conditional.evaluations[0].score_position,
        evaluations[0].score_position
    );
}

/// X16: X14 の記録を G-BATTLE の相手のリプレイとして再生する。相手の判定の数・ゲージは、
/// X14 の主セッションと一致する（3 通りの更新）。相手の組み立ては `legacy_battle_host_with` に倣う。
#[test]
fn x16_recorded_branch_replays_the_same_as_the_battle_opponent() {
    let chart = imported_k7(&x14_body());
    let mut played = play(chart.clone(), x14_input());
    advance_at(&mut played, &mut TestAudio::default(), 1_100_000);
    let recorded = played.replay_recorder.events.clone();
    let player = replay_with_branches(
        recorded.clone(),
        played.conditional.evaluations.clone(),
        played.conditional.decisions.clone(),
    );
    let total = chart.total_notes;
    for updates in three_update_modes(1_100_000) {
        let mut host = legacy_battle_host_with(
            chart.clone(),
            Some(recorded.clone()),
            GaugeState::new(GaugeType::Hard, 160.0, total),
        );
        let rival = host.opponent.independent.as_mut().expect("opponent");
        rival.replay_player = Some(player.clone());
        rival.conditional = super::super::conditional::ConditionalRuntime::from_player(
            rival.replay_player.as_ref(),
        );
        let mut audio = TestAudio::default();
        for now in updates {
            advance_at(&mut host, &mut audio, now);
        }
        let rival = host.opponent.independent.as_ref().expect("opponent");
        assert_eq!(score_judge_counts(&rival.score), judge_counts(&played));
        assert!((rival.gauge.current().value - played.gauge.current().value).abs() < 1e-6, "gauge");
    }
}
#[test]
fn bms_fixture_helpers_build_the_expected_base_chart() {
    let chart = imported_k7(&bms_base_body());
    let times: Vec<i64> = note_positions(&chart).iter().map(|(_, _, t)| *t).collect();
    let mut sorted = times.clone();
    sorted.sort_unstable();
    assert_eq!(sorted, vec![1_000_000, 1_500_000, 2_000_000, 2_500_000, 3_000_000]);
}

/// F1: BPM 反転 1000.0、KEY1 にノート 799.5（見逃しの期限 999.5）。入力なし。
/// 1000 のポーリングで POOR。1 回の更新で反転をまたいでも同じ。
#[test]
fn f1_a_note_missed_before_a_reflection_at_1000_0_is_poor_at_the_1000_poll() {
    let mut chart = taps_chart(&[(Lane::Key1, 799_500)]);
    reflect_at(&mut chart, 1_000_000);
    let runs = run_in_three_updates(END, || legacy_session(chart.clone()));
    assert_same_in_three_updates(&runs);
    let judgements = &runs[0].0;
    assert_eq!(judgements.len(), 1, "{judgements:?}");
    assert_eq!(judgements[0].1, Judge::Poor, "{judgements:?}");
    assert_eq!(judgements[0].0, Some(NoteId(1)), "{judgements:?}");
    assert_eq!(judgements[0].3, 1_000_000, "{judgements:?}");
}

/// F2: BPM 反転 1000.9、KEY1 にノート 800.5（見逃しの期限 1000.5）。入力なし。
/// 反転前にも、反転後のポーリングでも POOR にならない（期限が最後の 1ms 未満の区間にある場合の、意図した差）。
#[test]
fn f2_a_note_whose_deadline_is_in_the_last_millisecond_before_a_reflection_is_not_poor() {
    let mut chart = taps_chart(&[(Lane::Key1, 800_500)]);
    reflect_at(&mut chart, 1_000_900);
    let runs = run_in_three_updates(END, || legacy_session(chart.clone()));
    assert_same_in_three_updates(&runs);
    let judgements = &runs[0].0;
    assert!(judgements.iter().all(|j| j.1 != Judge::Poor), "{judgements:?}");
}

/// F3: BPM 反転 1000.9、KEY1 にノート 799.5（見逃しの期限 999.5）。入力なし。1000 のポーリングで POOR。
#[test]
fn f3_a_note_missed_before_a_reflection_at_1000_9_is_poor_at_the_1000_poll() {
    let mut chart = taps_chart(&[(Lane::Key1, 799_500)]);
    reflect_at(&mut chart, 1_000_900);
    let runs = run_in_three_updates(END, || legacy_session(chart.clone()));
    assert_same_in_three_updates(&runs);
    let judgements = &runs[0].0;
    assert_eq!(judgements.len(), 1, "{judgements:?}");
    assert_eq!(judgements[0].1, Judge::Poor, "{judgements:?}");
    assert_eq!(judgements[0].3, 1_000_000, "{judgements:?}");
}

/// S6 の譜面: スクラッチに FREE ZONE 500〜1000.2（内側で 700 に 1 回スクラッチ）、KEY1 に 1000.9 のノート。
fn s6_chart() -> PlayableChart {
    let mut chart = taps_chart(&[(Lane::Key1, 1_000_900), (Lane::Scratch, 700_000)]);
    push_note(&mut chart, Lane::Scratch, NoteKind::FreeZoneEnd, 1_000_200, 3, None);
    chart.metadata.free_zones.push(FreeZone {
        note_id: NoteId(3),
        lane: Lane::Scratch,
        start_tick: ChartTick(0),
        start_sub_tick: 0,
        end_tick: ChartTick(0),
        end_sub_tick: 0,
        start_time: TimeUs(500_000),
        end_time: TimeUs(1_000_200),
        inner_notes: vec![NoteId(2)],
    });
    chart
}

/// S6-1: KEY1 を 1000.9 で押す。FREE ZONE の確定は、KEY1 の判定より後の 1001 のポーリングで出る。
#[test]
fn s6_1_free_zone_ends_at_the_end_of_the_poll_after_the_lane_judgement() {
    let input = vec![
        press_on(Lane::Scratch, InputKind::Press, 700_000),
        press_on(Lane::Key1, InputKind::Press, 1_000_900),
    ];
    let runs = run_in_three_updates(2_000_000, || play(s6_chart(), input.clone()));
    assert_same_in_three_updates(&runs);
    let judged = &runs[0].0;
    let key1 = judged.iter().position(|j| j.0 == Some(NoteId(1))).expect("KEY1 is judged");
    let zone = judged
        .iter()
        .position(|j| j.0 == Some(NoteId(3)) || j.0 == Some(NoteId(2)))
        .expect("the zone is confirmed");
    assert!(zone > key1, "{judged:?}");
    assert_eq!(judged[zone].3, 1_001_000, "{judged:?}");
}

/// S6-2: KEY1 の入力がなくても、FREE ZONE の確定は 1001 のポーリングで出る。
#[test]
fn s6_2_free_zone_ends_at_the_poll_without_any_lane_input() {
    let input = vec![press_on(Lane::Scratch, InputKind::Press, 700_000)];
    let runs = run_in_three_updates(2_000_000, || play(s6_chart(), input.clone()));
    assert_same_in_three_updates(&runs);
    let zone = runs[0]
        .0
        .iter()
        .find(|j| j.0 == Some(NoteId(3)) || j.0 == Some(NoteId(2)))
        .expect("the zone is confirmed");
    assert_eq!(zone.3, 1_001_000, "{:?}", runs[0].0);
}
