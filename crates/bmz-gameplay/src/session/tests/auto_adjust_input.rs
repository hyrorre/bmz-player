//! Automatic timing adjustment of the input offset.

use bmz_core::input::InputKind::{Press, Release};

use super::legacy::{judge_counts, taps_chart};
use super::legacy_progression::press_on;
use super::legacy_replay::drive;
use super::rule_comparison::{compare, manual};
use super::*;
use crate::rule::RuleMode::{self, Beatoraja, Lr2};

const SPACING_US: i64 = 200_000;

fn chart(notes: i64) -> PlayableChart {
    let taps: Vec<_> = (1..=notes).map(|note| (Lane::Key1, note * SPACING_US)).collect();
    taps_chart(&taps)
}

fn adjusting(chart: &PlayableChart, rule: RuleMode) -> GameSession {
    let mut session = manual(Arc::new(chart.clone()), rule);
    session.input_offset_auto_adjust = Some(InputOffsetAutoAdjustState::default());
    session.input_offset_auto_adjust_target = OffsetAutoAdjustTarget::Input;
    session
}

/// Plays one note `late_us` after it, as the translator would time the press.
fn hit(session: &mut GameSession, note: i64, late_us: i64) {
    let at = note * SPACING_US + late_us + session.offsets.input_offset_us;
    session.conditional.pending_inputs.push(press_on(Lane::Key1, Press, at));
    session.conditional.pending_inputs.push(press_on(Lane::Key1, Release, at + 20_000));
    drive(session, &[note * SPACING_US + 90_000]);
}

fn offsets(session: &GameSession) -> (i64, i64) {
    (session.offsets.input_offset_us, session.offsets.visual_offset_us)
}

#[test]
fn a_bias_moves_the_input_offset_at_the_start_of_the_next_update() {
    let chart = chart(30);
    for (late_us, step_us) in [(10_000, -1_000), (-10_000, 1_000)] {
        let mut session = adjusting(&chart, Beatoraja);
        compare(&mut session, Lr2);
        session.offsets.visual_offset_us = 7_000;
        // Ten samples per batch for a chart this short.
        for note in 1..=10 {
            hit(&mut session, note, late_us);
        }
        // The update that completed the batch judged with one offset.
        assert_eq!(session.offsets.input_offset_us, 0);
        assert_eq!(session.pending_input_offset_delta_us, step_us);
        assert_eq!(offsets(&session.comparisons[0].session), offsets(&session));

        drive(&mut session, &[2_100_000]);
        assert_eq!(session.offsets.input_offset_us, step_us);
        assert_eq!(session.offsets.visual_offset_us, 7_000);
        assert_eq!(session.pending_input_offset_delta_us, 0);
        assert_eq!(offsets(&session.comparisons[0].session), offsets(&session));
    }
}

#[test]
fn the_input_offset_stops_at_its_limits() {
    let chart = chart(20);
    for (limit, late_us) in
        [(INPUT_OFFSET_AUTO_ADJUST_MIN_US, 10_000), (INPUT_OFFSET_AUTO_ADJUST_MAX_US, -10_000)]
    {
        let mut session = adjusting(&chart, Beatoraja);
        session.offsets.input_offset_us = limit;
        for _ in 0..10 {
            input::apply_input_offset_auto_adjust(&mut session, TimeUs(late_us));
        }
        drive(&mut session, &[100_000]);
        assert_eq!(session.offsets.input_offset_us, limit);
    }
}

#[test]
fn a_constant_delay_is_cancelled_to_within_the_dead_band() {
    let chart = chart(450);
    for late_us in [20_000, -20_000] {
        let mut session = adjusting(&chart, Beatoraja);
        for note in 1..=450 {
            hit(&mut session, note, late_us);
        }
        let error_us = late_us + session.offsets.input_offset_us;
        assert!(error_us.abs() < 2_000, "{error_us}");
        assert_eq!(session.offsets.visual_offset_us, 0);
    }
}

#[test]
fn a_replay_of_an_adjusted_play_judges_the_same() {
    let chart = chart(200);
    for (rule, other) in [(Beatoraja, Lr2), (Lr2, Beatoraja)] {
        let mut live = adjusting(&chart, rule);
        compare(&mut live, other);
        for note in 1..=200 {
            // Around the PGREAT edge, so that the moving offset changes judgements.
            hit(&mut live, note, 24_000 + (note % 7) * 1_000);
        }
        assert!(live.offsets.input_offset_us <= -5_000, "{}", live.offsets.input_offset_us);

        let mut replay = manual(Arc::new(chart.clone()), rule);
        replay.replay_player = Some(ReplayPlayer {
            late_batch_starts: live.replay_recorder.late_batch_starts.clone(),
            input_grace: live.replay_recorder.input_grace.clone(),
            ..ReplayPlayer::new(live.replay_recorder.events.clone())
        });
        compare(&mut replay, other);
        for note in 1..=200 {
            drive(&mut replay, &[note * SPACING_US + 90_000]);
        }
        assert_eq!(judge_counts(&replay), judge_counts(&live), "{rule:?}");
        assert_eq!(replay.score.ex_score(), live.score.ex_score());
        let (a, b) = (&replay.comparisons[0].session, &live.comparisons[0].session);
        assert_eq!(judge_counts(a), judge_counts(b), "{rule:?}");
        assert_eq!(a.score.ex_score(), b.score.ex_score());
    }
}
