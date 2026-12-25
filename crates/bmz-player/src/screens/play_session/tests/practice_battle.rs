use super::cases_04::{register_temp_bms, replay_opponent};
use super::replay_inputs::press;
use super::*;
use crate::screens::play_snapshot::{
    PlayRenderSnapshotCache, PlayfieldProjection, ProjectionClock, build_render_snapshot,
};
use bmz_core::judge::Judge;
use bmz_core::replay::ReplayEvent;
use bmz_gameplay::session::{advance_session_frame, natural_result_settled};
use bmz_render::snapshot::{LongBodyState, RenderSnapshot};

fn round(
    bms: &str,
    start_time_ms: u32,
    opponent: BattleOpponentOptions,
    mode: Option<LongNoteMode>,
) -> GameSession {
    let (path, db, id) = register_temp_bms(bms);
    let options = PlaySessionOptions {
        session_mode: SessionMode::Practice,
        battle_opponent: Some(opponent),
        ..Default::default()
    };
    let mut preloaded = preload_play_session_for_chart(&db, id, options.clone()).unwrap();
    std::fs::remove_file(path).unwrap();
    if let Some(mode) = mode {
        for chart in [&mut preloaded.chart, preloaded.opponent_chart.as_mut().unwrap()] {
            for pair in &mut Arc::make_mut(chart).long_notes {
                pair.mode = Some(mode);
            }
        }
    }
    build_practice_prepared_from_preloaded(
        preloaded,
        &ProfileConfig::new_default("default", "Default", 1),
        &PracticeProperty { start_time_ms, end_time_ms: 6000, ..Default::default() },
        options,
        Box::new(NullInputBackend),
    )
    .session
}

fn advance(session: &mut GameSession, now: TimeUs) {
    session.audio_clock.pause_at(now);
    advance_session_frame(session, &mut bmz_audio::queue::ScheduledSoundQueue::new());
}

fn project(session: &GameSession, now: TimeUs) -> RenderSnapshot {
    let cache = PlayRenderSnapshotCache::from_chart(&session.chart);
    let pool = PlayfieldProjection::pool(session, &cache);
    let mut snapshot = build_render_snapshot(session, now, &[], None);
    pool[0].project(&mut snapshot, now, &mut ProjectionClock::default());
    snapshot
}

#[test]
fn practice_battle_replay_keeps_the_original_targets_on_both_section_edges() {
    use bmz_gameplay::judge::model::JudgeAlgorithm;

    let before = format!("{}010000", "00".repeat(197));
    let (path, db, id) = register_temp_bms(&format!(
        "#TITLE Edges\n#BPM 120\n#00019:01\n#00011:{before}\n#00111:01\n#00112:01\n\
         #00113:{before}\n#00213:01\n#00114:{before}\n#00415:01\n"
    ));
    // At 1970 ms and 4000 ms, one press hits a removed tap exactly, the
    // other legitimately hits a kept tap 30 ms early or late.
    let options = PlaySessionOptions {
        session_mode: SessionMode::Practice,
        battle_opponent: Some(replay_opponent(ReplayPlayer {
            input_excludes_start_margin: true,
            judge_algorithm: Some(JudgeAlgorithm::Duration),
            events: vec![
                press(Lane::Key1, 1_970_000),
                press(Lane::Key2, 1_970_000),
                press(Lane::Key3, 4_000_000),
                press(Lane::Key4, 4_000_000),
            ],
            ..Default::default()
        })),
        ..Default::default()
    };
    let preloaded = preload_play_session_for_chart(&db, id, options.clone()).unwrap();
    std::fs::remove_file(path).unwrap();
    let original = preloaded.opponent_chart.as_ref().unwrap();
    let start = original.notes_for_lane(Lane::Key2)[0].time;
    let end = original.notes_for_lane(Lane::Key3)[1].time;
    let section = PracticeProperty {
        start_time_ms: (start.0 / 1000) as u32,
        end_time_ms: (end.0 / 1000) as u32,
        ..Default::default()
    };
    let mut prepared = build_practice_prepared_from_preloaded(
        preloaded.clone_loaded_resources(),
        &ProfileConfig::new_default("default", "Default", 1),
        &section,
        options,
        Box::new(NullInputBackend),
    );
    let session = &mut prepared.session;
    advance(session, TimeUs(end.0 + 500_000));
    let rival = session.opponent.independent.as_ref().unwrap();
    assert_eq!(rival.scored_total_notes, 4);
    assert_eq!(rival.score.past_notes, 4);
    for (lane, i, expected) in [
        (Lane::Key1, 1, Judge::Poor),
        (Lane::Key2, 0, Judge::Great),
        (Lane::Key3, 0, Judge::Poor),
        (Lane::Key4, 0, Judge::Great),
    ] {
        let id = original.notes_for_lane(lane)[i].id;
        assert_eq!(rival.judge.core.judged_notes.get(&id), Some(&expected), "{lane:?}");
    }
    assert_eq!(rival.score.ex_score(), 2);
    assert_eq!(rival.display_chart().total_notes, 4);
    assert_eq!(rival.chart.total_notes, 8);
    assert!(natural_result_settled(session, TimeUs(end.0 + 500_000)));
}

#[test]
fn practice_battle_replay_ignores_excluded_hold_ticks_and_projects_the_kept_pair() {
    let release = |us| ReplayEvent { kind: InputKind::Release, ..press(Lane::Key1, us) };
    for mode in [LongNoteMode::Hcn, LongNoteMode::Hln] {
        let mut session = round(
            "#TITLE Holds\n#BPM 120\n#LNMODE 3\n#00151:01000001\n#00251:01000001\n#00319:01\n#00451:0101\n",
            3500,
            replay_opponent(ReplayPlayer::new(vec![
                press(Lane::Key1, 2_000_000),
                release(3_500_000),
                press(Lane::Key1, 4_000_000),
                release(5_500_000),
            ])),
            Some(mode),
        );
        let initial = session.opponent.independent.as_ref().unwrap().gauge.current().value;
        advance(&mut session, TimeUs(3_750_000));
        let rival = session.opponent.independent.as_ref().unwrap();
        assert_eq!(rival.chart.long_notes.len(), 3);
        assert_eq!(rival.display_chart().long_notes.len(), 1);
        assert_eq!(rival.gauge.current().value, initial, "{mode:?}");
        assert_eq!(rival.score.past_notes, 0);

        let now = TimeUs(4_500_000);
        advance(&mut session, now);
        assert!(session.opponent.independent.as_ref().unwrap().gauge.current().value > initial);
        let snapshot = project(&session, now);
        let body = snapshot.visible_long_notes.iter().find(|n| n.lane == Lane::Key8).unwrap();
        assert_eq!(body.mode, mode);
        assert_eq!(body.body_state, LongBodyState::Processing, "{mode:?}");

        advance(&mut session, TimeUs(5_800_000));
        let rival = session.opponent.independent.as_ref().unwrap();
        assert_eq!(rival.score.combo, rival.scored_total_notes);
        assert!(rival.full_combo_started_at.is_some(), "{mode:?}");
    }
}

#[test]
fn practice_battle_replay_retains_a_late_tap_on_the_opponent_judge_line() {
    let mut session = round(
        "#TITLE Retention\n#BPM 120\n#00111:01\n#00211:01\n#00319:01\n",
        3500,
        replay_opponent(ReplayPlayer::new(vec![press(Lane::Key1, 4_030_000)])),
        None,
    );
    session.note_retention = true;
    session.missed_note_fall = false;
    for (now, retained) in [(TimeUs(4_010_000), true), (TimeUs(4_040_000), false)] {
        advance(&mut session, now);
        let snapshot = project(&session, now);
        let notes = &snapshot.visible_notes[Lane::Key8.index()];
        assert_eq!(
            notes.iter().any(|note| note.time == TimeUs(4_000_000) && note.y == 0.0),
            retained,
            "{now:?}"
        );
    }
}

#[test]
fn practice_battle_hln_after_the_round_does_not_change_hazard_scoring() {
    let mut session = round(
        "#TITLE Hazard\n#BPM 120\n#00111:01\n#00212:01\n#00451:0101\n",
        2000,
        BattleOpponentOptions {
            gauge: Some(GaugeType::Hazard),
            ..replay_opponent(ReplayPlayer::new(vec![press(Lane::Key2, 4_000_000)]))
        },
        Some(LongNoteMode::Hln),
    );
    advance(&mut session, TimeUs(4_500_000));
    let rival = session.opponent.independent.as_ref().unwrap();
    assert!(rival.gauge.current_closes_play_on_zero());
    assert_eq!(rival.score.past_notes, 2);
    assert_eq!(rival.score.ex_score(), 2);
}

#[test]
fn practice_battle_waits_for_a_last_in_section_empty_poor() {
    let mut session = round(
        "#TITLE Empty poor\n#BPM 120\n#00111:01\n#00312:0001000000000000000000000000000000000000\n",
        2000,
        replay_opponent(ReplayPlayer::new(vec![
            press(Lane::Key1, 2_000_000),
            press(Lane::Key2, 5_700_000),
        ])),
        None,
    );
    advance(&mut session, TimeUs(3_000_000));
    assert!(!natural_result_settled(&session, TimeUs(3_000_000)));
    advance(&mut session, TimeUs(5_750_000));
    let rival = session.opponent.independent.as_ref().unwrap();
    assert_eq!(rival.score.judges.fast_empty_poor, 1);
    assert!(natural_result_settled(&session, TimeUs(5_750_000)));
}
