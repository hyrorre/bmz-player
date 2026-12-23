//! LR2 判定の保持（HCN / HLN）とゲージ・BP の受け入れテスト（段階4）。
//! `docs/legacy-judge.md` の C11、C12、C15、G1、G3、G4 を扱う。
//! C1〜C10、C13、C14、G2 は `legacy_long_end.rs` にある。
use bmz_chart::model::LongNoteMode;
use bmz_core::clear::GaugeType;
use bmz_core::input::InputKind;
use bmz_core::key_mode::RuleKeyMode;
use bmz_core::lane::Lane;
use bmz_core::replay::ReplayEvent;
use bmz_core::time::TimeUs;

use crate::gauge::GaugeProperty;

use super::legacy::{
    advance_at, assert_same_in_three_updates, judge_counts, legacy_battle_host_with,
    legacy_human_session_with, legacy_ln_chart, legacy_replay_session, replay_event,
    run_in_three_updates, taps_chart,
};
use super::*;
use crate::session::hcn::hold_log::{self, Owner};

const END: i64 = 3_000_000;

#[test]
fn overlapping_hln_does_not_mask_hcn_or_pass_its_remainder() {
    let lane = Lane::Key1;
    let chart = long_chart(
        &[
            (lane, LongNoteMode::Hln, 1_000_000, 3_000_000),
            (lane, LongNoteMode::Hcn, 1_500_000, 2_500_000),
        ],
        &[],
    );
    let mut s = session_for_rule(chart, RuleMode::Lr2, vec![]);
    advance_at(&mut s, &mut TestAudio::default(), 1_490_000);
    let i = lane.index();
    let hln = s.lane_hcn_timer[i].unwrap();
    assert_eq!(hln.source, HoldTimerSource::Hln(NoteId(100)));
    assert_ne!(hln.passing_count_us, 0);
    s.judge.core.judged_notes.insert(NoteId(102), Judge::PGreat);
    update_hcn_lane_timers(&mut s, TimeUs(1_500_000));
    let timer = s.lane_hcn_timer[i].unwrap();
    assert_eq!(timer.source, HoldTimerSource::Hcn(NoteId(102)));
    assert_eq!(timer.passing_count_us, 0);
    s.last_hcn_gauge_at = Some(TimeUs(1_500_000));
    hold_log::take(Owner::Primary);
    apply_hcn_gauge(&mut s, TimeUs(1_700_001));
    assert!(hold_log::take(Owner::Primary).contains(&(1_700_001, lane, false)));
}

#[test]
fn ready_hln_holds_survive_replay_seek_and_battle_without_an_attack() {
    let chart = ln_chart(LongNoteMode::Hln);
    let run = |s: &mut GameSession, owner| {
        hold_log::take(owner);
        advance_at(s, &mut TestAudio::default(), 1_950_000);
        hold_log::take(owner)
    };
    for rule in [RuleMode::Lr2, RuleMode::Beatoraja, RuleMode::Lr2Oraja, RuleMode::Dx] {
        let mut live = session_for_rule(chart.clone(), rule, vec![]);
        live.replay_player = None;
        update_lane_key_states(&mut live, &[human_press(TimeUs(-100_000))]);
        let holds = run(&mut live, Owner::Primary);
        assert!(!holds.is_empty() && holds.iter().all(|e| e.2));
        assert_eq!(live.score.bp(), 1);
        assert!(live.replay_recorder.events.is_empty());
        let ready = live.replay_recorder.ready_holds;
        assert_eq!(ready.len(), 1);
        let mut replay = session_for_rule(chart.clone(), rule, vec![]);
        replay.replay_player.as_mut().unwrap().ready_holds = ready.clone();
        prepare_viewer_seek(&mut replay, TimeUs(500_000));
        assert_eq!(run(&mut replay, Owner::Primary), holds);
        assert_eq!(live.gauge.current().value, replay.gauge.current().value);
        if rule == RuleMode::Lr2 {
            let mut host =
                legacy_battle_host_with(chart.clone(), Some(vec![]), replay.gauge.clone());
            let rival = host.opponent.independent.as_mut().unwrap();
            let mut holds_at_start = ready;
            holds_at_start.push(bmz_core::replay::ReplayReadyHold {
                lane: Lane::Scratch2,
                ..holds_at_start[0]
            });
            rival.replay_player.as_mut().unwrap().ready_holds = holds_at_start;
            assert_eq!(run(&mut host, Owner::Opponent), holds);
            assert!(
                !host.opponent.independent.as_ref().unwrap().lane_key_hold[Lane::Scratch2.index()]
                    .is_held()
            );
            assert!(!host.scoring_held(Lane::Key1.index()));
        }
    }
}

#[test]
fn free_zone_hln_only_scores_the_zone_even_on_a_hold_tick() {
    use InputKind::{Press, Release};
    for rule in [RuleMode::Lr2, RuleMode::Beatoraja, RuleMode::Lr2Oraja, RuleMode::Dx] {
        for held in [false, true] {
            for hcn in [false, true] {
                let mut body =
                    String::from("#HLNOBJ ZZ\n#HCNOBJ YY\n#001SF:01\n#00116:01ZZ\n#00212:01");
                let mut events = Vec::new();
                if held {
                    events.push(replay_event(
                        Lane::Scratch,
                        Press,
                        2000,
                        Some(bmz_core::input::ScratchDirection::Up),
                    ));
                }
                if hcn {
                    body.push_str("\n#00111:01\n#00211:YY");
                    events.push(replay_event(Lane::Key1, Press, 2000, None));
                    events.push(replay_event(Lane::Key1, Release, 4000, None));
                }
                events.push(replay_event(Lane::Key2, Press, 4000, None));
                let chart = super::conditional::imported(&body);
                let mut session = session_for_rule(chart, rule, events);
                advance_at(&mut session, &mut TestAudio::default(), 5_000_000);
                let expected = if hcn { 4 } else { 2 };
                assert_eq!(session.score.past_notes, expected, "{rule:?} {held} {hcn}");
                assert_eq!(session.score.bp(), u32::from(!held));
                assert_eq!(session.score.ex_score(), 2 * (expected - u32::from(!held)));
                assert!(
                    session
                        .result_judgements
                        .contains_key(&session.chart.metadata.free_zones[0].note_id)
                );
            }
        }
    }
}

/// 時刻（µs）で押下・離しの入力を作る。レーンは KEY1。
fn at_us(kind: InputKind, us: i64) -> ReplayEvent {
    ReplayEvent { time: TimeUs(us), ..replay_event(Lane::Key1, kind, 0, None) }
}

/// KEY1 に 1000〜2000 のロングノート。種別は `mode`。
fn ln_chart(mode: LongNoteMode) -> PlayableChart {
    let mut chart = legacy_ln_chart(Lane::Key1);
    chart.metadata.long_note_mode = mode;
    chart.long_notes[0].mode = Some(mode);
    chart
}

/// 規則 `rule` のセッションを、NORMAL ゲージ（初期値 50）で作る。
/// LR2 以外は、同じ譜面・入力を LR2oraja / beatoraja の判定幅と規則で再生する。
fn session_for_rule(chart: PlayableChart, rule: RuleMode, events: Vec<ReplayEvent>) -> GameSession {
    let mut session = legacy_replay_session(chart, events);
    if rule != RuleMode::Lr2 {
        let windows =
            crate::judge::window::judge_windows_for_keymode_and_rule_mode(RuleKeyMode::K7, rule);
        session.rule_mode = rule;
        session.base_judge_windows = windows;
        session.base_judge_window = windows.note;
        session.judge = JudgeEngine::new_with_window_set(windows, rule)
            .with_chart_index(Arc::clone(&session.chart));
    }
    session.gauge = GaugeState::new_with_property_and_rule_mode(
        GaugeType::Normal,
        160.0,
        1_000,
        GaugeProperty::for_rule_mode(RuleKeyMode::K7, rule, None),
        rule,
    );
    session.gauge.set_initial_value(50.0);
    session
}

/// 1ms ごとに進めて、判定の数かゲージの値が変わった時刻を記録する。
/// `judged` は判定の数が変わったか、`gauge` はゲージの増減（+1 / -1、変化なしは 0）。
#[derive(Debug, PartialEq, Eq)]
struct Step {
    ms: i64,
    judged: bool,
    gauge: i8,
}

fn timeline(mut session: GameSession, until_ms: i64) -> Vec<Step> {
    let mut audio = TestAudio::default();
    let mut steps = Vec::new();
    let mut judges = judge_counts(&session);
    let mut gauge = session.gauge.current().value;
    for ms in 0..=until_ms {
        advance_at(&mut session, &mut audio, ms * 1_000 + 1);
        let next_judges = judge_counts(&session);
        let next_gauge = session.gauge.current().value;
        let judged = next_judges != judges;
        let sign = if (next_gauge - gauge).abs() < 1e-6 {
            0
        } else if next_gauge > gauge {
            1
        } else {
            -1
        };
        if judged || sign != 0 {
            steps.push(Step { ms, judged, gauge: sign });
        }
        judges = next_judges;
        gauge = next_gauge;
    }
    steps
}

/// C11: HCN・NORMAL。1000 で Press（PGREAT）、1900 で Release（終点も PGREAT）。
/// 保持ゲージの回復の回数と時刻が、同じ譜面・入力の LR2oraja と一致する（量は比べない）。
#[test]
fn c11_hcn_gauge_ticks_match_lr2oraja_in_count_and_time() {
    let chart = ln_chart(LongNoteMode::Hcn);
    let events = || vec![at_us(InputKind::Press, 1_000_000), at_us(InputKind::Release, 1_900_000)];
    let runs =
        run_in_three_updates(END, || session_for_rule(chart.clone(), RuleMode::Lr2, events()));
    assert_same_in_three_updates(&runs);
    assert_eq!(judge_counts(&runs[0].1), [2, 0, 0, 0, 0, 0]);

    let legacy = timeline(session_for_rule(chart.clone(), RuleMode::Lr2, events()), 2_500);
    let oraja = timeline(session_for_rule(chart.clone(), RuleMode::Lr2Oraja, events()), 2_500);
    assert!(legacy.iter().filter(|step| step.gauge > 0).count() >= 4, "{legacy:?}");
    assert_same_steps(&legacy, &oraja, "C11");
}

/// C12: HCN・NORMAL。1300 で Release、1500 で再 Press、2000 で Release。
/// 保持ゲージの回復・ダメージの回数と時刻が、同じ譜面・入力の LR2oraja と一致する。
#[test]
fn c12_hcn_gauge_ticks_and_drains_match_lr2oraja_across_a_release() {
    let chart = ln_chart(LongNoteMode::Hcn);
    let events = || {
        vec![
            at_us(InputKind::Press, 1_000_000),
            at_us(InputKind::Release, 1_300_000),
            at_us(InputKind::Press, 1_500_000),
            at_us(InputKind::Release, 2_000_000),
        ]
    };
    let runs =
        run_in_three_updates(END, || session_for_rule(chart.clone(), RuleMode::Lr2, events()));
    assert_same_in_three_updates(&runs);

    let legacy = timeline(session_for_rule(chart.clone(), RuleMode::Lr2, events()), 2_500);
    let oraja = timeline(session_for_rule(chart.clone(), RuleMode::Lr2Oraja, events()), 2_500);
    assert!(legacy.iter().any(|step| step.gauge < 0), "no drain: {legacy:?}");
    assert!(legacy.iter().any(|step| step.gauge > 0), "no recovery: {legacy:?}");
    assert_same_steps(&legacy, &oraja, "C12");
}

/// C15: HLN・NORMAL。KaleidBeat 拡張の状態遷移表から 4 行を選ぶ。
/// 選んだ理由: 押す（保持の基本）、離す（途中で離して見逃し扱いの減衰）、
/// 押し直す（減衰から回復への切り替え）、見逃し（始点を押さないまま終わる）。
/// 判定とゲージイベントの種類・時刻が、同じ入力の非 LR2（beatoraja 規則）と一致する。
#[test]
fn c15_hln_rows_match_the_non_legacy_judgements_and_gauge_events() {
    let chart = ln_chart(LongNoteMode::Hln);
    let rows: [(&str, Vec<ReplayEvent>); 4] = [
        ("押す", vec![at_us(InputKind::Press, 1_000_000), at_us(InputKind::Release, 2_000_000)]),
        ("離す", vec![at_us(InputKind::Press, 1_000_000), at_us(InputKind::Release, 1_400_000)]),
        (
            "押し直す",
            vec![
                at_us(InputKind::Press, 1_000_000),
                at_us(InputKind::Release, 1_400_000),
                at_us(InputKind::Press, 1_600_000),
                at_us(InputKind::Release, 2_000_000),
            ],
        ),
        ("見逃し", Vec::new()),
    ];
    for (name, events) in rows {
        let runs = run_in_three_updates(END, || {
            session_for_rule(chart.clone(), RuleMode::Lr2, events.clone())
        });
        assert_same_in_three_updates(&runs);
        let legacy =
            timeline(session_for_rule(chart.clone(), RuleMode::Lr2, events.clone()), 2_500);
        let beatoraja =
            timeline(session_for_rule(chart.clone(), RuleMode::Beatoraja, events.clone()), 2_500);
        assert_same_order(&legacy, &beatoraja, name);
    }
}

/// G1 と G3 の譜面。KEY1 に地雷 1000（ダメージ 10）と、通常ノート 3000。
/// `with_mine` が false のときは地雷を外した基準の譜面にする。
fn g1_chart(with_mine: bool) -> PlayableChart {
    let mut chart = chart_with_mine(TimeUs(1_000_000), 10.0);
    let mut note = chart_with_keysound().lane_notes[Lane::Key1.index()][0].clone();
    note.id = NoteId(9001);
    note.time = TimeUs(3_000_000);
    chart.lane_notes[Lane::Key1.index()].push(note);
    if !with_mine {
        chart.lane_notes[Lane::Key1.index()].retain(|note| note.kind != NoteKind::Mine);
    }
    chart.total_notes = 1;
    chart.end_time = TimeUs(3_000_000);
    chart
}

/// G1 と G3 の入力: KEY1 を 900 で Press し、2000 で Release、3000 で再 Press する。
fn g1_events() -> Vec<ReplayEvent> {
    vec![
        at_us(InputKind::Press, 900_000),
        at_us(InputKind::Release, 2_000_000),
        at_us(InputKind::Press, 3_000_000),
    ]
}

/// G1: KEY1 に地雷 1000（ダメージ 10）と通常ノート 3000。KEY1 を 900 から保持し、2000 で離して 3000 で押す。
/// 主セッション。ゲージは、地雷のダメージの分だけ減る（基準の譜面の最終ゲージに適用して比べる）。
/// BP は 1。ノートは PGREAT。
#[test]
fn g1_a_mine_held_from_900_costs_its_damage_and_one_bp() {
    let runs = run_in_three_updates(4_000_000, || {
        session_for_rule(g1_chart(true), RuleMode::Lr2, g1_events())
    });
    assert_same_in_three_updates(&runs);
    let session = &runs[0].1;
    assert_eq!(judge_counts(session), [1, 0, 0, 0, 0, 1]);
    assert_eq!(session.score.bp(), 1);

    let base = run_in_three_updates(4_000_000, || {
        session_for_rule(g1_chart(false), RuleMode::Lr2, g1_events())
    });
    assert_eq!(judge_counts(&base[0].1), [1, 0, 0, 0, 0, 0]);
    let mut expected = base[0].1.gauge.clone();
    crate::session::judgement::apply_mine_hit(&mut expected, None, RuleMode::Lr2, 10.0, None);
    assert!(
        (session.gauge.current().value - expected.current().value).abs() < 1e-6,
        "gauge {} expected {}",
        session.gauge.current().value,
        expected.current().value
    );
    assert!(session.gauge.current().value < base[0].1.gauge.current().value);
}

/// G3: G1 と同じ譜面。G-BATTLE の独立した相手が、リプレイで G1 と同じ入力を再生する。
/// 相手の BP は 1。3 通りの更新でも同じ。
#[test]
fn g3_a_battle_opponent_hit_by_a_mine_in_its_replay_has_one_bp() {
    let runs = run_in_three_updates(4_000_000, || {
        legacy_battle_host_with(
            g1_chart(true),
            Some(g1_events()),
            GaugeState::new(GaugeType::Normal, 160.0, 1),
        )
    });
    assert_same_in_three_updates(&runs);
    for (_, host) in &runs {
        let rival = host.opponent.independent.as_ref().expect("opponent");
        assert_eq!(rival.score.bp(), 1);
    }
}

/// 2 つの timeline を比べる。判定の増減と、その向き（+1 / -1）は一致しなければならない。
/// 時刻は、LR2 が 0〜1ms 後になることを許す。リプレイは、そのmsの入力がすべて
/// そろってからポーリングするため（`legacy_last_tick`）、サンプルで見える時刻が 1ms 遅れる。
/// 判定イベントの時刻そのものは入力時刻と一致する（`C11` の判定の時刻で確認）。
fn assert_same_steps(legacy: &[Step], other: &[Step], label: &str) {
    assert_eq!(legacy.len(), other.len(), "{label}: legacy {legacy:?} other {other:?}");
    for (a, b) in legacy.iter().zip(other) {
        assert_eq!((a.judged, a.gauge), (b.judged, b.gauge), "{label}: {a:?} vs {b:?}");
        assert!((0..=1).contains(&(a.ms - b.ms)), "{label}: {a:?} vs {b:?}");
    }
}

/// 時刻を外して、判定の増減と向きの順序だけを比べる。非 LR2 は、同じ入力の見逃しの判定を
/// LR2 より遅く（約 10ms）反映することがあり、その時刻は仕様の対象ではないため（C15）。
fn assert_same_order(legacy: &[Step], other: &[Step], label: &str) {
    let key = |steps: &[Step]| -> Vec<(bool, i8)> {
        steps.iter().map(|step| (step.judged, step.gauge)).collect()
    };
    assert_eq!(key(legacy), key(other), "row {label}");
}

/// G4: NORMAL。KEY1 に CN 1000〜2000。1000 で Press（PGREAT）、1899 で Release（終点は BAD）。
/// 増減は、単ノートの PGREAT の増減と BAD の増減の和に一致する。
#[test]
fn g4_a_cn_gauge_change_is_the_sum_of_a_single_pgreat_and_a_single_bad() {
    let cn = ln_chart(LongNoteMode::Cn);
    let cn_events =
        || vec![at_us(InputKind::Press, 1_000_000), at_us(InputKind::Release, 1_899_000)];
    let runs =
        run_in_three_updates(END, || session_for_rule(cn.clone(), RuleMode::Lr2, cn_events()));
    assert_same_in_three_updates(&runs);
    assert_eq!(judge_counts(&runs[0].1), [1, 0, 0, 1, 0, 0]);
    let cn_value = runs[0].1.gauge.current().value;

    // 単ノートの PGREAT（1000 で押す）と BAD（1150 で押す。RANK NORMAL の BAD 帯）。
    let single = |press_us: i64| {
        let mut chart = taps_chart(&[(Lane::Key1, 1_000_000)]);
        chart.total_notes = 1;
        let mut session =
            session_for_rule(chart, RuleMode::Lr2, vec![at_us(InputKind::Press, press_us)]);
        advance_at(&mut session, &mut TestAudio::default(), END);
        (session.gauge.current().value, judge_counts(&session))
    };
    let (pgreat_value, pgreat_counts) = single(1_000_000);
    let (bad_value, bad_counts) = single(1_150_000);
    assert_eq!(pgreat_counts, [1, 0, 0, 0, 0, 0]);
    assert_eq!(bad_counts, [0, 0, 0, 1, 0, 0]);
    let start = 50.0_f32;
    let expected = start + (pgreat_value - start) + (bad_value - start);
    assert!(
        (cn_value - expected).abs() < 1e-4,
        "CN gauge {cn_value} expected {expected} (pgreat {pgreat_value}, bad {bad_value})"
    );
}

/// S5-1 の入力: HCN 1000〜2000。1000 で Press、1300.001 で Release、1300.999 で Press、2000 で Release。
fn s5_events(release_us: i64, press_us: i64) -> Vec<ReplayEvent> {
    vec![
        at_us(InputKind::Press, 1_000_000),
        at_us(InputKind::Release, release_us),
        at_us(InputKind::Press, press_us),
        at_us(InputKind::Release, 2_000_000),
    ]
}

/// S5-1 / S5-2: 1ms の内側で離して押し直しても、離していた区間は保持にならない。保持ゲージの
/// 回復・ダメージの回数と時刻は LR2oraja と一致し、離さない場合とは違う。3 通りの更新でも同じ。
fn assert_s5_release_and_press_again(
    release_us: i64,
    press_us: i64,
    recoveries_after_release: Vec<i64>,
    label: &str,
) {
    let chart = ln_chart(LongNoteMode::Hcn);
    let events = || s5_events(release_us, press_us);
    let runs =
        run_in_three_updates(END, || session_for_rule(chart.clone(), RuleMode::Lr2, events()));
    assert_same_in_three_updates(&runs);
    let legacy = timeline(session_for_rule(chart.clone(), RuleMode::Lr2, events()), 2_500);
    let oraja = timeline(session_for_rule(chart.clone(), RuleMode::Lr2Oraja, events()), 2_500);
    assert_same_steps(&legacy, &oraja, label);
    // The time released is not a hold: the recoveries after the release come later than those
    // of a note held throughout (1402, 1602 and 1802), by the time it was released.
    let recoveries = |steps: &[Step]| -> Vec<i64> {
        steps.iter().filter(|s| s.gauge > 0 && !s.judged && s.ms > 1_300).map(|s| s.ms).collect()
    };
    assert_eq!(recoveries(&legacy), recoveries_after_release, "{label}: {legacy:?}");
    assert_ne!(recoveries(&legacy), vec![1_402, 1_602, 1_802], "{label}: {legacy:?}");
}

#[test]
fn s5_1_a_release_and_press_inside_one_poll_is_not_a_hold() {
    assert_s5_release_and_press_again(1_300_001, 1_300_999, vec![1_403, 1_603, 1_803], "S5-1");
}

/// S5-2: 離しと押し直しが 2 つのポーリングに分かれる。
#[test]
fn s5_2_a_release_and_press_in_two_polls_is_not_a_hold() {
    assert_s5_release_and_press_again(1_300_001, 1_301_999, vec![1_405, 1_605, 1_805], "S5-2");
}

/// S5-3: S5-1 を G-BATTLE の相手のリプレイで行う。相手の保持ゲージの値の列が主セッションと同じ。
#[test]
fn s5_3_a_battle_opponent_integrates_the_release_like_the_main_session() {
    let chart = ln_chart(LongNoteMode::Hcn);
    let gauge = || {
        let mut gauge = GaugeState::new(GaugeType::Normal, 160.0, 1_000);
        gauge.set_initial_value(50.0);
        gauge
    };
    let events = || s5_events(1_300_001, 1_300_999);
    let mut main = legacy_replay_session(chart.clone(), events());
    main.gauge = gauge();
    let mut host = legacy_battle_host_with(chart.clone(), Some(events()), gauge());
    let (mut audio_main, mut audio_host) = (TestAudio::default(), TestAudio::default());
    let (mut main_values, mut opponent_values) = (Vec::new(), Vec::new());
    for ms in 0..=2_500 {
        advance_at(&mut main, &mut audio_main, ms * 1_000 + 1);
        advance_at(&mut host, &mut audio_host, ms * 1_000 + 1);
        main_values.push(main.gauge.current().value);
        opponent_values
            .push(host.opponent.independent.as_ref().expect("opponent").gauge.current().value);
    }
    assert_eq!(opponent_values, main_values);
    let recoveries: Vec<usize> =
        (1_302..main_values.len()).filter(|&ms| main_values[ms] > main_values[ms - 1]).collect();
    assert_eq!(recoveries, vec![1_403, 1_603, 1_803]);
}

/// O2: HCNs at 1000–2000 on `hcn_lanes` and taps at `taps`, in a 7KEY chart.
fn o2_chart(hcn_lanes: &[Lane], taps: &[(Lane, i64)]) -> PlayableChart {
    let longs: Vec<_> =
        hcn_lanes.iter().map(|&lane| (lane, LongNoteMode::Hcn, 1_000_000, 2_000_000)).collect();
    long_chart(&longs, taps)
}

/// Long notes (lane, kind, start µs, end µs) and taps at `taps`, in a 7KEY chart. The long
/// notes have the ids 100 and up (start 100 + 2n, end 101 + 2n).
fn long_chart(longs: &[(Lane, LongNoteMode, i64, i64)], taps: &[(Lane, i64)]) -> PlayableChart {
    let mut chart = taps_chart(taps);
    chart.metadata.long_note_mode = longs.first().map_or(LongNoteMode::Ln, |long| long.1);
    for (index, &(lane, mode, start, end)) in longs.iter().enumerate() {
        let start_id = NoteId(100 + index as u32 * 2);
        let end_id = NoteId(101 + index as u32 * 2);
        let note = |id, kind, time| NoteEvent {
            id,
            lane,
            kind,
            tick: Default::default(),
            sub_tick: 0,
            time: TimeUs(time),
            sound: None,
            layered_sounds: Vec::new(),
            damage: None,
        };
        chart.lane_notes[lane.index()].push(note(start_id, NoteKind::LongStart, start));
        chart.lane_notes[lane.index()].push(note(end_id, NoteKind::LongEnd, end));
        chart.long_notes.push(bmz_chart::model::LongNotePair {
            lane,
            style: bmz_chart::model::LongNoteStyle::ChannelPair,
            mode: Some(mode),
            start_note_id: start_id,
            end_note_id: end_id,
            start_tick: Default::default(),
            start_sub_tick: 0,
            end_tick: Default::default(),
            end_sub_tick: 0,
            start_time: TimeUs(start),
            end_time: TimeUs(end),
            sound: None,
        });
    }
    for notes in &mut chart.lane_notes {
        notes.sort_by_key(|note| note.time);
    }
    chart.total_notes = (taps.len() + longs.len()) as u32;
    chart.end_time = TimeUs(longs.iter().map(|long| long.3).max().unwrap_or(0).max(2_000_000));
    chart
}

fn o2_gauge() -> GaugeState {
    let mut gauge = GaugeState::new(GaugeType::Normal, 160.0, 1_000);
    gauge.set_initial_value(50.0);
    gauge
}

/// A key edge: lane, kind, time in µs.
type O2Edge = (Lane, InputKind, i64);

/// What a run left: the hold-gauge events (time µs, lane, recovered), the gauge and the judgements.
#[derive(Debug, PartialEq)]
struct O2Run {
    holds: Vec<(i64, Lane, bool)>,
    /// The judgements of the main session: note id, judge, time. An opponent's are not kept.
    judgements: Vec<(u32, Judge, i64)>,
    gauge: f32,
    judges: [u32; 6],
}

/// The three ways to update to `end` µs, as in `run_in_three_updates`.
fn o2_updates(end: i64) -> [Vec<i64>; 3] {
    [
        vec![end],
        (0..end).step_by(16_667).chain([end]).collect(),
        (0..end).step_by(400).chain([end]).collect(),
    ]
}

/// A manual play of `edges`, each delivered by the first update at or after its time. Returns the
/// run and the replay the play recorded.
/// The scratch direction of each edge is in `directions` (`None` past its end).
fn o2_manual_dir(
    chart: &PlayableChart,
    edges: &[O2Edge],
    directions: &[Option<bmz_core::input::ScratchDirection>],
    updates: &[i64],
) -> (O2Run, Vec<ReplayEvent>) {
    let (mut session, _keys) = legacy_human_session_with(chart.clone(), &[]);
    session.gauge = o2_gauge();
    let mut audio = TestAudio::default();
    let mut delivered = 0;
    hold_log::take(Owner::Primary);
    let mut judgements = Vec::new();
    for &now in updates {
        let due = edges[delivered..].iter().take_while(|edge| edge.2 <= now).count();
        session.conditional.pending_inputs.extend(
            edges[delivered..delivered + due].iter().enumerate().map(|(i, &(lane, kind, time))| {
                InputEvent {
                    lane,
                    kind,
                    time: TimeUs(time),
                    source: InputSource::Human,
                    device_kind: InputDeviceKind::Keyboard,
                    scratch_direction: directions.get(delivered + i).copied().flatten(),
                }
            }),
        );
        delivered += due;
        let frame = advance_at(&mut session, &mut audio, now);
        judgements.extend(frame_judgements(&frame));
    }
    assert_eq!(delivered, edges.len());
    judgements.sort_by_key(|j| (j.2, j.0));
    let run = O2Run {
        holds: hold_log::take(Owner::Primary),
        judgements,
        gauge: session.gauge.current().value,
        judges: judge_counts(&session),
    };
    (run, session.replay_recorder.events.clone())
}

/// A replay of the recorded edges, played by the main session.
fn o2_replay(chart: &PlayableChart, events: &[ReplayEvent], updates: &[i64]) -> O2Run {
    let mut session = legacy_replay_session(chart.clone(), events.to_vec());
    session.gauge = o2_gauge();
    let mut audio = TestAudio::default();
    hold_log::take(Owner::Primary);
    let mut judgements = Vec::new();
    for &now in updates {
        let frame = advance_at(&mut session, &mut audio, now);
        judgements.extend(frame_judgements(&frame));
    }
    judgements.sort_by_key(|j| (j.2, j.0));
    O2Run {
        holds: hold_log::take(Owner::Primary),
        judgements,
        gauge: session.gauge.current().value,
        judges: judge_counts(&session),
    }
}

/// A replay of the recorded edges, played by a G-BATTLE opponent.
fn o2_opponent(chart: &PlayableChart, events: &[ReplayEvent], updates: &[i64]) -> O2Run {
    let mut host = legacy_battle_host_with(chart.clone(), Some(events.to_vec()), o2_gauge());
    let mut audio = TestAudio::default();
    hold_log::take(Owner::Opponent);
    for &now in updates {
        advance_at(&mut host, &mut audio, now);
    }
    let rival = host.opponent.independent.as_ref().expect("opponent");
    O2Run {
        holds: hold_log::take(Owner::Opponent),
        judgements: Vec::new(),
        gauge: rival.gauge.current().value,
        judges: score_counts_of(&rival.score),
    }
}

/// The judgements of one frame; their order inside a frame is not compared (the runs are
/// sorted by time and id).
fn frame_judgements(frame: &SessionFrame) -> Vec<(u32, Judge, i64)> {
    frame
        .judgements
        .iter()
        .filter_map(|event| Some((event.note_id?.0, event.judge, event.time.0)))
        .collect()
}

fn score_counts_of(score: &ScoreState) -> [u32; 6] {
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

/// Plays `edges` as a manual play, as the replay it recorded and as an opponent's replay, each
/// in the three updates. Every run leaves the same events and gauge; returns the first.
fn o2_all_runs(chart: &PlayableChart, edges: &[O2Edge]) -> O2Run {
    o2_all_runs_until(chart, edges, 3_000_000)
}

/// `o2_all_runs` with the updates ending at `end` µs.
fn o2_all_runs_until(chart: &PlayableChart, edges: &[O2Edge], end: i64) -> O2Run {
    o2_all_runs_dir(chart, edges, &[], end)
}

/// `o2_all_runs_until` with the scratch direction of each edge.
fn o2_all_runs_dir(
    chart: &PlayableChart,
    edges: &[O2Edge],
    directions: &[Option<bmz_core::input::ScratchDirection>],
    end: i64,
) -> O2Run {
    let mut first: Option<O2Run> = None;
    for updates in o2_updates(end) {
        let (manual, recorded) = o2_manual_dir(chart, edges, directions, &updates);
        let replay = o2_replay(chart, &recorded, &updates);
        let opponent = o2_opponent(chart, &recorded, &updates);
        let reference = first.get_or_insert_with(|| clone_run(&manual));
        assert_eq!(&manual, reference, "manual, {} updates", updates.len());
        assert_eq!(&replay, reference, "replay, {} updates", updates.len());
        let without_judgements = O2Run { judgements: Vec::new(), ..clone_run(reference) };
        assert_eq!(&opponent, &without_judgements, "opponent, {} updates", updates.len());
    }
    first.unwrap()
}

fn clone_run(run: &O2Run) -> O2Run {
    O2Run {
        holds: run.holds.clone(),
        judgements: run.judgements.clone(),
        gauge: run.gauge,
        judges: run.judges,
    }
}

const US: i64 = 1_000;

fn press(lane: Lane, time: i64) -> O2Edge {
    (lane, InputKind::Press, time)
}

fn release(lane: Lane, time: i64) -> O2Edge {
    (lane, InputKind::Release, time)
}

/// The events of `lane`.
fn on_lane(run: &O2Run, lane: Lane) -> Vec<(i64, bool)> {
    run.holds.iter().filter(|hold| hold.1 == lane).map(|hold| (hold.0, hold.2)).collect()
}

/// O2-1: KEY2 releases its HCN at 1200.0 while KEY1 presses at 1200.8. The release is not
/// integrated as a hold up to 1200.8: no recovery at 1200.001, and the damages follow from 1200.0.
#[test]
fn o2_1_a_release_is_not_a_hold_up_to_another_lanes_later_edge() {
    let chart = o2_chart(&[Lane::Key2], &[(Lane::Key1, 1_200_000)]);
    let run = o2_all_runs(
        &chart,
        &[
            press(Lane::Key2, 1_000 * US),
            release(Lane::Key2, 1_200 * US),
            press(Lane::Key1, 1_200_800),
        ],
    );
    assert_eq!(on_lane(&run, Lane::Key2), vec![(1_600_001, false), (1_800_001, false)]);
    assert_eq!(run.holds.len(), 2, "{:?}", run.holds);
    // The KEY1 note is a PGREAT, the HCN head too, and the early release of the tail is a POOR.
    assert_eq!(run.judges[0], 2, "{:?}", run.judges);
}

/// O2-2: O2-1 with the lanes swapped: the HCN is on KEY1, the note on KEY2.
#[test]
fn o2_2_the_same_with_the_lanes_swapped() {
    let chart = o2_chart(&[Lane::Key1], &[(Lane::Key2, 1_200_000)]);
    let run = o2_all_runs(
        &chart,
        &[
            press(Lane::Key1, 1_000 * US),
            release(Lane::Key1, 1_200 * US),
            press(Lane::Key2, 1_200_800),
        ],
    );
    assert_eq!(on_lane(&run, Lane::Key1), vec![(1_600_001, false), (1_800_001, false)]);
    assert_eq!(run.holds.len(), 2, "{:?}", run.holds);
}

/// O2-3: the release is at 1200.5: the hold counts to 1200.001 (one recovery), and the counter's
/// 500 µs carry into the release (three damages from 1401.001).
#[test]
fn o2_3_a_release_after_the_first_tick_recovers_once_and_keeps_the_counter() {
    let chart = o2_chart(&[Lane::Key2], &[(Lane::Key1, 1_200_000)]);
    let run = o2_all_runs(
        &chart,
        &[
            press(Lane::Key2, 1_000 * US),
            release(Lane::Key2, 1_200_500),
            press(Lane::Key1, 1_200_800),
        ],
    );
    assert_eq!(
        on_lane(&run, Lane::Key2),
        vec![(1_200_001, true), (1_401_001, false), (1_601_001, false), (1_801_001, false)]
    );
}

/// O2-4: without the KEY1 edge the events are those of O2-1.
#[test]
fn o2_4_without_the_other_lanes_edge_the_events_are_those_of_o2_1() {
    let chart = o2_chart(&[Lane::Key2], &[(Lane::Key1, 1_200_000)]);
    let run =
        o2_all_runs(&chart, &[press(Lane::Key2, 1_000 * US), release(Lane::Key2, 1_200 * US)]);
    assert_eq!(run.holds, vec![(1_600_001, Lane::Key2, false), (1_800_001, Lane::Key2, false)]);
}

/// O2-5: both lanes hold an HCN. KEY1 is held to 2000 (four recoveries); KEY2 releases at 1200.0
/// and presses again at 1200.9, so its events are those of a chart with KEY2 alone.
#[test]
fn o2_5_each_lane_keeps_its_own_integrated_time() {
    let key2 = [
        press(Lane::Key2, 1_000 * US),
        release(Lane::Key2, 1_200 * US),
        press(Lane::Key2, 1_200_900),
        release(Lane::Key2, 2_000 * US),
    ];
    let both = o2_chart(&[Lane::Key1, Lane::Key2], &[]);
    let mut edges = vec![press(Lane::Key1, 1_000 * US)];
    edges.extend(key2);
    edges.push(release(Lane::Key1, 2_000 * US));
    // Edges are delivered in time order.
    edges.sort_by_key(|edge| edge.2);
    let run = o2_all_runs(&both, &edges);
    assert_eq!(
        on_lane(&run, Lane::Key1),
        vec![(1_200_001, true), (1_400_001, true), (1_600_001, true), (1_800_001, true)]
    );
    let alone = o2_all_runs(&o2_chart(&[Lane::Key2], &[]), &key2);
    assert_eq!(on_lane(&run, Lane::Key2), on_lane(&alone, Lane::Key2));
}

fn o3_edges(edges: &[O2Edge]) -> Vec<O2Edge> {
    let mut edges = edges.to_vec();
    edges.sort_by_key(|edge| edge.2);
    edges
}

/// The judgements of the long notes (ids 100 and up).
fn long_judgements(run: &O2Run) -> Vec<(u32, Judge, i64)> {
    run.judgements.iter().filter(|j| j.0 >= 100).copied().collect()
}

/// Runs `edges`, and `edges` without the ones of `other`; the events of `lane` and the
/// judgements of the long notes are the same in both. Returns the first run.
fn o3_same_without(chart: &PlayableChart, edges: &[O2Edge], lane: Lane, other: Lane) -> O2Run {
    let with = o2_all_runs(chart, &o3_edges(edges));
    let without_edges: Vec<_> = edges.iter().copied().filter(|e| e.0 != other).collect();
    let without = o2_all_runs(chart, &o3_edges(&without_edges));
    assert_eq!(on_lane(&with, lane), on_lane(&without, lane), "hold events");
    assert_eq!(long_judgements(&with), long_judgements(&without), "judgements of the long notes");
    with
}

fn hln_chart(lane: Lane, tap_lane: Lane) -> PlayableChart {
    long_chart(&[(lane, LongNoteMode::Hln, 1_000_000, 2_000_000)], &[(tap_lane, 1_200_000)])
}

/// O3-1: KEY2 releases its HLN at 1200.0 while KEY1 presses at 1200.8. The release is not a hold
/// up to 1200.8: no recovery at 1200.001.
#[test]
fn o3_1_a_hln_release_is_not_a_hold_up_to_another_lanes_later_edge() {
    let chart = hln_chart(Lane::Key2, Lane::Key1);
    let run = o3_same_without(
        &chart,
        &[
            press(Lane::Key2, 1_000 * US),
            release(Lane::Key2, 1_200 * US),
            press(Lane::Key1, 1_200_800),
        ],
        Lane::Key2,
        Lane::Key1,
    );
    assert_eq!(on_lane(&run, Lane::Key2), vec![(1_600_001, false), (1_800_001, false)]);
    assert_eq!(run.holds.len(), 2, "{:?}", run.holds);
    assert!(
        run.judgements.iter().any(|j| j.0 < 100 && j.1 == Judge::PGreat),
        "{:?}",
        run.judgements
    );
}

/// O3-2: O3-1 with the lanes swapped.
#[test]
fn o3_2_the_same_with_the_lanes_swapped() {
    let chart = hln_chart(Lane::Key1, Lane::Key2);
    let run = o3_same_without(
        &chart,
        &[
            press(Lane::Key1, 1_000 * US),
            release(Lane::Key1, 1_200 * US),
            press(Lane::Key2, 1_200_800),
        ],
        Lane::Key1,
        Lane::Key2,
    );
    assert_eq!(on_lane(&run, Lane::Key1), vec![(1_600_001, false), (1_800_001, false)]);
    assert_eq!(run.holds.len(), 2, "{:?}", run.holds);
}

/// O3-3: without the KEY1 edge the events are those of O3-1.
#[test]
fn o3_3_without_the_other_lanes_edge_the_events_are_those_of_o3_1() {
    let chart = hln_chart(Lane::Key2, Lane::Key1);
    let run =
        o2_all_runs(&chart, &[press(Lane::Key2, 1_000 * US), release(Lane::Key2, 1_200 * US)]);
    assert_eq!(run.holds, vec![(1_600_001, Lane::Key2, false), (1_800_001, Lane::Key2, false)]);
}

/// O3-4: the release is at 1200.5: one recovery at 1200.001, then three damages.
#[test]
fn o3_4_a_hln_release_after_the_first_tick_recovers_once_and_keeps_the_counter() {
    let chart = hln_chart(Lane::Key2, Lane::Key1);
    let run = o3_same_without(
        &chart,
        &[
            press(Lane::Key2, 1_000 * US),
            release(Lane::Key2, 1_200_500),
            press(Lane::Key1, 1_200_800),
        ],
        Lane::Key2,
        Lane::Key1,
    );
    assert_eq!(
        on_lane(&run, Lane::Key2),
        vec![(1_200_001, true), (1_401_001, false), (1_601_001, false), (1_801_001, false)]
    );
}

/// O3-5: KEY2 releases at 1200.2, presses again at 1200.9 and releases at 2000.
#[test]
fn o3_5_a_release_and_press_inside_one_ms_is_a_hold_whatever_other_lanes_do() {
    let chart = hln_chart(Lane::Key2, Lane::Key1);
    let run = o3_same_without(
        &chart,
        &[
            press(Lane::Key2, 1_000 * US),
            release(Lane::Key2, 1_200_200),
            press(Lane::Key2, 1_200_900),
            release(Lane::Key2, 2_000 * US),
            press(Lane::Key1, 1_200_800),
        ],
        Lane::Key2,
        Lane::Key1,
    );
    assert_eq!(
        on_lane(&run, Lane::Key2),
        vec![(1_200_001, true), (1_401_401, true), (1_601_401, true), (1_801_401, true)]
    );
}

fn hln_and_hcn_chart() -> PlayableChart {
    long_chart(
        &[
            (Lane::Key2, LongNoteMode::Hln, 1_000_000, 2_000_000),
            (Lane::Key3, LongNoteMode::Hcn, 1_000_000, 2_000_000),
        ],
        &[(Lane::Key1, 1_200_000)],
    )
}

/// O3-6: KEY2 is an HLN and KEY3 an HCN. KEY3 releases at 1200.0; KEY1 presses at 1200.8.
#[test]
fn o3_6_an_hcn_release_next_to_a_held_hln() {
    let run = o2_all_runs(
        &hln_and_hcn_chart(),
        &o3_edges(&[
            press(Lane::Key2, 1_000 * US),
            press(Lane::Key3, 1_000 * US),
            release(Lane::Key3, 1_200 * US),
            release(Lane::Key2, 2_000 * US),
            press(Lane::Key1, 1_200_800),
        ]),
    );
    assert_eq!(on_lane(&run, Lane::Key3), vec![(1_600_001, false), (1_800_001, false)]);
    assert_eq!(
        on_lane(&run, Lane::Key2),
        vec![(1_200_001, true), (1_400_001, true), (1_600_001, true), (1_800_001, true)]
    );
}

/// O3-7: O3-6 with the lanes that release swapped.
#[test]
fn o3_7_an_hln_release_next_to_a_held_hcn() {
    let run = o2_all_runs(
        &hln_and_hcn_chart(),
        &o3_edges(&[
            press(Lane::Key2, 1_000 * US),
            press(Lane::Key3, 1_000 * US),
            release(Lane::Key2, 1_200 * US),
            release(Lane::Key3, 2_000 * US),
            press(Lane::Key1, 1_200_800),
        ]),
    );
    assert_eq!(on_lane(&run, Lane::Key2), vec![(1_600_001, false), (1_800_001, false)]);
    assert_eq!(
        on_lane(&run, Lane::Key3),
        vec![(1_200_001, true), (1_400_001, true), (1_600_001, true), (1_800_001, true)]
    );
}

/// O3-8: KEY1 is an HCN and KEY2 an HLN. KEY2 releases at 1200.0; KEY1 releases at 1200.3 and
/// presses again at 1200.9. The HLN's events are those of a KEY1 that stays held.
#[test]
fn o3_8_an_hcn_release_and_press_does_not_move_an_hln_of_another_lane() {
    let chart = long_chart(
        &[
            (Lane::Key1, LongNoteMode::Hcn, 1_000_000, 2_000_000),
            (Lane::Key2, LongNoteMode::Hln, 1_000_000, 2_000_000),
        ],
        &[],
    );
    let wiggle = o2_all_runs(
        &chart,
        &o3_edges(&[
            press(Lane::Key1, 1_000 * US),
            press(Lane::Key2, 1_000 * US),
            release(Lane::Key2, 1_200 * US),
            release(Lane::Key1, 1_200_300),
            press(Lane::Key1, 1_200_900),
            release(Lane::Key1, 2_000 * US),
        ]),
    );
    let steady = o2_all_runs(
        &chart,
        &o3_edges(&[
            press(Lane::Key1, 1_000 * US),
            press(Lane::Key2, 1_000 * US),
            release(Lane::Key2, 1_200 * US),
            release(Lane::Key1, 2_000 * US),
        ]),
    );
    assert_eq!(on_lane(&wiggle, Lane::Key2), on_lane(&steady, Lane::Key2));
    assert!(on_lane(&wiggle, Lane::Key2).iter().all(|hold| !hold.1), "{:?}", wiggle.holds);
    let key2 = |run: &O2Run| -> Vec<_> {
        run.judgements.iter().filter(|j| j.0 == 102 || j.0 == 103).copied().collect()
    };
    assert_eq!(key2(&wiggle), key2(&steady));
}

/// O3-9: KEY2's HLN head is pressed at 1200.0, before the head's miss at 1200.001.
#[test]
fn o3_9_a_press_before_the_head_expires_is_not_missed_by_another_lanes_edge() {
    let chart = hln_chart(Lane::Key2, Lane::Key1);
    let run = o3_same_without(
        &chart,
        &[
            press(Lane::Key2, 1_200_000),
            release(Lane::Key2, 2_000 * US),
            press(Lane::Key1, 1_200_800),
        ],
        Lane::Key2,
        Lane::Key1,
    );
    assert!(run.judgements.iter().any(|j| j.0 == 100), "{:?}", run.judgements);
}

/// O3-10: the same with the press at 1200.5, after the miss.
#[test]
fn o3_10_a_press_after_the_head_expired_is_the_same_with_or_without_another_lanes_edge() {
    let chart = hln_chart(Lane::Key2, Lane::Key1);
    let run = o3_same_without(
        &chart,
        &[
            press(Lane::Key2, 1_200_500),
            release(Lane::Key2, 2_000 * US),
            press(Lane::Key1, 1_200_800),
        ],
        Lane::Key2,
        Lane::Key1,
    );
    assert!(
        run.judgements.iter().any(|j| j.0 == 100 && j.1 == Judge::Poor),
        "{:?}",
        run.judgements
    );
}

/// O3-11: an HLN of 1000 to 1200.5, released at 1200.2 (before its end).
#[test]
fn o3_11_an_end_is_not_settled_before_the_lanes_release() {
    let chart = long_chart(
        &[(Lane::Key2, LongNoteMode::Hln, 1_000_000, 1_200_500)],
        &[(Lane::Key1, 1_200_000)],
    );
    o3_same_without(
        &chart,
        &[
            press(Lane::Key2, 1_000 * US),
            release(Lane::Key2, 1_200_200),
            press(Lane::Key1, 1_200_800),
        ],
        Lane::Key2,
        Lane::Key1,
    );
}

/// O3-12: the same HLN, released at 1300 (after its end).
#[test]
fn o3_12_an_end_is_settled_by_the_first_poll_after_it_with_or_without_another_lanes_edge() {
    let chart = long_chart(
        &[(Lane::Key2, LongNoteMode::Hln, 1_000_000, 1_200_500)],
        &[(Lane::Key1, 1_200_000)],
    );
    o3_same_without(
        &chart,
        &[
            press(Lane::Key2, 1_000 * US),
            release(Lane::Key2, 1_300 * US),
            press(Lane::Key1, 1_200_800),
        ],
        Lane::Key2,
        Lane::Key1,
    );
}

/// O6-A2: an LN on KEY1 (2500 to 3000), a note on KEY2 (4000), an HLN on KEY3 (4000 to 5000) and
/// a note on KEY4 (6000). `total` is the loaded total: 3 when the LN replaced a mine, 4 without.
fn a2_chart(total: u32) -> PlayableChart {
    let mut chart = long_chart(
        &[
            (Lane::Key1, LongNoteMode::Ln, 2_500_000, 3_000_000),
            (Lane::Key3, LongNoteMode::Hln, 4_000_000, 5_000_000),
        ],
        &[(Lane::Key2, 4_000_000), (Lane::Key4, 6_000_000)],
    );
    chart.metadata.long_note_mode = LongNoteMode::Ln;
    chart.total_notes = total;
    chart.end_time = TimeUs(7_000_000);
    chart
}

fn a2_edges(key3: &[O2Edge]) -> Vec<O2Edge> {
    let mut edges = vec![
        press(Lane::Key1, 2_500 * US),
        release(Lane::Key1, 3_000 * US),
        press(Lane::Key2, 4_000 * US),
    ];
    edges.extend_from_slice(key3);
    edges.push(press(Lane::Key4, 6_000 * US));
    edges.sort_by_key(|edge| edge.2);
    edges
}

fn a2_pgreats(run: &O2Run) -> u32 {
    run.judges[0]
}

/// O6-A2a: the HLN is held to its end. Its judgement is the third processed note: the note after
/// it (KEY4) has no judgement, as for a note past OpenLR2's `totalnotes`. PGREAT 3, EX 6, BP 0.
#[test]
fn o6_a2a_a_held_hln_counts_as_a_processed_note() {
    let run = o2_all_runs_until(
        &a2_chart(3),
        &a2_edges(&[press(Lane::Key3, 4_000 * US), release(Lane::Key3, 5_100 * US)]),
        7_000_000,
    );
    assert_eq!(run.judges, [3, 0, 0, 0, 0, 0], "{:?}", run.judgements);
    assert!(!run.judgements.iter().any(|j| j.1 == Judge::Poor), "{:?}", run.judgements);
}

/// O6-A2b: the HLN head is not pressed: its POOR is the third processed note, and KEY4 has no
/// judgement. EX 4.
#[test]
fn o6_a2b_a_missed_hln_head_counts_as_a_processed_note() {
    let run = o2_all_runs_until(&a2_chart(3), &a2_edges(&[]), 7_000_000);
    assert_eq!(run.judges[0], 2, "{:?}", run.judgements);
    assert_eq!(run.judges[4], 1, "{:?}", run.judgements);
    assert_eq!(a2_pgreats(&run) * 2, 4);
}

/// O6-A2c: the HLN is released early: the final judgement is the third processed note.
#[test]
fn o6_a2c_an_early_released_hln_counts_as_a_processed_note() {
    let run = o2_all_runs_until(
        &a2_chart(3),
        &a2_edges(&[press(Lane::Key3, 4_000 * US), release(Lane::Key3, 4_500 * US)]),
        7_000_000,
    );
    let judged: u32 = run.judges.iter().sum();
    assert_eq!(judged, 3, "{:?} {:?}", run.judges, run.judgements);
    assert!(!run.judgements.iter().any(|j| j.2 >= 6_000_000), "{:?}", run.judgements);
}

/// O6-A2d: the chart without the replaced mine: four notes, all PGREAT; the processed count
/// is 4 (the HLN is counted once).
#[test]
fn o6_a2d_every_judgement_is_counted_once() {
    let run = o2_all_runs_until(
        &a2_chart(4),
        &a2_edges(&[press(Lane::Key3, 4_000 * US), release(Lane::Key3, 5_100 * US)]),
        7_000_000,
    );
    assert_eq!(run.judges, [4, 0, 0, 0, 0, 0], "{:?}", run.judgements);
}

#[test]
fn unjudged_scratch_press_integrates_the_missed_hln_before_changing_hold() {
    use bmz_core::input::ScratchDirection::{Down, Up};
    let chart = long_chart(&[(Lane::Scratch, LongNoteMode::Hln, 2_000_000, 4_000_000)], &[]);
    let gauge = GaugeState::new_with_property_and_rule_mode(
        GaugeType::Normal,
        19.0,
        1,
        GaugeProperty::for_rule_mode(RuleKeyMode::K7, RuleMode::Lr2, None),
        RuleMode::Lr2,
    );
    let (mut live, _keys) = legacy_human_session_with(chart.clone(), &[]);
    live.gauge = gauge.clone();
    for (direction, time) in [(Up, 2_400_800), (Down, 2_400_900)] {
        live.conditional.pending_inputs.push(InputEvent {
            lane: Lane::Scratch,
            kind: InputKind::Press,
            time: TimeUs(time),
            source: InputSource::Human,
            device_kind: InputDeviceKind::Keyboard,
            scratch_direction: Some(direction),
        });
    }
    let run = |session: &mut GameSession, owner| {
        hold_log::take(owner);
        advance_at(session, &mut TestAudio::default(), 5_000_000);
        hold_log::take(owner)
    };
    let holds = run(&mut live, Owner::Primary);
    let events = live.replay_recorder.events.clone();
    assert_eq!(events.len(), 2);
    let mut replay = legacy_replay_session(chart.clone(), events.clone());
    replay.gauge = gauge.clone();
    let mut host = legacy_battle_host_with(chart, Some(events), gauge);
    assert_eq!(run(&mut replay, Owner::Primary), holds);
    assert_eq!(run(&mut host, Owner::Opponent), holds);
    let rival = host.opponent.independent.unwrap();
    assert_eq!(holds.first(), Some(&(2_400_002, Lane::Scratch, false)));
    assert_eq!(holds.len(), 8);
    assert!(holds[1..].iter().all(|event| event.2));
    for (score, gauge) in
        [(&live.score, &live.gauge), (&replay.score, &replay.gauge), (&rival.score, &rival.gauge)]
    {
        assert_eq!(score_counts_of(score), [0, 0, 0, 0, 1, 0]);
        assert_eq!(gauge.current().value, 78.5);
        assert_eq!(
            crate::score::compute_clear_type_for_rule(RuleMode::Lr2, 1, false, score, gauge),
            bmz_core::clear::ClearType::Failed
        );
    }
}

#[test]
fn recursive_bad_activates_the_charge_end() {
    use super::legacy_progression::{play, press_on};
    for mode in [LongNoteMode::Cn, LongNoteMode::Hcn] {
        let chart =
            long_chart(&[(Lane::Key1, mode, 1_150_000, 2_000_000)], &[(Lane::Key1, 1_000_000)]);
        for (release_at, tail) in [(2_000_000, Judge::PGreat), (1_500_000, Judge::Poor)] {
            let edges = [press(Lane::Key1, 1_150_000), release(Lane::Key1, release_at)];
            let run = o2_all_runs_until(&chart, &edges, END);
            assert_eq!(
                run.judgements,
                [
                    (1, Judge::Bad, 1_150_000),
                    (100, Judge::PGreat, 1_150_000),
                    (101, tail, release_at),
                ],
                "{mode:?}"
            );
            let inputs = edges.map(|(lane, kind, time)| press_on(lane, kind, time));
            let mut live = play(chart.clone(), inputs.to_vec());
            live.gauge = o2_gauge();
            advance_at(&mut live, &mut TestAudio::default(), END);
            let events = live.replay_recorder.events;
            let mut replay = legacy_replay_session(chart.clone(), events.clone());
            replay.gauge = o2_gauge();
            let mut host = legacy_battle_host_with(chart.clone(), Some(events), o2_gauge());
            advance_at(&mut replay, &mut TestAudio::default(), END);
            advance_at(&mut host, &mut TestAudio::default(), END);
            let rival = host.opponent.independent.unwrap();
            for score in [&live.score, &replay.score, &rival.score] {
                assert_eq!(score.past_notes, 3);
                assert_eq!(
                    (score.combo, score.max_combo),
                    if tail == Judge::Poor { (0, 1) } else { (2, 2) }
                );
            }
            if mode == LongNoteMode::Hcn {
                assert!(run.holds.iter().any(|event| event.2));
                assert_eq!(run.holds.iter().any(|event| !event.2), tail == Judge::Poor);
            } else {
                assert!(run.holds.is_empty());
            }
        }
    }
}

/// O13: a scratch HLN at 2000-4000 ms in LR2, and the turntable moved Up 2000, Down pressed 2200
/// while Up is held, Up released 2400, Down released 2600. The merged key is never released at
/// 2400, but it is at 2600: the HLN ends there (kaleid.md: the hold follows every direction, and
/// an early release is the release of all of them).
fn o13_run(directions_up_first: bool) -> O2Run {
    use bmz_core::input::ScratchDirection::{Down, Up};
    let chart = long_chart(&[(Lane::Scratch, LongNoteMode::Hln, 2_000_000, 4_000_000)], &[]);
    let (first, second) = if directions_up_first { (Up, Down) } else { (Down, Up) };
    let edges = [
        press(Lane::Scratch, 2_000 * US),
        press(Lane::Scratch, 2_200 * US),
        release(Lane::Scratch, 2_400 * US),
        release(Lane::Scratch, 2_600 * US),
    ];
    let directions = [Some(first), Some(second), Some(first), Some(second)];
    o2_all_runs_dir(&chart, &edges, &directions, 5_000_000)
}

#[test]
fn o13_1_an_hln_ends_when_every_scratch_direction_is_released() {
    for up_first in [true, false] {
        let run = o13_run(up_first);
        // The head is a PGREAT at 2000; the release of the last direction at 2600 (1400 ms before
        // the end) is an early release: the long note ends as a BAD there, and the head's PGREAT
        // is not taken at the end.
        assert_eq!(
            run.judgements,
            vec![(100, Judge::PGreat, 2_000_000), (100, Judge::Bad, 2_600_000)],
            "up_first {up_first}"
        );
        // The hold is over from 2600: the gauge drains from there, it does not recover.
        let after: Vec<_> = run.holds.iter().filter(|hold| hold.0 > 2_600_000).collect();
        assert!(after.iter().all(|hold| !hold.2), "{:?}", run.holds);
    }
}

/// O13-2: the same turntable moves on the other long notes keep what they had before: the
/// merged key still holds from 2000 to 2600, the key state, the replay and the opponent follow
/// every edge, and nothing ends the hold at 2400.
#[test]
fn o13_2_the_other_long_notes_and_the_key_state_follow_every_edge() {
    use bmz_core::input::ScratchDirection::{Down, Up};
    let edges = [
        press(Lane::Scratch, 2_000 * US),
        press(Lane::Scratch, 2_200 * US),
        release(Lane::Scratch, 2_400 * US),
        release(Lane::Scratch, 2_600 * US),
    ];
    let directions = [Some(Up), Some(Down), Some(Up), Some(Down)];
    let expected = [
        // The second press re-grabs the LN (OpenLR2 overwrites the head), the release at 2600 ends it.
        (
            LongNoteMode::Ln,
            vec![
                (100, Judge::PGreat, 2_000_000),
                (100, Judge::Bad, 2_200_000),
                (100, Judge::Bad, 2_600_000),
            ],
        ),
        // A press of the other direction ends a CN / HCN (BSS), as before.
        (LongNoteMode::Cn, vec![(100, Judge::PGreat, 2_000_000), (101, Judge::Poor, 2_200_000)]),
        (LongNoteMode::Hcn, vec![(100, Judge::PGreat, 2_000_000), (101, Judge::Poor, 2_200_000)]),
    ];
    for (mode, judgements) in expected {
        let chart = long_chart(&[(Lane::Scratch, mode, 2_000_000, 4_000_000)], &[]);
        let run = o2_all_runs_dir(&chart, &edges, &directions, 5_000_000);
        assert_eq!(run.judgements, judgements, "{mode:?}");
        if mode == LongNoteMode::Hcn {
            // The hold gauge follows the merged key: recovery until 2600, only drains after.
            assert!(run.holds.iter().filter(|hold| hold.0 <= 2_600_000).all(|hold| hold.2));
            assert!(run.holds.iter().filter(|hold| hold.0 > 2_600_000).all(|hold| !hold.2));
        }
    }
    // Every edge is recorded, with its direction, and the key is up at the end.
    let chart = long_chart(&[(Lane::Scratch, LongNoteMode::Hln, 2_000_000, 4_000_000)], &[]);
    let (_run, recorded) = o2_manual_dir(&chart, &edges, &directions, &[5_000_000]);
    let recorded: Vec<_> =
        recorded.iter().map(|event| (event.kind, event.scratch_direction)).collect();
    assert_eq!(
        recorded,
        vec![
            (InputKind::Press, Some(Up)),
            (InputKind::Press, Some(Down)),
            (InputKind::Release, Some(Up)),
            (InputKind::Release, Some(Down)),
        ]
    );
}
