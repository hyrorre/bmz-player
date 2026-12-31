use super::*;
use crate::gauge::{GaugeAutoShiftMode, GaugeRules, GaugeState, LegacyCourseType};
use bmz_audio::queue::ScheduledSoundQueue;
use bmz_core::clear::GaugeType;
use bmz_core::replay::ReplayEvent;
use std::io::Write;

pub(super) fn imported(body: &str) -> PlayableChart {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    write!(file, "#BPM 120\n#WAV01 a.wav\n#WAV02 b.wav\n{body}\n").unwrap();
    bmz_chart::import::import_chart(file.path(), Some(1), false).unwrap().chart
}

pub(super) fn advance(session: &mut GameSession, time: i64, audio: &mut ScheduledSoundQueue) {
    session.audio_clock.start_output_frame = 0;
    session.audio_clock.running = true;
    session
        .audio_clock
        .current_frame
        .store((time * 48 / 1000) as u64, std::sync::atomic::Ordering::Relaxed);
    advance_session_frame(session, audio);
}

#[test]
fn empty_default_does_not_close_scoring_before_a_later_branch_and_replay_finishes() {
    let chart = imported("#CONDITIONAL 4\n#WHEN RATE>=100\n#00511:01\n#DEFAULT\n#ENDCONDITIONAL");
    for replay in [false, true] {
        let mut session = session_with_autoplay(chart.clone());
        if replay {
            session.autoplay = None;
            session.replay_player = Some(ReplayPlayer {
                branch_decisions: Some(vec![bmz_core::replay::BranchDecision {
                    block: 0,
                    branch: 0,
                    time: TimeUs(8_000_000),
                }]),
                ..Default::default()
            });
            session.conditional = super::super::conditional::ConditionalRuntime::from_player(
                session.replay_player.as_ref(),
            );
        }
        let mut audio = ScheduledSoundQueue::new();
        advance(&mut session, 1_000_000, &mut audio);
        assert_eq!(session.scoring_closed_at, None);
        assert_eq!(session.state, PlayState::Playing);
        advance(&mut session, 12_000_000, &mut audio);
        assert_eq!(session.conditional.decisions[0].branch, 0);
        assert_eq!(session.score.past_notes, 1);
        assert!(session.scoring_closed_at.is_some());
        // Scoring closes before the existing audio tail; wait through that tail.
        let finished_at = session.chart.end_time.0 + SESSION_END_MARGIN_US + 1_000;
        advance(&mut session, finished_at, &mut audio);
        assert_eq!(session.state, PlayState::Finished);
    }
}

#[test]
fn same_time_snapshot_and_actual_count_are_frame_rate_independent() {
    let body = "#00011:01\n#00111:01\n#CONDITIONAL 1\n#WHEN COMBO>=2\n#00211:0101\n#DEFAULT\n#00211:01\n#ENDCONDITIONAL\n#CONDITIONAL 1\n#WHEN SCORE==2\n#00312:01\n#DEFAULT\n#00312:0101\n#ENDCONDITIONAL";
    for step in [1_000, 16_000, 9_000_000] {
        let mut s = session_with_autoplay(imported(body));
        let mut audio = ScheduledSoundQueue::new();
        let reference = s.scored_total_notes;
        let mut time = 0;
        while time < 9_000_000 {
            advance(&mut s, time, &mut audio);
            time += step;
        }
        advance(&mut s, 9_000_000, &mut audio);
        assert_eq!(
            s.conditional.decisions.iter().map(|d| d.branch).collect::<Vec<_>>(),
            vec![1, 0]
        );
        assert_eq!(reference, 5);
        assert_eq!(s.scored_total_notes, 4);
        assert_eq!(s.score.ex_score(), 8);
        assert_eq!(s.score.bp(), 0);
    }
}

#[test]
fn replay_comparison_follows_the_recorded_branch_before_and_after_a_seek() {
    let chart = Arc::new(imported(
        "#00011:01\n#CONDITIONAL 1\n#WHEN AUTO==1\n#00211:0101\n#DEFAULT\n#00211:01\n#ENDCONDITIONAL",
    ));
    let decision =
        bmz_core::replay::BranchDecision { block: 0, branch: 0, time: TimeUs(2_000_000) };
    for seek in [false, true] {
        let mut primary = session_with_autoplay_chart(Arc::clone(&chart));
        primary.autoplay = None;
        primary.replay_player =
            Some(ReplayPlayer { branch_decisions: Some(vec![decision]), ..Default::default() });
        primary.conditional = super::super::conditional::ConditionalRuntime::from_player(
            primary.replay_player.as_ref(),
        );
        let mut other = session_with_autoplay_chart(Arc::clone(&chart));
        other.autoplay = None;
        other.replay_player = Some(ReplayPlayer::default());
        primary.comparisons.push(RuleComparison::new(other));
        if seek {
            prepare_viewer_seek(&mut primary, TimeUs(3_000_000));
        }
        advance(&mut primary, 8_000_000, &mut ScheduledSoundQueue::new());
        let other = &primary.comparisons[0].session;
        assert_eq!(primary.conditional.decisions[0].branch, 0);
        assert_eq!(primary.conditional.decisions, other.conditional.decisions);
        // Reporting a different calculated branch can copy the primary chart.
        let notes = |session: &GameSession| {
            session.chart.lane_notes[Lane::Key1.index()]
                .iter()
                .map(|note| (note.id, note.time))
                .collect::<Vec<_>>()
        };
        assert_eq!(notes(&primary), notes(other));
        assert_eq!(other.scored_total_notes, 3);
        assert_eq!(other.score.past_notes, 3);
        assert!(other.scoring_closed_at.is_some());
    }
}

#[test]
fn comparison_uses_the_primary_branch_and_shares_its_rebound_chart() {
    let chart = Arc::new(imported(
        "#00011:01\n#CONDITIONAL 1\n#WHEN AUTO==1\n#00211:0101\n#DEFAULT\n#00211:01\n#ENDCONDITIONAL",
    ));
    let mut primary = session_with_autoplay_chart(chart.clone());
    let mut other = session_with_autoplay_chart(chart);
    other.autoplay = None;
    primary.comparisons.push(RuleComparison::new(other));
    advance(&mut primary, 8_000_000, &mut ScheduledSoundQueue::new());
    let other = &primary.comparisons[0].session;
    assert!(Arc::ptr_eq(&primary.chart, &other.chart));
    assert_eq!(primary.conditional.decisions[0].branch, 0);
    assert_eq!(primary.conditional.decisions, other.conditional.decisions);
    assert_eq!(other.scored_total_notes, 3);
    assert_eq!(other.score.past_notes, 3);
    assert!(other.scoring_closed_at.is_some());
}

#[test]
fn comparison_keeps_an_early_long_head_when_the_primary_branch_replaces_it() {
    let chart = Arc::new(imported(
        "#LNOBJ ZZ\n#CONDITIONAL 1\n#WHEN SCORE==0\n#00111:02\n#DEFAULT\n#00111:01\n#00211:ZZ\n#ENDCONDITIONAL",
    ));
    let mut primary = session_with_autoplay_chart(chart.clone());
    primary.autoplay = None;
    let mut other = session_with_autoplay_chart(chart);
    other.autoplay = None;
    primary.comparisons.push(RuleComparison::new(other));
    let other = &mut primary.comparisons[0].session;
    process_session_input(other, human_press(TimeUs(1_990_000)));
    assert!(other.judge.core.lanes[Lane::Key1.index()].active_long.is_some());
    let mut audio = ScheduledSoundQueue::new();
    advance(&mut primary, 2_000_000, &mut audio);
    assert!(primary.chart.long_notes.is_empty());
    let other = &primary.comparisons[0].session;
    assert_eq!(other.chart.long_notes.len(), 1);
    assert!(other.judge.core.lanes[Lane::Key1.index()].active_long.is_some());
    advance(&mut primary, 6_000_000, &mut audio);
    let other = &primary.comparisons[0].session;
    assert_eq!(other.score.past_notes, other.scored_total_notes);
    assert_eq!(other.score.bp(), 0);
}

#[test]
fn comparison_counts_an_early_tap_once_when_the_branch_changes_its_id() {
    let mut chart =
        imported("#CONDITIONAL 1\n#WHEN SCORE==0\n#00111:02\n#DEFAULT\n#00111:01\n#ENDCONDITIONAL");
    let old_id = bmz_core::ids::NoteId(9001);
    chart.lane_notes[Lane::Key1.index()][0].id = old_id;
    let chart = Arc::new(chart);
    let mut primary = session_with_autoplay_chart(chart.clone());
    primary.autoplay = None;
    let mut other = session_with_autoplay_chart(chart);
    other.autoplay = None;
    process_session_input(&mut other, human_press(TimeUs(1_990_000)));
    assert_eq!(other.score.past_notes, 1);
    primary.comparisons.push(RuleComparison::new(other));
    let mut audio = ScheduledSoundQueue::new();
    advance(&mut primary, 2_000_000, &mut audio);
    assert_ne!(primary.chart.notes_for_lane(Lane::Key1)[0].id, old_id);
    advance(&mut primary, 3_000_000, &mut audio);
    let other = &primary.comparisons[0].session;
    assert_eq!(other.scored_total_notes, 1);
    assert_eq!(other.score.past_notes, 1);
    assert_eq!(other.score.bp(), 0);
}

#[test]
fn early_primary_press_suppresses_the_selected_head_at_its_lane_and_time() {
    // A press 10 ms before T consumes the DEFAULT tap. The selected branch puts a
    // tap or an LN start with another ID at the same lane and time.
    for body in [
        "#CONDITIONAL 1\n#WHEN SCORE>=1\n#00111:02\n#DEFAULT\n#00111:01\n#ENDCONDITIONAL",
        "#LNOBJ ZZ\n#CONDITIONAL 1\n#WHEN SCORE>=1\n#00111:02\n#00211:ZZ\n#DEFAULT\n#00111:01\n#ENDCONDITIONAL",
    ] {
        let mut chart = imported(body);
        let old_id = bmz_core::ids::NoteId(9001);
        chart.lane_notes[Lane::Key1.index()][0].id = old_id;
        let mut session = session_with_autoplay_chart(Arc::new(chart));
        session.autoplay = None;
        process_session_input(&mut session, human_press(TimeUs(1_990_000)));
        let mut audio = ScheduledSoundQueue::new();
        advance(&mut session, 2_000_000, &mut audio);
        assert_eq!(session.conditional.decisions[0].branch, 0, "{body}");
        let lane: Vec<_> = session.chart.notes_for_lane(Lane::Key1).iter().map(|n| n.id).collect();
        assert_eq!(lane, [old_id], "{body}");
        assert!(session.chart.long_notes.is_empty(), "{body}");
        advance(&mut session, 6_000_000, &mut audio);
        assert_eq!(session.scored_total_notes, 1, "{body}");
        assert_eq!(session.score.past_notes, 1, "{body}");
        assert_eq!(session.score.bp(), 0, "{body}");
    }
}

#[test]
fn recorded_choice_overrides_current_score_and_lamp() {
    let body = "#CONDITIONAL 1\n#WHEN LAMP>=5\n#00211:0101\n#DEFAULT\n#00211:01\n#ENDCONDITIONAL";
    let mut s = session_with_autoplay(imported(body));
    s.conditional.best_lamp = 10;
    s.conditional.replay_decisions = Some(vec![bmz_core::replay::BranchDecision {
        block: 0,
        branch: 1,
        time: TimeUs(2_000_000),
    }]);
    advance(&mut s, 8_000_000, &mut ScheduledSoundQueue::new());
    assert_eq!(s.scored_total_notes, 1);
    assert_eq!(s.score.ex_score(), 2);
    assert_eq!(s.conditional.evaluations[0].calculated_branch, 0);
    assert_eq!(s.conditional.evaluations[0].decision.branch, 1);
    assert!(s.conditional.evaluations[0].from_replay);
}

#[test]
fn stopped_replay_does_not_evaluate_or_score_the_future_suffix() {
    let mut s = session_with_autoplay(imported(
        "#00011:01\n#CONDITIONAL 1\n#WHEN AUTO==1\n#00211:0101\n#DEFAULT\n#00211:01\n#ENDCONDITIONAL",
    ));
    s.autoplay = None;
    s.replay_player = Some(ReplayPlayer {
        kaleid: Some(bmz_chart::kaleid::KaleidPlayEvidence {
            reference_total: 2,
            actual_total: 2,
            preplay_lamp: 5,
            // The stop arrived after the branch boundary, before another scoring update.
            scored_through: Some(TimeUs(1_000_000)),
            ended_at: TimeUs(2_100_000),
            manually_stopped: true,
            ..Default::default()
        }),
        branch_decisions: Some(vec![]),
        events: vec![ReplayEvent {
            applied_after: None,
            lane: Lane::Key1,
            kind: InputKind::Press,
            time: TimeUs(0),
            device_kind: Default::default(),
            scratch_direction: None,
        }],
        ..Default::default()
    });
    s.conditional =
        super::super::conditional::ConditionalRuntime::from_player(s.replay_player.as_ref());
    advance(&mut s, 9_000_000, &mut ScheduledSoundQueue::new());
    assert_eq!(s.state, PlayState::Failed);
    assert_eq!(s.score.ex_score(), 2);
    assert_eq!(s.conditional.best_lamp, 5);
    assert!(s.conditional.evaluations.is_empty());
    assert_eq!(s.conditional.decisions[0].branch, 1);
}

#[test]
fn viewer_seek_uses_the_selected_prefix_and_keeps_boundary_inputs_pending() {
    let mut s = session_with_autoplay(imported(
        "#00011:01\n#CONDITIONAL 1\n#WHEN SCORE>=2\n#00211:0101\n#DEFAULT\n#00211:01\n#ENDCONDITIONAL",
    ));
    prepare_viewer_seek(&mut s, TimeUs(4_000_000));
    assert_eq!(s.conditional.decisions[0].branch, 0);
    assert_eq!(s.score.ex_score(), 2);
    assert!(s.pending_keysounds.is_empty());
    advance(&mut s, 4_000_000, &mut ScheduledSoundQueue::new());
    assert_eq!(s.score.ex_score(), 4);
}

#[test]
fn selected_media_extends_the_optional_result_wait() {
    let mut session = session_with_autoplay(imported(
        "#00011:01\n#CONDITIONAL 1\n#WHEN AUTO==1\n#00501:01\n#DEFAULT\n#ENDCONDITIONAL",
    ));
    session.result_wait_end_time = Some(TimeUs(0));
    advance(&mut session, 3_000_000, &mut ScheduledSoundQueue::new());
    assert_eq!(session.result_wait_end_time, Some(TimeUs(10_000_000)));
    assert!(!should_finish(&session, TimeUs(3_000_000)));
}

#[test]
fn pending_branch_prevents_full_combo_and_result_settlement() {
    let mut s = session_with_autoplay(imported(
        "#00011:01\n#CONDITIONAL 3\n#WHEN AUTO==1\n#00411:01\n#DEFAULT\n#ENDCONDITIONAL",
    ));
    let mut audio = ScheduledSoundQueue::new();
    advance(&mut s, 0, &mut audio);
    assert!(s.full_combo_started_at.is_none());
    assert!(!result_is_settled(&s, TimeUs(100_000_000)));
    assert!(!should_finish(&s, TimeUs(100_000_000)));
    advance(&mut s, 9_000_000, &mut audio);
    assert_eq!(s.scored_total_notes, 2);
    assert_eq!(s.score.ex_score(), 4);
    assert!(s.full_combo_started_at.is_some());
}

fn conditional_battle(independent: bool, threshold: u32) -> GameSession {
    let body = if independent {
        format!(
            "#00011:01\n#CONDITIONAL 3\n#WHEN COMBO>={threshold}\n#00411:01\n#DEFAULT\n#ENDCONDITIONAL"
        )
    } else {
        format!(
            "#PLAYER 3\n#00011:01\n#00021:01\n#CONDITIONAL 3\n#WHEN COMBO>={threshold}\n#00411:01\n#00421:01\n#DEFAULT\n#ENDCONDITIONAL"
        )
    };
    let mut session = session_with_autoplay(imported(&body));
    if independent {
        let mut rival = super::result_settlement::independent_replay(
            session_with_autoplay(imported(&body)),
            ReplayPlayer::default(),
        );
        rival.replay_player = None;
        rival.autoplay = Some(AutoplayController::default());
        session.opponent.independent = Some(rival);
    } else {
        session.display_only_lane_mask[Lane::Key8.index()] = true;
        session.scored_total_notes = crate::score::scored_note_count_excluding_lanes(
            &session.chart,
            &session.display_only_lane_mask,
        );
        session.opponent.score = Some(ScoreState::default());
        session.opponent.gauge = Some(GaugeState::new(
            bmz_core::clear::GaugeType::Normal,
            160.0,
            session.scored_total_notes,
        ));
    }
    session
}

#[test]
fn empty_final_branch_starts_both_timers_at_the_decision_even_after_a_stall() {
    for independent in [false, true] {
        for split in [false, true] {
            let mut session = conditional_battle(independent, 2);
            let mut audio = ScheduledSoundQueue::new();
            if split {
                advance(&mut session, 0, &mut audio);
            }
            advance(&mut session, 7_000_000, &mut audio);
            let rival = session.opponent.display_state(session.scored_total_notes).unwrap();
            assert_eq!(session.full_combo_started_at, Some(TimeUs(6_000_000)), "split={split}");
            assert_eq!(
                rival.full_combo_elapsed_ms(TimeUs(7_000_000)),
                Some(1_000),
                "independent={independent} split={split}"
            );
        }
    }
}

#[test]
fn viewer_prefix_waits_for_an_independent_opponents_own_branch() {
    let mut session = session_with_autoplay(imported("#00011:01"));
    session.opponent = conditional_battle(true, 1).opponent;
    prepare_viewer_seek(&mut session, TimeUs(1_000_000));
    assert_eq!(session.full_combo_started_at, Some(TimeUs(1_000_000)));
    let rival = session.opponent.independent.as_ref().unwrap();
    assert_eq!(rival.score.combo, 1);
    assert_eq!(rival.full_combo_started_at, None);
}

#[test]
fn both_battle_timers_wait_for_the_branch_and_its_last_note() {
    for independent in [false, true] {
        let mut session = conditional_battle(independent, 1);
        let mut audio = ScheduledSoundQueue::new();
        for (time, total, combo, expected) in [
            (0, 1, 1, None),
            (6_000_000, 2, 1, None),
            (8_000_000, 2, 2, Some(0)),
            (9_000_000, 2, 2, Some(1_000)),
        ] {
            advance(&mut session, time, &mut audio);
            let rival = session.opponent.display_state(session.scored_total_notes).unwrap();
            assert_eq!((rival.total_notes, rival.score.combo), (total, combo));
            assert_eq!(
                rival.full_combo_elapsed_ms(TimeUs(time)),
                expected,
                "independent={independent} t={time}"
            );
            assert_eq!(session.full_combo_started_at, expected.map(|_| TimeUs(8_000_000)));
        }
    }
}

#[test]
fn independent_replay_missing_the_added_note_never_starts_full_combo() {
    let body = "#00011:01\n#CONDITIONAL 3\n#WHEN COMBO>=1\n#00411:01\n#DEFAULT\n#ENDCONDITIONAL";
    let mut session = session_with_autoplay(imported(body));
    let events =
        [(InputKind::Press, 0), (InputKind::Release, 100_000)].map(|(kind, time)| ReplayEvent {
            applied_after: None,
            lane: Lane::Key1,
            kind,
            time: TimeUs(time),
            device_kind: InputDeviceKind::Keyboard,
            scratch_direction: None,
        });
    let mut replay = ReplayPlayer::new(events.into());
    replay.branch_decisions = Some(vec![bmz_core::replay::BranchDecision {
        block: 0,
        branch: 0,
        time: TimeUs(6_000_000),
    }]);
    let mut rival =
        super::result_settlement::independent_replay(session_with_autoplay(imported(body)), replay);
    rival.conditional =
        super::super::conditional::ConditionalRuntime::from_player(rival.replay_player.as_ref());
    session.opponent.independent = Some(rival);
    let mut audio = ScheduledSoundQueue::new();
    advance(&mut session, 0, &mut audio);
    let rival = session.opponent.independent.as_ref().unwrap();
    assert_eq!(rival.score.combo, 1);
    assert_eq!(rival.full_combo_started_at, None);
    advance(&mut session, 9_000_000, &mut audio);
    let rival = session.opponent.independent.as_ref().unwrap();
    assert_eq!((rival.scored_total_notes, rival.score.bp()), (2, 1));
    assert_eq!(rival.full_combo_started_at, None);
    assert_eq!(session.full_combo_started_at, Some(TimeUs(8_000_000)));
}

#[test]
fn started_ln_keeps_original_endpoint() {
    let body = "#LNOBJ ZZ\n#00011:01\n#CONDITIONAL 1\n#WHEN AUTO==1\n#00211:ZZ\n#DEFAULT\n#00311:ZZ\n#ENDCONDITIONAL";
    let mut s = session_with_autoplay(imported(body));
    advance(&mut s, 8_000_000, &mut ScheduledSoundQueue::new());
    assert_eq!(s.chart.long_notes[0].end_time, TimeUs(6_000_000));
    assert_eq!(s.score.ex_score(), 2);
    assert_eq!(s.score.bp(), 0);
}

#[test]
fn undecided_branch_blocks_audio_lookahead_and_common_bgm_is_not_repeated() {
    let body = "#00101:01\n#CONDITIONAL 1\n#WHEN AUTO==1\n#00101:02\n#00211:01\n#DEFAULT\n#00101:01\n#00211:01\n#ENDCONDITIONAL";
    let mut s = session_with_autoplay(imported(body));
    let old_sound = s.chart.sounds.iter().find(|a| a.path.ends_with("a.wav")).unwrap().id;
    let new_sound = s.chart.sounds.iter().find(|a| a.path.ends_with("b.wav")).unwrap().id;
    let mut audio = ScheduledSoundQueue::new();
    advance(&mut s, 1_950_000, &mut audio);
    assert_eq!(audio.drain_all().count(), 0);
    advance(&mut s, 2_000_000, &mut audio);
    advance(&mut s, 2_020_000, &mut audio);
    let sounds: Vec<_> = audio.drain_all().collect();
    assert_eq!(sounds.iter().filter(|event| event.sound_id == old_sound).count(), 1);
    assert_eq!(sounds.iter().filter(|event| event.sound_id == new_sound).count(), 1);
}

#[test]
fn stalled_update_queues_bgm_and_auto_keysounds_before_each_branch_boundary() {
    let body = concat!(
        "#00001:00000000000000000000000000000001\n", // 1.875s
        "#00011:0000000000000002\n",                 // 1.75s
        "#CONDITIONAL 1\n#WHEN AUTO==1\n",
        "#00101:01000000000000000000000000000001\n", // 2s and 3.875s
        "#00111:00000000000000000000000000000002\n", // 3.875s
        "#DEFAULT\n#00101:02\n#ENDCONDITIONAL\n",
        "#CONDITIONAL 2\n#WHEN AUTO==1\n",
        "#00201:01\n#00211:02\n", // 4s
        "#DEFAULT\n#00201:02\n#ENDCONDITIONAL",
    );
    let mut session = session_with_autoplay(imported(body));
    session.audio_clock.schedule_ahead = true;
    let bgm = session.chart.sounds.iter().find(|asset| asset.path.ends_with("a.wav")).unwrap().id;
    let key = session.chart.sounds.iter().find(|asset| asset.path.ends_with("b.wav")).unwrap().id;
    let mut audio = ScheduledSoundQueue::new();
    advance(&mut session, 1_600_000, &mut audio);
    assert_eq!(audio.drain_all().count(), 0);
    advance(&mut session, 4_010_000, &mut audio);
    advance(&mut session, 4_020_000, &mut audio);
    let mut sounds = audio
        .drain_all()
        .map(|sound| (sound.start_frame, sound.sound_id.0, sound.catch_up))
        .collect::<Vec<_>>();
    sounds.sort_unstable();
    assert_eq!(session.conditional.decisions.len(), 2);
    let mut expected = [
        (84_000, key.0, false),
        (90_000, bgm.0, true),
        (96_000, bgm.0, true),
        (186_000, bgm.0, true),
        (186_000, key.0, false),
        (192_000, bgm.0, true),
        (192_000, key.0, false),
    ];
    expected.sort_unstable();
    assert_eq!(sounds, expected);
}

#[test]
fn multiple_tempo_branches_in_one_update_match_small_updates() {
    let body = "#BPM01 240\n#STOP01 192\n#CONDITIONAL 1\n#WHEN AUTO==1\n#00108:01\n#00109:01\n#00202:0.5\n#DEFAULT\n#ENDCONDITIONAL\n#CONDITIONAL 3\n#WHEN AUTO==1\n#00411:0101\n#DEFAULT\n#00411:01\n#ENDCONDITIONAL";
    let mut s = session_with_autoplay(imported(body));
    advance(&mut s, 8_000_000, &mut ScheduledSoundQueue::new());
    assert_eq!(s.conditional.decisions[0].time, TimeUs(2_000_000));
    assert_eq!(s.conditional.decisions[1].time, TimeUs(4_500_000));
    assert_eq!(s.scored_total_notes, 2);
    assert_eq!(s.score.ex_score(), 4);
}

#[test]
fn early_judged_future_note_is_kept_when_branch_removes_it() {
    let mut s = session_with_autoplay(imported(
        "#CONDITIONAL 1\n#WHEN AUTO==0\n#DEFAULT\n#00111:01\n#ENDCONDITIONAL",
    ));
    s.autoplay = None;
    s.conditional.pending_inputs.push(InputEvent {
        lane: Lane::Key1,
        kind: InputKind::Press,
        time: TimeUs(1_990_000),
        source: InputSource::Human,
        device_kind: InputDeviceKind::Keyboard,
        scratch_direction: None,
    });
    advance(&mut s, 2_010_000, &mut ScheduledSoundQueue::new());
    assert_eq!(s.conditional.decisions[0].branch, 0);
    assert_eq!(s.scored_total_notes, 1);
    assert_eq!(s.score.ex_score(), 2);
    assert_eq!(s.score.bp(), 0);
}

#[test]
fn hcn_gauge_before_branch_matches_fine_updates() {
    for measure in [1, 4] {
        let body = format!(
            "#LNMODE 3\n#00051:01\n#00351:01\n#CONDITIONAL {measure}\n#WHEN GAUGE>=20\n#00512:01\n#DEFAULT\n#00512:0101\n#ENDCONDITIONAL"
        );
        let evaluation = measure * 2_000_000;
        let mut values = Vec::new();
        for step in [1_000, evaluation] {
            let mut s = session_with_autoplay(imported(&body));
            s.autoplay = None;
            s.gauge =
                GaugeState::new(bmz_core::clear::GaugeType::Normal, 1.0, s.scored_total_notes);
            s.replay_player = Some(ReplayPlayer::new(vec![
                bmz_core::replay::ReplayEvent {
                    applied_after: None,
                    lane: Lane::Key1,
                    kind: InputKind::Press,
                    time: TimeUs(0),
                    device_kind: InputDeviceKind::Keyboard,
                    scratch_direction: None,
                },
                bmz_core::replay::ReplayEvent {
                    applied_after: None,
                    lane: Lane::Key1,
                    kind: InputKind::Release,
                    time: TimeUs(1_000_000),
                    device_kind: InputDeviceKind::Keyboard,
                    scratch_direction: None,
                },
            ]));
            let mut t = 0;
            let mut audio = ScheduledSoundQueue::new();
            while t < evaluation {
                advance(&mut s, t, &mut audio);
                t += step;
            }
            advance(&mut s, evaluation, &mut audio);
            values.push((s.gauge.current().value, s.conditional.decisions[0].branch));
        }
        assert_eq!(values[0], values[1]);
    }
}

#[test]
fn zero_default_denominator_rate_is_one_hundred() {
    let mut session = session_with_autoplay(imported(
        "#CONDITIONAL 0\n#WHEN RATE==100\n#00111:01\n#DEFAULT\n#ENDCONDITIONAL",
    ));
    advance(&mut session, 4_000_000, &mut ScheduledSoundQueue::new());
    assert_eq!(session.conditional.reference_total, Some(0));
    assert_eq!(session.conditional.decisions[0].branch, 0);
    assert_eq!(session.score.ex_score(), 2);
}

#[test]
fn battle_players_select_independently_before_same_time_inputs() {
    for step in [1_000, 9_000_000] {
        let body = "#00011:01\n#00111:01\n#CONDITIONAL 1\n#WHEN COMBO>=1\n#00212:0101\n#DEFAULT\n#00212:01\n#ENDCONDITIONAL";
        let mut session = session_with_autoplay(imported(body));
        session.opponent.independent = Some(super::result_settlement::independent_replay(
            session_with_autoplay(imported(body)),
            ReplayPlayer::new(Vec::new()),
        ));
        let mut audio = ScheduledSoundQueue::new();
        let mut time = 0;
        while time < 9_000_000 {
            advance(&mut session, time, &mut audio);
            time += step;
        }
        advance(&mut session, 9_000_000, &mut audio);
        let opponent = session.opponent.independent.as_ref().unwrap();
        assert_eq!(session.conditional.decisions[0].branch, 0);
        assert_eq!(opponent.conditional.decisions[0].branch, 1);
        assert_eq!(session.scored_total_notes, 4);
        assert_eq!(opponent.scored_total_notes, 3);
        assert_eq!(session.score.ex_score(), 8);
        assert_eq!(opponent.score.bp(), 3);
    }
}

#[test]
fn negative_offset_queues_branch_bgm_when_the_audio_reaches_the_branch() {
    let body =
        "#00211:01\n#CONDITIONAL 1\n#WHEN AUTO==1\n#00101:02\n#DEFAULT\n#00101:01\n#ENDCONDITIONAL";
    let mut s = session_with_autoplay(imported(body));
    s.autoplay = None;
    s.offsets.input_offset_us = -50_000;
    s.audio_clock.schedule_ahead = true;
    let mut audio = ScheduledSoundQueue::new();
    advance(&mut s, 1_999_000, &mut audio);
    assert_eq!(audio.drain_all().count(), 0);
    // Scoring still runs 53ms behind, but the branch and its BGM follow the audio.
    let runtime = crate::runtime::GameplayRuntime::new(s);
    assert_eq!(
        runtime.next_wake_after(std::time::Duration::from_millis(2)),
        std::time::Duration::from_millis(1)
    );
    let mut s = runtime.session;
    advance(&mut s, 2_000_000, &mut audio);
    let sounds: Vec<_> = audio.drain_all().collect();
    assert_eq!(s.conditional.decisions.len(), 1);
    assert_eq!(sounds.len(), 1);
    assert_eq!(sounds[0].start_frame, 96_000);
}

/// An LR2 non-class course gauge built, as at the start of a play, from
/// `notes` scored notes.
fn lr2_course_gauge(mode: GaugeAutoShiftMode, notes: u32) -> GaugeState {
    GaugeState::for_play(
        GaugeType::Normal,
        mode,
        200.0,
        notes,
        GaugeRules {
            property: Default::default(),
            rule_mode: RuleMode::Lr2,
            key_mode: bmz_core::key_mode::RuleKeyMode::K7,
            legacy_beatoraja_gauge: false,
            assist_easy_equal_damage: false,
            legacy_course: Some(LegacyCourseType::Other),
        },
    )
}

fn course_hp(gauge: &GaugeState) -> Vec<(GaugeType, f64)> {
    gauge.gauges.iter().map(|g| (g.definition.gauge_type, g.legacy_hp.unwrap())).collect()
}

#[test]
fn lr2_course_judges_move_the_gauge_once_a_branch_brings_notes_to_an_empty_stage() {
    let chart =
        imported("#CONDITIONAL 0\n#WHEN RATE==100\n#00211:0101010101\n#DEFAULT\n#ENDCONDITIONAL");
    for replay in [false, true] {
        let mut session = session_with_autoplay(chart.clone());
        session.autoplay = None;
        session.rule_mode = RuleMode::Lr2;
        session.gauge = lr2_course_gauge(GaugeAutoShiftMode::BestClear, 0);
        session.opponent.gauge = Some(lr2_course_gauge(GaugeAutoShiftMode::Off, 0));
        // HP carried from the stage before.
        let mut carried = session.gauge.carry_values();
        for value in &mut carried {
            value.legacy_hp = Some(50.000000001);
            value.value = 50.0;
        }
        session.gauge.set_initial_values(&carried);
        if replay {
            session.replay_player = Some(ReplayPlayer {
                branch_decisions: Some(vec![bmz_core::replay::BranchDecision {
                    block: 0,
                    branch: 0,
                    time: TimeUs(1),
                }]),
                ..Default::default()
            });
            session.conditional = super::super::conditional::ConditionalRuntime::from_player(
                session.replay_player.as_ref(),
            );
        }
        let mut audio = ScheduledSoundQueue::new();
        advance(&mut session, 1_000_000, &mut audio);
        assert_eq!(session.scored_total_notes, 5);
        assert!(course_hp(&session.gauge).iter().all(|&(_, hp)| hp == 50.000000001));
        advance(&mut session, 12_000_000, &mut audio);

        // Five POORs: -2, -2, -10 and -100 a note.
        let hp = course_hp(&session.gauge);
        for (gauge_type, loss) in [(GaugeType::Easy, 8.0), (GaugeType::Normal, 10.0)] {
            let value = hp.iter().find(|(t, _)| *t == gauge_type).unwrap().1;
            assert!((value - (50.000000001 - loss)).abs() < 1e-9, "{gauge_type:?} {value}");
        }
        // HARD: -10 a note, at 0.6 from HP 30. HAZARD dies on the first.
        let hard = hp.iter().find(|(t, _)| *t == GaugeType::Hard).unwrap().1;
        assert!((hard - 12.000000001).abs() < 1e-9, "{hard}");
        assert_eq!(hp.iter().find(|(t, _)| *t == GaugeType::Hazard).unwrap().1, 0.0);
        assert_eq!(session.gauge.selected, GaugeType::Hard);
    }
}

#[test]
fn a_branch_keeps_the_lr2_course_damage_of_a_stage_that_started_with_notes() {
    for (branch, notes) in [("", 0), ("#00211:0101\n", 2)] {
        let mut session = session_with_autoplay(imported(&format!(
            "#00111:01\n#CONDITIONAL 1\n#WHEN COMBO>=0\n{branch}#DEFAULT\n#00211:01\n#ENDCONDITIONAL"
        )));
        session.rule_mode = RuleMode::Lr2;
        session.gauge = lr2_course_gauge(GaugeAutoShiftMode::Off, 2);
        let initial = session.gauge.clone();
        advance(&mut session, 3_000_000, &mut ScheduledSoundQueue::new());
        assert_eq!(session.scored_total_notes, 1 + notes);
        let damage = |gauge: &GaugeState| {
            gauge.gauges.iter().map(|g| g.definition.legacy).collect::<Vec<_>>()
        };
        assert_eq!(damage(&session.gauge), damage(&initial));
    }
}

#[test]
fn a_branch_to_a_stage_still_without_notes_keeps_the_zero_table() {
    let mut session = session_with_autoplay(imported(
        "#CONDITIONAL 0\n#WHEN COMBO>=0\n#00201:01\n#DEFAULT\n#ENDCONDITIONAL",
    ));
    session.rule_mode = RuleMode::Lr2;
    session.gauge = lr2_course_gauge(GaugeAutoShiftMode::Off, 0);
    advance(&mut session, 1_000_000, &mut ScheduledSoundQueue::new());
    assert_eq!(session.scored_total_notes, 0);
    assert!(session.gauge.gauges.iter().all(|g| g.definition.legacy.unwrap().damage == [0.0; 6]));
}
