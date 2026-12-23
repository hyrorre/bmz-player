use super::*;
use crate::judge::window::{
    JudgeWindowRates, judge_percent_at_time_for_keymode, judge_windows_for_keymode_and_rule_mode,
    judge_windows_for_rule_mode_and_keymode,
};
use crate::score::ScoreState;

#[test]
fn hcn_empty_poor_uses_the_effective_kind_lane_and_half_open_judge_time() {
    for (time, suppressed) in [
        (999_999, false),
        (1_000_000, true),
        (1_000_001, true),
        (1_999_999, true),
        (2_000_000, false),
        (2_000_001, false),
    ] {
        for (mode, lane) in [
            (LongNoteMode::Hcn, Lane::Key1),
            (LongNoteMode::Hcn, Lane::Key2),
            (LongNoteMode::Cn, Lane::Key1),
            (LongNoteMode::Ln, Lane::Key1),
        ] {
            let mut chart = chart_with_long_start(TimeUs(1_000_000), TimeUs(2_000_000));
            // Resolve an undefined pair through the effective chart mode.
            chart.metadata.long_note_mode = mode;
            let mut tap =
                chart_with_lane_tap(lane, TimeUs(2_350_000)).lane_notes[lane.index()][0].clone();
            tap.id = NoteId(3);
            chart.lane_notes[lane.index()].push(tap.clone());
            if lane != Lane::Key1 {
                tap.id = NoteId(4);
                tap.time = TimeUs(1_350_000);
                chart.lane_notes[lane.index()].insert(0, tap);
            }
            let mut judge =
                engine(RuleMode::Beatoraja, RuleKeyMode::K7, 100, JudgeAlgorithm::Combo);
            judge.process_input(&chart, press_at(TimeUs(950_000)));
            judge.process_input(&chart, release_at(TimeUs(960_000)));
            assert!(judge.core.lanes[Lane::Key1.index()].active_long.is_none());

            // The dispatch time intentionally sits outside the HCN. Only the
            // corrected judgement time should determine suppression.
            let result = judge.process_input_at(
                &chart,
                press_lane_at(lane, TimeUs(3_000_000)),
                TimeUs(time),
                false,
            );
            if suppressed && mode == LongNoteMode::Hcn && lane == Lane::Key1 {
                assert!(result.events.is_empty() && result.keysounds.is_empty());
                assert!(result.consumed_input);
            } else {
                assert_eq!(result.events[0].judge, Judge::EmptyPoor, "{time} {mode:?} {lane:?}");
            }
        }
    }
}

#[test]
fn hcn_missed_head_allows_regrab_without_recording_empty_poor_history_in_nine_key() {
    for rule in [RuleMode::Beatoraja, RuleMode::Dx] {
        let mut chart = chart_with_long_start(TimeUs(1_000_000), TimeUs(2_000_000));
        chart.long_notes[0].mode = Some(LongNoteMode::Hcn);
        let mut tap = chart_with_tap(TimeUs(2_100_000)).lane_notes[Lane::Key1.index()][0].clone();
        tap.id = NoteId(3);
        chart.lane_notes[Lane::Key1.index()].push(tap);
        let mut judge = engine(rule, RuleKeyMode::K9, 100, JudgeAlgorithm::Combo);
        let missed = judge.process_misses(&chart, TimeUs(1_190_000));
        assert_eq!(missed.events.len(), 2);
        assert!(
            missed.events.iter().all(|event| event.judge == Judge::Poor && event.affects_score)
        );
        assert!(judge.core.lanes[Lane::Key1.index()].active_long.is_none());
        let regrab = judge.process_input(&chart, press_at(TimeUs(1_700_000)));
        assert!(regrab.events.is_empty() && regrab.keysounds.is_empty());
        assert!(!judge.core.attempted_notes.contains(&NoteId(3)));
        let missed_tap = judge.process_misses(&chart, TimeUs(2_300_000));
        assert!(missed_tap.events[0].affects_score);
        assert_eq!(missed_tap.events[0].note_id, Some(NoteId(3)));
    }
}

#[test]
fn hcn_suppression_does_not_reselect_a_farther_bad() {
    let mut chart = chart_with_long_start(TimeUs(1_000_000), TimeUs(2_000_000));
    chart.long_notes[0].mode = Some(LongNoteMode::Hcn);
    let mut taps = chart_with_two_taps(TimeUs(1_500_000), TimeUs(1_880_000));
    for (index, mut tap) in taps.lane_notes[Lane::Key1.index()].drain(..).enumerate() {
        tap.id = NoteId(index as u32 + 3);
        chart.lane_notes[Lane::Key1.index()].insert(index + 1, tap);
    }
    let mut judge = engine(RuleMode::Beatoraja, RuleKeyMode::K7, 75, JudgeAlgorithm::Duration);
    judge.process_input(&chart, press_at(TimeUs(1_000_000)));
    let release = judge.process_input(&chart, release_at(TimeUs(1_200_000)));
    assert_eq!(release.events[0].judge, Judge::Poor);
    let regrab = judge.process_input(&chart, press_at(TimeUs(1_700_000)));
    assert!(regrab.events.is_empty());
    assert!(!judge.core.judged_notes.contains_key(&NoteId(3)));
    assert!(!judge.core.judged_notes.contains_key(&NoteId(4)));
}

#[test]
fn hcn_regrab_still_judges_normal_notes_and_multi_bad() {
    for rule in [RuleMode::Beatoraja, RuleMode::Lr2Oraja, RuleMode::Dx] {
        let mut chart = chart_with_long_start(TimeUs(1_000_000), TimeUs(2_000_000));
        chart.long_notes[0].mode = Some(LongNoteMode::Hcn);
        let mut prototype = chart_with_tap(TimeUs(0)).lane_notes[Lane::Key1.index()][0].clone();
        for (window_band, expected) in
            [(0, Judge::PGreat), (1, Judge::Great), (2, Judge::Good), (3, Judge::Bad)]
        {
            let mut judge = engine(rule, RuleKeyMode::K7, 75, JudgeAlgorithm::Combo);
            let mut chart = chart.clone();
            let [pg, gr, gd] = judge.core.windows.bands(true);
            let delta = [pg, gr, gd, gd + 1][window_band];
            prototype.time = TimeUs(1_500_000 + delta);
            prototype.id = NoteId(3);
            chart.lane_notes[Lane::Key1.index()].insert(1, prototype.clone());
            if expected == Judge::Bad {
                chart.lane_notes[Lane::Key1.index()].insert(
                    2,
                    NoteEvent {
                        id: NoteId(4),
                        time: TimeUs(prototype.time.0 + 1),
                        ..prototype.clone()
                    },
                );
            }
            judge.process_input(&chart, press_at(TimeUs(1_000_000)));
            let release = judge.process_input(&chart, release_at(TimeUs(1_200_000)));
            assert_eq!(release.events[0].judge, Judge::Poor);
            let hit = judge.process_input(&chart, press_at(TimeUs(1_500_000)));
            let expected_count =
                if expected == Judge::Bad && rule != RuleMode::Beatoraja { 2 } else { 1 };
            assert_eq!(hit.events.len(), expected_count);
            assert!(hit.events.iter().all(|event| event.judge == expected));
        }
    }
}

fn engine(rule: RuleMode, mode: RuleKeyMode, rank: i32, algorithm: JudgeAlgorithm) -> JudgeEngine {
    let base = judge_windows_for_keymode_and_rule_mode(mode, rule);
    let windows = judge_windows_for_rule_mode_and_keymode(base, rank, rule, mode);
    JudgeEngine::new_with_window_set_algorithm_and_keymode(windows, rule, algorithm, mode)
}

#[test]
fn keyboard_keys_and_each_wheel_use_the_reference_judge_boundaries() {
    use Judge::{Bad, Good, Great, PGreat};
    for source in [bmz_core::lane::KeyMode::K24, bmz_core::lane::KeyMode::K48] {
        let mode = bmz_core::key_mode::PlayKeyModes::from_import(source);
        for (rule, bands, bad, miss, end_fast, end_slow) in [
            (
                RuleMode::Beatoraja,
                [30_000, 90_000, 200_000],
                [240_000, 320_000],
                [650_000, 200_000],
                [25_000, 75_000, 140_000],
                [160_000, 200_000, 260_000],
            ),
            (
                RuleMode::Lr2Oraja,
                [21_000, 60_000, 120_000],
                [200_000; 2],
                [1_000_000, 0],
                [120_000; 3],
                [120_000; 3],
            ),
            (
                RuleMode::Dx,
                [16_666, 33_333, 116_666],
                [200_000; 2],
                [500_000, 200_000],
                [116_666; 3],
                [116_666; 3],
            ),
        ] {
            let e = engine(rule, mode.rule(), 100, JudgeAlgorithm::Combo);
            for &lane in mode.layout().active_lanes() {
                assert!(!e.core.scratch_lane_mask[lane.index()]);
                let press = e.core.window_set.press_window(lane);
                assert_eq!([press.empty_poor_fast_us, press.empty_poor_slow_us], miss);
                assert_eq!(e.core.window_set.long_release_margin_us(lane), 0);
                for (sign, bad, end) in [(-1, bad[0], end_fast), (1, bad[1], end_slow)] {
                    let release = long_end_window(e.core.window_set, false, sign);
                    for (window, bands) in [(press, bands), (release, end)] {
                        assert_eq!(window.bands(sign < 0), bands);
                        let [pg, gr, gd] = bands;
                        for (bound, expected) in [(pg, PGreat), (gr, Great), (gd, Good), (bad, Bad)]
                        {
                            let at = if bound == pg {
                                PGreat
                            } else if bound == gr {
                                Great
                            } else {
                                expected
                            };
                            assert_eq!(classify_normal_delta(sign * bound, window), Some(at));
                            let next = if bound < gr {
                                Some(Great)
                            } else if bound < gd {
                                Some(Good)
                            } else if bound < bad {
                                Some(Bad)
                            } else {
                                None
                            };
                            assert_eq!(
                                classify_normal_delta(sign * (bound + 1), window),
                                next,
                                "{mode:?} {rule:?} {lane:?} {sign} {bound}"
                            );
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn keyboard_wheel_long_notes_release_like_keys_without_a_reverse_press() {
    for source in [bmz_core::lane::KeyMode::K24, bmz_core::lane::KeyMode::K48] {
        let mode = bmz_core::key_mode::PlayKeyModes::from_import(source);
        for &lane in mode.layout().active_lanes().iter().filter(|lane| lane.is_wheel()) {
            for ln in [LongNoteMode::Ln, LongNoteMode::Cn, LongNoteMode::Hcn] {
                let mut chart =
                    chart_with_lane_long_start(lane, TimeUs(1_000_000), TimeUs(2_000_000));
                chart.lane_notes[Lane::Key1.index()].clear();
                chart.metadata.key_modes = mode;
                chart.metadata.long_note_mode = ln;
                for (early, expected) in [
                    (25_000, Judge::PGreat),
                    (25_001, Judge::Great),
                    (75_001, Judge::Good),
                    (140_001, Judge::Bad),
                ] {
                    let mut e =
                        engine(RuleMode::Beatoraja, mode.rule(), 100, JudgeAlgorithm::Combo);
                    e.process_input(&chart, press_lane_at(lane, TimeUs(1_000_000)));
                    let mut out =
                        e.process_input(&chart, release_lane_at(lane, TimeUs(2_000_000 - early)));
                    if out.events.is_empty() && ln == LongNoteMode::Ln {
                        out = e.process_misses(&chart, TimeUs(2_000_001));
                    }
                    assert_eq!(
                        out.events.last().map(|ev| ev.judge),
                        Some(expected),
                        "{mode:?} {lane:?} {ln:?} {early}"
                    );
                    assert!(e.core.lanes[lane.index()].active_long.is_none());
                }
            }
        }
    }
}

#[test]
fn omitted_rank_on_imported_bms_and_bmson_uses_each_formats_default() {
    use bmz_chart::import::{AssetLookup, BmsRandomSource, import_chart_bytes_with_assets};
    let bms = "#TITLE Rank\n#BPM 120\n#WAV01 note.wav\n#00111:01\n#00219:01\n";
    let bmson = r#"{
        "version":"1.0.0","info":{"title":"Rank","artist":"Test","genre":"Test","level":1,
        "init_bpm":120,"resolution":240,"mode_hint":"beat-7k"},
        "sound_channels":[{"name":"note.wav","notes":[{"x":1,"y":960,"l":0,"c":false}]}]}"#;
    for (path, source, expected) in
        [("rank.bms", bms, Judge::Great), ("rank.bmson", bmson, Judge::PGreat)]
    {
        let chart = import_chart_bytes_with_assets(
            std::path::Path::new(path),
            source.as_bytes(),
            BmsRandomSource::Seed(None),
            AssetLookup::Declared,
        )
        .unwrap()
        .chart;
        let rule = RuleMode::Beatoraja;
        let rank = judge_percent_at_time_for_keymode(
            chart.metadata.judge_rank_spec,
            &chart.judge_rank_events,
            TimeUs(0),
            chart.metadata.key_modes.rule(),
            rule,
        );
        let mut judge = engine(rule, chart.metadata.key_modes.rule(), rank, JudgeAlgorithm::Combo);
        let at = chart.notes_for_lane(Lane::Key1)[0].time;
        assert_eq!(
            judge.process_input(&chart, press_at(TimeUs(at.0 + 18_000))).events[0].judge,
            expected,
            "{path}"
        );
    }
}

#[test]
fn asymmetric_custom_good_window_controls_actual_press_judgements() {
    let rule = RuleMode::Beatoraja;
    let chart = chart_with_tap(TimeUs(1_000_000));
    for (offset, expected) in [
        (-165_001, Some(Judge::EmptyPoor)),
        (-165_000, Some(Judge::Good)),
        (-164_999, Some(Judge::Good)),
        (180_000, Some(Judge::Good)),
        (209_999, Some(Judge::Good)),
        (210_000, Some(Judge::Good)),
        (210_001, None),
    ] {
        let mut judge = engine(rule, RuleKeyMode::K7, 75, JudgeAlgorithm::Combo);
        let rates = JudgeWindowRates { keys: [100, 100, 200], ..Default::default() };
        judge.set_window_set(rates.apply(judge.core.window_set));
        let event = judge.process_input(&chart, press_at(TimeUs(1_000_000 + offset)));
        assert_eq!(event.events.first().map(|event| event.judge), expected, "{offset}");
    }
}

#[test]
fn dx_no_good_keeps_both_close_pgreats() {
    let mut judge = engine(RuleMode::Dx, RuleKeyMode::K7, 100, JudgeAlgorithm::Combo);
    let rates = JudgeWindowRates { keys: [100, 100, 0], ..Default::default() };
    judge.set_window_set(rates.apply(judge.core.window_set));
    let chart = chart_with_two_taps(TimeUs(990_000), TimeUs(1_000_000));
    for (id, time) in [(NoteId(1), 1_000_000), (NoteId(2), 1_001_000)] {
        let outcome = judge.process_input(&chart, press_at(TimeUs(time)));
        assert_eq!(outcome.events.len(), 1);
        assert_eq!(outcome.events[0].note_id, Some(id));
        assert_eq!(outcome.events[0].judge, Judge::PGreat);
        judge.process_input(&chart, release_at(TimeUs(time)));
    }
}

#[test]
fn bms_rank_source_controls_out_of_range_fallback() {
    use bmz_chart::import::{BmsRandomSource, import_chart_bytes_with_random_source};
    use std::path::Path;
    for (header, expected) in [
        ("", [75, 75, 100]),
        ("#RANK 0", [25, 25, 100]),
        ("#RANK 4", [125, 75, 100]),
        ("#RANK 100", [75, 75, 100]),
        ("#DEFEXRANK 100", [75, 75, 100]),
    ] {
        let bytes = format!("#BPM 120\n{header}\n#00111:01\n");
        let chart = import_chart_bytes_with_random_source(
            Path::new("rank.bms"),
            bytes.as_bytes(),
            BmsRandomSource::Seed(Some(1)),
            false,
        )
        .unwrap()
        .chart;
        for (rule, percent) in
            [RuleMode::Beatoraja, RuleMode::Lr2Oraja, RuleMode::Dx].into_iter().zip(expected)
        {
            assert_eq!(
                judge_percent_at_time_for_keymode(
                    chart.metadata.judge_rank_spec,
                    &chart.judge_rank_events,
                    TimeUs(0),
                    RuleKeyMode::K7,
                    rule,
                ),
                percent,
                "{header} {rule:?}"
            );
        }
    }
}

#[test]
fn nine_key_ln_bad_counts_without_advancing_ghost_then_ln_can_be_recovered() {
    for rule in [RuleMode::Beatoraja, RuleMode::Dx] {
        let chart = chart_with_long_start(TimeUs(1_000_000), TimeUs(2_000_000));
        let mut judge = engine(rule, RuleKeyMode::K9, 100, JudgeAlgorithm::Combo);
        let mut score = ScoreState::for_rule_mode(RuleKeyMode::K9, rule);
        let bad = judge.process_input(&chart, press_at(TimeUs(850_000)));
        assert_eq!(bad.events[0].judge, Judge::Bad);
        assert!(!judge.core.judged_notes.contains_key(&NoteId(1)));
        score.combo = 2;
        score.apply(&bad.events[0]);
        assert_eq!((score.bp(), score.combo, score.past_notes), (1, 0, 0));
        assert!(score.ghost.is_empty());
        judge.process_input(&chart, release_at(TimeUs(860_000)));
        let head = judge.process_input(&chart, press_at(TimeUs(1_000_000)));
        score.apply(&head.events[0]);
        assert_eq!(score.past_notes, 0);
        let end = judge.process_misses(&chart, TimeUs(2_000_001));
        score.apply(&end.events[0]);
        assert_eq!((score.bp(), score.combo, score.past_notes), (1, 1, 1));
        assert_eq!(score.judges.fast_pgreat, 1);
        assert_eq!(score.ghost, [0]);
    }
}

#[test]
fn miss_once_remembers_empty_poor_but_consumes_the_later_miss() {
    for rule in [RuleMode::Beatoraja, RuleMode::Dx] {
        let chart = chart_with_tap(TimeUs(1_000_000));
        let mut judge = engine(rule, RuleKeyMode::K9, 100, JudgeAlgorithm::Combo);
        let mut score = ScoreState::for_rule_mode(RuleKeyMode::K9, rule);
        let first = judge.process_input(&chart, press_at(TimeUs(700_000)));
        assert_eq!(first.events[0].judge, Judge::EmptyPoor);
        score.apply(&first.events[0]);
        assert!(judge.process_input(&chart, press_at(TimeUs(750_000))).events.is_empty());
        let miss = judge.process_misses(&chart, TimeUs(1_300_000));
        assert!(!miss.events[0].affects_score);
        score.apply(&miss.events[0]);
        assert_eq!((score.bp(), score.past_notes), (1, 1));
        assert_eq!(score.ghost, [4]);
        assert!(judge.is_exhausted(&chart));

        let mut judge = engine(rule, RuleKeyMode::K9, 100, JudgeAlgorithm::Combo);
        judge.process_input(&chart, press_at(TimeUs(1_000_000)));
        assert!(judge.process_input(&chart, press_at(TimeUs(1_010_000))).events.is_empty());
    }
}

#[test]
fn duration_can_prefer_an_empty_poor_to_a_farther_bad() {
    let chart = chart_with_two_taps(TimeUs(1_000_000), TimeUs(1_380_000));
    for (algorithm, first_judge, bp) in [
        (JudgeAlgorithm::Duration, Judge::EmptyPoor, 2),
        (JudgeAlgorithm::Combo, Judge::Bad, 1),
        (JudgeAlgorithm::Lowest, Judge::Bad, 1),
    ] {
        let mut judge = engine(RuleMode::Beatoraja, RuleKeyMode::K7, 75, algorithm);
        let mut score = ScoreState::default();
        let first = judge.process_input(&chart, press_at(TimeUs(1_200_000)));
        assert_eq!(first.events[0].judge, first_judge);
        score.apply(&first.events[0]);
        for event in judge.process_misses(&chart, TimeUs(1_211_000)).events {
            score.apply(&event);
        }
        judge.process_input(&chart, release_at(TimeUs(1_220_000)));
        let second = judge.process_input(&chart, press_at(TimeUs(1_380_000)));
        assert_eq!(second.events[0].judge, Judge::PGreat);
        score.apply(&second.events[0]);
        assert_eq!(score.bp(), bp);
        assert_eq!(score.past_notes, 2);
    }
}

#[test]
fn early_scan_limit_is_exclusive_without_changing_internal_band_boundaries() {
    for rule in [RuleMode::Beatoraja, RuleMode::Lr2Oraja, RuleMode::Dx] {
        for lane in [Lane::Key1, Lane::Scratch] {
            let chart = chart_with_lane_tap(lane, TimeUs(2_000_000));
            let mut judge = engine(rule, RuleKeyMode::K7, 75, JudgeAlgorithm::Combo);
            let (_, limit) = judge.core.window_set.press_scan_limits();
            for (offset, count) in [(-1, 0), (0, 0), (1, 1)] {
                let time = TimeUs(2_000_000 - limit + offset);
                assert_eq!(
                    judge.process_input(&chart, press_lane_at(lane, time)).events.len(),
                    count
                );
            }
            let width = judge.core.window_set.press_window(lane).bands(true)[0];
            let event = judge.process_input(&chart, press_lane_at(lane, TimeUs(2_000_000 - width)));
            assert_eq!(event.events[0].judge, Judge::PGreat);
        }
    }
}

fn ln_chart_with_following_tap() -> PlayableChart {
    let mut chart = chart_with_long_start(TimeUs(1_000_000), TimeUs(2_000_000));
    let mut tap = chart_with_tap(TimeUs(2_300_000)).lane_notes[Lane::Key1.index()][0].clone();
    tap.id = NoteId(3);
    chart.lane_notes[Lane::Key1.index()].push(tap);
    chart
}

#[test]
fn beatoraja_ln_good_release_waits_for_the_tail_and_regrab_restores_the_start() {
    let chart = ln_chart_with_following_tap();
    let mut judge = engine(RuleMode::Beatoraja, RuleKeyMode::K7, 100, JudgeAlgorithm::Combo);
    judge.process_input(&chart, press_at(TimeUs(1_010_000)));
    let release = judge.process_input(&chart, release_at(TimeUs(1_850_000)));
    assert!(release.events.is_empty() && release.consumed_input);
    assert!(judge.process_misses(&chart, TimeUs(1_900_000)).events.is_empty());
    let regrab = judge.process_input(&chart, press_at(TimeUs(1_950_000)));
    assert!(regrab.events.is_empty() && regrab.consumed_input);
    let end = judge.process_misses(&chart, TimeUs(2_000_001));
    assert_eq!(end.events.len(), 1);
    assert_eq!((end.events[0].judge, end.events[0].delta), (Judge::PGreat, TimeUs(10_000)));
    assert!(!judge.core.judged_notes.contains_key(&NoteId(3)));
}

#[test]
fn beatoraja_ln_good_release_without_regrab_scores_the_release_at_the_tail() {
    let chart = ln_chart_with_following_tap();
    let mut judge = engine(RuleMode::Beatoraja, RuleKeyMode::K7, 100, JudgeAlgorithm::Combo);
    judge.process_input(&chart, press_at(TimeUs(1_000_000)));
    assert!(judge.process_input(&chart, release_at(TimeUs(1_850_000))).events.is_empty());
    assert!(judge.process_misses(&chart, TimeUs(2_000_000)).events.is_empty());
    let end = judge.process_misses(&chart, TimeUs(2_000_001));
    assert_eq!((end.events[0].judge, end.events[0].delta), (Judge::Great, TimeUs(-150_000)));
    assert_eq!(end.events[0].side, TimingSide::Fast);
}

#[test]
fn beatoraja_ln_late_start_and_lr2oraja_early_release_settle_immediately() {
    for (rule, press, release) in [
        (RuleMode::Beatoraja, 1_100_000, 1_950_000),
        (RuleMode::Lr2Oraja, 1_000_000, 1_900_000),
        (RuleMode::Dx, 1_000_000, 1_900_000),
    ] {
        let chart = ln_chart_with_following_tap();
        let mut judge = engine(rule, RuleKeyMode::K7, 100, JudgeAlgorithm::Combo);
        judge.process_input(&chart, press_at(TimeUs(press)));
        let outcome = judge.process_input(&chart, release_at(TimeUs(release)));
        assert_eq!(outcome.events.len(), 1, "{rule:?}");
    }
}

fn dx_hln_after_tap() -> PlayableChart {
    let mut chart = chart_with_long_start(TimeUs(1_300_000), TimeUs(3_000_000));
    chart.long_notes[0].mode = Some(LongNoteMode::Hln);
    let mut tap = chart_with_tap(TimeUs(1_000_000)).lane_notes[Lane::Key1.index()][0].clone();
    tap.id = NoteId(3);
    chart.lane_notes[Lane::Key1.index()].insert(0, tap);
    chart
}

#[test]
fn dx_multi_bad_finishes_a_short_hln_once_at_the_input_time() {
    let mut chart = chart_with_long_start(TimeUs(860_000), TimeUs(950_000));
    chart.long_notes[0].mode = Some(LongNoteMode::Hln);
    let notes = &mut chart.lane_notes[Lane::Key1.index()];
    let mut tap = chart_with_tap(TimeUs(840_000)).lane_notes[Lane::Key1.index()][0].clone();
    tap.id = NoteId(3);
    notes.insert(0, tap.clone());
    tap.id = NoteId(4);
    tap.time = TimeUs(1_000_000);
    notes.push(tap);
    chart.total_notes = 3;

    let mut judge = engine(RuleMode::Dx, RuleKeyMode::K7, 100, JudgeAlgorithm::Combo);
    let at = TimeUs(1_000_500);
    let hit = judge.process_input_at(&chart, press_at(at), TimeUs(1_000_000), false);
    let grades: Vec<_> = hit
        .events
        .iter()
        .filter(|e| e.note_id == Some(NoteId(1)))
        .map(|e| (e.judge, e.affects_score, e.time, e.delta))
        .collect();
    assert_eq!(
        grades,
        [(Judge::Bad, false, at, TimeUs(140_000)), (Judge::Bad, true, at, TimeUs(140_000)),]
    );
    let sounds: Vec<_> = hit
        .keysounds
        .iter()
        .filter(|e| e.note_id != NoteId(2))
        .map(|e| (e.note_id, e.time))
        .collect();
    assert_eq!(sounds, [(NoteId(4), at), (NoteId(1), at)]);
    assert!(judge.process_misses(&chart, TimeUs(1_500_000)).events.is_empty());
}

#[test]
fn dx_multi_bad_leaves_an_unfinished_hln_untouched() {
    let chart = dx_hln_after_tap();
    let mut judge = engine(RuleMode::Dx, RuleKeyMode::K7, 100, JudgeAlgorithm::Combo);
    let press = judge.process_input(&chart, press_at(TimeUs(1_170_000)));
    assert_eq!(press.events.len(), 1);
    assert_eq!((press.events[0].note_id, press.events[0].judge), (Some(NoteId(3)), Judge::Bad));
    assert!(!judge.core.judged_notes.contains_key(&NoteId(1)));
    judge.process_input(&chart, release_at(TimeUs(1_180_000)));
    let hit = judge.process_input(&chart, press_at(TimeUs(1_300_000)));
    assert!(
        judge.core.judged_notes.contains_key(&NoteId(1))
            || judge.core.lanes[0].active_long.is_some()
    );
    assert!(hit.events.iter().all(|event| event.judge != Judge::Bad));
    let end = judge.process_input(&chart, release_at(TimeUs(3_000_000)));
    let finished = end.events.iter().chain(&hit.events).find(|e| e.note_id == Some(NoteId(1)));
    assert_eq!(finished.map(|event| event.judge), Some(Judge::PGreat));
}

#[test]
fn lr2oraja_and_dx_drop_a_late_bad_on_hln_heads() {
    for rule in [RuleMode::Lr2Oraja, RuleMode::Dx] {
        let mut chart = chart_with_long_start(TimeUs(1_000_000), TimeUs(3_000_000));
        chart.long_notes[0].mode = Some(LongNoteMode::Hln);
        let mut judge = engine(rule, RuleKeyMode::K7, 100, JudgeAlgorithm::Combo);
        let good = judge.core.window_set.note.good_us;
        let late = judge.process_input(&chart, press_at(TimeUs(1_000_000 + good + 1)));
        assert!(late.events.iter().all(|event| event.judge != Judge::Bad), "{rule:?}");
        assert!(!judge.core.judged_notes.contains_key(&NoteId(1)), "{rule:?}");
    }
}

#[test]
fn dx_pop_multi_bad_scores_an_attempted_note_again() {
    let mut chart = chart_with_two_taps(TimeUs(1_000_000), TimeUs(1_300_000));
    chart.total_notes = 2;
    let mut judge = engine(RuleMode::Dx, RuleKeyMode::K9, 100, JudgeAlgorithm::Combo);
    let bad = judge.core.window_set.note.bad_slow_us;
    let good = judge.core.window_set.note.good_us;
    let first_delta = (good + bad) / 2;
    let first = judge.process_input(&chart, press_at(TimeUs(1_000_000 + first_delta)));
    assert_eq!(first.events[0].judge, Judge::Bad);
    assert!(!first.events[0].advances_score);
    judge.process_input(&chart, release_at(TimeUs(1_000_000 + first_delta + 1)));
    // The second press hits the next note, and the attempted note is in BAD range again.
    let second_at = 1_000_000 + first_delta + 5_000;
    let mut chart = chart;
    chart.lane_notes[Lane::Key1.index()][1].time = TimeUs(second_at);
    let second = judge.process_input(&chart, press_at(TimeUs(second_at)));
    let first_again: Vec<_> =
        second.events.iter().filter(|event| event.note_id == Some(NoteId(1))).collect();
    assert_eq!(first_again.len(), 1);
    assert_eq!(first_again[0].judge, Judge::Bad);
    assert!(first_again[0].affects_score && !first_again[0].advances_score);
}

#[test]
fn beatoraja_pop_ln_settles_pending_bad_when_tail_passes_before_release_deadline() {
    let chart = chart_with_long_start(TimeUs(1_000_000), TimeUs(2_000_000));
    let mut judge = engine(RuleMode::Beatoraja, RuleKeyMode::K9, 70, JudgeAlgorithm::Combo);
    judge.process_input(&chart, press_at(TimeUs(1_000_000)));
    assert!(judge.process_input(&chart, release_at(TimeUs(1_830_000))).events.is_empty());
    assert!(judge.process_misses(&chart, TimeUs(2_000_000)).events.is_empty());
    let events = judge.process_misses(&chart, TimeUs(2_000_001)).events;
    assert_eq!(events.len(), 1);
    assert_eq!((events[0].judge, events[0].delta), (Judge::Bad, TimeUs(-170_000)));
    assert!(judge.process_misses(&chart, TimeUs(2_030_000)).events.is_empty());
}

#[test]
fn dx_pop_empty_poor_also_scores_the_preceding_non_vanishing_bad() {
    let chart = chart_with_two_taps(TimeUs(1_000_000), TimeUs(1_500_000));
    let mut judge = engine(RuleMode::Dx, RuleKeyMode::K9, 100, JudgeAlgorithm::Combo);
    let first = judge.process_input(&chart, press_at(TimeUs(850_000)));
    assert_eq!(first.events[0].judge, Judge::Bad);
    judge.process_input(&chart, release_at(TimeUs(900_000)));
    let second = judge.process_input(&chart, press_at(TimeUs(1_150_000)));
    assert_eq!(
        second.events.iter().map(|e| (e.note_id, e.judge)).collect::<Vec<_>>(),
        [(Some(NoteId(1)), Judge::Bad), (None, Judge::EmptyPoor)]
    );
}

#[test]
fn five_key_bss_applies_custom_rates_before_nesting_the_end_windows() {
    for mode in [RuleKeyMode::K5, RuleKeyMode::K10] {
        let rule = RuleMode::Beatoraja;
        let base = judge_windows_for_keymode_and_rule_mode(mode, rule);
        let rates = JudgeWindowRates {
            keys: [100, 50, 100],
            scratch: [100, 50, 100],
            ..Default::default()
        };
        let end = rates.for_rank(base, 100, rule, mode).long_scratch_end;
        for fast in [true, false] {
            assert_eq!(end.bands(fast), [130_000; 3]);
        }
        assert_eq!(classify_normal_delta(-145_000, end), Some(Judge::Bad));
    }
}
