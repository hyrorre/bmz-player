use super::conditional::{advance, imported};
use super::*;
use bmz_audio_contract::queue::ScheduledSoundQueue;

#[test]
fn free_zone_replaces_inner_judgements_with_one_score_and_display_event() {
    for body in ["#001SF:01", "#001SF:01\n#00116:01010000"] {
        let mut session = session_with_autoplay(imported(body));
        let mut audio = ScheduledSoundQueue::new();
        advance(&mut session, 5_000_000, &mut audio);
        assert_eq!(session.scored_total_notes, 1);
        assert_eq!(session.score.ex_score(), 2);
        assert_eq!(session.score.combo, 1);
        assert_eq!(session.score.bp(), 0);
        assert_eq!(session.result_judgements.len(), 1);
        let zone = &session.chart.metadata.free_zones[0];
        assert!(session.result_judgements.contains_key(&zone.note_id));
    }
}

#[test]
fn free_zone_press_and_settlement_do_not_feed_timing_auto_adjust() {
    let chart = imported("#001SF:01\n#00116:01000000");
    let zone = &chart.metadata.free_zones[0];
    let inner = chart.note_by_id(zone.inner_notes[0]).unwrap();
    let inner_id = inner.id;
    let zone_id = zone.note_id;
    let press = InputEvent { lane: inner.lane, ..human_press(TimeUs(inner.time.0 + 2_000)) };
    let end_press = InputEvent { lane: zone.lane, ..human_press(zone.end_time) };
    let mut session = session_with_autoplay(chart);
    session.autoplay = None;
    let empty = Some(InputOffsetAutoAdjustState::default());
    session.input_offset_auto_adjust = empty;

    process_session_input(&mut session, press);
    assert_eq!(session.judge.core.judged_notes.get(&inner_id), Some(&Judge::PGreat));
    assert_eq!(session.input_offset_auto_adjust, empty);

    let events = process_session_input(&mut session, end_press);
    assert!(events.iter().any(|event| event.note_id == Some(zone_id) && event.affects_score));
    assert_eq!(session.input_offset_auto_adjust, empty);
}

#[test]
fn free_zone_waits_for_normal_ln_moved_to_another_lane() {
    let mut chart = imported("#LNMODE 1\n#LNOBJ ZZ\n#001SF:01\n#00116:0100ZZ00");
    let zone = &chart.metadata.free_zones[0];
    let pair = &mut chart.long_notes[0];
    let zone_id = zone.note_id;
    let start_id = pair.start_note_id;
    let start = pair.start_time;
    let zone_end = zone.end_time;
    assert_eq!((start.0, zone_end.0, pair.end_time.0), (2_000_000, 2_500_000, 3_000_000));
    assert!(zone.inner_notes.contains(&start_id));

    // S-RANDOM EX leaves the zone on scratch while moving both LN endpoints.
    pair.lane = Lane::Key1;
    let (moved, remaining): (Vec<_>, Vec<_>) =
        std::mem::take(&mut chart.lane_notes[Lane::Scratch.index()])
            .into_iter()
            .partition(|note| zone.inner_notes.contains(&note.id));
    chart.lane_notes[Lane::Scratch.index()] = remaining;
    chart.lane_notes[Lane::Key1.index()] =
        moved.into_iter().map(|note| NoteEvent { lane: Lane::Key1, ..note }).collect();

    let mut session = session_with_autoplay(chart);
    session.autoplay = None;
    session.conditional.pending_inputs.push(human_press(start));
    let mut audio = ScheduledSoundQueue::new();
    advance(&mut session, zone_end.0, &mut audio);
    assert_eq!(session.judge.core.judged_notes.get(&start_id), Some(&Judge::PGreat));
    assert!(!session.result_judgements.contains_key(&zone_id));
    assert_eq!(session.score.past_notes, 0);

    let release = TimeUs(2_550_000);
    session.conditional.pending_inputs.push(human_release(release));
    advance(&mut session, release.0, &mut audio);
    assert_eq!(session.judge.core.judged_notes.get(&start_id), Some(&Judge::Bad));
    assert_eq!(session.result_judgements[&zone_id].judge, Judge::Good);
    assert_eq!(session.score.past_notes, 1);
    assert_eq!(session.score.ex_score(), 0);
}

#[test]
fn free_zone_inner_hcn_and_hln_do_not_apply_body_gauge() {
    for mode in [3, 4] {
        let mut session = session_with_autoplay(imported(&format!(
            "#LNMODE {mode}\n#LNOBJ ZZ\n#001SF:01\n#00116:01ZZ"
        )));
        session.gauge.set_initial_value(20.0);
        let mut audio = ScheduledSoundQueue::new();
        advance(&mut session, 2_450_000, &mut audio);
        assert_eq!(session.gauge.current().value, 20.0, "mode {mode}");
        assert_eq!(session.score.past_notes, 0);
        advance(&mut session, 5_000_000, &mut audio);
        assert_eq!(session.score.ex_score(), 2);
        assert_eq!(session.score.past_notes, 1);
    }
}

#[test]
fn missed_inner_notes_do_not_add_bp_or_play_miss_keysounds() {
    let mut session = session_with_autoplay(imported("#001SF:01\n#00116:01010000"));
    session.autoplay = None;
    session.play_keysound_on_miss = true;
    let mut audio = ScheduledSoundQueue::new();
    advance(&mut session, 5_000_000, &mut audio);
    assert_eq!(session.score.bp(), 1);
    assert_eq!(session.score.past_notes, 1);
    assert_eq!(session.result_judgements.len(), 1);
    assert_eq!(audio.drain_all().count(), 0);
}

#[test]
fn scratch_in_empty_zone_gives_good_without_empty_poor_or_fallback_sound() {
    let mut session = session_with_autoplay(imported("#001SF:01\n#00316:01"));
    session.autoplay = None;
    session
        .conditional
        .pending_inputs
        .push(InputEvent { lane: Lane::Scratch, ..human_press(TimeUs(2_200_000)) });
    let mut audio = ScheduledSoundQueue::new();
    advance(&mut session, 3_000_000, &mut audio);
    assert_eq!(session.score.total_good(), 1);
    assert_eq!(session.score.bp(), 0);
    assert_eq!(audio.drain_all().count(), 0);
}

#[test]
fn potion_crossing_uses_input_timestamps_even_in_one_large_frame() {
    for step in [1_000, 3_000_000] {
        let mut session = session_with_autoplay(imported("#001F1:0A\n#00312:01"));
        session.autoplay = None;
        session.gauge.set_initial_value(20.0);
        session
            .conditional
            .pending_inputs
            .extend([human_press(TimeUs(1_900_000)), human_release(TimeUs(2_100_000))]);
        let mut audio = ScheduledSoundQueue::new();
        let mut time = 0;
        while time < 3_000_000 {
            advance(&mut session, time, &mut audio);
            time += step;
        }
        advance(&mut session, 3_000_000, &mut audio);
        assert_eq!(session.gauge.current().value, 30.0);
        assert_eq!(session.score.ex_score(), 0);
        assert_eq!(session.score.past_notes, 0);
        assert_eq!(audio.drain_all().count(), 0);
    }
}

#[test]
fn potion_does_not_revive_zero_gauge_and_autoplay_does_not_collect_it() {
    let mut session = session_with_autoplay(imported("#001F1:0A\n#00312:01"));
    session.gauge.set_initial_value(20.0);
    advance(&mut session, 3_000_000, &mut ScheduledSoundQueue::new());
    assert_eq!(session.gauge.current().value, 20.0);
    session.gauge = GaugeState::new(bmz_core::clear::GaugeType::Hard, 160.0, 1);
    session.gauge.set_initial_value(0.0);
    session.gauge.apply_potion(100.0);
    assert_eq!(session.gauge.current().value, 0.0);
}

#[test]
fn dummy_notes_have_no_scoring_audio_or_hold_gauge() {
    let mut session = session_with_autoplay(imported(
        "#LNMODE 4\n#001H1:01\n#001J2:01\n#002J2:01\n#001L3:01\n#001N4:01",
    ));
    session.gauge.set_initial_value(50.0);
    let mut audio = ScheduledSoundQueue::new();
    advance(&mut session, 6_000_000, &mut audio);
    assert_eq!(session.scored_total_notes, 0);
    assert_eq!(session.score.ex_score(), 0);
    assert_eq!(session.score.bp(), 0);
    assert_eq!(session.gauge.current().value, 50.0);
    assert_eq!(audio.drain_all().count(), 0);
}
