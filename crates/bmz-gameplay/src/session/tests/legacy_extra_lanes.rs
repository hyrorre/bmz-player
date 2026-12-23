//! O10-1: the LR2 poll visits the extra lanes of 24K / 48K (KEY15 and after, the wheels) in every
//! poll, with or without an input on them, so their misses and mines fall due and the play ends.
use bmz_chart::model::PlayableChart;
use bmz_core::clear::GaugeType;
use bmz_core::input::InputKind;
use bmz_core::lane::{KeyMode, Lane};
use bmz_core::replay::ReplayEvent;

use super::legacy::{
    advance_at, judge_counts, legacy_battle_host_with, legacy_human_session_with,
    legacy_replay_session, legacy_session, replay_event, run_in_three_updates, score_counts,
    taps_chart,
};
use super::legacy_progression::push_note;
use super::*;

const END: i64 = 12_000_000;

fn chart_of(mode: KeyMode, taps: &[(Lane, i64)], mines: &[(Lane, i64)]) -> PlayableChart {
    let mut chart = taps_chart(&taps.iter().map(|&(l, ms)| (l, ms * 1_000)).collect::<Vec<_>>());
    chart.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(mode);
    for (id, &(lane, ms)) in (100..).zip(mines) {
        push_note(&mut chart, lane, NoteKind::Mine, ms * 1_000, id, Some(10.0));
    }
    chart.total_notes = taps.len() as u32;
    chart.end_time = TimeUs(taps.iter().chain(mines).map(|&(_, ms)| ms * 1_000).max().unwrap_or(0));
    chart
}

fn presses(list: &[(Lane, i64, bool)]) -> Vec<ReplayEvent> {
    list.iter()
        .map(|&(lane, ms, down)| {
            replay_event(lane, if down { InputKind::Press } else { InputKind::Release }, ms, None)
        })
        .collect()
}

/// One way of playing the chart.
#[derive(Clone, Copy, Debug)]
enum Player {
    Replay,
    Auto,
    Opponent,
}

/// (judgements as (lane, judge, ms), counts, bp, finished, exhausted) of every update split;
/// the splits must agree.
type Result = (Vec<(Option<NoteId>, Judge, i64)>, [u32; 6], u32, bool, bool);

fn play(chart: &PlayableChart, events: &[ReplayEvent], player: Player) -> Result {
    let make = || match player {
        Player::Replay => legacy_replay_session(chart.clone(), events.to_vec()),
        Player::Auto => {
            let mut s = legacy_replay_session(chart.clone(), Vec::new());
            s.replay_player = None;
            s.autoplay = Some(crate::autoplay::AutoplayController::default());
            s
        }
        Player::Opponent => legacy_battle_host_with(
            chart.clone(),
            Some(events.to_vec()),
            GaugeState::new(GaugeType::Normal, 160.0, chart.total_notes),
        ),
    };
    let runs = run_in_three_updates(END, make);
    let results: Vec<Result> = runs
        .iter()
        .map(|(judgements, session)| {
            let (counts, bp, exhausted) = match player {
                Player::Opponent => {
                    let o = session.opponent.independent.as_ref().unwrap();
                    (score_counts(&o.score), o.score.bp(), o.judge.is_exhausted(&o.chart))
                }
                _ => (
                    judge_counts(session),
                    session.score.bp(),
                    session.judge.is_exhausted(&session.chart),
                ),
            };
            (
                judgements.iter().map(|j| (j.0, j.1, j.3 / 1_000)).collect(),
                counts,
                bp,
                session.state == PlayState::Finished,
                exhausted,
            )
        })
        .collect();
    for r in &results[1..] {
        assert_eq!(r, &results[0], "{player:?}: the update splits differ");
    }
    results.into_iter().next().unwrap()
}

#[test]
fn o10_1a_an_unplayed_note_on_key15_falls_due_and_the_play_ends() {
    let chart = chart_of(KeyMode::K24, &[(Lane::Key15, 2_000)], &[]);
    for player in [Player::Replay, Player::Opponent] {
        let (judgements, counts, bp, finished, exhausted) = play(&chart, &[], player);
        assert_eq!(counts, [0, 0, 0, 0, 1, 0], "{player:?}");
        assert_eq!(bp, 1, "{player:?}");
        if !matches!(player, Player::Opponent) {
            assert_eq!(judgements, vec![(Some(NoteId(1)), Judge::Poor, 2_201)], "{player:?}");
            assert!(finished, "{player:?}");
        }
        assert!(exhausted, "{player:?}");
    }
    // A human who presses nothing.
    let (mut human, _keys) = legacy_human_session_with(chart.clone(), &[("Z", Lane::Key15, None)]);
    let mut audio = TestAudio::default();
    for ms in (0..=12_000).step_by(100) {
        advance_at(&mut human, &mut audio, ms * 1_000);
    }
    assert_eq!(judge_counts(&human), [0, 0, 0, 0, 1, 0]);
    assert_eq!(human.state, PlayState::Finished);
}

#[test]
fn o10_1b_input_only_on_the_first_fourteen_lanes_still_polls_the_rest() {
    let chart = chart_of(KeyMode::K24, &[(Lane::Key1, 2_000), (Lane::Key15, 3_000)], &[]);
    let events = presses(&[(Lane::Key1, 2_000, true), (Lane::Key1, 2_050, false)]);
    for player in [Player::Replay, Player::Opponent] {
        let (judgements, counts, bp, finished, _) = play(&chart, &events, player);
        assert_eq!(counts, [1, 0, 0, 0, 1, 0], "{player:?}");
        assert_eq!(bp, 1, "{player:?}");
        if !matches!(player, Player::Opponent) {
            assert_eq!(
                judgements.last(),
                Some(&(Some(NoteId(2)), Judge::Poor, 3_201)),
                "{player:?}"
            );
            assert!(finished, "{player:?}");
        }
    }
    let (mut human, keys) = legacy_human_session_with(chart.clone(), &[("Z", Lane::Key1, None)]);
    let mut audio = TestAudio::default();
    for ms in (0..=12_000).step_by(100) {
        advance_at(&mut human, &mut audio, ms * 1_000);
        if ms == 2_000 {
            keys.press();
            advance_at(&mut human, &mut audio, 2_000_500);
            keys.release();
        }
    }
    assert_eq!(judge_counts(&human), [1, 0, 0, 0, 1, 0]);
    assert_eq!(human.state, PlayState::Finished);
}

#[test]
fn o10_1c_a_wheel_note_falls_due() {
    let chart = chart_of(KeyMode::K24, &[(Lane::WheelUp, 2_000)], &[]);
    let (judgements, counts, bp, finished, exhausted) = play(&chart, &[], Player::Replay);
    assert_eq!(judgements, vec![(Some(NoteId(1)), Judge::Poor, 2_201)]);
    assert_eq!((counts, bp, finished, exhausted), ([0, 0, 0, 0, 1, 0], 1, true, true));
}

#[test]
fn o10_1d_48k_polls_up_to_its_last_lane() {
    let chart = chart_of(KeyMode::K48, &[(Lane::Key48, 2_000), (Lane::WheelDown2, 2_000)], &[]);
    let (judgements, counts, bp, finished, exhausted) = play(&chart, &[], Player::Replay);
    assert_eq!(judgements.len(), 2);
    assert!(judgements.iter().all(|j| j.1 == Judge::Poor && j.2 == 2_201), "{judgements:?}");
    assert_eq!((counts, bp, finished, exhausted), ([0, 0, 0, 0, 2, 0], 2, true, true));
}

#[test]
fn o10_1e_a_mine_on_an_extra_lane_is_passed_without_an_input_there() {
    // The mine on KEY15 and the note on KEY16 play out as the same chart on KEY5 and KEY6 of 7K
    // does, where the mine's POOR and the free slots after it use up LR2's note count.
    let play_on = |mode, mine, tap| {
        let mut chart = chart_of(mode, &[(tap, 3_000)], &[(mine, 2_000)]);
        chart.total_notes = 2;
        let events = presses(&[(mine, 1_000, true), (mine, 2_500, false)]);
        play(&chart, &events, Player::Replay)
    };
    let extra = play_on(KeyMode::K24, Lane::Key15, Lane::Key16);
    let base = play_on(KeyMode::K7, Lane::Key5, Lane::Key6);
    assert_eq!(extra, base);
    // A mine's POOR was judged at the poll after it.
    assert_eq!(extra.0[0], (None, Judge::Poor, 2_002));
    assert!(extra.3, "the play ends");
}

#[test]
fn o10_1f_a_press_on_key15_is_judged() {
    let chart = chart_of(KeyMode::K24, &[(Lane::Key15, 2_000)], &[]);
    let events = presses(&[(Lane::Key15, 2_000, true), (Lane::Key15, 2_050, false)]);
    let (_, counts, bp, finished, _) = play(&chart, &events, Player::Replay);
    assert_eq!((counts, bp, finished), ([1, 0, 0, 0, 0, 0], 0, true));
}

#[test]
fn o10_1g_the_extra_lanes_follow_the_sixteen_and_a_closing_poll_finishes_them() {
    let chart = chart_of(KeyMode::K24, &[(Lane::Key14, 2_000), (Lane::Key15, 2_000)], &[]);
    let make = || {
        let mut s = legacy_replay_session(chart.clone(), Vec::new());
        s.gauge = GaugeState::new(GaugeType::Hazard, 160.0, chart.total_notes);
        s
    };
    let runs = run_in_three_updates(END, make);
    let lanes =
        |judgements: &[(Option<NoteId>, Judge, i64, i64)]| -> Vec<(Option<NoteId>, Judge, i64)> {
            judgements.iter().map(|j| (j.0, j.1, j.3)).collect()
        };
    for (judgements, session) in &runs {
        // KEY14 (ID 1) is polled before KEY15 (ID 2), and the poll that closes the play
        // still reaches KEY15.
        let seen = lanes(judgements);
        assert_eq!(
            seen,
            vec![
                (Some(NoteId(1)), Judge::Poor, 2_201_000),
                (Some(NoteId(2)), Judge::Poor, 2_201_000)
            ],
        );
        assert_eq!(session.state, PlayState::Failed);
    }
}

#[test]
fn o10_1h_the_sixteen_lane_modes_have_no_extra_lanes() {
    for mode in [
        KeyMode::K4,
        KeyMode::K5,
        KeyMode::K6,
        KeyMode::K7,
        KeyMode::K8,
        KeyMode::K9,
        KeyMode::K10,
        KeyMode::K14,
    ] {
        assert!(mode.legacy_extra_lanes().is_empty(), "{mode:?}");
    }
}

#[test]
fn o10_1_a_full_auto_plays_the_extra_lanes_and_ends() {
    let chart = chart_of(
        KeyMode::K24,
        &[(Lane::Key1, 1_000), (Lane::Key15, 2_000), (Lane::WheelUp, 3_000)],
        &[],
    );
    let (_, counts, bp, finished, exhausted) = play(&chart, &[], Player::Auto);
    assert_eq!((counts, bp, finished, exhausted), ([3, 0, 0, 0, 0, 0], 0, true, true));
    let _ = legacy_session; // keep the import used by the helpers above
}

#[test]
fn o10_1_an_edge_on_a_lane_the_mode_lacks_is_polled_like_any_lane_after_the_sixteen() {
    // A replay of another mode presses KEY20 on a 7K chart: nothing is judged but the note.
    let chart = chart_of(KeyMode::K7, &[(Lane::Key1, 2_000)], &[]);
    let events = presses(&[
        (Lane::Key20, 1_000, true),
        (Lane::Key20, 1_100, false),
        (Lane::Key1, 2_000, true),
        (Lane::Key1, 2_050, false),
    ]);
    let (_, counts, bp, finished, _) = play(&chart, &events, Player::Replay);
    assert_eq!(bp, 0);
    assert_eq!(counts[0], 1);
    assert!(finished);
}
