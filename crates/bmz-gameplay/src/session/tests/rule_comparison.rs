//! Simultaneous scoring uses one input stream, with independent windows and gauges.

use bmz_chart::model::LongNoteMode;
use bmz_core::clear::{ClearType, GaugeType};
use bmz_core::input::InputKind::{Press, Release};
use bmz_core::key_mode::RuleKeyMode;

use super::legacy::{judge_counts, legacy_human_session_with, taps_chart};
use super::legacy_progression::{press_on, push_long_note, push_note, reflect_at};
use super::legacy_replay::{drive, replay_of};
use super::*;
use crate::gauge::GaugeProperty;
use crate::judge::window::judge_windows_for_keymode_and_rule_mode;
use crate::rule::RuleMode::{Beatoraja, Dx, Lr2};
use crate::score::compute_clear_type_for_rule;

#[path = "rule_comparison/branches.rs"]
mod branches;

fn gauge(rule: RuleMode, notes: u32) -> GaugeState {
    GaugeState::new_with_property_and_rule_mode(
        GaugeType::Hard,
        160.0,
        notes,
        GaugeProperty::SevenKeys,
        rule,
    )
}

fn normal_gauge(rule: RuleMode, notes: u32) -> GaugeState {
    GaugeState::new_with_property_and_rule_mode(
        GaugeType::Normal,
        160.0,
        notes,
        GaugeProperty::SevenKeys,
        rule,
    )
}

pub(super) fn manual(chart: Arc<PlayableChart>, rule: RuleMode) -> GameSession {
    let mut session = session_with_autoplay_chart(chart);
    session.autoplay = None;
    session.rule_mode = rule;
    let windows = judge_windows_for_keymode_and_rule_mode(RuleKeyMode::K7, rule);
    session.base_judge_window = windows.note;
    session.base_judge_windows = windows;
    session.judge =
        JudgeEngine::new_with_window_set(windows, rule).with_chart_index(session.chart.clone());
    session.gauge = gauge(rule, session.scored_total_notes);
    session
}

pub(super) fn compare(primary: &mut GameSession, rule: RuleMode) {
    let mut other = manual(primary.chart.clone(), rule);
    other.replay_player = primary.replay_player.as_ref().map(|_| ReplayPlayer::default());
    primary.comparisons.push(RuleComparison::new(other));
}

fn with_lr2(chart: &PlayableChart) -> GameSession {
    let mut session = manual(Arc::new(chart.clone()), Beatoraja);
    compare(&mut session, Lr2);
    session
}

fn replay_with_lr2(chart: &PlayableChart, live: &GameSession) -> GameSession {
    let mut replay = manual(Arc::new(chart.clone()), Beatoraja);
    replay.replay_player = Some(ReplayPlayer {
        late_batch_starts: live.replay_recorder.late_batch_starts.clone(),
        input_grace: live.replay_recorder.input_grace.clone(),
        ..ReplayPlayer::new(live.replay_recorder.events.clone())
    });
    compare(&mut replay, Lr2);
    replay
}

#[test]
fn a_fatal_mine_stops_the_comparison_before_lr2_would_poll_it() {
    let mut chart = taps_chart(&[(Lane::Key1, 2_000_000)]);
    push_note(&mut chart, Lane::Key1, NoteKind::Mine, 1_005_000, 2, Some(100.0));
    for updates in [&[900_000, 1_010_000][..], &[900_000, 1_005_000, 1_010_000]] {
        let mut live = with_lr2(&chart);
        live.conditional.pending_inputs.push(press_on(Lane::Key1, Press, 900_000));
        drive(&mut live, updates);
        let mut replay = replay_with_lr2(&chart, &live);
        drive(&mut replay, &[1_010_000]);
        for session in [&live, &replay] {
            assert_eq!(session.state, PlayState::Failed);
            assert_eq!(session.gauge.current().death_point.unwrap().time, TimeUs(1_005_000));
            let other = &session.comparisons[0];
            assert!(other.interrupted);
            assert_eq!(other.session.gauge.current().value, 100.0);
            assert_eq!(other.session.score.bp(), 0);
        }
    }
}

#[test]
fn a_closing_bad_delivers_its_press_but_not_the_following_mine() {
    let mut chart = taps_chart(&[(Lane::Key1, 1_140_000), (Lane::Key2, 2_000_000)]);
    push_note(&mut chart, Lane::Key2, NoteKind::Mine, 1_005_000, 3, Some(5.0));
    for updates in [&[900_000, 1_010_000][..], &[900_000, 1_000_000, 1_010_000]] {
        let mut live = with_lr2(&chart);
        live.gauge.set_initial_value(1.0);
        live.conditional
            .pending_inputs
            .extend([press_on(Lane::Key2, Press, 900_000), press_on(Lane::Key1, Press, 1_000_000)]);
        drive(&mut live, updates);
        let mut replay = replay_with_lr2(&chart, &live);
        replay.gauge.set_initial_value(1.0);
        drive(&mut replay, &[1_010_000]);
        for session in [&live, &replay] {
            assert_eq!(session.state, PlayState::Failed);
            assert_eq!(judge_counts(session)[3], 1);
            let other = &session.comparisons[0];
            assert!(other.interrupted);
            assert!(other.session.lane_key_hold[Lane::Key1.index()].is_held());
            assert_eq!(other.session.conditional.processed_time, Some(TimeUs(1_000_000)));
        }
        assert_eq!(live.comparisons[0].session.gauge, replay.comparisons[0].session.gauge);
    }
}

#[test]
fn lr2_waits_for_a_release_in_the_same_millisecond_in_live_play_and_replay() {
    let mut chart = taps_chart(&[(Lane::Key1, 2_000_000)]);
    push_note(&mut chart, Lane::Key1, NoteKind::Mine, 1_000_000, 2, Some(5.0));
    let mut live = with_lr2(&chart);
    live.conditional.pending_inputs.push(press_on(Lane::Key1, Press, 900_000));
    drive(&mut live, &[900_000, 1_001_000]);
    live.conditional.pending_inputs.push(press_on(Lane::Key1, Release, 1_001_500));
    drive(&mut live, &[1_001_500, 1_200_000]);
    assert_eq!(live.replay_recorder.events[1].applied_after, None);
    assert_eq!(live.comparisons[0].session.gauge.current().value, 100.0);
    for updates in [&[1_200_000][..], &[900_000, 1_001_000, 1_001_500, 1_200_000]] {
        let mut replay = replay_with_lr2(&chart, &live);
        drive(&mut replay, updates);
        assert_eq!(live.gauge, replay.gauge);
        assert_eq!(live.comparisons[0].session.gauge, replay.comparisons[0].session.gauge);
    }
}

#[test]
fn a_live_stop_flushes_the_partial_lr2_poll() {
    let chart = taps_chart(&[(Lane::Key1, 1_000_000), (Lane::Key2, 2_000_000)]);
    let mut live = with_lr2(&chart);
    live.conditional.pending_inputs.push(press_on(Lane::Key1, Press, 1_000_000));
    drive(&mut live, &[1_000_000]);
    assert_eq!(live.comparisons[0].inputs.len(), 1);
    assert!(live.request_manual_stop());
    drive(&mut live, &[1_000_500]);
    let other = &live.comparisons[0];
    assert_eq!(other.session.score.past_notes, 1);
    assert!(other.interrupted && other.inputs.is_empty());
}

#[test]
fn delivered_input_can_settle_a_comparison_before_the_negative_offset_allowance() {
    let chart = taps_chart(&[(Lane::Key1, 1_000_000)]);
    for updates in [&[1_251_100, 1_254_500][..], &[1_254_500]] {
        let mut live = manual(Arc::new(chart.clone()), Lr2);
        live.offsets.input_offset_us = -50_000;
        compare(&mut live, Dx);
        drive(&mut live, &[1_250_000]);
        live.conditional.pending_inputs.push(press_on(Lane::Key2, Press, 1_201_100));
        drive(&mut live, updates);
        assert_eq!(live.state, PlayState::Failed);
        assert_eq!(live.scoring_closed_at, Some(TimeUs(1_201_000)));
        let other = &live.comparisons[0];
        assert_eq!(other.session.conditional.processed_time, Some(TimeUs(1_201_100)));
        assert_eq!(other.session.score.past_notes, 1);
        assert!(!other.interrupted);
    }
}

#[test]
fn finishing_after_a_missed_cn_skips_the_empty_remainder() {
    use crate::session::legacy_poll::LEGACY_POLL_COUNT;

    let run = |end, potion| {
        let mut chart = taps_chart(&[]);
        push_long_note(&mut chart, Lane::Key1, LongNoteMode::Cn, 1_000_000, end, 1);
        if potion {
            push_note(&mut chart, Lane::Key2, NoteKind::Potion, 500_000, 3, Some(10.0));
            chart.metadata.kaleid.effective.potion = true;
        }
        chart.total_notes = 1;
        chart.end_time = TimeUs(end);
        let mut primary = with_lr2(&chart);
        let normal = |rule| normal_gauge(rule, 2);
        primary.gauge = normal(Beatoraja);
        primary.comparisons[0].session.gauge = normal(Lr2);
        drive(&mut primary, &[1_300_000]);
        assert!(primary.judge.is_exhausted(&primary.chart));
        let other = &primary.comparisons[0].session;
        assert!(other.judge.is_exhausted(&other.chart));
        assert_eq!(other.score.past_notes, 2);
        assert!(primary.request_finish());
        LEGACY_POLL_COUNT.set(0);
        drive(&mut primary, &[1_301_000]);
        assert_eq!(primary.comparisons[0].session.state, PlayState::Finished);
        LEGACY_POLL_COUNT.get()
    };
    for potion in [false, true] {
        assert_eq!(run(3_000_000, potion), run(180_000_000, potion));
    }
}

#[test]
fn a_reflection_can_leave_the_last_note_unreachable_only_on_the_comparison() {
    let mut taps = Vec::new();
    let mut keys = Vec::new();
    for i in 1..=32 {
        let at = i * 200_000;
        taps.push((Lane::Key7, at));
        keys.push(press_on(Lane::Key7, Press, at));
        keys.push(press_on(Lane::Key7, Release, at + 50_000));
    }
    taps.push((Lane::Key1, 8_000_000));
    let mut chart = taps_chart(&taps);
    // LR2 misses at +201 ms. The conventional window is still open at +205 ms.
    reflect_at(&mut chart, 8_205_000);
    let mut primary = manual(Arc::new(chart), Lr2);
    let mut solo = manual(primary.chart.clone(), Beatoraja);
    solo.conditional.pending_inputs.extend(keys.iter().copied());
    primary.conditional.pending_inputs.extend(keys);
    compare(&mut primary, Beatoraja);
    let updates = [8_201_000, 8_210_000, 13_500_000];
    drive(&mut solo, &updates);
    drive(&mut primary, &updates);
    assert_eq!(solo.state, PlayState::Failed);
    assert_eq!(primary.state, PlayState::Finished);
    let other = &primary.comparisons[0].session;
    assert_eq!(other.score.past_notes, 32);
    assert_eq!(other.state, solo.state);
    assert_eq!(other.gauge.current().value, solo.gauge.current().value);
    assert_eq!(
        compute_clear_type_for_rule(
            other.rule_mode,
            other.scored_total_notes,
            other.state == PlayState::Failed,
            &other.score,
            &other.gauge,
        ),
        ClearType::Failed,
    );
}

#[test]
fn lr2_records_simultaneous_presses_in_the_order_seen_by_the_comparison() {
    let chart =
        taps_chart(&[(Lane::Key3, 500_000), (Lane::Key2, 1_000_000), (Lane::Key1, 1_140_000)]);
    let (mut live, backend) = legacy_human_session_with(
        chart.clone(),
        &[("Z", Lane::Key1, None), ("X", Lane::Key2, None), ("C", Lane::Key3, None)],
    );
    let setup = |session: &mut GameSession| {
        session.gauge = normal_gauge(Lr2, chart.total_notes);
        compare(session, Beatoraja);
    };
    setup(&mut live);
    backend.push_key("C", Press);
    drive(&mut live, &[500_000]);
    // PGREAT then BAD. Lane order would break the combo first.
    backend.push_key("X", Press);
    backend.push_key("Z", Press);
    drive(&mut live, &[1_000_000, 2_500_000]);
    let mut replay = replay_of(&chart, &live);
    setup(&mut replay);
    drive(&mut replay, &[2_500_000]);
    assert_eq!(judge_counts(&live), judge_counts(&replay));
    assert_eq!(live.score.max_combo, replay.score.max_combo);
    let a = &live.comparisons[0].session;
    let b = &replay.comparisons[0].session;
    assert_eq!(a.score.max_combo, 2);
    assert_eq!(judge_counts(a), judge_counts(b));
    assert_eq!(a.score.max_combo, b.score.max_combo);
    assert_eq!(a.gauge, b.gauge);
}

#[test]
fn ordered_comparison_applies_a_miss_before_a_later_potion_in_any_batch() {
    use super::lr2_conditional::{line, lr2_chart, slot_of_ms};

    let body = format!(
        "#TOTAL 160\n#RANK 2\n{}\n{}\n#CONDITIONAL 0.7503\n#WHEN SCORE>0\n#00113:01\n#DEFAULT\n#ENDCONDITIONAL\n#00318:{}",
        line(0, "12", &[(slot_of_ms(1000.0), "01")]),
        line(0, "F1", &[(slot_of_ms(1213.0), "0A")]),
        "01".repeat(32),
    );
    let chart = lr2_chart(&body);
    assert!(chart.metadata.conditional.is_some());
    for updates in [&[900_000, 1_210_000, 1_212_000, 1_214_000, 2_500_000][..], &[2_500_000]] {
        let mut live = manual(Arc::new(chart.clone()), Lr2);
        live.conditional.pending_inputs.push(press_on(Lane::Key1, Press, 900_000));
        compare(&mut live, Beatoraja);
        drive(&mut live, updates);
        let mut replay = replay_of(&chart, &live);
        replay.gauge = gauge(Lr2, chart.total_notes);
        compare(&mut replay, Beatoraja);
        drive(&mut replay, updates);
        assert_eq!(judge_counts(&live), judge_counts(&replay));
        for session in [&live, &replay] {
            let other = &session.comparisons[0].session;
            assert_eq!(judge_counts(other)[4], 1);
            assert_eq!(other.gauge.current().value, 100.0);
        }
    }
}

#[test]
fn finishing_lr2_keeps_the_comparison_miss_before_a_later_potion() {
    let mut chart = taps_chart(&[(Lane::Key1, 500_000), (Lane::Key2, 1_000_000)]);
    push_note(&mut chart, Lane::Key1, NoteKind::Potion, 1_300_000, 3, Some(10.0));
    chart.metadata.kaleid.effective.potion = true;
    chart.end_time = TimeUs(1_300_000);
    let run = |early| {
        let mut p = manual(Arc::new(chart.clone()), Lr2);
        compare(&mut p, Beatoraja);
        let normal = |rule| normal_gauge(rule, 2);
        p.gauge = normal(Lr2);
        p.comparisons[0].session.gauge = normal(Beatoraja);
        p.conditional.pending_inputs.push(press_on(Lane::Key1, Press, 500_000));
        drive(&mut p, &[1_201_000]);
        assert!(p.judge.is_exhausted(&p.chart));
        assert_eq!(p.comparisons[0].session.gauge.current().value, 100.0);
        assert_eq!(p.comparisons[0].session.score.past_notes, 1);
        if early {
            p.play_end.request(PlayEndRequest::Finish);
            drive(&mut p, &[1_202_000]);
            assert_eq!(p.state, PlayState::Finished);
        } else {
            drive(&mut p, &[2_000_000]);
        }
        p.comparisons.pop().unwrap().session
    };
    let natural = run(false);
    let early = run(true);
    assert_eq!(judge_counts(&early), judge_counts(&natural));
    assert_eq!(natural.gauge.current().value, 100.0);
    assert_eq!(early.gauge.current().value, natural.gauge.current().value);
}

fn lr2_with_normal_gauge(chart: &PlayableChart, player: Option<ReplayPlayer>) -> GameSession {
    let mut primary = manual(Arc::new(chart.clone()), Lr2);
    primary.gauge = normal_gauge(Lr2, chart.total_notes);
    primary.replay_player = player;
    compare(&mut primary, Beatoraja);
    primary
}

#[test]
fn a_late_bad_replays_outside_the_settled_lr2_input_stream() {
    let chart = taps_chart(&[(Lane::Key1, 1_000_000)]);
    let mut live = lr2_with_normal_gauge(&chart, None);
    drive(&mut live, &[1_201_000]);
    assert!(live.scoring_closed_at.is_some());
    assert!(live.comparisons[0].session.scoring_closed_at.is_none());
    live.conditional.pending_inputs.push(press_on(Lane::Key1, Press, 1_205_000));
    drive(&mut live, &[1_205_000, 1_300_000]);
    let recorded = &live.replay_recorder;
    assert!(recorded.events.is_empty());
    assert_eq!(recorded.post_settlement_events.len(), 1);
    for updates in [&[1_300_000][..], &[1_202_000, 1_205_000, 1_300_000]] {
        let player = ReplayPlayer {
            post_settlement_events: recorded.post_settlement_events.clone(),
            ..Default::default()
        };
        let mut replay = lr2_with_normal_gauge(&chart, Some(player));
        drive(&mut replay, updates);
        assert_eq!(judge_counts(&live), judge_counts(&replay));
        let a = &live.comparisons[0].session;
        let b = &replay.comparisons[0].session;
        assert_eq!(judge_counts(a)[3], 1);
        assert_eq!(judge_counts(a), judge_counts(b));
        assert_eq!(a.gauge, b.gauge);
    }
}

#[test]
fn fractional_input_ends_passage_before_a_potion_in_the_same_millisecond() {
    let mut chart = taps_chart(&[(Lane::Key1, 1_000_000), (Lane::Key7, 3_000_000)]);
    push_note(&mut chart, Lane::Key2, NoteKind::Potion, 1_210_700, 3, Some(10.0));
    chart.metadata.kaleid.effective.potion = true;
    for updates in [&[1_210_001, 1_300_000][..], &[1_300_000]] {
        let mut live = lr2_with_normal_gauge(&chart, None);
        live.conditional
            .pending_inputs
            .extend([press_on(Lane::Key2, Press, 900_000), press_on(Lane::Key3, Press, 1_210_001)]);
        drive(&mut live, updates);
        let player = ReplayPlayer::new(live.replay_recorder.events.clone());
        let mut replay = lr2_with_normal_gauge(&chart, Some(player));
        drive(&mut replay, &[1_300_000]);
        assert_eq!(judge_counts(&live), judge_counts(&replay));
        let a = &live.comparisons[0].session;
        let b = &replay.comparisons[0].session;
        assert_eq!(judge_counts(a), judge_counts(b));
        assert_eq!(a.gauge.current().value, 100.0);
        assert_eq!(a.gauge, b.gauge);
    }
}

#[test]
fn a_mine_at_the_first_tail_poll_boundary_does_not_disable_skipping_the_rest() {
    use crate::session::legacy_poll::LEGACY_POLL_COUNT;

    let run = |end| {
        let mut chart = taps_chart(&[(Lane::Key1, 1_000_000)]);
        push_note(&mut chart, Lane::Key1, NoteKind::Mine, 1_209_000, 2, Some(5.0));
        push_note(&mut chart, Lane::Key1, NoteKind::Mine, end, 3, Some(5.0));
        chart.end_time = TimeUs(end);
        let mut primary = with_lr2(&chart);
        primary.conditional.pending_inputs.push(press_on(Lane::Key1, Press, 1_000_000));
        drive(&mut primary, &[1_010_000]);
        assert!(primary.judge.is_exhausted(&primary.chart));
        let other = &primary.comparisons[0].session;
        assert_eq!(other.conditional.processed_time, Some(TimeUs(1_009_000)));
        assert_eq!(other.judge.core.window_set.result_settle_margin_us(), 200_000);
        assert!(primary.request_finish());
        LEGACY_POLL_COUNT.set(0);
        drive(&mut primary, &[1_011_000]);
        let other = &primary.comparisons[0].session;
        assert_eq!(other.state, PlayState::Finished);
        assert_eq!(other.gauge.current().value, 90.0);
        LEGACY_POLL_COUNT.get()
    };
    assert_eq!(run(3_000_000), run(8_000_000));
}

#[test]
fn a_closed_conventional_comparison_freezes_before_the_next_lr2_branch() {
    use super::lr2_conditional::{line, lr2_chart, slot_of_ms};
    let body = format!(
        "#RANK 2\n#DEFEXRANK 50\n{}\n#CONDITIONAL 0.7503\n#WHEN SCORE>=0\n#00118:01\n#DEFAULT\n#ENDCONDITIONAL",
        line(0, "11", &[(slot_of_ms(1000.0), "01")]),
    );
    let chart = lr2_chart(&body);
    let run = |updates: &[i64]| {
        let mut p = manual(Arc::new(chart.clone()), Lr2);
        compare(&mut p, Beatoraja);
        let hazard = |rule| {
            GaugeState::new_with_property_and_rule_mode(
                GaugeType::Hazard,
                160.0,
                1,
                GaugeProperty::SevenKeys,
                rule,
            )
        };
        p.gauge = hazard(Lr2);
        p.comparisons[0].session.gauge = hazard(Beatoraja);
        // 75 ms FAST is GOOD for LR2, BAD for beatoraja at this rank.
        p.conditional.pending_inputs.push(press_on(Lane::Key1, Press, 925_000));
        drive(&mut p, updates);
        assert_eq!(p.conditional.decisions[0].branch, 0);
        assert_eq!(p.scored_total_notes, 2);
        assert_eq!(judge_counts(&p)[2], 1);
        assert_eq!(p.state, PlayState::Playing);
        let other = p.comparisons.pop().unwrap().session;
        assert_eq!(judge_counts(&other)[3], 1);
        assert_eq!(other.state, PlayState::Failed);
        assert_eq!(other.gauge.current().death_point.unwrap().time, TimeUs(925_000));
        other
    };
    let split = run(&[1_000_000, 1_600_000]);
    let batch = run(&[1_600_000]);
    assert_eq!(split.scored_total_notes, 1);
    assert_eq!(batch.scored_total_notes, split.scored_total_notes);
    assert_eq!(batch.scoring_closed_at, split.scoring_closed_at);
}

#[test]
fn the_last_complete_lr2_comparison_poll_does_not_overflow() {
    use crate::session::legacy_poll::legacy_replay_now;

    let mut p = with_lr2(&taps_chart(&[(Lane::Key1, 1_000_000)]));
    let other = &mut p.comparisons[0].session;
    other.conditional.legacy_poll_through = true;
    let last = TimeUs(i64::MAX.div_euclid(1_000) * 1_000);
    assert_eq!(legacy_replay_now(other, last, usize::MAX), last);
}

#[test]
fn lr2_submillisecond_lane_order_cannot_hide_a_valid_conventional_press() {
    use super::lr2_conditional::lr2_chart;
    // Existing bmz-chart import test O1-1. The LR2 sort leaves the later head first.
    let chart = lr2_chart("#00102:0.001\n#00111:00000101\n");
    let lane = chart.notes_for_lane(Lane::Key1);
    assert_eq!((lane[0].time.0, lane[1].time.0), (2_001_500, 2_001_000));
    let mut primary = manual(Arc::new(chart), Lr2);
    compare(&mut primary, Beatoraja);
    // 500.250 ms FAST for the first stored head, 499.750 ms FAST for the second.
    // Only the latter is in the beatoraja 500 ms Empty Poor window.
    primary.conditional.pending_inputs.push(press_on(Lane::Key1, Press, 1_501_250));
    drive(&mut primary, &[1_506_000]);
    assert_eq!(primary.chart.notes_for_lane(Lane::Key1)[0].time, TimeUs(2_001_500));
    let other = &primary.comparisons[0].session;
    assert_eq!(other.judge.core.window_set.note.empty_poor_fast_us, 500_000);
    assert_eq!(judge_counts(other), [0, 0, 0, 0, 0, 1]);
}

#[test]
fn replay_dx_post_settlement_stroke_repolls_the_last_lr2_millisecond() {
    let chart = Arc::new(taps_chart(&[(Lane::Key1, 998_000), (Lane::Key1, 1_000_000)]));
    let make = |player: Option<ReplayPlayer>| {
        let mut p = manual(chart.clone(), Dx);
        p.replay_player = player;
        compare(&mut p, Lr2);
        let normal = |rule| normal_gauge(rule, chart.total_notes);
        p.gauge = normal(Dx);
        p.comparisons[0].session.gauge = normal(Lr2);
        p
    };
    let mut live = make(None);
    // DX missed both. LR2 polled 1199 ms and missed only the 998 ms head.
    drive(&mut live, &[1_200_500]);
    assert!(live.scoring_closed_at.is_some());
    let other = &live.comparisons[0].session;
    assert!(other.scoring_closed_at.is_none());
    assert_eq!(other.conditional.processed_time, Some(TimeUs(1_199_000)));
    assert_eq!(other.score.past_notes, 1);
    live.conditional.pending_inputs.push(press_on(Lane::Key1, Press, 1_199_500));
    drive(&mut live, &[1_202_000, 1_300_000]);
    let rec = &live.replay_recorder;
    assert_eq!(rec.post_settlement_events.len(), 1);
    for updates in [&[1_300_000][..], &[1_200_500, 1_202_000, 1_300_000]] {
        let mut replay = make(Some(ReplayPlayer {
            events: rec.events.clone(),
            post_settlement_events: rec.post_settlement_events.clone(),
            ..Default::default()
        }));
        drive(&mut replay, updates);
        assert_eq!(judge_counts(&live), judge_counts(&replay));
        let a = &live.comparisons[0].session;
        let b = &replay.comparisons[0].session;

        assert_eq!(judge_counts(a), judge_counts(b));
    }
}

#[test]
fn replay_fast_only_lr2_cn_does_not_poll_a_whole_stop_on_exit() {
    use crate::session::legacy_poll::LEGACY_POLL_COUNT;
    let run = |end| {
        let mut chart = taps_chart(&[]);
        push_long_note(&mut chart, Lane::Key1, LongNoteMode::Cn, 1_000_000, end, 1);
        chart.total_notes = 1;
        chart.end_time = TimeUs(end);
        let mut primary = with_lr2(&chart);
        let normal = |rule| normal_gauge(rule, 2);
        primary.gauge = normal(Beatoraja);
        primary.comparisons[0].session.gauge = normal(Lr2);
        // K7 default #RANK2 is 165ms FAST on beatoraja, 200ms on LR2.
        primary.conditional.pending_inputs.push(press_on(Lane::Key1, Press, 819_000));
        drive(&mut primary, &[1_300_000]);
        let other = &primary.comparisons[0].session;

        assert!(primary.judge.is_exhausted(&primary.chart));
        assert!(!other.judge.is_exhausted(&other.chart));
        assert!(primary.request_finish());
        LEGACY_POLL_COUNT.set(0);
        drive(&mut primary, &[1_301_000]);
        let other = &primary.comparisons[0].session;
        assert_eq!(other.state, PlayState::Finished);
        assert_eq!(other.score.past_notes, 2);
        LEGACY_POLL_COUNT.get()
    };
    assert_eq!(run(3_000_000), run(8_000_000));
}

#[test]
fn post_settlement_does_not_overtake_the_last_lr2_poll() {
    let mut chart = taps_chart(&[(Lane::Key1, 1_000_500)]);
    push_note(&mut chart, Lane::Key3, NoteKind::Potion, 500_000, 2, Some(10.0));
    chart.metadata.kaleid.effective.potion = true;
    let mut live = lr2_with_normal_gauge(&chart, None);
    drive(&mut live, &[500_000]);
    let bad = live.comparisons[0].session.judge.core.window_set.note.bad_slow_us;
    let last = 1_000_500 + bad;
    assert!(bad > 201_000 && last % 1000 == 500);
    live.conditional.pending_inputs.push(press_on(Lane::Key1, Press, last - 100));
    drive(&mut live, &[last - 100]);
    assert!(live.scoring_closed_at.is_some());
    assert!(live.comparisons[0].session.scoring_closed_at.is_none());
    live.conditional.pending_inputs.push(press_on(Lane::Key2, Press, last + 100));
    drive(&mut live, &[last + 100, 1_500_000]);
    let r = &live.replay_recorder;
    assert_eq!((r.events.len(), r.post_settlement_events.len()), (1, 1));
    assert_eq!(judge_counts(&live.comparisons[0].session)[3], 1);
    for times in [&[1_500_000][..], &[last + 100, 1_500_000]] {
        let player = ReplayPlayer {
            events: r.events.clone(),
            post_settlement_events: r.post_settlement_events.clone(),
            ..Default::default()
        };
        let mut replay = lr2_with_normal_gauge(&chart, Some(player));
        drive(&mut replay, times);
        assert_eq!(judge_counts(&live), judge_counts(&replay));
        let a = &live.comparisons[0].session;
        let b = &replay.comparisons[0].session;
        assert_eq!(judge_counts(a), judge_counts(b), "times={times:?} bad={bad}");
        assert_eq!(a.gauge, b.gauge);
    }
}

#[test]
fn conventional_comparison_orders_a_replacing_lr2_branch_without_mutating_the_primary() {
    use super::lr2_conditional::lr2_chart;
    let chart = lr2_chart(
        "#00102:0.001\n#CONDITIONAL 0.5\n#WHEN SCORE>=0\n#00118:00000101\n#DEFAULT\n#00118:01\n#ENDCONDITIONAL",
    );
    let mut primary = manual(Arc::new(chart), Lr2);
    compare(&mut primary, Beatoraja);
    assert!(Arc::ptr_eq(&primary.chart, &primary.comparisons[0].session.chart));
    primary.conditional.pending_inputs.push(press_on(Lane::Key6, Press, 1_501_250));
    drive(&mut primary, &[1_506_000]);
    assert_eq!(primary.conditional.decisions[0].branch, 0);
    let other = &primary.comparisons[0].session;
    let lane = |session: &GameSession| {
        session.chart.notes_for_lane(Lane::Key6).iter().map(|n| (n.id, n.time)).collect::<Vec<_>>()
    };
    let original = lane(&primary);
    assert_eq!(original.len(), 2);
    assert_eq!((original[0].1, original[1].1), (TimeUs(2_001_500), TimeUs(2_001_000)));
    assert_eq!(lane(other), [original[1], original[0]]);
    assert!(other.judge.chart_index().unwrap().matches(&other.chart));
    assert_eq!(judge_counts(other), [0, 0, 0, 0, 0, 1]);
}

#[test]
fn an_open_comparison_receives_post_settlement_input_before_its_first_poll() {
    let mut primary = with_lr2(&taps_chart(&[(Lane::Key1, 1_000_000)]));
    primary.scoring_closed_at = Some(TimeUs(0));
    let edge = press_on(Lane::Key1, Press, 200);
    primary.conditional.pending_inputs.push(edge);
    super::super::input::present_inputs_after_scoring_closed(&mut primary, TimeUs(200));
    assert!(primary.replay_recorder.events.is_empty());
    let recorded = &primary.replay_recorder.post_settlement_events;
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].applied_after, None);
    assert_eq!(primary.comparisons[0].inputs.len(), 1);
    assert_eq!(primary.comparisons[0].inputs[0].input, edge);

    primary.comparisons[0].session.scoring_closed_at = Some(TimeUs(300));
    primary.conditional.pending_inputs.push(press_on(Lane::Key1, Release, 400));
    super::super::input::present_inputs_after_scoring_closed(&mut primary, TimeUs(400));
    assert_eq!(primary.replay_recorder.post_settlement_events.len(), 1);
    assert_eq!(primary.comparisons[0].inputs.len(), 1);
}

#[test]
fn a_second_open_judge_cannot_move_a_post_settlement_lr2_repoll() {
    let chart = Arc::new(taps_chart(&[(Lane::Key1, 999_000), (Lane::Key1, 1_000_000)]));
    let make = |other, player| {
        let mut p = manual(chart.clone(), Dx);
        p.replay_player = player;
        compare(&mut p, Lr2);
        if other {
            compare(&mut p, Beatoraja);
        }
        p
    };
    let live = |other| {
        let mut p = make(other, None);
        drive(&mut p, &[1_200_500]);
        assert!(p.scoring_closed_at.is_some());
        assert!(p.comparisons.iter().all(|c| c.session.scoring_closed_at.is_none()));
        // LR2 has polled 1199, whereas beatoraja reached 1200.5. Polling
        // 1200 before this stroke would miss the first tap.
        p.conditional.pending_inputs.push(press_on(Lane::Key1, Press, 1_199_500));
        drive(&mut p, &[1_202_000, 1_300_000]);
        p
    };
    let one = live(false);
    let both = live(true);
    assert_eq!(
        judge_counts(&one.comparisons[0].session),
        judge_counts(&both.comparisons[0].session)
    );
    for recording in [&one, &both] {
        let r = &recording.replay_recorder;
        let mut replay = make(
            true,
            Some(ReplayPlayer {
                events: r.events.clone(),
                post_settlement_events: r.post_settlement_events.clone(),
                ..Default::default()
            }),
        );
        drive(&mut replay, &[1_300_000]);
        for (expected, actual) in both.comparisons.iter().zip(&replay.comparisons) {
            assert_eq!(judge_counts(&expected.session), judge_counts(&actual.session));
            assert_eq!(expected.session.gauge, actual.session.gauge);
        }
    }
}

#[test]
fn a_future_main_release_does_not_block_the_comparison_stream() {
    let chart = taps_chart(&[(Lane::Key1, 1_000_000)]);
    let mut recorder = ReplayRecorder::default();
    recorder.record(press_on(Lane::Key2, Release, 1_600_000));
    recorder.record_post_settlement(press_on(Lane::Key1, Press, 1_205_000), None);
    let player = ReplayPlayer {
        events: recorder.events,
        post_settlement_events: recorder.post_settlement_events,
        ..Default::default()
    };
    let mut p = lr2_with_normal_gauge(&chart, Some(player));
    drive(&mut p, &[1_300_000]);
    let replay = p.replay_player.as_ref().unwrap();
    assert_eq!((replay.next_index, replay.next_post_settlement_index), (0, 1));
    assert_eq!(judge_counts(&p.comparisons[0].session)[3], 1);
}

#[test]
fn finishing_an_hcn_keeps_the_gauge_crossings_between_chart_events() {
    use crate::session::legacy_poll::LEGACY_POLL_COUNT;
    let mut chart = taps_chart(&[]);
    push_long_note(&mut chart, Lane::Key1, LongNoteMode::Hcn, 1_000_000, 6_012_750, 1);
    push_note(&mut chart, Lane::Key2, NoteKind::Mine, 3_001_000, 3, Some(10.0));
    chart.total_notes = 1;
    chart.end_time = TimeUs(6_012_750);
    let run = |early, gauge| {
        let mut primary = with_lr2(&chart);
        let make = |rule, gauge| {
            GaugeState::new_with_property_and_rule_mode(
                gauge,
                400.0,
                1_000,
                GaugeProperty::SevenKeys,
                rule,
            )
        };
        // Use a full chart's damage scale so an initial missed HCN does not empty HARD.
        primary.gauge = make(Beatoraja, GaugeType::Normal);
        primary.comparisons[0].session.gauge = make(Lr2, gauge);
        primary.conditional.pending_inputs.push(press_on(Lane::Key2, Press, 950_000));
        drive(&mut primary, &[1_300_000]);
        assert!(primary.judge.is_exhausted(&primary.chart));
        assert!(primary.comparisons[0].session.lane_hcn_timer[Lane::Key1.index()].is_some());
        LEGACY_POLL_COUNT.set(0);
        if early {
            assert!(primary.request_finish());
            drive(&mut primary, &[1_301_000]);
        } else {
            drive(&mut primary, &[6_400_000]);
        }
        (primary.comparisons.pop().unwrap().session, LEGACY_POLL_COUNT.get())
    };
    for gauge in [GaugeType::Normal, GaugeType::Hard] {
        let (early, polls) = run(true, gauge);
        let (natural, all) = run(false, gauge);
        assert_eq!(judge_counts(&early), judge_counts(&natural));
        assert_eq!(early.gauge, natural.gauge);
        assert_eq!(early.gauge.current().death_point, natural.gauge.current().death_point);
        assert!(polls < all / 2, "{gauge:?} {polls} vs {all}");
    }
}

#[test]
fn two_post_settlement_lr2_scratch_repolls_keep_their_separate_boundaries() {
    use bmz_core::input::ScratchDirection;
    let chart = Arc::new(taps_chart(&[(Lane::Scratch, 999_000), (Lane::Scratch, 1_000_000)]));
    let make = |player: Option<ReplayPlayer>| {
        let mut p = manual(chart.clone(), Dx);
        p.replay_player = player;
        compare(&mut p, Lr2);
        let normal = |rule| normal_gauge(rule, 2);
        p.gauge = normal(Dx);
        p.comparisons[0].session.gauge = normal(Lr2);
        p
    };
    for (together, interleaved) in [(true, false), (false, false), (false, true)] {
        let mut live = make(None);
        drive(&mut live, &[1_200_100]);
        assert!(live.scoring_closed_at.is_some());
        let other = &live.comparisons[0].session;
        assert_eq!(other.conditional.processed_time, Some(TimeUs(1_199_000)));
        for (direction, time) in
            [(ScratchDirection::Up, 1_099_100), (ScratchDirection::Down, 1_099_500)]
        {
            let mut edge = press_on(Lane::Scratch, Press, time);
            edge.scratch_direction = Some(direction);
            live.conditional.pending_inputs.push(edge);
            if direction == ScratchDirection::Up && !together {
                if interleaved {
                    // This stroke is pending for the next millisecond on LR2.
                    live.conditional.pending_inputs.push(press_on(Lane::Key1, Press, 1_200_200));
                }
                drive(&mut live, &[1_200_300]);
            }
        }
        drive(&mut live, &[1_200_800, 1_300_000]);
        let rec = &live.replay_recorder;
        assert!(rec.events.is_empty());
        let mut post = rec.post_settlement_events.clone();
        assert_eq!(post.len(), 2 + usize::from(interleaved));
        post.sort_by_key(bmz_core::replay::ReplayEvent::delivery_time);
        let live_counts = judge_counts(&live.comparisons[0].session);
        assert_eq!(live_counts[2], if together { 1 } else { 2 });
        for times in [&[1_300_000][..], &[1_200_100, 1_200_300, 1_200_800, 1_300_000]] {
            let mut replay = make(Some(ReplayPlayer {
                post_settlement_events: post.clone(),
                ..Default::default()
            }));
            drive(&mut replay, times);
            assert_eq!(judge_counts(&live), judge_counts(&replay));
            assert_eq!(judge_counts(&replay.comparisons[0].session), live_counts);
        }
    }
}

#[test]
fn a_late_press_must_not_overtake_a_later_release_in_a_pending_lr2_poll() {
    let mut chart = taps_chart(&[(Lane::Key1, 1_000_000), (Lane::Key2, 2_000_000)]);
    push_note(&mut chart, Lane::Key1, NoteKind::Mine, 1_350_000, 3, Some(5.0));
    let mut live = with_lr2(&chart);
    drive(&mut live, &[1_000_350]);
    // Both arrive in this update. The primary has processed part of this
    // millisecond, but the LR2 comparison has not polled it yet.
    live.conditional
        .pending_inputs
        .extend([press_on(Lane::Key1, Press, 1_000_100), press_on(Lane::Key1, Release, 1_000_900)]);
    drive(&mut live, &[1_002_000, 1_400_000]);
    assert_eq!(live.replay_recorder.events[0].applied_after, Some(TimeUs(1_000_350)));
    assert_eq!(live.replay_recorder.events[1].applied_after, None);
    let mut replay = replay_with_lr2(&chart, &live);
    drive(&mut replay, &[1_400_000]);
    for game in [&live, &replay] {
        assert!(!game.scoring_held(Lane::Key1.index()));
        let other = &game.comparisons[0].session;
        assert_eq!(judge_counts(other)[0], 1);
        assert_eq!(other.gauge.current().value, 100.0, "release must precede the mine");
        assert!(!other.scoring_held(Lane::Key1.index()));
    }
}

#[test]
fn a_backdated_release_in_a_pending_lr2_poll_stays_after_the_delivered_press() {
    let chart = taps_chart(&[(Lane::Key1, 1_000_000), (Lane::Key2, 2_000_000)]);
    let mut live = with_lr2(&chart);
    live.conditional.pending_inputs.push(press_on(Lane::Key1, Press, 1_000_200));
    drive(&mut live, &[1_000_350]);
    // The driver reports a timestamp preceding the press already delivered.
    live.conditional.pending_inputs.push(press_on(Lane::Key1, Release, 1_000_100));
    drive(&mut live, &[1_002_000]);
    let mut replay = replay_with_lr2(&chart, &live);
    drive(&mut replay, &[1_002_000]);
    for game in [&live, &replay] {
        assert!(!game.scoring_held(Lane::Key1.index()));
        assert!(!game.comparisons[0].session.scoring_held(Lane::Key1.index()));
    }
}

#[test]
fn backdated_post_release_remains_after_a_pending_lr2_press_on_replay() {
    let chart = Arc::new(taps_chart(&[(Lane::Key1, 999_000), (Lane::Key1, 1_000_000)]));
    let make = |player| {
        let mut p = manual(chart.clone(), Dx);
        p.replay_player = player;
        compare(&mut p, Lr2);
        p
    };
    let mut live = make(None);
    drive(&mut live, &[1_200_100]);
    assert!(live.scoring_closed_at.is_some());
    assert_eq!(live.comparisons[0].session.conditional.processed_time, Some(TimeUs(1_199_000)));
    live.conditional.pending_inputs.push(press_on(Lane::Key1, Press, 1_200_300));
    drive(&mut live, &[1_200_500]);
    assert_eq!(live.comparisons[0].inputs.len(), 1);
    live.conditional.pending_inputs.push(press_on(Lane::Key1, Release, 1_200_200));
    drive(&mut live, &[1_200_800]);
    live.conditional.pending_inputs.push(press_on(Lane::Key2, Press, 1_200_150));
    drive(&mut live, &[1_200_900, 1_300_000]);
    let rec = &live.replay_recorder;
    assert!(rec.events.is_empty());
    let mut post = rec.post_settlement_events.clone();
    assert_eq!(post.len(), 3);
    assert!(post.is_sorted_by_key(bmz_core::replay::ReplayEvent::delivery_time));
    // store_play_result() and parse_replay() stably sort by delivery time.
    post.sort_by_key(bmz_core::replay::ReplayEvent::delivery_time);
    let mut replay =
        make(Some(ReplayPlayer { post_settlement_events: post.clone(), ..Default::default() }));
    drive(&mut replay, &[1_300_000]);
    let a = &live.comparisons[0].session;
    let b = &replay.comparisons[0].session;
    assert_eq!(judge_counts(&live), judge_counts(&replay));
    assert_eq!(judge_counts(a), judge_counts(b), "post={post:?}");
    assert_eq!(a.gauge, b.gauge);
    assert_eq!(a.scoring_held(Lane::Key1.index()), b.scoring_held(Lane::Key1.index()));
}

#[test]
fn backdated_release_cannot_jump_a_pending_press_into_the_previous_poll() {
    let mut chart = taps_chart(&[(Lane::Key1, 1_000_000), (Lane::Key2, 2_000_000)]);
    push_note(&mut chart, Lane::Key1, NoteKind::Mine, 1_350_000, 3, Some(5.0));
    let mut live = with_lr2(&chart);
    live.conditional.pending_inputs.push(press_on(Lane::Key1, Press, 1_000_200));
    drive(&mut live, &[1_000_350]);
    assert_eq!(live.comparisons[0].inputs.len(), 1);
    // Only 0.3ms older than the delivered press, but in the preceding integer ms.
    live.conditional.pending_inputs.push(press_on(Lane::Key1, Release, 999_900));
    drive(&mut live, &[1_002_000, 1_400_000]);
    let mut replay = replay_with_lr2(&chart, &live);
    drive(&mut replay, &[1_400_000]);
    for game in [&live, &replay] {
        assert!(!game.scoring_held(Lane::Key1.index()));
        let other = &game.comparisons[0].session;
        assert_eq!(judge_counts(other)[0], 1);
        assert_eq!(other.gauge.current().value, 100.0);
        assert!(!other.scoring_held(Lane::Key1.index()));
    }
}

#[test]
fn two_live_lr2_repolls_on_a_stationary_conventional_clock_stay_separate() {
    use bmz_core::input::ScratchDirection;
    let chart = taps_chart(&[
        (Lane::Scratch, 999_000),
        (Lane::Scratch, 1_000_000),
        (Lane::Key1, 1_001_100),
    ]);
    let mut live = with_lr2(&chart);
    live.offsets.input_offset_us = -5_000;
    // An on-time input leads the passive 3 ms allowance.
    live.conditional.pending_inputs.push(press_on(Lane::Key1, Press, 1_001_100));
    drive(&mut live, &[1_006_300]);
    assert_eq!(live.conditional.processed_time, Some(TimeUs(1_001_100)));
    assert_eq!(live.comparisons[0].session.conditional.processed_time, Some(TimeUs(1_000_000)));
    // Different devices can deliver two earlier strokes in separate updates.
    // The primary's clock stays at 1_001_100; LR2 repolls 1000 twice.
    for (direction, time, update) in
        [(ScratchDirection::Up, 999_100, 1_006_700), (ScratchDirection::Down, 999_500, 1_007_000)]
    {
        let mut edge = press_on(Lane::Scratch, Press, time);
        edge.scratch_direction = Some(direction);
        live.conditional.pending_inputs.push(edge);
        drive(&mut live, &[update]);
        assert_eq!(live.conditional.processed_time, Some(TimeUs(1_001_100)));
    }
    drive(&mut live, &[1_400_000]);
    assert_eq!(live.replay_recorder.events.len(), 3);
    assert_eq!(live.replay_recorder.late_batch_starts, [2]);
    assert!(live.replay_recorder.post_settlement_events.is_empty());
    let counts = judge_counts(&live.comparisons[0].session);
    assert_eq!(counts[0], 3);
    let mut replay = replay_with_lr2(&chart, &live);
    drive(&mut replay, &[1_400_000]);
    assert_eq!(judge_counts(&replay), judge_counts(&live));
    assert_eq!(judge_counts(&replay.comparisons[0].session), counts);
}

#[test]
fn finishing_lr2_stops_at_the_drain_of_an_overlapping_hln_before_a_later_potion() {
    for (first, start) in [(LongNoteMode::Hln, 1_000_000), (LongNoteMode::Hcn, 1_099_000)] {
        let mut chart = taps_chart(&[]);
        push_long_note(&mut chart, Lane::Key1, first, start, 3_000_000, 1);
        push_long_note(&mut chart, Lane::Key1, LongNoteMode::Hln, 1_100_000, 3_500_000, 3);
        push_note(&mut chart, Lane::Key2, NoteKind::Potion, 1_749_900, 5, Some(50.0));
        chart.metadata.kaleid.effective.potion = true;
        chart.metadata.kaleid.effective.hln = true;
        chart.total_notes = 2;
        chart.end_time = TimeUs(3_500_000);
        // Model the exit state directly, with the primary's taps exhausted
        // and holds left only on LR2. The branch tests cover chart replacement.
        let mut primary = taps_chart(&[(Lane::Key1, start), (Lane::Key1, 1_100_000)]);
        primary.end_time = chart.end_time;
        let run = |early| {
            let mut p = manual(Arc::new(primary.clone()), Beatoraja);
            let mut lr2 = manual(Arc::new(chart.clone()), Lr2);
            p.gauge = normal_gauge(Beatoraja, 2);
            lr2.gauge = normal_gauge(Lr2, 2);
            p.comparisons.push(RuleComparison::new(lr2));
            p.conditional.pending_inputs.push(press_on(Lane::Key2, Press, 950_000));
            drive(&mut p, &[1_350_000]);
            assert!(p.judge.is_exhausted(&p.chart));
            // Both heads were missed. The fourth drain after this point
            // must come from the second HLN, which has no lane timer.
            let other = &mut p.comparisons[0].session;
            assert!(!other.judge.is_exhausted(&other.chart));
            other.gauge = gauge(Lr2, 1_000);
            other.gauge.set_initial_value(13.0);
            if early {
                p.play_end.request(PlayEndRequest::Finish);
                drive(&mut p, &[1_351_000]);
                assert_eq!(p.state, PlayState::Finished);
            } else {
                drive(&mut p, &[2_000_000]);
            }
            p.comparisons.pop().unwrap().session
        };
        let natural = run(false);
        let early = run(true);
        assert_eq!(natural.state, PlayState::Failed);
        assert_eq!(natural.conditional.processed_time, Some(TimeUs(1_701_000)), "{first:?}");
        assert_eq!(early.state, natural.state, "{first:?}");
        assert_eq!(early.judge.potion_cursors()[Lane::Key2.index()], 0, "{first:?}");
        assert_eq!(
            early.conditional.processed_time, natural.conditional.processed_time,
            "{first:?}"
        );
        assert_eq!(early.gauge, natural.gauge, "{first:?}");
    }
}

#[test]
fn finishing_a_missed_hcn_stops_polling_unchanged_saturated_gauges() {
    use crate::session::legacy_poll::LEGACY_POLL_COUNT;
    let run = |end| {
        let mut chart = taps_chart(&[]);
        push_long_note(&mut chart, Lane::Key1, LongNoteMode::Hcn, 1_000_000, end, 1);
        chart.total_notes = 1;
        chart.end_time = TimeUs(end);
        let mut primary = with_lr2(&chart);
        let normal = |rule| normal_gauge(rule, 2);
        primary.gauge = normal(Beatoraja);
        primary.comparisons[0].session.gauge = normal(Lr2);
        drive(&mut primary, &[1_300_000]);
        assert!(primary.judge.is_exhausted(&primary.chart));
        assert!(primary.comparisons[0].session.lane_hcn_timer[Lane::Key1.index()].is_some());
        assert!(primary.request_finish());
        LEGACY_POLL_COUNT.set(0);
        drive(&mut primary, &[1_301_000]);
        let other = primary.comparisons.pop().unwrap().session;
        assert_eq!(other.state, PlayState::Finished);
        (other.gauge, LEGACY_POLL_COUNT.get())
    };
    let (first, short) = run(60_000_000);
    let (second, long) = run(600_000_000);
    assert_eq!(first, second);
    assert!(long <= short + 4, "polls to exit: 60s={short}, 600s={long}");
}

#[test]
fn saturated_comparisons_keep_the_hcn_counter_for_a_late_potion() {
    use crate::session::hcn::hold_log::{self, Owner};
    let run = |main, other, base: i64, early| {
        let mut chart = taps_chart(&[]);
        let end = base + 430_000;
        // The earlier HLN has already ended when this HCN begins.
        push_long_note(&mut chart, Lane::Key3, LongNoteMode::Hln, 500_000, 850_000, 1);
        push_long_note(&mut chart, Lane::Key1, LongNoteMode::Hcn, 1_000_000, end, 3);
        // Each side has one more drain after this recovery. Resetting the
        // signed counter while saturated would miss it.
        push_note(&mut chart, Lane::Key2, NoteKind::Potion, base + 280_500, 5, Some(40.0));
        chart.metadata.kaleid.effective.potion = true;
        chart.metadata.kaleid.effective.hln = true;
        chart.total_notes = 2;
        chart.end_time = TimeUs(end);
        let mut p = manual(Arc::new(chart), main);
        compare(&mut p, other);
        let normal = |rule| normal_gauge(rule, 3);
        p.gauge = normal(main);
        p.comparisons[0].session.gauge = normal(other);
        p.conditional.pending_inputs.push(press_on(Lane::Key2, Press, 950_000));
        drive(&mut p, &[1_300_000]);
        assert!(p.judge.is_exhausted(&p.chart));
        let _ = hold_log::take(Owner::Primary);
        if early {
            assert!(p.request_finish());
            drive(&mut p, &[1_301_000]);
        } else {
            drive(&mut p, &[end + 400_000]);
        }
        // On explicit finish only the comparison runs. Its crossings also
        // appear under Owner::Primary in the hold log.
        let ticks = hold_log::take(Owner::Primary).len();
        (p.comparisons.pop().unwrap().session, ticks)
    };
    for (main, other) in [(Beatoraja, Lr2), (Lr2, Beatoraja)] {
        let (natural, _) = run(main, other, 12_000_000, false);
        let (early, _) = run(main, other, 12_000_000, true);
        assert_eq!(judge_counts(&early), judge_counts(&natural));
        assert_eq!(early.gauge, natural.gauge);
        let value = early.gauge.current().value;
        assert!(value > 2.0 && value < 42.0, "{other:?} value={value}");
        let (short, a) = run(main, other, 60_000_000, true);
        let (long, b) = run(main, other, 600_000_000, true);
        assert_eq!(short.gauge, long.gauge);
        assert!(b <= a + 2, "{other:?} tick count 60s={a}, 600s={b}");
    }
}

#[test]
fn on_time_repress_stays_behind_the_second_late_batch_in_a_pending_poll() {
    let mut chart =
        taps_chart(&[(Lane::Key1, 1_000_000), (Lane::Key2, 1_000_000), (Lane::Key3, 2_000_000)]);
    push_note(&mut chart, Lane::Key1, NoteKind::Mine, 1_350_000, 4, Some(5.0));
    let mut live = with_lr2(&chart);
    live.offsets.input_offset_us = -5_000;
    live.conditional.pending_inputs.push(press_on(Lane::Key1, Press, 1_000_200));
    drive(&mut live, &[1_005_400]);
    live.conditional.pending_inputs.push(press_on(Lane::Key2, Press, 999_500));
    drive(&mut live, &[1_005_800]);
    assert_eq!(live.conditional.processed_time, Some(TimeUs(1_000_200)));
    assert_eq!(live.comparisons[0].inputs.len(), 1);
    // An older release has to wait for the pending Key1 press. The next
    // on-time Key1 press inherits the same LR2 repoll as this release.
    live.conditional
        .pending_inputs
        .extend([press_on(Lane::Key1, Release, 999_900), press_on(Lane::Key1, Press, 1_000_900)]);
    drive(&mut live, &[1_006_300, 1_400_000]);
    assert_eq!(live.replay_recorder.late_batch_starts, [2]);
    assert!(live.comparisons[0].session.scoring_held(Lane::Key1.index()));
    for times in [&[1_400_000][..], &[1_000_000, 1_001_000, 1_400_000]] {
        let mut replay = replay_with_lr2(&chart, &live);
        drive(&mut replay, times);
        assert_eq!(judge_counts(&replay), judge_counts(&live));
        let expected = &live.comparisons[0].session;
        let actual = &replay.comparisons[0].session;
        assert_eq!(actual.gauge.current().value, expected.gauge.current().value);
        assert!(actual.scoring_held(Lane::Key1.index()));
    }
}

#[test]
fn pending_scratch_repoll_uses_the_same_batch_boundaries_in_live_and_replay() {
    use bmz_core::input::ScratchDirection;
    let chart = taps_chart(&[
        (Lane::Scratch, 600_000),
        (Lane::Scratch, 999_000),
        (Lane::Scratch, 1_000_000),
        (Lane::Key3, 2_000_000),
    ]);
    let mut live = with_lr2(&chart);
    live.offsets.input_offset_us = -5_000;
    for (kind, direction, time, update) in [
        (Press, ScratchDirection::Up, 600_000, 606_000),
        (Release, ScratchDirection::Up, 1_000_200, 1_005_400),
        (Press, ScratchDirection::Up, 999_100, 1_005_700),
        (Press, ScratchDirection::Down, 999_500, 1_006_000),
    ] {
        let mut edge = press_on(Lane::Scratch, kind, time);
        edge.scratch_direction = Some(direction);
        live.conditional.pending_inputs.push(edge);
        drive(&mut live, &[update]);
    }
    assert_eq!(live.conditional.processed_time, Some(TimeUs(1_000_200)));
    assert_eq!(live.replay_recorder.late_batch_starts, [3]);
    assert_eq!(live.comparisons[0].inputs.len(), 3);
    drive(&mut live, &[1_400_000]);
    // Both strokes waited for the same incomplete poll. LR2 judges the
    // last scratch press in that poll, in addition to the first note.
    assert_eq!(judge_counts(&live.comparisons[0].session)[0], 2);
    let mut replay = replay_with_lr2(&chart, &live);
    drive(&mut replay, &[1_400_000]);
    assert_eq!(judge_counts(&replay), judge_counts(&live));
    assert_eq!(
        judge_counts(&replay.comparisons[0].session),
        judge_counts(&live.comparisons[0].session)
    );
}

#[test]
fn ordered_replay_keeps_late_scratch_repolls_after_a_completed_poll_separate() {
    use bmz_core::input::ScratchDirection;
    let mut chart = taps_chart(&[
        (Lane::Scratch, 600_000),
        (Lane::Scratch, 999_000),
        (Lane::Scratch, 1_000_000),
        (Lane::Key3, 2_000_000),
    ]);
    // An ordered timeline can feed several milliseconds to the comparison at once.
    chart.metadata.kaleid.effective.potion = true;
    let mut live = with_lr2(&chart);
    for (kind, direction, time, update) in [
        (Press, ScratchDirection::Up, 600_000, 601_000),
        (Release, ScratchDirection::Up, 1_000_900, 1_001_100),
        (Press, ScratchDirection::Up, 999_100, 1_001_300),
        (Press, ScratchDirection::Down, 999_500, 1_001_700),
    ] {
        let mut edge = press_on(Lane::Scratch, kind, time);
        edge.scratch_direction = Some(direction);
        live.conditional.pending_inputs.push(edge);
        drive(&mut live, &[update]);
    }
    drive(&mut live, &[1_400_000]);
    let rec = &live.replay_recorder;
    assert_eq!(rec.events[2].applied_after, Some(TimeUs(1_001_100)));
    assert_eq!(rec.events[3].applied_after, Some(TimeUs(1_001_300)));
    let counts = judge_counts(&live.comparisons[0].session);
    assert_eq!(counts[0], 3);
    for times in [&[1_001_100, 1_400_000][..], &[1_400_000]] {
        let mut replay = replay_with_lr2(&chart, &live);
        drive(&mut replay, times);
        assert_eq!(judge_counts(&replay), judge_counts(&live));
        assert_eq!(judge_counts(&replay.comparisons[0].session), counts, "{rec:?} {times:?}");
    }
}

#[test]
fn post_settlement_lr2_repolls_survive_a_frozen_clock_at_the_last_partial_tick() {
    use bmz_core::input::ScratchDirection;
    let chart = Arc::new(taps_chart(&[(Lane::Scratch, 999_000), (Lane::Scratch, 1_000_000)]));
    let make = |player: Option<ReplayPlayer>| {
        let mut p = manual(chart.clone(), Dx);
        p.replay_player = player;
        compare(&mut p, Lr2);
        let normal = |rule| normal_gauge(rule, 2);
        p.gauge = normal(Dx);
        p.comparisons[0].session.gauge = normal(Lr2);
        p
    };
    let mut live = make(None);
    live.offsets.input_offset_us = -5_000;
    // An unrelated edge has advanced the primary into the delivery allowance.
    live.conditional.pending_inputs.push(press_on(Lane::Key1, Press, 1_200_998));
    drive(&mut live, &[1_208_100]);
    assert!(live.scoring_closed_at.is_some());
    assert_eq!(live.conditional.processed_time, Some(TimeUs(1_200_998)));
    assert_eq!(live.comparisons[0].session.conditional.processed_time, Some(TimeUs(1_199_000)));
    for (direction, time, update) in [
        (ScratchDirection::Up, 1_099_100, 1_208_300),
        (ScratchDirection::Down, 1_099_500, 1_208_800),
    ] {
        let mut edge = press_on(Lane::Scratch, Press, time);
        edge.scratch_direction = Some(direction);
        live.conditional.pending_inputs.push(edge);
        drive(&mut live, &[update]);
    }
    drive(&mut live, &[1_300_000]);
    let rec = &live.replay_recorder;
    assert_eq!(rec.events.len(), 1);
    assert_eq!(rec.post_settlement_events.len(), 2);
    assert_eq!(rec.late_batch_starts, [2]);
    let live_counts = judge_counts(&live.comparisons[0].session);
    assert_eq!(live_counts[2], 2);
    let mut replay = make(Some(ReplayPlayer {
        events: rec.events.clone(),
        late_batch_starts: rec.late_batch_starts.clone(),
        input_grace: rec.input_grace.clone(),
        post_settlement_events: rec.post_settlement_events.clone(),
        ..Default::default()
    }));
    drive(&mut replay, &[1_300_000]);
    assert_eq!(judge_counts(&live), judge_counts(&replay));
    assert_eq!(judge_counts(&replay.comparisons[0].session), live_counts, "{rec:?}");
}

#[test]
fn a_dummy_hln_cannot_keep_a_saturated_hcn_polling_after_exit() {
    use crate::session::hcn::hold_log::{self, Owner};
    let run = |bar: u32| {
        // LNMODE supplies the dummy HLN's mode. Explicit CN and HCN markers
        // make the scoring chart mixed even with the player's auto LN policy.
        let chart = super::conditional::imported(&format!(
            "#LNMODE 4\n#HCNOBJ ZZ\n#CNOBJ YY\n#00019:0001\n#00012:01YY\n#00111:01\n#001J3:01\n#{bar:03}11:ZZ\n#{bar:03}J3:01"
        ));
        assert!(chart.long_notes.iter().any(|pair| {
            chart.is_dummy_long(pair)
                && pair.mode.unwrap_or(chart.metadata.long_note_mode) == LongNoteMode::Hln
        }));
        let mut p = with_lr2(&chart);
        let normal = |rule| normal_gauge(rule, 5);
        p.gauge = normal(Beatoraja);
        p.comparisons[0].session.gauge = normal(Lr2);
        drive(&mut p, &[2_300_000]);
        assert!(p.judge.is_exhausted(&p.chart));
        assert!(p.comparisons[0].session.lane_hcn_timer[Lane::Key1.index()].is_some());
        let _ = hold_log::take(Owner::Primary);
        assert!(p.request_finish());
        drive(&mut p, &[2_301_000]);
        (p.comparisons.pop().unwrap().session.gauge, hold_log::take(Owner::Primary).len())
    };
    let (a, short) = run(30);
    let (b, long) = run(300);
    assert_eq!(a, b);
    assert!(long <= short + 2, "HCN ticks: 60s={short}, 600s={long}");
}

#[test]
fn a_missed_hidden_lr2_tap_cannot_interrupt_an_already_complete_comparison() {
    // K7 layout with #00119:01 and #00221:01 inside the #IF omitted from the LR2 scan.
    let mut chart = taps_chart(&[(Lane::Key7, 2_000_000), (Lane::Key8, 4_000_000)]);
    chart.metadata.legacy_note_ms = Some(Default::default());
    assert!(!chart.layout_key_mode().active_lanes().contains(&Lane::Key8));
    let mut live = manual(Arc::new(chart), Lr2);
    compare(&mut live, Beatoraja);
    live.comparisons[0].session.scored_total_notes = 1;
    live.conditional.pending_inputs.push(press_on(Lane::Key7, Press, 2_000_000));
    drive(&mut live, &[2_500_000, 4_500_000]);
    assert_eq!(live.state, PlayState::Failed);
    let c = &live.comparisons[0];
    assert_eq!(c.session.score.ex_score(), 2);
    assert_eq!(c.session.score.past_notes, c.session.scored_total_notes);
    assert!(!c.interrupted);
}

fn rank_zero_scratch(time: i64) -> PlayableChart {
    use bmz_chart::model::{JudgeRankKind, JudgeRankSpec};
    let mut chart = taps_chart(&[(Lane::Scratch, time)]);
    chart.metadata.judge_rank_spec = Some(JudgeRankSpec { kind: JudgeRankKind::BmsRank, value: 0 });
    chart.metadata.lr2_rank = Some(0);
    chart
}

fn hit_scratch(session: &mut GameSession, at: i64) {
    for (kind, time) in [(Press, at), (Release, 1_030_000)] {
        let mut edge = press_on(Lane::Scratch, kind, time);
        edge.scratch_direction = Some(bmz_core::input::ScratchDirection::Up);
        session.conditional.pending_inputs.push(edge);
    }
}

// An otherwise valid empty POOR delivered after the last input window.
fn late_reverse_scratch(session: &mut GameSession) {
    let mut edge = press_on(Lane::Scratch, Press, 1_159_900);
    edge.scratch_direction = Some(bmz_core::input::ScratchDirection::Down);
    session.conditional.pending_inputs.push(edge);
}

#[test]
fn late_lr2_repoll_after_the_other_rule_settled_cannot_add_an_empty_poor_on_replay() {
    let chart = rank_zero_scratch(1_000_000);
    for delayed in [false, true] {
        let mut live = lr2_with_normal_gauge(&chart, None);
        hit_scratch(&mut live, 1_000_000);
        let offset = if delayed { 5_000 } else { 0 };
        if delayed {
            // An unrelated press moves the poll past the deadline while the
            // delivery allowance is still open.
            live.offsets.input_offset_us = -offset;
            live.conditional.pending_inputs.push(press_on(Lane::Key1, Press, 1_161_100));
        }
        drive(&mut live, &[1_161_100 + offset]);
        assert!(live.scoring_closed_at.is_none());
        let other = &live.comparisons[0].session;
        assert_eq!(other.judge.core.window_set.result_settle_margin_us(), 160_000);
        assert_eq!(other.scoring_closed_at.is_none(), delayed);
        late_reverse_scratch(&mut live);
        drive(&mut live, &[1_161_700 + offset, 1_300_000]);
        let rec = &live.replay_recorder;
        assert_eq!(rec.events.last().unwrap().applied_after, Some(TimeUs(1_161_000)));
        let counts = judge_counts(&live.comparisons[0].session);
        assert_eq!(rec.input_grace.len(), usize::from(delayed));
        assert_eq!(counts, [1, 0, 0, 0, 0, u32::from(delayed)]);
        for times in [&[1_161_000, 1_300_000][..], &[1_161_999, 1_300_000], &[1_300_000]] {
            let player = ReplayPlayer {
                input_grace: rec.input_grace.clone(),
                ..ReplayPlayer::new(rec.events.clone())
            };
            let mut replay = lr2_with_normal_gauge(&chart, Some(player));
            drive(&mut replay, times);
            assert_eq!(judge_counts(&replay), judge_counts(&live));
            assert_eq!(judge_counts(&replay.comparisons[0].session), counts, "{rec:?} {times:?}");
        }
    }
}

#[test]
fn late_lr2_repoll_after_a_fractional_settlement_cannot_add_empty_poor_on_replay() {
    let chart = rank_zero_scratch(1_000_000);
    let mut live = lr2_with_normal_gauge(&chart, None);
    hit_scratch(&mut live, 1_000_000);
    // A fractional edge closes the comparison 100 us past its 160 ms window.
    live.conditional.pending_inputs.push(press_on(Lane::Key1, Press, 1_160_100));
    drive(&mut live, &[1_160_100]);
    assert!(live.scoring_closed_at.is_none());
    let other = &live.comparisons[0].session;
    assert_eq!(other.conditional.processed_time, Some(TimeUs(1_160_100)));
    assert!(other.scoring_closed_at.is_some());
    late_reverse_scratch(&mut live);
    drive(&mut live, &[1_160_700, 1_300_000]);
    let rec = &live.replay_recorder;
    assert_eq!(rec.events[3].applied_after, Some(TimeUs(1_160_000)));
    assert!(rec.input_grace.is_empty());
    let counts = judge_counts(&live.comparisons[0].session);
    assert_eq!(counts, [1, 0, 0, 0, 0, 0]);
    for times in [&[1_160_999, 1_300_000][..], &[1_300_000]] {
        let mut events = rec.events.clone();
        events.sort_by_key(bmz_core::replay::ReplayEvent::delivery_time);
        let mut replay = lr2_with_normal_gauge(&chart, Some(ReplayPlayer::new(events)));
        drive(&mut replay, times);
        assert_eq!(judge_counts(&replay), judge_counts(&live));
        assert_eq!(judge_counts(&replay.comparisons[0].session), counts, "{rec:?} {times:?}");
    }
}

#[test]
fn mixed_hcn_directions_do_not_repeat_the_whole_stop_on_exit() {
    use crate::session::hcn::hold_log::{self, Owner};
    use crate::session::legacy_poll::LEGACY_POLL_COUNT;
    let run = |main, other, end, early| {
        let mut chart = taps_chart(&[]);
        push_long_note(&mut chart, Lane::Key1, LongNoteMode::Hcn, 1_000_000, end, 1);
        push_long_note(&mut chart, Lane::Key2, LongNoteMode::Hcn, 1_000_000, end, 3);
        chart.total_notes = 2;
        chart.end_time = TimeUs(end);
        let mut primary = manual(Arc::new(chart), main);
        compare(&mut primary, other);
        let normal = |rule| normal_gauge(rule, 4);
        primary.gauge = normal(main);
        primary.comparisons[0].session.gauge = normal(other);
        drive(&mut primary, &[1_300_000]);
        assert!(primary.judge.is_exhausted(&primary.chart));
        primary.conditional.pending_inputs.push(press_on(Lane::Key1, Press, 1_310_000));
        drive(&mut primary, &[1_320_000]);
        let other = &primary.comparisons[0].session;
        assert!(other.lane_hcn_timer[Lane::Key1.index()].unwrap().inclease);
        assert!(!other.lane_hcn_timer[Lane::Key2.index()].unwrap().inclease);
        let _ = hold_log::take(Owner::Primary);
        LEGACY_POLL_COUNT.set(0);
        if early {
            assert!(primary.request_finish());
            drive(&mut primary, &[1_321_000]);
        } else {
            drive(&mut primary, &[end + 400_000]);
        }
        let other = primary.comparisons.pop().unwrap().session;
        assert!(other.scoring_closed_at.is_some());
        let work = (LEGACY_POLL_COUNT.get(), hold_log::take(Owner::Primary).len());
        (other.gauge, work)
    };
    for (main, other) in [(Beatoraja, Lr2), (Lr2, Beatoraja)] {
        let (natural, _) = run(main, other, 12_030_000, false);
        let (early, _) = run(main, other, 12_030_000, true);
        assert_eq!(natural, early);
        let (short_gauge, short) = run(main, other, 60_030_000, true);
        let (long_gauge, long) = run(main, other, 600_030_000, true);
        assert_eq!(short_gauge, long_gauge);
        assert!(
            long.0 <= short.0 + 4 && long.1 <= short.1 + 4,
            "{other:?} polls and ticks to exit: 60s={short:?}, 600s={long:?}"
        );
    }
}

#[test]
fn a_split_replay_keeps_a_conventional_primary_open_during_its_recorded_input_grace() {
    let chart = rank_zero_scratch(1_000_000);
    let mut live = with_lr2(&chart);
    hit_scratch(&mut live, 1_000_000);
    live.offsets.input_offset_us = -5_000;
    live.conditional.pending_inputs.push(press_on(Lane::Key1, Press, 1_161_100));
    drive(&mut live, &[1_166_100]);
    assert!(live.scoring_closed_at.is_none());
    late_reverse_scratch(&mut live);
    drive(&mut live, &[1_166_700, 1_300_000]);
    assert_eq!(live.replay_recorder.input_grace.len(), 1);
    assert_eq!(judge_counts(&live), [1, 0, 0, 0, 0, 1]);
    for times in [&[1_300_000][..], &[1_161_000, 1_300_000]] {
        let mut replay = replay_with_lr2(&chart, &live);
        drive(&mut replay, times);
        assert_eq!(judge_counts(&replay), judge_counts(&live), "{times:?}");
        assert_eq!(
            judge_counts(&replay.comparisons[0].session),
            judge_counts(&live.comparisons[0].session)
        );
    }
}

#[test]
fn a_fractional_comparison_deadline_can_still_have_delivery_grace_after_the_lr2_poll() {
    let mut chart = rank_zero_scratch(1_000_400);
    push_note(&mut chart, Lane::Key3, NoteKind::Potion, 500_000, 2, Some(10.0));
    chart.metadata.kaleid.effective.potion = true;
    let mut live = lr2_with_normal_gauge(&chart, None);
    hit_scratch(&mut live, 1_000_400);
    live.offsets.input_offset_us = -5_000;
    live.conditional.pending_inputs.push(press_on(Lane::Key1, Press, 1_160_800));
    drive(&mut live, &[1_168_200]);
    let other = &live.comparisons[0].session;
    assert_eq!(other.conditional.processed_time, Some(TimeUs(1_160_800)));
    assert!(other.scoring_closed_at.is_none());
    assert_eq!(live.replay_recorder.previous_passive, Some(TimeUs(1_160_200)));
    late_reverse_scratch(&mut live);
    drive(&mut live, &[1_168_700, 1_300_000]);
    let rec = &live.replay_recorder;
    assert_eq!(rec.events[3].applied_after, Some(TimeUs(1_160_000)));
    let counts = judge_counts(&live.comparisons[0].session);
    assert_eq!(counts, [1, 0, 0, 0, 0, 1]);
    let player = ReplayPlayer {
        input_grace: rec.input_grace.clone(),
        ..ReplayPlayer::new(rec.events.clone())
    };
    let mut replay = lr2_with_normal_gauge(&chart, Some(player));
    drive(&mut replay, &[1_300_000]);
    assert_eq!(judge_counts(&replay.comparisons[0].session), counts, "{rec:?}");
}

#[test]
fn finishing_replay_before_grace_delivery_must_close_every_comparison() {
    let chart = rank_zero_scratch(1_000_000);
    let mut live = lr2_with_normal_gauge(&chart, None);
    hit_scratch(&mut live, 1_000_000);
    live.offsets.input_offset_us = -5_000;
    live.conditional.pending_inputs.push(press_on(Lane::Key1, Press, 1_162_000));
    drive(&mut live, &[1_167_100]);
    late_reverse_scratch(&mut live);
    drive(&mut live, &[1_167_700, 1_300_000]);
    let rec = &live.replay_recorder;
    assert!(rec.events.is_sorted_by_key(bmz_core::replay::ReplayEvent::delivery_time));
    assert_eq!(rec.input_grace.len(), 1);
    let player = ReplayPlayer {
        input_grace: rec.input_grace.clone(),
        ..ReplayPlayer::new(rec.events.clone())
    };
    let mut replay = lr2_with_normal_gauge(&chart, Some(player));
    drive(&mut replay, &[1_161_999]);
    assert!(replay.judge.is_exhausted(&replay.chart));
    assert!(replay.comparisons[0].session.scoring_closed_at.is_none());
    replay.play_end.request(PlayEndRequest::Finish);
    drive(&mut replay, &[1_162_200, 1_300_000]);
    assert_eq!(replay.state, PlayState::Finished);
    assert!(replay.scoring_closed_at.is_some());
    let c = &replay.comparisons[0];
    assert!(c.session.scoring_closed_at.is_some(), "the worker cannot publish the result");
    assert_eq!(judge_counts(&c.session), [1, 0, 0, 0, 0, 0]);
}

#[test]
fn comparisons_keep_the_index_after_a_sorted_branch_is_selected() {
    let body = "#CONDITIONAL 0.5\n#WHEN SCORE>=0\n#00151:0102\n#DEFAULT\n#00151:01000200\n#ENDCONDITIONAL\n#00218:01";
    for (chart, main, extra) in [
        (super::conditional::imported(body), Beatoraja, Lr2),
        (super::lr2_conditional::lr2_chart(body), Lr2, Beatoraja),
    ] {
        let mut primary = manual(Arc::new(chart), main);
        compare(&mut primary, extra);
        drive(&mut primary, &[1_500_000]);
        assert_eq!(primary.conditional.decisions[0].branch, 0);
        let other = &primary.comparisons[0].session;
        assert!(!other.chart.long_notes.is_empty());
        assert!(other.judge.chart_index().unwrap().matches(&other.chart), "{main:?} -> {extra:?}");
        assert!(Arc::ptr_eq(
            primary.judge.chart_index().unwrap(),
            other.judge.chart_index().unwrap()
        ));
    }
}

#[test]
fn dx_with_lr2_and_beatoraja_keeps_the_first_settled_comparison_closed() {
    let chart = rank_zero_scratch(1_000_000);
    let make = |player| {
        let mut primary = manual(Arc::new(chart.clone()), Dx);
        primary.replay_player = player;
        compare(&mut primary, Beatoraja);
        compare(&mut primary, Lr2);
        primary
    };
    let mut live = make(None);
    hit_scratch(&mut live, 1_000_000);
    drive(&mut live, &[1_161_100]);
    assert!(live.scoring_closed_at.is_none());
    assert!(live.comparisons[0].session.scoring_closed_at.is_some());
    late_reverse_scratch(&mut live);
    drive(&mut live, &[1_161_700, 1_300_000]);
    let rec = &live.replay_recorder;
    assert_eq!(rec.events[2].applied_after, Some(TimeUs(1_161_100)));
    let counts = judge_counts(&live.comparisons[0].session);
    assert_eq!(counts, [1, 0, 0, 0, 0, 0]);
    for times in [&[1_161_000, 1_300_000][..], &[1_300_000]] {
        let mut replay = make(Some(ReplayPlayer::new(rec.events.clone())));
        drive(&mut replay, times);
        assert_eq!(judge_counts(&replay), judge_counts(&live));
        assert_eq!(
            judge_counts(&replay.comparisons[1].session),
            judge_counts(&live.comparisons[1].session)
        );
        assert_eq!(judge_counts(&replay.comparisons[0].session), counts, "{rec:?} {times:?}");
    }
}

#[test]
fn a_post_settlement_graced_scratch_waiting_for_a_fractional_tick_is_still_judged() {
    let chart = taps_chart(&[(Lane::Scratch, 1_000_000)]);
    let mut live = lr2_with_normal_gauge(&chart, None);
    live.offsets.input_offset_us = -5_000;
    hit_scratch(&mut live, 1_000_000);
    drive(&mut live, &[1_209_000]);
    assert!(live.scoring_closed_at.is_some());
    let other = &live.comparisons[0].session;
    assert!(other.scoring_closed_at.is_none());
    let deadline = 1_000_000 + other.judge.core.window_set.result_settle_margin_us();
    let tick = (deadline / 1000 + 1) * 1000;
    live.conditional.pending_inputs.push(press_on(Lane::Key1, Press, tick + 100));
    drive(&mut live, &[tick + 5_100]);
    assert!(live.comparisons[0].session.scoring_closed_at.is_none());
    late_reverse_scratch(&mut live);
    drive(&mut live, &[tick + 5_700, 1_500_000]);
    let rec = &live.replay_recorder;
    assert_eq!(rec.post_settlement_events.len(), 2);
    assert_eq!(rec.post_settlement_events[1].applied_after, Some(TimeUs(tick + 100)));
    assert_eq!(rec.input_grace.len(), 1);
    let counts = judge_counts(&live.comparisons[0].session);
    assert_eq!(counts, [1, 0, 0, 0, 0, 1]);
    let make_replay = || {
        let player = ReplayPlayer {
            input_grace: rec.input_grace.clone(),
            post_settlement_events: rec.post_settlement_events.clone(),
            ..ReplayPlayer::new(rec.events.clone())
        };
        lr2_with_normal_gauge(&chart, Some(player))
    };
    for times in [&[1_211_000, 1_500_000][..], &[1_211_000, tick + 999, 1_500_000]] {
        let mut replay = make_replay();
        drive(&mut replay, times);
        assert_eq!(judge_counts(&replay), judge_counts(&live));
        assert_eq!(judge_counts(&replay.comparisons[0].session), counts, "{rec:?} {times:?}");
    }
    for split in [false, true] {
        let mut replay = make_replay();
        drive(&mut replay, &[1_100_000]);
        assert!(replay.judge.is_exhausted(&replay.chart));
        if split {
            drive(&mut replay, &[1_211_000]);
            assert!(replay.scoring_closed_at.is_some());
        }
        replay.play_end.request(PlayEndRequest::Finish);
        drive(&mut replay, &[tick + 999]);
        assert_eq!(replay.state, PlayState::Finished);
        assert_eq!(replay.replay_player.as_ref().unwrap().next_post_settlement_index, 2);
        assert_eq!(judge_counts(&replay.comparisons[0].session), counts, "split={split}");
    }
}

#[test]
fn increasing_the_negative_offset_cannot_reopen_a_closed_comparison_on_replay() {
    let chart = rank_zero_scratch(1_000_000);
    for (initial, first_update) in [(0, 1_161_100), (-5_000, 1_169_100)] {
        let mut live = lr2_with_normal_gauge(&chart, None);
        live.offsets.input_offset_us = initial;
        hit_scratch(&mut live, 1_000_000);
        drive(&mut live, &[first_update]);
        assert!(live.scoring_closed_at.is_none());
        assert!(live.comparisons[0].session.scoring_closed_at.is_some());
        live.offsets.input_offset_us = -20_000;
        drive(&mut live, &[1_178_000]);
        late_reverse_scratch(&mut live);
        drive(&mut live, &[1_180_000, 1_300_000]);
        let rec = &live.replay_recorder;
        assert_eq!(rec.events.last().unwrap().applied_after, Some(TimeUs(1_161_000)));
        let counts = judge_counts(&live.comparisons[0].session);
        assert_eq!(counts, [1, 0, 0, 0, 0, 0]);
        for times in [&[1_300_000][..], &[1_161_999, 1_300_000]] {
            let player = ReplayPlayer {
                input_grace: rec.input_grace.clone(),
                ..ReplayPlayer::new(rec.events.clone())
            };
            let mut replay = lr2_with_normal_gauge(&chart, Some(player));
            drive(&mut replay, times);
            assert_eq!(judge_counts(&replay), judge_counts(&live));
            assert_eq!(judge_counts(&replay.comparisons[0].session), counts, "{rec:?} {times:?}");
        }
    }
}

#[test]
fn finishing_across_a_saturated_stop_uses_the_last_representable_lr2_poll() {
    let last_poll = i64::MAX / 1_000 * 1_000;
    for (at, expected) in [(last_poll - 1, 95.0), (i64::MAX, 100.0)] {
        let mut chart = taps_chart(&[(Lane::Key1, 1_000_000)]);
        push_note(&mut chart, Lane::Key1, NoteKind::Mine, at, 2, Some(5.0));
        chart.end_time = TimeUs(at);
        let mut p = with_lr2(&chart);
        p.conditional.pending_inputs.push(press_on(Lane::Key1, Press, 1_000_000));
        drive(&mut p, &[1_010_000]);
        assert!(p.request_finish());
        drive(&mut p, &[1_011_000]);
        let other = &p.comparisons[0].session;
        assert!(other.scoring_closed_at.is_some());
        assert_eq!(other.gauge.current().value, expected);
    }
}

#[test]
fn lr2_hold_death_still_delivers_the_closing_integer_poll_to_the_comparison() {
    let mut chart = taps_chart(&[(Lane::Key2, 3_000_000)]);
    push_long_note(&mut chart, Lane::Key1, LongNoteMode::Hcn, 1_000_000, 2_000_000, 2);
    push_note(&mut chart, Lane::Key2, NoteKind::Mine, 1_301_500, 4, Some(5.0));
    chart.total_notes = 2;
    let mut primary = manual(Arc::new(chart), Lr2);
    compare(&mut primary, Beatoraja);
    primary.gauge = gauge(Lr2, 1_000);
    primary.comparisons[0].session.gauge = gauge(Beatoraja, 1_000);
    primary.conditional.pending_inputs.push(press_on(Lane::Key2, Press, 900_000));
    drive(&mut primary, &[1_300_000]);
    assert_eq!(primary.state, PlayState::Playing);
    assert_eq!(primary.lane_hcn_timer[Lane::Key1.index()].unwrap().since, TimeUs(1_101_000));
    primary.gauge.set_initial_value(2.0);
    let before = primary.comparisons[0].session.gauge.current().value;
    drive(&mut primary, &[1_310_000]);
    assert_eq!(primary.state, PlayState::Failed);
    assert_eq!(primary.gauge.current().death_point.unwrap().time, TimeUs(1_301_001));
    assert_eq!(primary.conditional.processed_time, Some(TimeUs(1_302_000)));
    let other = &primary.comparisons[0].session;
    assert_eq!(other.gauge.current().value, before - 5.0);
    assert_eq!(other.conditional.processed_time, Some(TimeUs(1_302_000)));
}

#[test]
fn a_spent_mine_lane_can_reach_the_last_lr2_poll_without_another_free_slot() {
    let mut chart = taps_chart(&[(Lane::Key1, 1_000_000)]);
    push_note(&mut chart, Lane::Key2, NoteKind::Mine, 1_005_000, 2, Some(5.0));
    push_note(&mut chart, Lane::Key3, NoteKind::Mine, i64::MAX, 3, Some(5.0));
    let mut p = with_lr2(&chart);
    p.conditional.pending_inputs.push(press_on(Lane::Key1, Press, 1_000_000));
    drive(&mut p, &[1_010_000]);
    assert!(p.comparisons[0].session.scoring_closed_at.is_none());
    assert!(p.request_finish());
    drive(&mut p, &[1_011_000]);
    assert!(p.comparisons[0].session.scoring_closed_at.is_some());
}

#[test]
fn lr2_finishes_the_fatal_miss_update_even_if_replay_detects_it_earlier() {
    let mut taps = vec![(Lane::Key1, 1_000_000), (Lane::Key2, 1_024_000)];
    // LR2 HARD must survive both misses on this chart.
    taps.extend((0..100).map(|i| (Lane::Key3, 3_000_000 + i * 100_000)));
    let chart = taps_chart(&taps);
    let mut live = with_lr2(&chart);
    live.gauge.set_initial_value(1.0);
    live.conditional.pending_inputs.push(press_on(Lane::Key4, Press, 900_000));
    drive(&mut live, &[900_000, 1_210_000, 1_230_000]);
    assert_eq!(live.state, PlayState::Failed);
    assert_eq!(judge_counts(&live)[4], 1);
    let other = &live.comparisons[0];
    assert_eq!(judge_counts(&other.session)[4], 2);
    assert!(other.interrupted);
    let evidence = bmz_chart::kaleid::KaleidPlayEvidence {
        ended_at: TimeUs(1_230_000),
        scored_through: live.replay_stop_scored_through(),
        ..Default::default()
    };
    assert_eq!(evidence.scored_through, Some(TimeUs(1_230_000)));
    let recorded = serde_json::to_vec(&evidence).unwrap();
    for updates in [&[1_230_000][..], &[1_211_000, 1_230_000]] {
        let mut replay = replay_with_lr2(&chart, &live);
        replay.replay_player.as_mut().unwrap().kaleid =
            Some(serde_json::from_slice(&recorded).unwrap());
        replay.gauge.set_initial_value(1.0);
        drive(&mut replay, updates);
        assert_eq!(replay.state, PlayState::Failed);
        assert_eq!(judge_counts(&replay), judge_counts(&live));
        let replayed = &replay.comparisons[0];
        assert_eq!(judge_counts(&replayed.session), judge_counts(&other.session));
        assert_eq!(replayed.interrupted, other.interrupted);
        assert_eq!(replayed.session.gauge, other.session.gauge);
    }
}

#[test]
fn overdue_lr2_scratch_notes_do_not_split_one_late_delivery_on_replay() {
    use bmz_core::input::ScratchDirection;
    let chart = Arc::new(taps_chart(&[
        (Lane::Scratch, 1_000_100),
        (Lane::Scratch, 1_000_300),
        (Lane::Scratch, 1_000_500),
    ]));
    // DX has already settled. Beatoraja still records both strokes in its
    // main stream. LR2 has passed the deadline but missed only one head.
    for rule in [Beatoraja, Dx] {
        let make = |player| {
            let mut p = manual(chart.clone(), rule);
            p.replay_player = player;
            compare(&mut p, Lr2);
            p.gauge = normal_gauge(rule, 3);
            p.comparisons[0].session.gauge = normal_gauge(Lr2, 3);
            p
        };
        for (up, down, expected) in
            [(1_090_100, 1_090_500, [0, 0, 1, 0, 2, 0]), (1_200_900, 1_201_100, [0, 0, 0, 0, 3, 0])]
        {
            let mut live = make(None);
            drive(&mut live, &[1_202_000]);
            assert_eq!(live.comparisons[0].session.score.past_notes, 1);
            for (direction, time) in [(ScratchDirection::Up, up), (ScratchDirection::Down, down)] {
                let mut edge = press_on(Lane::Scratch, Press, time);
                edge.scratch_direction = Some(direction);
                live.conditional.pending_inputs.push(edge);
            }
            drive(&mut live, &[1_202_500, 1_300_000]);
            let rec = &live.replay_recorder;
            assert_eq!(rec.post_settlement_events.len(), if rule == Dx { 2 } else { 0 });
            assert!(rec.late_batch_starts.is_empty());
            let other = &live.comparisons[0].session;
            let counts = judge_counts(other);
            assert_eq!(counts, expected);
            for updates in [&[1_300_000][..], &[1_202_000, 1_300_000]] {
                let mut replay = make(Some(ReplayPlayer {
                    events: rec.events.clone(),
                    post_settlement_events: rec.post_settlement_events.clone(),
                    input_grace: rec.input_grace.clone(),
                    late_batch_starts: rec.late_batch_starts.clone(),
                    ..Default::default()
                }));
                drive(&mut replay, updates);
                assert_eq!(judge_counts(&live), judge_counts(&replay));
                let replayed = &replay.comparisons[0].session;
                assert_eq!(judge_counts(replayed), counts, "{rule:?} {updates:?} {rec:?}");
                assert_eq!(replayed.gauge, other.gauge);
            }
        }
    }
}

#[test]
fn recorded_death_tail_preserves_fractional_lr2_release_before_mine() {
    let mut taps = vec![(Lane::Key1, 2_000_000), (Lane::Key2, 3_000_000)];
    taps.extend((0..100).map(|i| (Lane::Key3, 3_000_000 + i * 100_000)));
    let mut chart = taps_chart(&taps);
    push_note(&mut chart, Lane::Key2, NoteKind::Mine, 1_500_900, 201, Some(0.5));
    // The potion enables ordered passage. A single replay update can
    // then carry both strokes and the fatal miss past the earlier mine.
    push_note(&mut chart, Lane::Key4, NoteKind::Potion, 2_500_000, 202, Some(10.0));
    chart.metadata.kaleid.effective.potion = true;
    let mut live = with_lr2(&chart);
    live.gauge.set_initial_value(1.5);
    live.conditional
        .pending_inputs
        .extend([press_on(Lane::Key2, Press, 1_000_000), press_on(Lane::Key2, Release, 1_501_500)]);
    drive(&mut live, &[1_000_000, 1_502_000, 2_210_000, 2_230_000]);
    assert_eq!(live.state, PlayState::Failed);
    assert_eq!(live.replay_stop_scored_through(), Some(TimeUs(2_230_000)));
    assert_eq!(live.comparisons[0].session.score.bp(), 1);
    for updates in [&[2_230_000][..], &[2_211_000, 2_230_000]] {
        let mut replay = replay_with_lr2(&chart, &live);
        replay.replay_player.as_mut().unwrap().kaleid =
            Some(bmz_chart::kaleid::KaleidPlayEvidence {
                ended_at: TimeUs(2_230_000),
                scored_through: live.replay_stop_scored_through(),
                ..Default::default()
            });
        replay.gauge.set_initial_value(1.5);
        drive(&mut replay, updates);
        assert_eq!(judge_counts(&replay), judge_counts(&live));
        let other = &replay.comparisons[0].session;
        assert_eq!(other.score.bp(), live.comparisons[0].session.score.bp(), "{updates:?}");
        assert_eq!(other.gauge, live.comparisons[0].session.gauge, "{updates:?}");
    }
}

#[test]
fn finishing_a_reflected_ln_cannot_wrap_the_comparison_clock_past_its_end() {
    use bmz_chart::model::{JudgeRankKind, JudgeRankSpec};

    // Only the comparison catches the early head. The reflection makes
    // the end unreachable even across a STOP spanning most of TimeUs.
    for (main, other, rank, press) in [(Beatoraja, Lr2, 2, 819_000), (Lr2, Beatoraja, 3, 790_000)] {
        for end in [6_000_000, 6_000_000_000_000_000_000] {
            let mut chart = taps_chart(&[]);
            push_long_note(&mut chart, Lane::Key1, LongNoteMode::Ln, 1_000_000, end, 1);
            chart.total_notes = 1;
            chart.end_time = TimeUs(end);
            chart.metadata.judge_rank_spec =
                Some(JudgeRankSpec { kind: JudgeRankKind::BmsRank, value: rank });
            chart.metadata.lr2_rank = Some(rank);
            reflect_at(&mut chart, 1_500_000);
            let mut p = manual(Arc::new(chart), main);
            compare(&mut p, other);
            p.gauge = normal_gauge(main, 1);
            p.comparisons[0].session.gauge = normal_gauge(other, 1);
            p.conditional.pending_inputs.push(press_on(Lane::Key1, Press, press));
            drive(&mut p, &[1_300_000]);
            assert!(p.judge.is_exhausted(&p.chart));
            let comparison = &p.comparisons[0].session;
            assert!(comparison.judge.core.representative_long(Lane::Key1).is_some());
            assert!(p.request_finish());
            drive(&mut p, &[1_301_000]);
            let comparison = &p.comparisons[0].session;
            assert_eq!(comparison.score.past_notes, 0);
            assert_eq!(comparison.state, PlayState::Failed);
        }
    }
}

#[test]
fn lr2_post_settlement_misses_match_on_hard() {
    // At this note count LR2 HARD survives the last two misses. The
    // release avoids the mine on LR2's poll but leaves beatoraja at 1%.
    let mut taps = (1..=100).map(|i| (Lane::Key3, i * 10_000)).collect::<Vec<_>>();
    let mut inputs = taps
        .iter()
        .flat_map(|&(lane, at)| [press_on(lane, Press, at), press_on(lane, Release, at + 5_000)])
        .collect::<Vec<_>>();
    taps.extend([(Lane::Key1, 2_000_100), (Lane::Key2, 2_000_700)]);
    let mut chart = taps_chart(&taps);
    push_note(&mut chart, Lane::Key1, NoteKind::Mine, 1_500_000, 103, Some(99.0));
    inputs
        .extend([press_on(Lane::Key1, Press, 1_100_000), press_on(Lane::Key1, Release, 1_500_500)]);
    let make = |player: Option<ReplayPlayer>| {
        let mut p = manual(Arc::new(chart.clone()), Lr2);
        if player.is_none() {
            p.conditional.pending_inputs.extend(inputs.clone());
        }
        p.replay_player = player;
        compare(&mut p, Beatoraja);
        drive(&mut p, &[2_202_000]);
        assert!(p.scoring_closed_at.is_some());
        assert_eq!(p.state, PlayState::Playing);
        let other = &p.comparisons[0].session;
        assert_eq!(other.gauge.current().value, 1.0);
        assert_eq!(other.judge.core.window_set.note.bad_slow_us, 210_000);
        assert!(other.scoring_closed_at.is_none());
        p
    };
    let mut split = make(None);
    let mut replay = make(Some(ReplayPlayer::new(split.replay_recorder.events.clone())));
    let mut batch = make(None);
    let updates = &[2_210_500, 2_211_000, 2_300_000];
    drive(&mut split, updates);
    drive(&mut replay, updates);
    drive(&mut batch, &[2_300_000]);
    let counts = |p: &GameSession| {
        let other = &p.comparisons[0].session;
        assert_eq!(other.state, PlayState::Failed);
        judge_counts(other)
    };
    assert_eq!(counts(&batch)[4], 2);
    assert_eq!(counts(&split), counts(&replay));
    assert_eq!(counts(&split), counts(&batch));
}

#[test]
fn moving_the_input_offset_while_the_last_lr2_poll_is_pending_preserves_the_window() {
    let chart = rank_zero_scratch(1_000_000);
    // The comparison has only reached the 1160 ms LR2 poll. Its window
    // includes 1160 ms exactly, but closes as soon as both clocks pass it.
    for (first, empty_poor) in [(1_160_000, 1), (1_160_400, 0)] {
        let mut live = lr2_with_normal_gauge(&chart, None);
        hit_scratch(&mut live, 1_000_000);
        drive(&mut live, &[first]);
        let other = &live.comparisons[0].session;
        assert_eq!(other.conditional.processed_time, Some(TimeUs(1_160_000)));
        assert!(other.scoring_closed_at.is_none());

        // The new offset puts passive scoring at 1158.1 ms. A different
        // lane advances the judge to 1161.1 ms before the reverse scratch.
        live.offsets.input_offset_us = -5_000;
        live.conditional.pending_inputs.push(press_on(Lane::Key1, Press, 1_161_100));
        drive(&mut live, &[1_166_100]);
        assert_eq!(live.comparisons[0].session.scoring_closed_at.is_some(), empty_poor == 0);
        late_reverse_scratch(&mut live);
        drive(&mut live, &[1_166_700, 1_300_000]);
        let rec = &live.replay_recorder;
        let counts = judge_counts(&live.comparisons[0].session);
        assert_eq!(counts, [1, 0, 0, 0, 0, empty_poor]);
        for times in [&[1_300_000][..], &[1_161_999, 1_300_000]] {
            let player = ReplayPlayer {
                input_grace: rec.input_grace.clone(),
                ..ReplayPlayer::new(rec.events.clone())
            };
            let mut replay = lr2_with_normal_gauge(&chart, Some(player));
            drive(&mut replay, times);
            assert_eq!(judge_counts(&replay), judge_counts(&live));
            assert_eq!(judge_counts(&replay.comparisons[0].session), counts, "{rec:?} {times:?}");
        }
    }
}
