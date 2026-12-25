use super::*;

fn with_ghost(chart: PlayableChart, judges: &[Judge]) -> GameSession {
    let mut session = dx_human_session(with_opponent_layout(tap_chart(TimeUs(2_000_000))), 0).0;
    session.display_only_lane_mask[Lane::Key8.index()] = true;
    session.display_only_lane_mask[Lane::Key9.index()] = true;
    let mut opponent = independent_replay(session_with_autoplay(chart), ReplayPlayer::default());
    opponent.replay_player = None;
    opponent.ghost = Some(BattleGhost::new(&opponent.chart, judges.into()).unwrap());
    opponent.display_uses_primary_arrangement = true;
    session.opponent.independent = Some(opponent);
    session
}

#[test]
fn rejects_missing_mismatched_or_conditional_history() {
    let mut chart = tap_chart(TimeUs(0));
    for judges in [vec![], vec![Judge::EmptyPoor], vec![Judge::Great, Judge::Good]] {
        assert!(BattleGhost::new(&chart, judges.into()).is_none());
    }
    chart.metadata.kaleid.source.conditional = true;
    assert!(BattleGhost::new(&chart, vec![Judge::PGreat].into()).is_none());
}

#[test]
fn practice_ghost_keeps_the_right_judges_when_a_hold_crosses_the_start() {
    let mut chart = chart_with_hcn_long_note();
    let mut tap = tap_chart(TimeUs(1_000_000)).lane_notes[Lane::Key1.index()][0].clone();
    tap.id = NoteId(3);
    tap.lane = Lane::Key2;
    chart.lane_notes[Lane::Key2.index()].push(tap);
    chart.total_notes += 1;
    let ghost = BattleGhost::new(
        &chart,
        Arc::from([
            Judge::Poor,
            Judge::EmptyPoor,
            Judge::Great,
            Judge::EmptyPoor,
            Judge::Good,
            Judge::EmptyPoor,
        ]),
    )
    .unwrap();
    bmz_chart::practice::apply_practice_section(&mut chart, TimeUs(500_000), TimeUs(1_500_000));
    let judges = ghost.judges_for_section(&chart);
    assert_eq!(&*judges, &[Judge::EmptyPoor, Judge::Good, Judge::EmptyPoor]);
    assert!(BattleGhost::new(&chart, judges).is_some());
}

#[test]
fn chord_order_and_long_endpoints_use_scored_positions() {
    for mode in [LongNoteMode::Ln, LongNoteMode::Hln, LongNoteMode::Cn, LongNoteMode::Hcn] {
        let mut chart = chart_with_hcn_long_note();
        chart.long_notes[0].mode = Some(mode);
        let mut tap = tap_chart(TimeUs(1_000_000)).lane_notes[Lane::Key1.index()][0].clone();
        tap.id = NoteId(3);
        tap.lane = Lane::Key2;
        chart.lane_notes[Lane::Key2.index()].push(tap);
        chart.total_notes += 1;
        let two = matches!(mode, LongNoteMode::Cn | LongNoteMode::Hcn);
        let judges = if two {
            vec![Judge::Great, Judge::Bad, Judge::Good]
        } else {
            vec![Judge::Bad, Judge::Good]
        };
        let mut ghost = BattleGhost::new(&chart, judges.into()).unwrap();
        if two {
            let head = ghost.next_through(TimeUs(0)).unwrap();
            assert_eq!((head.note_id, head.judge), (Some(NoteId(1)), Judge::Great));
        }
        assert!(ghost.next_through(TimeUs(999_999)).is_none());
        let tail = ghost.next_through(TimeUs(1_000_000)).unwrap();
        let tap = ghost.next_through(TimeUs(1_000_000)).unwrap();
        assert_eq!(tail.note_id, Some(NoteId(if two { 2 } else { 1 })));
        assert_eq!(tail.judge, Judge::Bad);
        assert_eq!((tap.note_id, tap.judge), (Some(NoteId(3)), Judge::Good));
        assert!(ghost.is_finished());
    }
}

#[test]
fn remaps_keybeams_without_polluting_primary_input_or_score() {
    let mut chart = tap_chart(TimeUs(10_000));
    let mut tap = chart.lane_notes[Lane::Key1.index()].pop().unwrap();
    tap.lane = Lane::Key2;
    chart.lane_notes[Lane::Key2.index()].push(tap);
    let mut session = with_ghost(chart, &[Judge::Great]);
    let mut audio = TestAudio::default();
    let gauge = session.gauge.carry_values();
    let frame = advance_at(&mut session, &mut audio, 10_000);
    assert!(frame.judgements.is_empty());
    assert!(matches!(
        frame.skin_events.as_slice(),
        [SkinRuntimeEvent {
            kind: SkinRuntimeEventKind::Judgement(JudgementEvent {
                lane: Lane::Key8,
                judge: Judge::Great,
                affects_score: false,
                ..
            }),
            ..
        }]
    ));
    assert_eq!(session.lane_keyon_started_at[Lane::Key8.index()], Some(TimeUs(10_000)));
    assert_eq!(session.lane_keyon_started_at[Lane::Key9.index()], None);
    assert_eq!(session.lane_keyon_started_at[Lane::Key1.index()], None);
    assert!(advance_at(&mut session, &mut audio, 89_999).skin_events.is_empty());
    assert_eq!(session.lane_keyoff_started_at[Lane::Key8.index()], None);
    advance_at(&mut session, &mut audio, 90_000);
    assert_eq!(session.lane_keyon_started_at[Lane::Key8.index()], None);
    assert_eq!(session.lane_keyoff_started_at[Lane::Key8.index()], Some(TimeUs(90_000)));
    assert_eq!(session.gauge.carry_values(), gauge);
    assert_eq!(session.score.past_notes, 0);
    assert!(session.replay_recorder.events.is_empty());
    assert!(audio.scheduled.is_empty());
}

#[test]
fn empty_poor_preserves_note_count_and_all_misses_are_beamless() {
    let mut session =
        with_ghost(tap_chart(TimeUs(0)), &[Judge::EmptyPoor, Judge::Poor, Judge::EmptyPoor]);
    let mut audio = TestAudio::default();
    let frame = advance_at(&mut session, &mut audio, 0);
    assert_eq!(frame.skin_events.len(), 3);
    let rival = session.opponent.independent.as_ref().unwrap();
    assert_eq!(rival.score.ghost, [4]);
    assert_eq!((rival.score.past_notes, rival.score.bp(), rival.score.cb()), (1, 3, 1));
    assert_eq!(session.lane_keyon_started_at[Lane::Key8.index()], None);
    assert!(advance_at(&mut session, &mut audio, 300_000).skin_events.is_empty());
}

#[test]
fn final_empty_poor_obeys_the_combo_rule_before_the_full_combo_timer_starts() {
    for breaks_combo in [true, false] {
        let mut session = with_ghost(tap_chart(TimeUs(0)), &[Judge::PGreat, Judge::EmptyPoor]);
        let rival = session.opponent.independent.as_mut().unwrap();
        rival.score.empty_poor_breaks_combo = breaks_combo;
        advance_at(&mut session, &mut TestAudio::default(), 0);
        let rival = session.opponent.independent.unwrap();
        assert_eq!(rival.full_combo_started_at, (!breaks_combo).then_some(TimeUs(0)));
        assert_eq!(rival.score.ex_score(), 2);
    }
}

#[test]
fn gauge_failure_does_not_truncate_the_history_or_wait_for_input_judges() {
    let run = |times: &[i64]| {
        let mut session = with_ghost(chart_with_hcn_long_note(), &[Judge::Bad, Judge::PGreat]);
        let rival = session.opponent.independent.as_mut().unwrap();
        rival.gauge = GaugeState::new(bmz_core::clear::GaugeType::Hard, 160.0, 2);
        rival.gauge.set_initial_value(1.0);
        let (mut primary, keys) = dx_human_session(tap_chart(TimeUs(0)), 0);
        primary.opponent = session.opponent;
        keys.press();
        let mut audio = TestAudio::default();
        advance_at(&mut primary, &mut audio, 0);
        assert_eq!(primary.opponent.independent.as_ref().unwrap().gauge.current().value, 0.0);
        for &time in times {
            advance_at(&mut primary, &mut audio, time);
            assert_eq!(primary.scoring_closed_at, None);
        }
        advance_at(&mut primary, &mut audio, 1_000_000);
        assert_eq!(primary.scoring_closed_at, Some(TimeUs(1_000_000)));
        let rival = primary.opponent.independent.unwrap();
        assert_eq!(rival.score.ghost, [3, 0]);
        assert_eq!((rival.score.ex_score(), rival.score.combo, rival.score.bp()), (2, 1, 1));
        rival.gauge.carry_values()
    };
    let fine = (1_000..1_000_000).step_by(1_000).collect::<Vec<_>>();
    assert_eq!(run(&fine), run(&[]));
}

#[test]
fn interrupted_play_never_consumes_future_ghost_judgements() {
    let mut session = with_ghost(chart_with_hcn_long_note(), &[Judge::Great, Judge::PGreat]);
    let mut audio = TestAudio::default();
    advance_at(&mut session, &mut audio, 0);
    assert!(session.request_manual_stop());
    advance_at(&mut session, &mut audio, 1_500_000);
    assert_eq!(session.opponent.independent.unwrap().score.ghost, [1]);
}
