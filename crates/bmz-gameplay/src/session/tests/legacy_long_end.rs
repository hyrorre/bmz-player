//! LR2 判定の CN / HCN の終点の窓（段階4）の受け入れテスト。
//! `docs/legacy-judge.md` の「C: CN / HCN / HLN」のうち C1、C2 と、その周辺。
use bmz_core::lane::Lane;
use bmz_core::replay::ReplayEvent;
use bmz_core::time::TimeUs;

use super::legacy::{
    advance_at, judge_counts, legacy_ln_chart, legacy_replay_session, legacy_session, replay_event,
    taps_chart,
};
use super::*;

/// KEY1 に CN 1000〜2000。
fn cn_chart() -> PlayableChart {
    let mut chart = legacy_ln_chart(Lane::Key1);
    chart.metadata.long_note_mode = LongNoteMode::Cn;
    chart.long_notes[0].mode = Some(LongNoteMode::Cn);
    chart
}

/// KEY1 を `press_us` で押し、`release_us`（なければ離さない）で離して `until_us` まで進める。
fn play(
    chart: PlayableChart,
    press_us: i64,
    release_us: Option<i64>,
    until_us: i64,
) -> GameSession {
    let mut events: Vec<ReplayEvent> = vec![ReplayEvent {
        time: TimeUs(press_us),
        ..replay_event(Lane::Key1, InputKind::Press, 0, None)
    }];
    events.extend(release_us.map(|time| ReplayEvent {
        time: TimeUs(time),
        ..replay_event(Lane::Key1, InputKind::Release, 0, None)
    }));
    let mut session = legacy_replay_session(chart, events);
    advance_at(&mut session, &mut TestAudio::default(), until_us);
    session
}

/// C1: CN、RANK NORMAL、始点 1000 を PGREAT で押して 1900 で離すと、終点も PGREAT。
#[test]
fn c1_a_cn_released_at_the_good_edge_is_a_pgreat() {
    let session = play(cn_chart(), 1_000_000, Some(1_900_000), 2_500_000);
    assert_eq!(judge_counts(&session), [2, 0, 0, 0, 0, 0]);
}

/// C2: 同じ CN を 1899 で離すと終点は BAD。その場で確定し、早離しの保留は残らない。
/// （1899 の入力は、1900.0 の更新が処理する 1899 のポーリングで確定する。）
#[test]
fn c2_a_cn_released_just_before_the_good_edge_is_a_bad_on_the_spot() {
    let session = play(cn_chart(), 1_000_000, Some(1_899_000), 1_900_000);
    assert_eq!(judge_counts(&session), [1, 0, 0, 1, 0, 0]);
    let lane = &session.judge.core.lanes[Lane::Key1.index()];
    assert!(lane.active_long.is_none(), "the release was not confirmed");
}

/// 終点の窓の境界。窓の中は PGREAT、窓の外 200ms までは BAD、それ以外は POOR。
/// 離した時刻は整数msで比べるので、+0.999ms は結果を変えない。
#[test]
fn a_cn_end_is_judged_on_integer_milliseconds_with_the_good_width() {
    for (release_us, expected) in [
        (1_900_000, [2, 0, 0, 0, 0, 0]),
        (1_900_999, [2, 0, 0, 0, 0, 0]),
        (1_899_000, [1, 0, 0, 1, 0, 0]),
        (1_899_999, [1, 0, 0, 1, 0, 0]),
        (1_800_000, [1, 0, 0, 1, 0, 0]),
        (1_799_999, [1, 0, 0, 0, 1, 0]),
        (1_799_000, [1, 0, 0, 0, 1, 0]),
        (2_100_000, [2, 0, 0, 0, 0, 0]),
        (2_100_999, [2, 0, 0, 0, 0, 0]),
        (2_101_000, [1, 0, 0, 1, 0, 0]),
        (2_200_999, [1, 0, 0, 1, 0, 0]),
    ] {
        let session = play(cn_chart(), 1_000_000, Some(release_us), 2_600_000);
        assert_eq!(judge_counts(&session), expected, "release at {release_us} us");
    }
    // 離さないと、終点は 2200 を過ぎた 2201 のポーリングで POOR。
    let before = play(cn_chart(), 1_000_000, None, 2_201_000);
    assert_eq!(judge_counts(&before), [1, 0, 0, 0, 0, 0]);
    let after = play(cn_chart(), 1_000_000, None, 2_202_000);
    assert_eq!(judge_counts(&after), [1, 0, 0, 0, 1, 0]);
}

/// RANK ごとに終点の窓は GOOD 幅になる（VERY HARD 60、HARD 80、EASY 120。
/// 判定は 1960 / 1940 / 1880 までが PGREAT）。
#[test]
fn a_cn_end_window_follows_the_rank_good_width() {
    use bmz_chart::model::{JudgeRankKind, JudgeRankSpec};
    // #RANK 0 (VERY HARD) から 3 (EASY)。
    for (rank, edge_ms) in [(0, 1_960), (1, 1_940), (2, 1_900), (3, 1_880)] {
        for (release_ms, expected) in
            [(edge_ms, [2, 0, 0, 0, 0, 0]), (edge_ms - 1, [1, 0, 0, 1, 0, 0])]
        {
            let mut chart = cn_chart();
            chart.metadata.judge_rank = Some(rank);
            chart.metadata.judge_rank_spec =
                Some(JudgeRankSpec { value: rank, kind: JudgeRankKind::BmsRank });
            let mut session = legacy_replay_session(
                chart,
                vec![
                    replay_event(Lane::Key1, InputKind::Press, 1_000, None),
                    replay_event(Lane::Key1, InputKind::Release, release_ms, None),
                ],
            );
            advance_at(&mut session, &mut TestAudio::default(), 2_600_000);
            assert_eq!(judge_counts(&session), expected, "rank {rank}, release {release_ms}");
        }
    }
}

/// C14: 始点を押さない CN は、始点の窓を過ぎた 1101 のポーリングで始点も終点も POOR。
#[test]
fn c14_an_unpressed_cn_misses_both_ends_at_the_start_deadline() {
    let mut session = legacy_replay_session(cn_chart(), Vec::new());
    advance_at(&mut session, &mut TestAudio::default(), 1_101_000);
    assert_eq!(judge_counts(&session), [0, 0, 0, 0, 0, 0]);
    advance_at(&mut session, &mut TestAudio::default(), 1_102_000);
    assert_eq!(judge_counts(&session), [0, 0, 0, 0, 2, 0]);
}

/// 未確定の点 4: CN の始点が BAD のときの現在の動作を固定する。始点の BAD は
/// 早押し（850、窓の外側）でだけ出る。遅い側は 1101 で POOR になって消える。
/// BAD の始点でも保持を始め、終点は終点の窓で判定する（1900 で離すと PGREAT）。
#[test]
fn a_cn_pressed_in_the_bad_band_still_holds_and_judges_its_end() {
    let session = play(cn_chart(), 850_000, Some(1_900_000), 2_500_000);
    assert_eq!(judge_counts(&session), [1, 0, 0, 1, 0, 0]);
    let session = play(cn_chart(), 850_000, Some(1_899_000), 2_500_000);
    assert_eq!(judge_counts(&session), [0, 0, 0, 2, 0, 0]);
    // 遅い側は、始点の窓（1100）を過ぎると始点を押しても POOR の取りこぼし。
    let session = play(cn_chart(), 1_150_000, Some(1_900_000), 2_500_000);
    assert_eq!(judge_counts(&session), [0, 0, 0, 0, 2, 0]);
}

/// 通常 LN の早離しの猶予は始点の窓から求める（RANK NORMAL は 100ms、C13）。
#[test]
fn c13_a_normal_ln_keeps_its_margin_from_the_start_window() {
    let mut ln = legacy_ln_chart(Lane::Key1);
    ln.long_notes[0].mode = Some(LongNoteMode::Ln);
    let session = play(ln.clone(), 1_000_000, Some(1_900_000), 2_500_000);
    assert_eq!(judge_counts(&session), [1, 0, 0, 0, 0, 0]);
    let session = play(ln, 1_000_000, Some(1_899_000), 2_500_000);
    assert_eq!(judge_counts(&session), [0, 0, 0, 1, 0, 0]);
}

/// G2: 2P 表示のレーンの地雷も、ゲージを削り、LR2 では 2P 側の POOR（BP）に数える。
#[test]
fn g2_a_mine_on_a_display_only_lane_counts_as_bp_under_legacy() {
    let mut session = legacy_session(taps_chart(&[(Lane::Key1, 2_000_000)]));
    session.display_only_lane_mask[Lane::Key8.index()] = true;
    session.opponent.score = Some(ScoreState::default());
    session.opponent.gauge = Some(session.gauge.clone());
    let primary = session.gauge.current().value;
    let rival = session.opponent.gauge.as_ref().unwrap().current().value;
    let outcome = JudgeOutcome {
        mine_hits: vec![crate::judge::model::MineHitEvent {
            note_id: NoteId(100),
            lane: Lane::Key8,
            damage: 10.0,
            sound: None,
            time: TimeUs(1_000_000),
        }],
        ..JudgeOutcome::default()
    };
    apply_judge_outcome(&mut session, outcome);
    assert_eq!(session.opponent.score.as_ref().unwrap().bp(), 1);
    assert!(session.opponent.gauge.as_ref().unwrap().current().value < rival);
    assert_eq!(session.score.bp(), 0);
    assert_eq!(session.gauge.current().value, primary);
}
