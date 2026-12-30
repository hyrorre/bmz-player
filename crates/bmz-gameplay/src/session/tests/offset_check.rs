//! A measuring play for the audio offset check: judged, but a note nobody
//! pressed shows nothing.

use super::*;
use crate::input::backend::{
    BufferedInputBackend, DeviceId, DeviceInputEvent, DeviceTimestamp, PhysicalControl,
};
use crate::input::binding::{BindingEntry, LaneBinding};

fn key(name: &str) -> PhysicalControl {
    PhysicalControl::KeyboardKey(name.to_string())
}

/// A note on Key1 at 1 s and on Key2 at 1.4 s, Z and Up bound to Key1.
fn measuring_session(rule_mode: RuleMode, presses: &[&str]) -> GameSession {
    let mut chart = chart_with_keysound();
    let mut note = chart.lane_notes[Lane::Key1.index()][0].clone();
    note.time = TimeUs(1_000_000);
    chart.lane_notes[Lane::Key1.index()] = vec![note.clone()];
    note.id = NoteId(2);
    note.lane = Lane::Key2;
    note.time = TimeUs(1_400_000);
    chart.lane_notes[Lane::Key2.index()] = vec![note];
    chart.total_notes = 2;
    chart.end_time = TimeUs(600_000_000);
    let mut session = session_with_autoplay(chart);
    session.autoplay = None;
    session.judge = JudgeEngine::new_with_rule_mode(session.base_judge_window, rule_mode)
        .with_chart_index(session.chart.clone());
    session.rule_mode = rule_mode;
    session.offsets = PlayOffsets { input_offset_us: 3_000, visual_offset_us: 50_000 };
    session.audio_clock.running = true;
    let mut backend = BufferedInputBackend::default();
    for &name in presses {
        backend.push(DeviceInputEvent {
            device: DeviceId(1),
            control: key(name),
            kind: InputKind::Press,
            // Taken as the time of the frame that reads it.
            timestamp: DeviceTimestamp::Unknown,
            bounce_policy: Default::default(),
        });
    }
    let entries = ["Z", "Up"]
        .map(|name| BindingEntry {
            device: None,
            control: key(name),
            lane: Lane::Key1,
            scratch_direction: None,
        })
        .to_vec();
    session.input_system = InputSystem {
        backend: Box::new(backend),
        translator: Box::new(DefaultInputTranslator { binding: LaneBinding { entries } }),
        bounce_filter: Default::default(),
    };
    session
}

fn advance_to(session: &mut GameSession, time_us: u64) {
    session.audio_clock.current_frame = Arc::new(AtomicU64::new(time_us * 48 / 1_000));
    advance_session_frame(session, &mut TestAudio::default());
}

#[test]
fn a_press_is_judged_with_the_input_offset_and_a_missed_note_shows_nothing() {
    for rule_mode in [RuleMode::Beatoraja, RuleMode::Lr2Oraja, RuleMode::Dx, RuleMode::Lr2] {
        let mut session = measuring_session(rule_mode, &["Z"]);
        session.use_for_offset_check(Vec::new());
        // Read at 1.01 s, 3 ms later with the input offset.
        advance_to(&mut session, 1_010_000);
        advance_to(&mut session, 1_020_000);
        assert_eq!(session.hit_error_ring.sequence, 1, "{rule_mode:?}");
        // The visual offset has no part in it.
        assert_eq!(session.recent_judgements[0].delta, TimeUs(13_000), "{rule_mode:?}");
        assert!(session.lane_keyon_started_at[Lane::Key1.index()].is_some());
        let gauge = session.gauge.current().value;
        let judged = format!("{:?}", session.score.judges);

        advance_to(&mut session, 3_000_000);
        assert_eq!(format!("{:?}", session.score.judges), judged, "{rule_mode:?}");
        assert_eq!((session.score.past_notes, session.score.combo), (1, 1), "{rule_mode:?}");
        assert_eq!(session.gauge.current().value, gauge);
        assert_eq!(session.hit_error_ring.sequence, 1, "{rule_mode:?}");
        assert!(session.full_combo_started_at.is_none());
        assert_ne!(session.state, PlayState::Failed);
    }

    // The same misses count in an ordinary play.
    let mut session = measuring_session(RuleMode::Beatoraja, &[]);
    advance_to(&mut session, 3_000_000);
    assert_eq!(session.score.past_notes, 2);
}

#[test]
fn an_ignored_control_does_not_reach_its_lane() {
    let mut session = measuring_session(RuleMode::Beatoraja, &["Up"]);
    session.use_for_offset_check(vec![key("Up")]);
    advance_to(&mut session, 1_000_000);
    advance_to(&mut session, 1_020_000);
    assert_eq!(session.hit_error_ring.sequence, 0);
    assert!(session.lane_keyon_started_at[Lane::Key1.index()].is_none());
    assert!(session.replay_recorder.events.is_empty());
}

#[test]
fn a_measuring_play_adjusts_no_offset_and_adds_no_guide_sound() {
    let mut session = measuring_session(RuleMode::Beatoraja, &[]);
    session.input_offset_auto_adjust_enabled = true;
    session.input_offset_auto_adjust = Some(Default::default());
    session.pending_input_offset_delta_us = 1_000;
    session.guide_se_enabled = true;
    session.use_for_offset_check(Vec::new());
    assert!(!session.input_offset_auto_adjust_enabled && !session.guide_se_enabled);
    assert!(session.input_offset_auto_adjust.is_none());
    assert_eq!(session.pending_input_offset_delta_us, 0);
}
