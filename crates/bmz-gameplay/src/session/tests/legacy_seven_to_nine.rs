//! 7to9 のリプレイ（P1〜P5）の受け入れテスト。`docs/legacy-judge.md` の「P」。
//! 9鍵に変換した譜面に、7KEYS ルールのレーン射影を付けた session で、Human で記録し、
//! 記録を再生して判定の列・判定数・ゲージ・最終状態が記録時と一致することを確かめる。
//! 記録時は一括の更新、再生は 3 通りの更新で行う。
use bmz_chart::model::LongNoteMode;
use bmz_core::clear::GaugeType;
use bmz_core::input::InputKind;
use bmz_core::key_mode::RuleKeyMode;
use bmz_core::lane::{KeyMode, Lane};

use super::legacy::{judge_counts, legacy_session, taps_chart};
use super::legacy_progression::{press_on, push_long_note};
use super::legacy_replay::{drive, update_modes};
use super::*;
use crate::gauge::GaugeProperty;
use crate::rule::RuleMode;

/// 判定の列（ノート ID、判定、時刻差、イベント時刻）。
type Judgements = Vec<(Option<NoteId>, Judge, i64, i64)>;

/// 全テストを進める終了時刻（µs）。
const END: i64 = 3_000_000;

/// 射影の形: 固定（KEY9 だけ）か交互（KEY8 と KEY9）。元の 7KEYS のスクラッチに戻す。
fn projection(alternating: bool) -> ReplayLaneProjection {
    let mut record_to_source = [None; LANE_COUNT];
    let mut playback_to_chart = std::array::from_fn(|i| Lane::ALL[i]);
    for lane in [Lane::Key1, Lane::Key2, Lane::Key3, Lane::Key4, Lane::Key5, Lane::Key6, Lane::Key7]
    {
        record_to_source[lane.index()] = Some(lane);
    }
    record_to_source[Lane::Key9.index()] = Some(Lane::Scratch);
    playback_to_chart[Lane::Scratch.index()] = Lane::Key9;
    let mut mask = [false; LANE_COUNT];
    mask[Lane::Key9.index()] = true;
    if alternating {
        record_to_source[Lane::Key8.index()] = Some(Lane::Scratch);
        mask[Lane::Key8.index()] = true;
    }
    ReplayLaneProjection {
        record_to_source,
        playback_to_chart,
        playback_scratch_lane_mask: mask,
        active_playback_scratch_lane: None,
    }
}

/// 9鍵の譜面の、射影付きの session。`rule` が LR2 以外なら、そのルールの判定幅にする。
fn session_7to9(chart: PlayableChart, alternating: bool, hp: f32, rule: RuleMode) -> GameSession {
    let mut chart = chart;
    chart.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::try_new(
        bmz_core::key_mode::SourceKeyMode::new(KeyMode::K7),
        bmz_core::key_mode::KeyTransformation::SevenToNine { keep_seven_key_rules: true },
    )
    .unwrap();
    let total_notes = chart.total_notes;
    let mut session = legacy_session(chart);
    if rule != RuleMode::Lr2 {
        let windows =
            crate::judge::window::judge_windows_for_keymode_and_rule_mode(RuleKeyMode::K9, rule);
        session.rule_mode = rule;
        session.base_judge_windows = windows;
        session.base_judge_window = windows.note;
        session.judge = JudgeEngine::new_with_window_set(windows, rule)
            .with_chart_index(std::sync::Arc::clone(&session.chart));
    }
    let p = projection(alternating);
    session.judge.set_scratch_lane_mask(p.playback_scratch_lane_mask);
    session.replay_lane_projection = Some(p);
    session.gauge = GaugeState::new_with_property_and_rule_mode(
        GaugeType::Hard,
        160.0,
        total_notes,
        GaugeProperty::for_rule_mode(RuleKeyMode::K9, rule, None),
        rule,
    );
    session.gauge.set_initial_value(hp);
    session
}

#[test]
fn ready_holds_preserve_the_alternate_scratch_lane_until_release() {
    let mut chart = taps_chart(&[(Lane::Key1, END)]);
    super::legacy_progression::push_note(
        &mut chart,
        Lane::Key8,
        NoteKind::Mine,
        500_000,
        100,
        Some(10.0),
    );
    let setup = || session_7to9(chart.clone(), true, 100.0, RuleMode::Lr2);
    let mut live = setup();
    update_lane_key_states(&mut live, &[press_on(Lane::Key8, InputKind::Press, -100_000)]);
    live.conditional.pending_inputs.push(press_on(Lane::Key8, InputKind::Release, 700_000));
    drive(&mut live, &[800_000]);
    assert!(live.gauge.current().value < 100.0);
    let mut replay = setup();
    replay.replay_player = Some(ReplayPlayer {
        ready_holds: live.replay_recorder.ready_holds,
        events: live.replay_recorder.events,
        ..Default::default()
    });
    drive(&mut replay, &[800_000]);
    assert_eq!(live.gauge, replay.gauge);
    assert!(!replay.lane_key_hold[Lane::Key8.index()].is_held());
}

/// 記録と再生の比較。記録時は一括の更新で進め、その記録を再生する（3 通りの更新）。
/// 判定の列・判定数・ゲージ・最終状態が、記録時と一致することを確かめる。
fn assert_recorded_replays_the_same(
    chart: &PlayableChart,
    alternating: bool,
    hp: f32,
    rule: RuleMode,
    input: Vec<InputEvent>,
) -> (Judgements, GameSession) {
    let mut live = session_7to9(chart.clone(), alternating, hp, rule);
    live.conditional.pending_inputs.extend(input);
    let live_judgements = drive(&mut live, &[END]);
    let events = live.replay_recorder.events.clone();
    for updates in update_modes(0, END) {
        let player = ReplayPlayer { events: events.clone(), ..Default::default() };
        let mut replay = session_7to9(chart.clone(), alternating, hp, rule);
        replay.conditional =
            super::super::conditional::ConditionalRuntime::from_player(Some(&player));
        replay.replay_player = Some(player);
        replay.replay_judge_rate_percent = 100;
        let judgements = drive(&mut replay, &updates);
        assert_eq!(judgements, live_judgements, "judgement sequence");
        assert_eq!(judge_counts(&replay), judge_counts(&live), "judge counts");
        assert_eq!(replay.gauge.current().value, live.gauge.current().value, "gauge");
        assert_eq!(replay.state, live.state, "play state");
    }
    (live_judgements, live)
}

/// 判定の列（ノート ID・判定）。
fn notes_and_judges(judgements: &Judgements) -> Vec<(Option<NoteId>, Judge)> {
    judgements.iter().map(|j| (j.0, j.1)).collect()
}

/// P1（固定、HARD の初期値 61.95）: KEY1 に 1000、KEY9 に 1160 のノート。1160 で KEY1 と KEY9 を Press、
/// 1200 で両方 Release。記録時も再生も、KEY1 の BAD、KEY9 の PGREAT の順。最終状態はどちらも閉店。
#[test]
fn p1_fixed_projection_judges_key1_bad_before_key9_pgreat_and_closes() {
    let chart = taps_chart(&[(Lane::Key1, 1_000_000), (Lane::Key9, 1_160_000)]);
    let input = vec![
        press_on(Lane::Key1, InputKind::Press, 1_160_000),
        press_on(Lane::Key9, InputKind::Press, 1_160_000),
        press_on(Lane::Key1, InputKind::Release, 1_200_000),
        press_on(Lane::Key9, InputKind::Release, 1_200_000),
    ];
    let (judgements, live) =
        assert_recorded_replays_the_same(&chart, false, 61.95, RuleMode::Lr2, input);
    assert_eq!(
        notes_and_judges(&judgements),
        vec![(Some(NoteId(1)), Judge::Bad), (Some(NoteId(2)), Judge::PGreat)]
    );
    assert_eq!(live.state, PlayState::Failed);
}

/// P2（交互）: KEY8 に CN 1000〜1500、KEY9 に 1500 のノート。KEY8 を 1000 で Press、1500 で Release。
/// KEY9 を 1500 で Press、1550 で Release。始点・終点・KEY9 のノートがすべて PGREAT、POOR 0。記録時と再生で同じ。
#[test]
fn p2_alternating_cn_end_and_key9_note_are_pgreat_with_no_poor() {
    let (chart, input) = p2_chart_and_input(0, 0);
    let (judgements, live) =
        assert_recorded_replays_the_same(&chart, true, 100.0, RuleMode::Lr2, input);
    assert!(judgements.iter().all(|j| j.1 == Judge::PGreat), "{judgements:?}");
    assert_eq!(judgements.len(), 3, "{judgements:?}");
    assert_eq!(judge_counts(&live)[4], 0);
}

/// P2 の譜面と入力。`key9_press_shift` と `key8_release_shift`（µs）だけ、P3 では時刻を動かす。
fn p2_chart_and_input(
    key9_press_shift: i64,
    key8_release_shift: i64,
) -> (PlayableChart, Vec<InputEvent>) {
    let mut chart = taps_chart(&[(Lane::Key9, 1_500_000)]);
    push_long_note(&mut chart, Lane::Key8, LongNoteMode::Cn, 1_000_000, 1_500_000, 100);
    // The CN's start and end count as notes too (the LR2 note cap).
    chart.total_notes += 2;
    let input = vec![
        press_on(Lane::Key8, InputKind::Press, 1_000_000),
        press_on(Lane::Key8, InputKind::Release, 1_500_000 + key8_release_shift),
        press_on(Lane::Key9, InputKind::Press, 1_500_000 + key9_press_shift),
        press_on(Lane::Key9, InputKind::Release, 1_550_000),
    ];
    (chart, input)
}

/// P3（交互）: P2 の入力で、KEY9 の Press を 1500.2、KEY8 の Release を 1500.7 にする。P2 と同じ。
#[test]
fn p3_alternating_with_the_release_and_press_split_inside_the_millisecond_is_the_same_as_p2() {
    let (chart, input) = p2_chart_and_input(200, 700);
    let (judgements, live) =
        assert_recorded_replays_the_same(&chart, true, 100.0, RuleMode::Lr2, input);
    assert!(judgements.iter().all(|j| j.1 == Judge::PGreat), "{judgements:?}");
    assert_eq!(judgements.len(), 3, "{judgements:?}");
    assert_eq!(judge_counts(&live)[4], 0);
}

#[test]
fn cross_rule_replay_comparisons_project_each_scratch_edge_once() {
    let (chart, input) = p2_chart_and_input(200, 700);
    let setup = |rule| session_7to9(chart.clone(), true, 100.0, rule);
    let mut live = setup(RuleMode::Lr2);
    live.conditional.pending_inputs.extend(input);
    drive(&mut live, &[END]);
    let recording = ReplayPlayer::new(live.replay_recorder.events);
    for (main, extra) in
        [(RuleMode::Lr2, RuleMode::Beatoraja), (RuleMode::Beatoraja, RuleMode::Lr2)]
    {
        let mut single = setup(extra);
        single.replay_player = Some(recording.clone());
        drive(&mut single, &[1_551_000]);
        let mut primary = setup(main);
        primary.replay_player = Some(recording.clone());
        let mut other = setup(extra);
        other.replay_player = Some(ReplayPlayer::default());
        primary.comparisons.push(RuleComparison::new(other));
        drive(&mut primary, &[1_500_000, 1_500_400, 1_500_999, 1_551_000]);
        // Compare while both sessions are scoring, before playback releases
        // any unpaired keys for display at the end of the song.
        for lane in [Lane::Key8, Lane::Key9] {
            assert_eq!(
                primary.comparisons[0].session.lane_key_hold[lane.index()].is_held(),
                single.lane_key_hold[lane.index()].is_held(),
                "{main:?} -> {extra:?}, {lane:?}"
            );
        }
        drive(&mut single, &[END]);
        drive(&mut primary, &[END]);
        let compared = &primary.comparisons[0].session;
        assert_eq!(compared.result_judgements, single.result_judgements, "{main:?}");
        assert_eq!(compared.gauge, single.gauge);
    }
}

/// S2 の譜面と入力: KEY8 に 1000〜2000 の LN、KEY9 に 1200 のノート。KEY8 を 1000 で Press、KEY9 を
/// 1200 で Press して 1250 で Release、KEY8 を 2000 で Release。
fn s2_chart_and_input(mode: LongNoteMode) -> (PlayableChart, Vec<InputEvent>) {
    let mut chart = taps_chart(&[(Lane::Key9, 1_200_000)]);
    push_long_note(&mut chart, Lane::Key8, mode, 1_000_000, 2_000_000, 100);
    chart.total_notes += 2;
    let input = vec![
        press_on(Lane::Key8, InputKind::Press, 1_000_000),
        press_on(Lane::Key9, InputKind::Press, 1_200_000),
        press_on(Lane::Key9, InputKind::Release, 1_250_000),
        press_on(Lane::Key8, InputKind::Release, 2_000_000),
    ];
    (chart, input)
}

/// S2-1（交互）: KEY9 の離し（1250）は、KEY8 の CN の終点の判定範囲より前なので KEY9 へ行く。
/// 始点・終点・KEY9 のノートがすべて PGREAT、POOR 0。記録時と再生で同じ。
#[test]
fn s2_1_a_release_before_the_cn_end_range_goes_to_the_last_pressed_lane() {
    let (chart, input) = s2_chart_and_input(LongNoteMode::Cn);
    let (judgements, live) =
        assert_recorded_replays_the_same(&chart, true, 100.0, RuleMode::Lr2, input);
    assert!(judgements.iter().all(|j| j.1 == Judge::PGreat), "{judgements:?}");
    assert_eq!(judgements.len(), 3, "{judgements:?}");
    assert_eq!(judge_counts(&live)[4], 0);
}

/// S2-3（交互）: S2-1 の CN を通常 LN にしても同じ（判定の数も同じ）。
#[test]
fn s2_3_the_same_with_a_normal_long_note() {
    let (chart, input) = s2_chart_and_input(LongNoteMode::Ln);
    let (judgements, live) =
        assert_recorded_replays_the_same(&chart, true, 100.0, RuleMode::Lr2, input);
    assert!(judgements.iter().all(|j| j.1 == Judge::PGreat), "{judgements:?}");
    assert_eq!(judgements.len(), 3, "{judgements:?}");
    assert_eq!(judge_counts(&live)[4], 0);
}

/// P4（交互）: KEY8 と KEY9 に 1000 のノート。1000 で両方を Press、1050 で両方 Release。
/// 2 つとも PGREAT。記録時と再生で同じ。
#[test]
fn p4_alternating_two_notes_at_1000_are_both_pgreat() {
    let chart = taps_chart(&[(Lane::Key8, 1_000_000), (Lane::Key9, 1_000_000)]);
    let input = vec![
        press_on(Lane::Key8, InputKind::Press, 1_000_000),
        press_on(Lane::Key9, InputKind::Press, 1_000_000),
        press_on(Lane::Key8, InputKind::Release, 1_050_000),
        press_on(Lane::Key9, InputKind::Release, 1_050_000),
    ];
    let (judgements, _) =
        assert_recorded_replays_the_same(&chart, true, 100.0, RuleMode::Lr2, input);
    assert_eq!(
        notes_and_judges(&judgements),
        vec![(Some(NoteId(1)), Judge::PGreat), (Some(NoteId(2)), Judge::PGreat)]
    );
}

/// P5（固定）: P1 の譜面と入力を、ルールを Beatoraja にして行う。LR2 でないルールは、ライブと再生で
/// 見逃しの POOR の時刻が変わる（ライブは更新の時刻、再生は判定窓の終わり）ので、同じとは比べず、
/// 修正の前（a89b38d7）と同じ値であることを確かめる。どちらも 16.667ms ごとの更新で進める。
#[test]
fn p5_beatoraja_rule_keeps_the_judgements_of_its_recording_and_its_replay() {
    let chart = taps_chart(&[(Lane::Key1, 1_000_000), (Lane::Key9, 1_160_000)]);
    let input = vec![
        press_on(Lane::Key1, InputKind::Press, 1_160_000),
        press_on(Lane::Key9, InputKind::Press, 1_160_000),
        press_on(Lane::Key1, InputKind::Release, 1_200_000),
        press_on(Lane::Key9, InputKind::Release, 1_200_000),
    ];
    let updates: Vec<i64> = (0..END).step_by(16_667).chain([END]).collect();
    let rule = RuleMode::Beatoraja;
    let mut live = session_7to9(chart.clone(), false, 61.95, rule);
    live.conditional.pending_inputs.extend(input);
    let live_judgements = drive(&mut live, &updates);
    let player = ReplayPlayer { events: live.replay_recorder.events.clone(), ..Default::default() };
    let mut replay = session_7to9(chart, false, 61.95, rule);
    replay.conditional = super::super::conditional::ConditionalRuntime::from_player(Some(&player));
    replay.replay_player = Some(player);
    replay.replay_judge_rate_percent = 100;
    let replay_judgements = drive(&mut replay, &updates);
    let expected = |poor_at: i64| -> Judgements {
        vec![
            (Some(NoteId(1)), Judge::Poor, poor_at - 1_000_000, poor_at),
            (None, Judge::EmptyPoor, 160_000, 1_160_000),
            (Some(NoteId(2)), Judge::PGreat, 0, 1_160_000),
        ]
    };
    assert_eq!(live_judgements, expected(1_150_023));
    assert_eq!(replay_judgements, expected(1_138_000));
    assert_eq!(judge_counts(&replay), judge_counts(&live), "judge counts");
}
