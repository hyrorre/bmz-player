//! Late deliveries and holds that survive a conditional chart replacement.
use super::*;
use crate::session::conditional::ConditionalRuntime;
use crate::session::tests::conditional::imported;
use crate::session::tests::legacy_progression::replay_with_branches;
use crate::session::tests::lr2_conditional::{line, lr2_chart, slot_of_ms};

fn branch_recording(live: &GameSession) -> ReplayPlayer {
    let rec = &live.replay_recorder;
    ReplayPlayer {
        late_batch_starts: rec.late_batch_starts.clone(),
        input_grace: rec.input_grace.clone(),
        post_settlement_events: rec.post_settlement_events.clone(),
        ..replay_with_branches(
            rec.events.clone(),
            live.conditional.evaluations.clone(),
            live.conditional.decisions.clone(),
        )
    }
}

#[test]
fn finishing_a_comparison_only_hln_does_not_poll_each_saturated_crossing() {
    use crate::session::hcn::hold_log::{self, Owner};
    use crate::session::legacy_poll::LEGACY_POLL_COUNT;
    for (main, other, rank, press) in
        [(Beatoraja, Lr2, 0, 1_819_000), (Lr2, Beatoraja, 3, 1_790_000)]
    {
        let run = |bar: u32| {
            let body = format!(
                "#RANK {rank}\n#TOTAL 160\n#HLNOBJ ZZ\n#00019:0001\n#CONDITIONAL 1\n#WHEN SCORE>=0\n#00113:02\n#DEFAULT\n#00111:01\n#{bar:03}11:ZZ\n#ENDCONDITIONAL"
            );
            let chart = if main == Lr2 { lr2_chart(&body) } else { imported(&body) };
            assert_eq!(chart.long_notes[0].start_time, TimeUs(2_000_000));
            let mut p = manual(Arc::new(chart), main);
            compare(&mut p, other);
            p.gauge = normal_gauge(main, 2);
            p.comparisons[0].session.gauge = normal_gauge(other, 2);
            // Only the comparison catches the early DEFAULT head. The
            // primary selects the replacement tap and has no held body.
            p.conditional.pending_inputs.extend([
                press_on(Lane::Key7, Press, 1_000_000),
                press_on(Lane::Key7, Release, 1_050_000),
                press_on(Lane::Key1, Press, press),
                press_on(Lane::Key3, Press, 2_000_000),
            ]);
            drive(&mut p, &[press, 2_350_000]);
            assert_eq!(p.conditional.decisions[0].branch, 0);
            assert!(p.chart.long_notes.is_empty());
            assert!(p.judge.is_exhausted(&p.chart));
            let other = &p.comparisons[0].session;
            assert_eq!(other.chart.long_notes.len(), 1);
            assert!(other.lane_hcn_timer[Lane::Key1.index()].is_some());
            assert!(!other.judge.is_exhausted(&other.chart));
            let _ = hold_log::take(Owner::Primary);
            LEGACY_POLL_COUNT.set(0);
            assert!(p.request_finish());
            drive(&mut p, &[2_351_000]);
            let other = p.comparisons.pop().unwrap().session;
            assert_eq!(other.state, PlayState::Finished);
            (other.gauge, LEGACY_POLL_COUNT.get(), hold_log::take(Owner::Primary).len())
        };
        let (a, short, short_ticks) = run(30);
        let (b, long, long_ticks) = run(300);
        // The provisional BAD at each tail kills the parallel HAZARD gauge
        // at its own timestamp. Compare gauge values, not those chart times.
        assert_eq!(a.carry_values(), b.carry_values());
        assert!(
            long <= short + 4 && long_ticks <= short_ticks + 4,
            "exit polls and hold ticks: 60s=({short},{short_ticks}) 600s=({long},{long_ticks})"
        );
    }
}

#[test]
fn late_scratch_batches_after_a_forced_partial_branch_poll_match_on_replay() {
    use bmz_core::input::ScratchDirection;
    let body = format!(
        "{}\n#00118:01\n#CONDITIONAL 0.75\n#WHEN SCORE>=0\n#00111:01\n#DEFAULT\n#00112:01\n#ENDCONDITIONAL",
        line(0, "16", &[(slot_of_ms(1498.0), "01"), (slot_of_ms(1499.0), "01")]),
    );
    let chart = imported(&body);
    // Until the forced millisecond completes, later strokes still
    // belong to the same pending poll. At its last microsecond they split.
    for advance in [None, Some(1_499_300), Some(1_499_999)] {
        let mut live = with_lr2(&chart);
        live.offsets.input_offset_us = -1_000;
        live.conditional.pending_inputs.push(press_on(Lane::Key3, Press, 1_499_100));
        drive(&mut live, &[1_500_100]);
        assert_eq!(live.conditional.evaluations[0].score_position.unwrap().time, TimeUs(1_499_100));
        assert_eq!(live.comparisons[0].session.conditional.processed_time, Some(TimeUs(1_499_000)));
        for (direction, time, update) in [
            (ScratchDirection::Up, 1_498_100, 1_500_500),
            (ScratchDirection::Down, 1_498_500, 1_500_800),
        ] {
            let mut edge = press_on(Lane::Scratch, Press, time);
            edge.scratch_direction = Some(direction);
            live.conditional.pending_inputs.push(edge);
            if direction == ScratchDirection::Up
                && let Some(at) = advance
            {
                live.conditional.pending_inputs.push(press_on(Lane::Key4, Press, at));
            }
            drive(&mut live, &[update]);
        }
        drive(&mut live, &[1_600_000]);
        let rec = &live.replay_recorder;
        assert_eq!(rec.late_batch_starts.len(), usize::from(advance.is_none()));
        let count = judge_counts(&live.comparisons[0].session)[0];
        assert_eq!(count, if advance == Some(1_499_999) { 2 } else { 1 });
        for updates in [&[1_600_000][..], &[1_500_000, 1_600_000]] {
            let mut replay = manual(Arc::new(chart.clone()), Beatoraja);
            replay.replay_player = Some(branch_recording(&live));
            replay.conditional = ConditionalRuntime::from_player(replay.replay_player.as_ref());
            compare(&mut replay, Lr2);
            drive(&mut replay, updates);
            assert_eq!(judge_counts(&live), judge_counts(&replay));
            assert_eq!(
                judge_counts(&live.comparisons[0].session),
                judge_counts(&replay.comparisons[0].session),
                "{updates:?} {rec:?}",
            );
        }
    }
}

#[test]
fn finishing_lr2_keeps_the_held_comparison_hln_before_the_next_mine() {
    let chart = lr2_chart(&format!(
        "#RANK 3\n#TOTAL 160\n#HLNOBJ ZZ\n#00019:0001\n#CONDITIONAL 1\n#WHEN SCORE>=0\n#00113:02\n#DEFAULT\n#00111:01\n#00211:ZZ\n#ENDCONDITIONAL\n{}",
        line(2, "D2", &[(5, "AA")])
    ));
    let run = |early| {
        let mut p = manual(Arc::new(chart.clone()), Lr2);
        compare(&mut p, Beatoraja);
        // The 210 ms FAST press is only in beatoraja's BAD window. The
        // primary replaces its uncaptured DEFAULT head with a tap.
        p.conditional.pending_inputs.extend([
            press_on(Lane::Key7, Press, 1_000_000),
            press_on(Lane::Key7, Release, 1_050_000),
            press_on(Lane::Key2, Press, 1_750_000),
            press_on(Lane::Key1, Press, 1_790_000),
            press_on(Lane::Key3, Press, 2_000_000),
        ]);
        drive(&mut p, &[1_810_000, 2_350_000]);
        assert_eq!(p.conditional.decisions[0].branch, 0);
        assert!(p.chart.long_notes.is_empty());
        assert!(p.judge.is_exhausted(&p.chart));
        let other = &p.comparisons[0].session;
        assert_eq!(other.chart.long_notes[0].end_time, TimeUs(4_000_000));
        assert!(!other.judge.is_exhausted(&other.chart));
        let mine = &other.chart.notes_for_lane(Lane::Key2)[0];
        assert!(mine.time > TimeUs(4_000_000) && mine.time <= TimeUs(4_001_000));
        assert!(mine.damage.unwrap() >= 100.0);
        if early {
            p.play_end.request(PlayEndRequest::Finish);
            drive(&mut p, &[2_351_000]);
        } else {
            drive(&mut p, &[4_000_000, 4_001_000, 4_500_000]);
        }
        p.comparisons.pop().unwrap().session
    };
    let natural = run(false);
    assert_eq!(judge_counts(&natural)[3], 1);
    let early = run(true);
    assert_eq!(judge_counts(&early), judge_counts(&natural));
    assert_eq!(early.gauge, natural.gauge);
}

#[test]
fn finishing_an_hln_keeps_its_earlier_recovery_before_a_mine() {
    let chart = lr2_chart(&format!(
        "#RANK 3\n#HLNOBJ ZZ\n#00019:0001\n#CONDITIONAL 1\n#WHEN SCORE>=0\n#00111:02\n#DEFAULT\n#00111:01ZZ\n#ENDCONDITIONAL\n{}",
        line(1, "D2", &[(9_000, "0A")])
    ));
    let run = |early| {
        let mut p = lr2_with_normal_gauge(&chart, None);
        p.comparisons[0].session.gauge = normal_gauge(Beatoraja, 2);
        p.conditional.pending_inputs.extend([
            press_on(Lane::Key7, Press, 1_000_000),
            press_on(Lane::Key7, Release, 1_050_000),
            press_on(Lane::Key2, Press, 1_750_000),
            press_on(Lane::Key1, Press, 1_790_000),
        ]);
        drive(&mut p, &[1_810_000, 2_350_000]);
        assert!(p.chart.long_notes.is_empty());
        assert!(p.judge.is_exhausted(&p.chart));
        let other = &p.comparisons[0].session;
        assert_eq!(other.chart.long_notes[0].end_time, TimeUs(3_000_000));
        assert!(!other.judge.is_exhausted(&other.chart));
        assert_eq!(other.gauge.current().value, 100.0);
        assert_eq!(other.chart.notes_for_lane(Lane::Key2)[0].time, TimeUs(2_900_000));
        if early {
            p.play_end.request(PlayEndRequest::Finish);
            drive(&mut p, &[2_351_000]);
        } else {
            drive(&mut p, &[2_900_000, 3_000_000, 3_500_000]);
        }
        p.comparisons.pop().unwrap().session
    };
    let natural = run(false);
    let early = run(true);
    assert_eq!(judge_counts(&early), judge_counts(&natural));
    assert_eq!(early.gauge.current().value, natural.gauge.current().value);
}

#[test]
fn post_settlement_input_cannot_play_the_default_note_removed_at_the_last_lr2_branch() {
    let body = format!(
        "#RANK 2\n{}\n#CONDITIONAL 0.7503\n#WHEN SCORE>=0\n#DEFAULT\n{}\n#ENDCONDITIONAL",
        line(0, "18", &[(slot_of_ms(1299.0), "01")]),
        line(0, "11", &[(slot_of_ms(1505.0), "01")]),
    );
    let chart = lr2_chart(&body);
    let mut live = lr2_with_normal_gauge(&chart, None);
    live.conditional.pending_inputs.push(press_on(Lane::Key6, Press, 1_299_000));
    drive(&mut live, &[1_500_700]);
    assert_eq!(live.conditional.evaluations[0].score_position.unwrap().time, TimeUs(1_500_000));
    assert_eq!(live.conditional.decisions[0].branch, 0);
    assert!(live.scoring_closed_at.is_some());
    assert!(live.comparisons[0].session.scoring_closed_at.is_none());
    assert!(live.chart.notes_for_lane(Lane::Key1).is_empty());
    live.conditional.pending_inputs.push(press_on(Lane::Key1, Press, 1_499_900));
    drive(&mut live, &[1_501_500, 1_850_000]);
    let rec = &live.replay_recorder;
    assert_eq!(rec.post_settlement_events[0].applied_after, Some(TimeUs(1_500_000)));
    assert_eq!(live.comparisons[0].session.scored_total_notes, 1);
    for updates in [&[1_850_000][..], &[1_500_000, 1_500_700, 1_850_000]] {
        let player = branch_recording(&live);
        let mut replay = lr2_with_normal_gauge(&chart, Some(player));
        replay.conditional = ConditionalRuntime::from_player(replay.replay_player.as_ref());
        drive(&mut replay, updates);
        assert_eq!(judge_counts(&live), judge_counts(&replay));
        assert_eq!(live.conditional.decisions, replay.conditional.decisions);
        let expected = &live.comparisons[0].session;
        let actual = &replay.comparisons[0].session;
        assert_eq!(judge_counts(expected), judge_counts(actual), "{updates:?} {rec:?}");
        assert_eq!(actual.scored_total_notes, expected.scored_total_notes);
    }
}

#[test]
fn negative_lr2_input_keeps_the_branch_selected_before_the_first_poll() {
    let chart = lr2_chart(
        "#RANK 2\n#CONDITIONAL 0.005\n#WHEN SCORE>=0\n#00011:0001000000\n#DEFAULT\n#00011:0000010000\n#ENDCONDITIONAL\n#00118:01",
    );
    assert_eq!(chart.notes_for_lane(Lane::Key1)[0].time, TimeUs(800_000));
    let mut live = lr2_with_normal_gauge(&chart, None);
    live.offsets.input_offset_us = -20_000;
    live.conditional.pending_inputs.push(press_on(Lane::Key1, Press, -5_000));
    drive(&mut live, &[15_000]);
    assert_eq!(live.conditional.evaluations[0].decision.branch, 0);
    assert_eq!(live.chart.notes_for_lane(Lane::Key1)[0].time, TimeUs(400_000));
    assert!(live.replay_recorder.events.is_empty());
    let position = live.conditional.evaluations[0].score_position.unwrap();
    assert_eq!((position.time, position.input_count), (TimeUs(-1), 0));
    drive(&mut live, &[30_000]);
    assert_eq!(live.replay_recorder.events.len(), 1);
    assert_eq!(judge_counts(&live.comparisons[0].session)[5], 1);
    for times in [&[30_000][..], &[5_000, 15_000, 30_000]] {
        let mut replay = lr2_with_normal_gauge(&chart, Some(branch_recording(&live)));
        replay.conditional = ConditionalRuntime::from_player(replay.replay_player.as_ref());
        drive(&mut replay, times);
        assert_eq!(judge_counts(&live), judge_counts(&replay));
        assert_eq!(live.conditional.decisions, replay.conditional.decisions);
        assert_eq!(
            judge_counts(&live.comparisons[0].session),
            judge_counts(&replay.comparisons[0].session),
            "times={times:?} evaluations={:?}",
            live.conditional.evaluations,
        );
    }
}

#[test]
fn post_settlement_scratch_after_a_partial_branch_poll_matches_replay() {
    use bmz_core::input::ScratchDirection;
    let body = format!(
        "#RANK 0\n#TOTAL 160\n{}\n#00019:0001\n#CONDITIONAL 0.5903\n#WHEN SCORE>=0\n#DEFAULT\n#00118:01\n#ENDCONDITIONAL",
        line(0, "16", &[(slot_of_ms(999.0), "01"), (slot_of_ms(1000.0), "01")]),
    );
    let chart = Arc::new(imported(&body));
    let make = |player: Option<ReplayPlayer>| {
        let mut p = manual(chart.clone(), Beatoraja);
        p.replay_player = player;
        p.conditional = ConditionalRuntime::from_player(p.replay_player.as_ref());
        compare(&mut p, Lr2);
        p.gauge = normal_gauge(Beatoraja, 3);
        p.comparisons[0].session.gauge = normal_gauge(Lr2, 3);
        p
    };
    // Separate deliveries before the end of the forced poll belong to
    // one repoll. If the first update completes it, the second is separate.
    for (first, second, hits) in
        [(1_180_800, 1_180_900, 1), (1_180_998, 1_180_999, 1), (1_180_999, 1_181_000, 2)]
    {
        let mut live = make(None);
        drive(&mut live, &[1_180_700]);
        assert_eq!(live.conditional.decisions[0].branch, 0);
        assert!(live.scoring_closed_at.is_some());
        assert!(live.comparisons[0].session.scoring_closed_at.is_none());
        assert_eq!(live.comparisons[0].session.conditional.processed_time, Some(TimeUs(1_180_000)));
        for (direction, time, update) in
            [(ScratchDirection::Up, 1_000_100, first), (ScratchDirection::Down, 1_000_500, second)]
        {
            let mut edge = press_on(Lane::Scratch, Press, time);
            edge.scratch_direction = Some(direction);
            live.conditional.pending_inputs.push(edge);
            drive(&mut live, &[update]);
        }
        drive(&mut live, &[1_300_000]);
        let rec = &live.replay_recorder;
        assert_eq!(rec.post_settlement_events.len(), 2);
        let counts = judge_counts(&live.comparisons[0].session);
        assert_eq!(counts[0], hits);
        for updates in [&[1_300_000][..], &[1_180_700, first, second, 1_300_000]] {
            let mut replay = make(Some(branch_recording(&live)));
            drive(&mut replay, updates);
            assert_eq!(judge_counts(&live), judge_counts(&replay));
            assert_eq!(counts, judge_counts(&replay.comparisons[0].session), "{updates:?} {rec:?}");
            assert_eq!(live.comparisons[0].session.gauge, replay.comparisons[0].session.gauge);
        }
    }
}
