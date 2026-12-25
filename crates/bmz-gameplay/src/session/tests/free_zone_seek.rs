//! #285: a seek into or past a FREE ZONE settles the zone as the play from the start does.
use bmz_chart::model::LongNoteMode;
use bmz_core::clear::GaugeType;
use bmz_core::input::{InputKind, InputSource};
use bmz_core::lane::KeyMode;
use bmz_core::time::TimeUs;

use super::legacy::{advance_at, judge_counts};
use super::legacy_auto::score_judge_counts;
use super::*;
use crate::judge::window::judge_windows_for_keymode_and_rule_mode;

/// The owner's chart of #285: a FREE ZONE (`SG`, 2 to 6 s) with a scratch note inside it at 2 s and
/// a last normal note at 8 s.
const ISSUE_285: &str = "#PLAYER 1\n#BPM 120\n#WAV01 a.wav\n#WAV02 b.wav\n#001SG:01\n#00116:01\n\
                         #003SG:01\n#00411:01\n";

fn import(text: &str) -> PlayableChart {
    import_in(text, KeyMode::K7)
}

/// `text` as the play start loads it under `rule` (`preload.rs`): the ordinary import, which only
/// LR2 reads again with OpenLR2's clock.
fn load_for_rule(text: &str, key_mode: KeyMode, rule: RuleMode) -> PlayableChart {
    let mut chart = super::legacy_auto::load_chart_for(text, rule);
    chart.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(key_mode);
    chart
}

/// `text` read the LR2 way under every rule. That is what only the LR2 play start does: for the
/// other rules this is a chart they never play, whose re-read storage order of a zone's inner
/// notes can differ (see `fz285_3b`). The tests that use it say so; `load_for_rule` is the load
/// of the play.
fn import_in(text: &str, key_mode: KeyMode) -> PlayableChart {
    use bmz_chart::import::{AssetLookup, BmsRandomSource, import_chart_bytes_with_assets};
    let path = std::path::Path::new("free_zone_seek.bms");
    let source = BmsRandomSource::Lr2Seed(1);
    let mut imported = import_chart_bytes_with_assets(
        path,
        text.as_bytes(),
        source.clone(),
        AssetLookup::Declared,
    )
    .unwrap();
    bmz_chart::import::openlr2::apply_from_bytes(
        &mut imported.chart,
        path,
        text.as_bytes(),
        &source,
        None,
    )
    .unwrap();
    imported.chart.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(key_mode);
    imported.chart
}

/// An AUTOPLAY session of `chart` under `rule`.
fn rule_session(chart: PlayableChart, rule: RuleMode) -> GameSession {
    let key_mode = chart.metadata.key_modes.rule();
    let mut session = session_with_autoplay(chart);
    let windows = judge_windows_for_keymode_and_rule_mode(key_mode, rule);
    session.rule_mode = rule;

    session.base_judge_windows = windows;
    session.base_judge_window = windows.note;
    session.judge = JudgeEngine::new_with_window_set(windows, rule)
        .with_chart_index(Arc::clone(&session.chart));
    session.autoplay = Some(AutoplayController::default());
    session.gauge = GaugeState::new(GaugeType::Hard, 160.0, session.chart.total_notes);
    session
}

/// What a play ended with.
#[derive(Debug, PartialEq)]
struct Outcome {
    state: PlayState,
    counts: [u32; 6],
    ex: u32,
    gauge: String,
    exhausted: bool,
    /// The grades of the FREE ZONE notes (inner notes and the zone's own note) at the end.
    zone_grades: Vec<(u32, Judge)>,
    /// AUTO presses for a note before the seek.
    past_presses: u32,
}

fn zone_grades(session: &GameSession) -> Vec<(u32, Judge)> {
    let chart = &session.chart;
    let mut grades: Vec<_> = chart
        .metadata
        .free_zones
        .iter()
        .flat_map(|zone| zone.inner_notes.iter().copied().chain([zone.note_id]))
        .filter_map(|id| session.judge.core.judged_notes.get(&id).map(|judge| (id.0, *judge)))
        .collect();
    grades.sort_by_key(|(id, _)| *id);
    grades
}

fn play(mut session: GameSession, from: i64, step: i64, end: i64) -> Outcome {
    let mut audio = TestAudio::default();
    let mut past_presses = 0;
    let mut now = from;
    while now <= end {
        let frame = advance_at(&mut session, &mut audio, now);
        for event in frame.skin_events {
            if let SkinRuntimeEventKind::Input(input) = event.kind
                && input.kind == InputKind::Press
                && input.source == InputSource::Auto
                && input.time.0 < from
            {
                past_presses += 1;
            }
        }
        if session.state == PlayState::Finished {
            break;
        }
        now += step;
    }
    Outcome {
        state: session.state,
        counts: judge_counts(&session),
        ex: session.score.ex_score(),
        gauge: format!("{:.4}", session.gauge.current().value),
        exhausted: session.judge.is_exhausted(&session.chart),
        zone_grades: zone_grades(&session),
        past_presses,
    }
}

const RULES: [RuleMode; 4] = [RuleMode::Beatoraja, RuleMode::Lr2Oraja, RuleMode::Dx, RuleMode::Lr2];
const STEPS: [i64; 2] = [16_667, 1_000];
const NON_LR2: [RuleMode; 3] = [RuleMode::Beatoraja, RuleMode::Lr2Oraja, RuleMode::Dx];

/// The start positions of the issue's table (the zone is 2 to 6 s), and some inside it.
const SEEKS_285: [i64; 8] =
    [2_000_000, 2_001_000, 3_000_000, 5_999_000, 6_000_000, 6_001_000, 7_000_000, 8_000_000];
/// Both end the play a little after the last note.
const END_285: i64 = 16_000_000;

/// Seeks `make()` to each of `seeks` and plays on: it ends as the play from the start does.
fn assert_seeks_match_straight_play(
    name: &str,
    make: &dyn Fn() -> GameSession,
    seeks: &[i64],
    end: i64,
) {
    assert_seeks_match_straight_play_at(name, make, seeks, end, &STEPS);
}

/// `assert_seeks_match_straight_play` at the given update intervals.
fn assert_seeks_match_straight_play_at(
    name: &str,
    make: &dyn Fn() -> GameSession,
    seeks: &[i64],
    end: i64,
    steps: &[i64],
) {
    for &step in steps {
        let full = play(make(), 0, step, end);
        assert_eq!(full.past_presses, 0);
        for &seek in seeks {
            let mut session = make();
            prepare_viewer_seek(&mut session, TimeUs(seek));
            let seeked = play(session, seek, step, end);
            assert_eq!(seeked, full, "{name} step {step} seek {seek}");
        }
    }
}

/// #285 and #291, each chart loaded as the play start loads it under the rule (`load_for_rule`),
/// in AUTO: the song ends by itself with 2 PGREAT judgements and EX 4, straight and after a seek
/// into, onto or past the zone, with no press for a note before the seek. The beatoraja GOOD of
/// the PR's description does not show here: it needs the LR2-read chart (the zone's inner notes
/// stored out of time order) judged by beatoraja's rules, which no play start produces
/// (`fz285_3b` pins that case).
#[test]
fn fz285_12_the_issue_charts_loaded_as_each_rule_plays_them_match_after_a_seek() {
    let issue_291 = |trailing: bool| super::legacy_auto::p291_free_zone_text(trailing);
    let charts: [(&str, String, &[i64], i64); 3] = [
        ("#285", ISSUE_285.to_string(), &SEEKS_285, END_285),
        ("#291", issue_291(true), &SEEKS_291, END_291),
        ("#291 without the trailing scratch", issue_291(false), &SEEKS_291, END_291),
    ];
    for (name, text, seeks, end) in charts {
        for rule in RULES {
            let chart = load_for_rule(&text, KeyMode::K7, rule);
            let make = || rule_session(chart.clone(), rule);
            for step in STEPS {
                let full = play(make(), 0, step, end);
                let label = format!("{name} {rule:?} step {step}");
                assert_eq!(full.state, PlayState::Finished, "{label}");
                assert!(full.exhausted, "{label}");
                assert_eq!(full.ex, 4, "{label}: {full:?}");
                assert_eq!(full.counts[0], 2, "{label}: {full:?}");
                assert_eq!(full.counts.iter().sum::<u32>(), 2, "{label}: {full:?}");
                assert_eq!(full.past_presses, 0, "{label}");
            }
            assert_seeks_match_straight_play(&format!("{name} {rule:?}"), &make, seeks, end);
        }
    }
}

/// The seeks around #291's zone (2000 to 2004 ms, inner taps at 2000 to 2002.25 ms) and the end
/// of its play (a last note at 6 s).
const SEEKS_291: [i64; 15] = [
    1_999_000, 2_000_000, 2_001_000, 2_001_600, 2_002_000, 2_002_100, 2_003_000, 2_004_000,
    2_004_001, 2_004_500, 2_100_000, 2_230_000, 2_240_000, 2_500_000, 3_000_000,
];
const END_291: i64 = 10_000_000;

/// #285: the owner's chart (read the LR2 way for every rule, as `import` does), in AUTO under
/// every rule: a seek to the start, the inside or the end of
/// the FREE ZONE, or after it, finishes the song with the 2 judgements and EX 4 of the play from
/// the start (and the same gauge).
#[test]
fn fz285_1_a_seek_into_the_issue_chart_zone_finishes_like_the_play_from_the_start() {
    let chart = import(ISSUE_285);
    for rule in RULES {
        let full = play(rule_session(chart.clone(), rule), 0, 16_667, END_285);
        assert_eq!(full.state, PlayState::Finished, "{rule:?}");
        assert_eq!((full.counts, full.ex, full.exhausted), ([2, 0, 0, 0, 0, 0], 4, true));
        assert_seeks_match_straight_play(
            &format!("{rule:?}"),
            &|| rule_session(chart.clone(), rule),
            &SEEKS_285,
            END_285,
        );
    }
}

/// #285: the seek restores the inner notes before it as judged (PGREAT, as AUTO judged them)
/// without scoring them, and scores the zone itself only once its end is behind the seek.
#[test]
fn fz285_2_the_seek_judges_the_inner_notes_before_it_without_scoring_them() {
    let chart = import(ISSUE_285);
    let zone = chart.metadata.free_zones[0].clone();
    assert_eq!(zone.inner_notes.len(), 1);
    let inner = zone.inner_notes[0];
    for rule in [RuleMode::Beatoraja, RuleMode::Lr2Oraja, RuleMode::Dx] {
        for (seek, zone_scored) in [
            (2_000_000, false),
            (2_000_001, false),
            (4_000_000, false),
            (6_000_000, false),
            (6_000_001, true),
        ] {
            let mut session = rule_session(chart.clone(), rule);
            prepare_viewer_seek(&mut session, TimeUs(seek));
            let label = format!("{rule:?} seek {seek}");
            let judged = session.judge.core.judged_notes.get(&inner).copied();
            assert_eq!(judged, (seek > 2_000_000).then_some(Judge::PGreat), "{label}");
            assert_eq!(
                session.judge.core.judged_notes.get(&zone.note_id).copied(),
                zone_scored.then_some(Judge::PGreat),
                "{label}"
            );
            // The inner note adds no score; only the zone's own note does.
            assert_eq!(session.score.past_notes, u32::from(zone_scored), "{label}");
            assert_eq!(session.score.ex_score(), 2 * u32::from(zone_scored), "{label}");
        }
    }
}

/// A zone with several inner notes, an LN or CN among them, and notes of other lanes, in AUTO.
fn zone_with_holds(mode: LongNoteMode) -> PlayableChart {
    let mut chart = import(
        "#PLAYER 1\n#BPM 120\n#WAV01 a.wav\n#001SG:01\n#00116:00010001\n\
         #00156:00000101\n#00216:00010000\n#00256:00000101\n#00211:01010101\n#003SG:01\n\
         #00311:01\n#00513:01\n",
    );
    chart.metadata.long_note_mode = mode;
    chart
}

/// The seeks into `zone_with_holds`: after the first tap (2.5 s), inside the first hold (3.0 to
/// 3.5 s), after it, inside the second hold (5.0 to 5.5 s), and at and after the zone's end.
const HOLD_SEEKS: [i64; 6] = [2_700_000, 3_250_000, 3_600_000, 5_250_000, 6_000_000, 6_001_000];
const END_HOLDS: i64 = 17_000_000;

/// #285: a zone whose inner notes are taps and an LN, CN, HCN or HLN (a seek inside a hold
/// restores it held), with the other lanes playing around it, settles after a seek as in the play
/// from the start, wherever the seek lands.
#[test]
fn fz285_3_a_seek_into_a_zone_with_holds_matches_the_play_from_the_start() {
    for mode in [LongNoteMode::Ln, LongNoteMode::Cn, LongNoteMode::Hcn, LongNoteMode::Hln] {
        let chart = zone_with_holds(mode);
        assert_eq!(chart.metadata.free_zones.len(), 1, "{mode:?}");
        assert!(chart.metadata.free_zones[0].inner_notes.len() >= 4, "{mode:?}");
        // LR2's own HLN seek is outside this fix (it keeps #291's restore, see the module docs).
        let rules = if mode == LongNoteMode::Hln { &NON_LR2[..] } else { &RULES[..] };
        for &rule in rules {
            let full = play(rule_session(chart.clone(), rule), 0, 16_667, END_HOLDS);
            assert_eq!(full.state, PlayState::Finished, "{mode:?} {rule:?}");
            assert!(full.exhausted, "{mode:?} {rule:?}");
            // The 1 ms updates (a long play) for the LN and the HLN of the rules that judge them.
            let steps =
                if matches!(mode, LongNoteMode::Ln | LongNoteMode::Hln) && rule != RuleMode::Lr2 {
                    &STEPS[..]
                } else {
                    &STEPS[..1]
                };
            assert_seeks_match_straight_play_at(
                &format!("{mode:?} {rule:?}"),
                &|| rule_session(chart.clone(), rule),
                &HOLD_SEEKS,
                END_HOLDS,
                steps,
            );
        }
    }
}

fn overlapping_zone_hlns(rule: RuleMode) -> PlayableChart {
    let mut chart = load_for_rule(
        "#PLAYER 1\n#BPM 120\n#WAV01 a.wav\n#LNMODE 4\n#001SG:01\n\
             #00156:00010001\n#00256:0101\n#003SG:01\n#00411:01\n",
        KeyMode::K7,
        rule,
    );
    // Make two overlapping HLNs on the same scratch, 2.5–4 s and 3.5–5 s.
    let [first, second] = chart.long_notes.as_mut_slice() else { panic!("expected two HLNs") };
    std::mem::swap(&mut first.end_time, &mut second.start_time);
    std::mem::swap(&mut first.end_tick, &mut second.start_tick);
    let lane = &mut chart.lane_notes[Lane::Scratch.index()];
    for note in &mut *lane {
        if note.id == first.end_note_id {
            note.time = first.end_time;
            note.tick = first.end_tick;
        } else if note.id == second.start_note_id {
            note.time = second.start_time;
            note.tick = second.start_tick;
        }
    }
    lane.sort_by_key(|note| note.time);
    assert_eq!(chart.metadata.free_zones[0].inner_notes.len(), 4);
    chart
}

#[test]
fn seeking_between_overlapping_zone_hln_heads_and_tails_restores_both_bodies() {
    for rule in NON_LR2 {
        let chart = overlapping_zone_hlns(rule);
        let make = || rule_session(chart.clone(), rule);
        let mut full = make();
        let mut sought = make();
        let mut audio = TestAudio::default();
        let mut seek_audio = TestAudio::default();
        for time in [0, 2_500_000, 3_500_000] {
            advance_at(&mut full, &mut audio, time);
        }
        prepare_viewer_seek(&mut sought, TimeUs(3_750_000));
        for (time, count) in [(3_750_000, 2), (4_000_000, 1), (4_250_000, 1), (5_000_000, 0)] {
            advance_at(&mut full, &mut audio, time);
            advance_at(&mut sought, &mut seek_audio, time);
            let bodies = |session: &GameSession| {
                session
                    .judge
                    .hln_body_visuals()
                    .map(|body| {
                        let state =
                            session.judge.hln_body_state(body.pair_index, TimeUs(time)).unwrap();
                        (body.pair_index, body.activated, state)
                    })
                    .collect::<Vec<_>>()
            };
            let expected = bodies(&full);
            assert_eq!(expected.len(), count);
            assert!(expected.iter().all(|(_, _, (held, ..))| *held));
            assert_eq!(bodies(&sought), expected, "{rule:?} at {time}");
        }
        assert_seeks_match_straight_play_at(
            "overlapping zone HLNs",
            &make,
            &[3_750_000, 4_000_000, 4_250_000],
            END_HOLDS,
            &STEPS[..1],
        );
    }
}

#[test]
fn a_zone_hln_blocked_by_an_ln_keeps_its_miss_and_hold_across_a_seek() {
    for rule in NON_LR2 {
        let mut chart = overlapping_zone_hlns(rule);
        chart.long_notes[0].mode = Some(LongNoteMode::Ln);
        let head = chart.long_notes[1].start_note_id;
        let make = || {
            let mut session = rule_session(chart.clone(), rule);
            // Start with ranked windows, as the player does before a seek on the first frame.
            crate::session::frame::sync_judge_windows(&mut session, TimeUs(0));
            session
        };
        let mut full = make();
        let mut audio = TestAudio::default();
        for at in [0, 2_500_000, 3_500_000, 3_990_000, 4_000_000, 4_250_000] {
            advance_at(&mut full, &mut audio, at);
        }
        let now = TimeUs(4_250_000);
        let expected = full.judge.hln_body_state(1, now);
        assert!(matches!(expected, Some((true, true, ..))), "{rule:?}: {expected:?}");
        assert_eq!(full.judge.core.judged_notes.get(&head), Some(&Judge::Poor));
        // Before and after the missed head is graded. AUTO releases the first hold at 4 s.
        for seek in [3_500_001, 3_990_000] {
            let mut sought = make();
            prepare_viewer_seek(&mut sought, TimeUs(seek));
            let mut audio = TestAudio::default();
            for at in [3_990_000, 4_000_000, now.0] {
                advance_at(&mut sought, &mut audio, at);
            }
            assert_eq!(
                sought.judge.core.judged_notes.get(&head),
                Some(&Judge::Poor),
                "{rule:?} at {seek}"
            );
            assert_eq!(sought.judge.hln_body_state(1, now), expected, "{rule:?} at {seek}");
        }
        assert_seeks_match_straight_play_at(
            "zone LN blocking an HLN",
            &make,
            &[3_500_001, 3_990_000],
            END_HOLDS,
            &STEPS[..1],
        );
    }
}

/// #291's FREE ZONE chart read the LR2 way for every rule (inner taps stored out of time order,
/// the last one at the zone's end). Only the LR2 play start loads the chart so; a non-LR2 rule
/// loads it in order and ends PGREAT (`fz285_12`), so the GOOD below is the LR2-read chart judged
/// by the other rules' windows, built on purpose to cover the reordered-storage case:
/// AUTO's presses are delivered to the judge in the batches of the update interval, and the zone
/// settles GOOD in the 16.667 ms play from the start (all three presses in one update) and PGREAT
/// in the 1 ms one (the first two in one update, the last one in its own). The seek cannot know
/// the interval the play continues at, so it restores the one-update case: with 16.667 ms updates
/// every seek ends exactly as the play from the start, and with 1 ms updates it ends as one of the
/// two plays from the start (never with a zone left waiting for a note the seek skipped).
#[test]
fn fz285_3b_a_seek_around_an_out_of_order_zone_ends_like_a_play_from_the_start() {
    let chart = super::legacy_auto::p291_free_zone_chart(true);
    for rule in NON_LR2 {
        let fulls: Vec<_> = STEPS
            .iter()
            .map(|&step| play(rule_session(chart.clone(), rule), 0, step, 5_000_000))
            .collect();
        assert!(fulls.iter().any(|full| full.ex == 2), "{rule:?}: the zone settles GOOD in play");
        for seek in [
            1_999_000, 2_000_000, 2_001_000, 2_001_600, 2_002_000, 2_002_100, 2_003_000, 2_004_000,
            2_004_001, 2_004_500, 2_100_000, 2_230_000, 2_240_000, 2_500_000, 3_000_000,
        ] {
            for (&step, full) in STEPS.iter().zip(&fulls) {
                let mut session = rule_session(chart.clone(), rule);
                prepare_viewer_seek(&mut session, TimeUs(seek));
                let seeked = play(session, seek, step, 5_000_000);
                if step == STEPS[0] {
                    assert_eq!(&seeked, full, "{rule:?} step {step} seek {seek}");
                } else {
                    assert!(
                        fulls.contains(&seeked),
                        "{rule:?} step {step} seek {seek}: {seeked:?} is none of {fulls:?}"
                    );
                }
            }
        }
    }
}

/// A G-BATTLE host whose independent AUTO opponent plays `rule`.
fn battle_session(chart: PlayableChart, rule: RuleMode) -> GameSession {
    let mut session = rule_session(chart, rule);
    let windows = session.base_judge_windows;
    session.opponent.independent = Some(BattleOpponentSession {
        conditional: Default::default(),
        chart: Arc::clone(&session.chart),
        scored_total_notes: session.scored_total_notes,
        judge: JudgeEngine::new_with_window_set(windows, rule)
            .with_chart_index(Arc::clone(&session.chart)),
        base_judge_windows: windows,
        rule_mode: rule,
        score: ScoreState::default(),
        gauge: GaugeState::new(GaugeType::Hard, 160.0, session.chart.total_notes),
        replay_player: None,
        replay_judge_rate_percent: 100,
        autoplay: Some(AutoplayController::default()),
        display_uses_primary_arrangement: false,
        publish_display_judgements: true,
        gauge_increase_started_at: None,
        gauge_max_started_at: None,
        full_combo_started_at: None,
        lane_keyon_started_at: std::array::from_fn(|_| None),
        lane_key_hold: std::array::from_fn(|_| Default::default()),
        lane_hcn_timer: std::array::from_fn(|_| None),
        last_hcn_gauge_at: None,
        lane_hcn_gauge_at: std::array::from_fn(|_| None),
        ghost: None,
    });
    session
}

/// The independent opponent's own outcome: counts, EX, gauge, the zone grades of its judge.
fn opponent_outcome(session: &GameSession) -> ([u32; 6], u32, String, Vec<(u32, Judge)>) {
    let rival = session.opponent.independent.as_ref().unwrap();
    let grades = rival
        .chart
        .metadata
        .free_zones
        .iter()
        .flat_map(|zone| zone.inner_notes.iter().copied().chain([zone.note_id]))
        .filter_map(|id| rival.judge.core.judged_notes.get(&id).map(|judge| (id.0, *judge)))
        .collect::<Vec<_>>();
    (
        score_judge_counts(&rival.score),
        rival.score.ex_score(),
        format!("{:.4}", rival.gauge.current().value),
        grades,
    )
}

/// #285, G-BATTLE: the independent AUTO opponent has the same FREE ZONE restored by a seek: it
/// ends as in the play from the start, for the issue's chart and for a zone with holds.
#[test]
fn fz285_4_a_seek_restores_the_free_zone_of_an_independent_auto_opponent() {
    for (name, chart, seeks, end) in [
        ("issue chart", import(ISSUE_285), vec![2_001_000, 4_000_000, 6_001_000], END_285),
        (
            "zone with holds",
            zone_with_holds(LongNoteMode::Ln),
            vec![3_250_000, 6_001_000],
            END_HOLDS,
        ),
    ] {
        for rule in [RuleMode::Beatoraja, RuleMode::Dx] {
            for step in STEPS {
                let run = |from: i64| {
                    let mut session = battle_session(chart.clone(), rule);
                    if from > 0 {
                        prepare_viewer_seek(&mut session, TimeUs(from));
                    }
                    let mut audio = TestAudio::default();
                    let mut now = from;
                    while now <= end {
                        advance_at(&mut session, &mut audio, now);
                        if session.state == PlayState::Finished {
                            break;
                        }
                        now += step;
                    }
                    session
                };
                let full = run(0);
                let rival = full.opponent.independent.as_ref().unwrap();
                assert!(rival.judge.is_exhausted(&rival.chart), "{name} {rule:?} straight");
                let full_outcome = (opponent_outcome(&full), play_outcome(&full));
                for &seek in &seeks {
                    let session = run(seek);
                    assert_eq!(
                        (opponent_outcome(&session), play_outcome(&session)),
                        full_outcome,
                        "{name} {rule:?} step {step} seek {seek}"
                    );
                }
            }
        }
    }
}

fn play_outcome(session: &GameSession) -> (PlayState, [u32; 6], u32) {
    (session.state, judge_counts(session), session.score.ex_score())
}

/// The zone's own note and the time it was settled at.
fn zone_settlement(session: &GameSession) -> (Judge, TimeUs) {
    let zone = &session.chart.metadata.free_zones[0];
    let detail = &session.result_judgements[&zone.note_id];
    (detail.judge, detail.time)
}

/// Moves the inner notes of the first zone from the scratch lane to `lane`, as an arrangement
/// option does (S-RANDOM EX leaves the zone where it is and re-places its inner notes).
fn move_inner_notes_to(chart: &mut PlayableChart, lane: Lane) {
    let inner = chart.metadata.free_zones[0].inner_notes.clone();
    let (moved, remaining): (Vec<_>, Vec<_>) =
        std::mem::take(&mut chart.lane_notes[Lane::Scratch.index()])
            .into_iter()
            .partition(|note| inner.contains(&note.id));
    assert_eq!(moved.len(), inner.len());
    chart.lane_notes[Lane::Scratch.index()] = remaining;
    chart.lane_notes[lane.index()] =
        moved.into_iter().map(|note| NoteEvent { lane, ..note }).collect();
}

/// #285: an arrangement option moves the inner notes of a zone to other lanes. AUTO plays them
/// there, so a seek leaves the zone PGREAT with EX 2, as the play from the start does (not GOOD
/// from inner notes missed on the zone's lane), also when it lands inside the zone.
#[test]
fn fz285_5_a_seek_into_a_zone_whose_inner_note_was_moved_to_another_lane() {
    let mut chart = import("#PLAYER 1\n#BPM 120\n#WAV01 a.wav\n#001SF:01\n#00116:01\n#00312:01\n");
    assert_eq!(chart.metadata.free_zones[0].inner_notes.len(), 1);
    move_inner_notes_to(&mut chart, Lane::Key1);
    for rule in NON_LR2 {
        let full = play(rule_session(chart.clone(), rule), 0, 16_667, 8_000_000);
        assert_eq!((full.counts, full.ex), ([2, 0, 0, 0, 0, 0], 4), "{rule:?} {full:?}");
        assert_seeks_match_straight_play(
            &format!("{rule:?}"),
            &|| rule_session(chart.clone(), rule),
            &[2_001_000, 2_200_000, 2_500_000, 2_501_000, 3_000_000],
            8_000_000,
        );
    }
}

/// #285: a zone that settled before the seek is scored at the time it settled, not at the time
/// of a later AUTO press of its lane (a scratch tap at 10 s with the seek at 11 s): the zone
/// (2 to 6 s) settles at its end, and the judgements before it keep their order.
#[test]
fn fz285_6_a_zone_settled_before_the_seek_keeps_its_own_settle_time() {
    let chart =
        import("#PLAYER 1\n#BPM 120\n#WAV01 a.wav\n#001SG:01\n#003SG:01\n#00116:01\n#00516:01\n");
    for rule in NON_LR2 {
        let straight = |step: i64| {
            let mut session = rule_session(chart.clone(), rule);
            let mut audio = TestAudio::default();
            for now in (0..=7_000_000).step_by(step as usize) {
                advance_at(&mut session, &mut audio, now);
            }
            zone_settlement(&session)
        };
        let (judge, exact) = straight(1_000);
        assert_eq!((judge, exact), (Judge::PGreat, TimeUs(6_000_000)), "{rule:?}");
        let (_, frame) = straight(16_667);
        assert!(frame.0 - exact.0 < 16_667, "{rule:?}");
        for seek in [6_001_000, 8_000_000, 11_000_000] {
            let mut session = rule_session(chart.clone(), rule);
            prepare_viewer_seek(&mut session, TimeUs(seek));
            assert_eq!(zone_settlement(&session), (Judge::PGreat, exact), "{rule:?} seek {seek}");
        }
        assert_seeks_match_straight_play(
            &format!("{rule:?}"),
            &|| rule_session(chart.clone(), rule),
            &[4_000_000, 6_001_000, 9_999_000, 10_001_000, 11_000_000],
            11_000_000,
        );
    }
}

/// #285: several zones on one lane, seeks between and inside them.
#[test]
fn fz285_7_a_seek_among_several_zones_on_one_lane() {
    let chart = import(
        "#PLAYER 1\n#BPM 120\n#WAV01 a.wav\n#001SF:01\n#00116:01\n#002SF:01\n#00216:01\n\
         #003SF:01\n#00316:01\n#00511:01\n",
    );
    assert_eq!(chart.metadata.free_zones.len(), 3);
    for rule in NON_LR2 {
        let full = play(rule_session(chart.clone(), rule), 0, 16_667, 11_000_000);
        assert_eq!((full.counts, full.ex), ([4, 0, 0, 0, 0, 0], 8), "{rule:?}");
        assert_seeks_match_straight_play(
            &format!("{rule:?}"),
            &|| rule_session(chart.clone(), rule),
            &[2_200_000, 3_000_000, 4_200_000, 5_000_000, 6_000_001, 7_000_000],
            11_000_000,
        );
    }
}

/// A zone (2 to 6 s) with a tap (2 s) and a mine (3 s) inside, and a normal scratch LN (10.5 to
/// 11.5 s) after it.
const ZONE_WITH_MINE: &str = "#PLAYER 1\n#BPM 120\n#WAV01 a.wav\n#001SG:01\n#003SG:01\n#00116:01\n\
                              #001D6:0001\n#00556:00010001\n";

/// #285: a mine inside the zone, and a normal LN of the zone's lane held across the seek. The
/// seek finishes as the play does, and leaves what the zone does not need as `skip_before` set
/// it: the lane's mine cursor and the hold's start (the mine cursor not rescanned would count a
/// passed mine as pending, a hold started at the scratch's own time would change its timers).
#[test]
fn fz285_8_a_seek_keeps_the_mine_cursor_and_the_hold_of_the_zone_lane() {
    let chart = import(ZONE_WITH_MINE);
    assert!(chart.lane_notes[Lane::Scratch.index()].iter().any(|note| note.kind == NoteKind::Mine));
    assert_eq!(chart.long_notes.len(), 1);
    for rule in NON_LR2 {
        let make = || rule_session(chart.clone(), rule);
        for seek in [3_500_000, 11_000_000] {
            let mut session = make();
            let mut reference = session.judge.clone();
            reference.skip_before(&session.chart, TimeUs(seek));
            prepare_viewer_seek(&mut session, TimeUs(seek));
            let lane = Lane::Scratch.index();
            let (real, expected) = (session.judge.core.lanes[lane], reference.core.lanes[lane]);
            assert_eq!(real.next_mine_index, expected.next_mine_index, "{rule:?} seek {seek}");
            assert_eq!(real.next_note_index, expected.next_note_index, "{rule:?} seek {seek}");
            assert_eq!(
                format!("{:?}", real.active_long),
                format!("{:?}", expected.active_long),
                "{rule:?} seek {seek}"
            );
        }
        assert_seeks_match_straight_play(
            &format!("{rule:?}"),
            &make,
            &[2_500_000, 3_500_000, 6_001_000, 11_000_000],
            13_000_000,
        );
    }
}

#[test]
fn seeking_into_an_hln_outside_the_zone_keeps_the_seek_start_on_the_same_lane() {
    let mut chart = import(ZONE_WITH_MINE);
    chart.metadata.long_note_mode = LongNoteMode::Hln;
    let seek = TimeUs(11_000_000);
    for rule in NON_LR2 {
        let mut session = rule_session(chart.clone(), rule);
        prepare_viewer_seek(&mut session, seek);
        assert_eq!(session.judge.hln_body_state(0, seek), Some((true, false, seek, 0)), "{rule:?}");
    }
}

/// #285: a double play chart with the zone on the 2P scratch.
#[test]
fn fz285_9_a_seek_into_a_zone_of_a_double_play_chart() {
    let chart = import_in(
        "#PLAYER 3\n#BPM 120\n#WAV01 a.wav\n#001SI:01\n#003SI:01\n#00126:01\n#00221:01\n\
         #00411:01\n",
        KeyMode::K14,
    );
    assert_eq!(chart.metadata.free_zones.len(), 1);
    assert_eq!(chart.metadata.free_zones[0].lane, Lane::Scratch2);
    for rule in NON_LR2 {
        let full = play(rule_session(chart.clone(), rule), 0, 16_667, 10_000_000);
        assert_eq!(full.ex, 6, "{rule:?}");
        assert_seeks_match_straight_play(
            &format!("{rule:?}"),
            &|| rule_session(chart.clone(), rule),
            &[2_200_000, 4_000_000, 6_000_000, 6_001_000],
            10_000_000,
        );
    }
}

/// #285: a zone on a lane AUTO does not play (a seek without autoplay, or autoplay of other
/// lanes) has its inner notes before the seek judged PGREAT, so the zone settles instead of
/// waiting for them forever. (The viewer always plays every lane.)
#[test]
fn fz285_10_a_zone_on_a_lane_auto_does_not_play_still_settles_after_a_seek() {
    let chart = import(ISSUE_285);
    for rule in NON_LR2 {
        for autoplay in [None, Some(AutoplayController::for_lanes(&[Lane::Key1]))] {
            let mut session = rule_session(chart.clone(), rule);
            session.autoplay = autoplay;
            prepare_viewer_seek(&mut session, TimeUs(4_000_000));
            let zone = session.chart.metadata.free_zones[0].clone();
            assert_eq!(
                session.judge.core.judged_notes.get(&zone.inner_notes[0]),
                Some(&Judge::PGreat),
                "{rule:?}"
            );
            let mut audio = TestAudio::default();
            for now in (4_000_000..=9_000_000).step_by(16_667) {
                advance_at(&mut session, &mut audio, now);
            }
            assert!(session.result_judgements.contains_key(&zone.note_id), "{rule:?}");
            assert!(session.judge.is_exhausted(&session.chart), "{rule:?}");
        }
    }
}

/// The chart of the review's measurement: a double play chart of 96 measures with a 2P scratch
/// FREE ZONE (`SI`, 0 to 8 s, 64 inner notes) and, when `ln_end` is given, a 2P scratch LN that
/// starts exactly at the zone's end (measure 5) and ends in measure `ln_end`, so the zone stays
/// unsettled until the LN ends. A 1P `SF` zone and 3,840 notes of other lanes surround it.
fn long_zone_chart(ln_end: Option<u32>) -> PlayableChart {
    let mut text =
        String::from("#PLAYER 3\n#BPM 120\n#WAV01 a.wav\n#001SF:01\n#001SI:01\n#005SI:01\n");
    for measure in 1..=96 {
        for channel in [11, 12, 21, 22, 16] {
            text.push_str(&format!("#{measure:03}{channel}:0101010101010101\n"));
        }
        if measure <= 4 {
            text.push_str(&format!("#{measure:03}26:{}\n", "01".repeat(16)));
        }
    }
    text.push_str("#00118:01\n#00128:01\n");
    if let Some(end) = ln_end {
        text.push_str(&format!("#00566:01\n#{end:03}66:01\n"));
    }
    import_in(&text, KeyMode::K14)
}

/// A zone's settlement, its number of inner notes and their grades.
type ZoneSeek = (Option<(Judge, TimeUs)>, usize, Vec<Judge>);

/// What `prepare` of a beatoraja AUTO seek to 193 s of `long_zone_chart(ln_end)` restored: per
/// zone the grade and time of its settlement and the grades of its inner notes, the EX score and
/// the number of scored notes.
fn long_zone_seek(ln_end: Option<u32>) -> (Vec<ZoneSeek>, u32, u32) {
    let mut session = rule_session(long_zone_chart(ln_end), RuleMode::Beatoraja);
    ReplaySeekCache::default().prepare(&mut session, TimeUs(193_000_000));
    let zones = session
        .chart
        .metadata
        .free_zones
        .iter()
        .map(|zone| {
            let settled = session.result_judgements.get(&zone.note_id).map(|d| (d.judge, d.time));
            let inner = zone
                .inner_notes
                .iter()
                .filter_map(|id| session.judge.core.judged_notes.get(id).copied())
                .collect();
            (settled, zone.inner_notes.len(), inner)
        })
        .collect();
    (zones, session.score.ex_score(), session.score.past_notes)
}

/// The review of the seek's cost: a scratch LN across the zone's end keeps the zone unsettled
/// until it ends, and the seek's simulation settles the zones after every input. The seek still
/// restores the zones as the play from the start settled them: the 1P zone at its end (2.5 s), the
/// 2P zone (0 to 8 s) at its end, or when the LN across its end is released (2 s after the LN's
/// end note), all PGREAT with every inner note judged, and EX 7642 for 3,821 scored notes.
#[test]
fn fz285_11_a_seek_past_a_zone_held_open_by_an_ln_settles_it_when_the_ln_ends() {
    for (ln_end, settled_at) in [(None, 10_000_000), (Some(13), 26_000_000)] {
        let (zones, ex, past_notes) = long_zone_seek(ln_end);
        assert_eq!(zones.len(), 2, "LN end {ln_end:?}");
        assert_eq!(zones[0], (Some((Judge::PGreat, TimeUs(2_500_000))), 3, vec![Judge::PGreat; 3]));
        // The 64 notes of measures 1 to 4, and the LN's head and end (only the head is graded).
        let (inner, graded) =
            (64 + 2 * usize::from(ln_end.is_some()), 64 + usize::from(ln_end.is_some()));
        assert_eq!(
            zones[1],
            (Some((Judge::PGreat, TimeUs(settled_at))), inner, vec![Judge::PGreat; graded]),
            "LN end {ln_end:?}"
        );
        assert_eq!((ex, past_notes), (7642, 3821), "LN end {ln_end:?}");
    }
}

/// The review's measurement (run alone, in release): `ReplaySeekCache::prepare` of a beatoraja
/// AUTO seek to 193 s of `long_zone_chart`, the median of 5. Before the zone's inner notes were
/// looked up by `ChartIndex` it took 1.9 / 33 / 121 / 345 ms for no LN / an LN ending 16 / 64 /
/// 182 s past the zone's end, now 1.4 / 2.0 / 3.7 / 7.5 ms; the limit catches the linear scan.
#[test]
#[ignore = "release CPU benchmark; run alone with --release --ignored --nocapture"]
fn fz285_profile_seek_with_a_long_ln_across_the_zone_end() {
    for (name, ln_end) in
        [("no LN", None), ("LN 16 s", Some(13)), ("LN 64 s", Some(37)), ("LN 182 s", Some(96))]
    {
        let chart = long_zone_chart(ln_end);
        let mut times = Vec::new();
        for _ in 0..5 {
            let mut session = rule_session(chart.clone(), RuleMode::Beatoraja);
            let started = std::time::Instant::now();
            ReplaySeekCache::default().prepare(&mut session, TimeUs(193_000_000));
            times.push(started.elapsed());
        }
        times.sort();
        println!("PROFILE {name}: notes {} median {:?}", chart.total_notes, times[2]);
        assert!(
            times[2] < std::time::Duration::from_millis(50),
            "{name}: the seek took {:?}",
            times[2]
        );
    }
}

/// A normal note just before the zone, on its lane, is not judged again by the zone's first AUTO
/// press after a seek (the straight play judges it once, before the zone).
#[test]
fn a_normal_tap_immediately_before_zone_is_not_rejudged() {
    let text = format!(
        "#PLAYER 1\n#BPM 120\n#WAV01 a.wav\n#00016:{}01\n\
         #001SF:01\n#00116:01\n#00311:01\n",
        "00".repeat(63)
    );
    for rule in RULES {
        let chart = load_for_rule(&text, KeyMode::K7, rule);
        let make = || rule_session(chart.clone(), rule);
        if rule != RuleMode::Lr2 {
            let full = play(make(), 0, 1_000, 9_000_000);
            assert_eq!((full.counts, full.ex), ([3, 0, 0, 0, 0, 0], 6), "{rule:?}");
        }
        assert_seeks_match_straight_play(
            &format!("{rule:?}"),
            &make,
            &[2_200_000, 3_000_000],
            9_000_000,
        );
    }
}
