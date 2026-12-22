use super::*;

fn fixture(bms: &str) -> PlayableChart {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("chart.bms");
    std::fs::write(&path, bms).unwrap();
    bmz_chart::import::import_chart(&path, None, false).unwrap().chart
}

// Additional cases checked with 0.9.0 BMSModelUtils.setStartNoteTime
// followed by ChartScoringPlan, with seed 123456789.
fn modified(bms: &str, mut settings: RecordedChartModifiers) -> PlayableChart {
    let mut chart = fixture(&format!("#BPM 120\n#WAV01 a.wav\n#WAV02 b.wav\n{bms}"));
    bmz_chart::start_margin::apply_start_note_margin(&mut chart);
    settings.seed = 123456789;
    settings.validate_chart(&chart).unwrap();
    settings.apply(&mut chart, AssistOptionConfig::default());
    chart
}

#[test]
fn ln_removal_draws_for_both_ends_and_preserves_the_end_time_for_blank_mines() {
    let chart = modified(
        "#00151:01010101\n#00119:01\n",
        RecordedChartModifiers {
            longnote_mode: 1,
            longnote_rate: 0.5,
            mine_mode: 4,
            ..Default::default()
        },
    );
    assert_eq!(chart.long_notes.len(), 1);
    assert_eq!(
        chart.lane_notes[Lane::Key1.index()].iter().map(|n| (n.time.0, n.kind)).collect::<Vec<_>>(),
        [
            (0, NoteKind::Mine),
            (2_000_000, NoteKind::LongStart),
            (2_500_000, NoteKind::LongEnd),
            (3_000_000, NoteKind::Tap),
            (3_500_000, NoteKind::Mine),
        ]
    );
}

#[test]
fn near_mines_follow_the_model_lane_order_across_a_held_dp_scratch() {
    let chart = modified(
        "#00156:01000001\n#00129:01\n#00101:00010000\n",
        RecordedChartModifiers { mine_mode: 3, ..Default::default() },
    );
    assert_eq!(chart.metadata.key_mode, KeyMode::K14);
    let mines_at = |t| {
        chart
            .lane_notes
            .iter()
            .flatten()
            .filter(|n| n.kind == NoteKind::Mine && n.time.0 == t)
            .map(|n| n.lane)
            .collect::<Vec<_>>()
    };
    assert_eq!(mines_at(2_000_000), [Lane::Key7, Lane::Key8, Lane::Key13, Lane::Scratch2]);
    assert_eq!(mines_at(2_500_000), [Lane::Key7, Lane::Key8]);
    assert_eq!(mines_at(3_500_000), [Lane::Key7, Lane::Key8]);
    assert_eq!(chart.bgm_events.len(), 1);
}

#[test]
fn extra_note_obeys_the_scratch_flag_at_full_depth() {
    for scratch in [true, false] {
        let chart = modified(
            "#00111:01\n#00112:01\n#00113:01\n#00114:01\n#00115:01\n#00118:01\n#00119:01\n#00101:02\n",
            RecordedChartModifiers {
                extranote_depth: 100,
                extranote_scratch: scratch,
                ..Default::default()
            },
        );
        assert_eq!(chart.bgm_events.is_empty(), scratch);
        assert_eq!(chart.lane_notes[Lane::Scratch.index()].len(), usize::from(scratch));
        assert_eq!(chart.total_notes, if scratch { 8 } else { 7 });
    }
}

#[test]
fn constant_keeps_the_removed_stop_as_an_hcn_end_and_preserves_note_times() {
    let chart = modified(
        "#STOP01 96\n#00109:0001\n#00111:01\n#00219:01\n",
        RecordedChartModifiers {
            scroll_mode: 1,
            longnote_mode: 4,
            longnote_rate: 1.0,
            ..Default::default()
        },
    );
    assert!(chart.timing_events.is_empty());
    let pair = &chart.long_notes[0];
    assert_eq!(pair.mode, Some(LongNoteMode::Hcn));
    assert_eq!((pair.start_time.0, pair.end_time.0), (2_000_000, 3_000_000));
    assert_eq!(chart.lane_notes[Lane::Key7.index()][0].time.0, 5_000_000);
}

#[test]
fn constant_reads_the_first_timeline_bpm_after_inserting_the_margin() {
    let settings = RecordedChartModifiers { scroll_mode: 1, ..Default::default() };
    let chart = modified("#00003:F0\n#00111:01\n#00219:01\n", settings);
    assert_eq!(chart.metadata.initial_bpm, 240.0);
    assert_eq!(chart.lane_notes[Lane::Key1.index()][0].time.0, 1_000_000);
    let chart = modified("#00003:F0\n#00011:00010000\n#00119:01\n", settings);
    assert_eq!(chart.metadata.initial_bpm, 120.0);
    assert_eq!(chart.lane_notes[Lane::Key7.index()][0].time.0, 1_750_000);
}

#[test]
fn bga_and_invisible_events_create_a_timeline_but_do_not_block_a_new_ln_end() {
    for row in ["#BMP01 a.png\n#00104:0001", "#00131:0001"] {
        let chart = modified(
            &format!("#00111:01\n{row}\n#00219:01\n"),
            RecordedChartModifiers { longnote_mode: 3, longnote_rate: 1.0, ..Default::default() },
        );
        let pair = &chart.long_notes[0];
        assert_eq!(pair.mode, Some(LongNoteMode::Cn));
        assert_eq!((pair.start_time.0, pair.end_time.0), (2_000_000, 3_000_000), "{row}");
    }
}

#[test]
fn speed_only_rows_can_end_a_cn_or_hold_mines_at_the_exact_beat() {
    for row in ["0001", "00010000000000"] {
        let bms = format!("#SPEED01 1.5\n#00111:01\n#001SP:{row}\n#00219:01\n");
        let chart = modified(
            &bms,
            RecordedChartModifiers { longnote_mode: 3, longnote_rate: 1.0, ..Default::default() },
        );
        let event = &chart.speed_events[0];
        if row == "0001" {
            assert_eq!(event.time.0, 3_000_000);
        } else {
            assert_ne!(event.sub_tick, 0);
        }
        let position = (event.time, event.tick, event.sub_tick);
        let pair = &chart.long_notes[0];
        assert_eq!((pair.end_time, pair.end_tick, pair.end_sub_tick), position);

        let chart = modified(&bms, RecordedChartModifiers { mine_mode: 4, ..Default::default() });
        assert!(chart.lane_notes[Lane::Key1.index()].iter().any(|note| {
            note.kind == NoteKind::Mine && (note.time, note.tick, note.sub_tick) == position
        }));
    }
}

#[test]
fn random_scroll_replaces_the_initial_factor_and_skips_the_synthetic_margin_bar() {
    let settings = RecordedChartModifiers {
        scroll_mode: 2,
        scroll_section: 1,
        scroll_rate: 0.5,
        ..Default::default()
    };
    let chart = modified("#SCROLL01 2\n#000SC:01\n#00011:00010000\n#00119:01\n", settings);
    assert_eq!(
        chart.scroll_events.iter().map(|e| (e.time.0, e.factor)).collect::<Vec<_>>(),
        [(500_000, 0.8019562653423589), (2_500_000, 0.6307510034093498)]
    );
    let chart = modified("#SCROLL01 2\n#000SC:01\n#00111:01\n#00219:01\n", settings);
    assert_eq!(
        chart.scroll_events.iter().map(|e| (e.time.0, e.factor)).collect::<Vec<_>>(),
        [(0, 1.6039125306847177), (2_000_000, 1.2615020068186995), (4_000_000, 1.2525572503201285)]
    );
}

#[test]
fn chart_scoring_plan_matches_beatoraja_090_after_every_pass() {
    use NoteKind::{LongEnd, LongStart, Mine, Tap};
    // This synthetic chart and the expected values were checked with the
    // official 0.9.0 BMSDecoder and ChartScoringPlan for each prefix of
    // [ScrollSpeedModifier, LongNoteModifier, MineNoteModifier, ExtraNoteModifier].
    let source = fixture(
        "#PLAYER 1
#TITLE BMZ playback fixture
#BPM 120
#RANK 2
#TOTAL 180
#WAV01 a.wav
#WAV02 b.wav
#WAV03 c.wav
#WAV04 d.wav
#WAV05 e.wav
#WAV06 f.wav
#00111:01020000
#00119:03000000
#00101:04000500
#00101:05000000
#00101:06000000
#00112:00000003
#00213:0004
#00318:05
#00411:06
",
    );
    assert_eq!(source.metadata.key_mode, KeyMode::K7);
    for stage in 0..=4 {
        let settings = RecordedChartModifiers {
            seed: 123456789,
            scroll_mode: if stage >= 1 { 2 } else { 0 },
            scroll_section: 1,
            scroll_rate: 0.5,
            longnote_mode: if stage >= 2 { 5 } else { 0 },
            longnote_rate: 0.6,
            mine_mode: if stage >= 3 { 2 } else { 0 },
            extranote_depth: if stage >= 4 { 3 } else { 0 },
            ..Default::default()
        };
        let mut chart = source.clone();
        settings.apply(&mut chart, AssistOptionConfig::default());
        if stage >= 1 {
            assert_eq!(
                chart.scroll_events.iter().map(|row| (row.time.0, row.factor)).collect::<Vec<_>>(),
                [
                    (0, 0.8019562653423589),
                    (2_000_000, 0.6307510034093498),
                    (4_000_000, 0.6262786251600643),
                    (6_000_000, 0.5195931098064204),
                    (8_000_000, 0.5372708636554657)
                ],
                "stage {stage}"
            );
        }
        let mut expected = vec![
            (2_000_000, 0, Tap, Some(0)),
            (2_000_000, 6, Tap, Some(2)),
            (2_500_000, 0, if stage >= 2 { LongStart } else { Tap }, Some(1)),
            (3_500_000, 1, Tap, Some(2)),
            (5_000_000, 2, Tap, Some(3)),
            (6_000_000, 5, if stage >= 2 { LongStart } else { Tap }, Some(4)),
            (8_000_000, 0, Tap, Some(5)),
        ];
        if stage >= 2 {
            expected.extend([(3_000_000, 0, LongEnd, None), (8_000_000, 5, LongEnd, None)]);
            assert_eq!(
                chart
                    .long_notes
                    .iter()
                    .map(|p| (p.start_time.0, p.end_time.0, p.mode))
                    .collect::<Vec<_>>(),
                [
                    (2_500_000, 3_000_000, Some(LongNoteMode::Cn)),
                    (6_000_000, 8_000_000, Some(LongNoteMode::Cn))
                ]
            );
        }
        if stage >= 3 {
            expected.extend([
                (0, 0, Mine, None),
                (0, 6, Mine, None),
                (3_000_000, 4, Mine, None),
                (3_500_000, 6, Mine, None),
                (4_000_000, 5, Mine, None),
            ]);
        }
        if stage >= 4 {
            // At 2 s the second BGM note replaces the first on lane 1.
            expected.extend([
                (2_000_000, 1, Tap, Some(4)),
                (2_000_000, 5, Tap, Some(5)),
                (3_000_000, 1, Tap, Some(4)),
            ]);
            assert!(chart.bgm_events.is_empty());
        } else {
            assert_eq!(
                chart.bgm_events.iter().map(|bg| (bg.time.0, bg.sound.0)).collect::<Vec<_>>(),
                [(2_000_000, 3), (2_000_000, 4), (2_000_000, 5), (3_000_000, 4)]
            );
        }
        let mut notes = chart
            .lane_notes
            .iter()
            .flatten()
            .map(|note| {
                assert_eq!(note.damage, (note.kind == Mine).then_some(10.0));
                let key = if note.lane == Lane::Scratch { 7 } else { note.lane.index() - 1 };
                (note.time.0, key, note.kind, note.sound.map(|s| s.0))
            })
            .collect::<Vec<_>>();
        notes.sort_by_key(|row| (row.0, row.1));
        expected.sort_by_key(|row| (row.0, row.1));
        assert_eq!(notes, expected, "stage {stage}");
        assert_eq!(chart.total_notes, if stage >= 4 { 10 } else { 7 }, "stage {stage}");
    }
}
