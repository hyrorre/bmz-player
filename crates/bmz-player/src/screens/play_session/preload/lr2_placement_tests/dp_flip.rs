//! Full chart preparation against the same OpenLR2 outputs as legacy_compare.
use super::*;

fn option(arrange: i64, scratch: i64) -> ArrangeOption {
    match (arrange, scratch) {
        (0, 0) => ArrangeOption::Normal,
        (1, 0) => ArrangeOption::Mirror,
        (2, 0) => ArrangeOption::Random,
        (3, 0) => ArrangeOption::SRandom,
        (3, 1) => ArrangeOption::SRandomEx,
        _ => panic!("unknown LR2 option {arrange}/{scratch}"),
    }
}

fn lane(number: i64) -> Lane {
    match number {
        0..=7 => Lane::ALL[number as usize],
        10 => Lane::Scratch2,
        11..=17 => Lane::ALL[Lane::Key8.index() + (number - 11) as usize],
        _ => panic!("unknown LR2 lane {number}"),
    }
}

#[test]
fn dp_layouts_match_the_oracle_for_all_side_options_and_both_flip_settings() {
    let root =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/legacy-compare/cases");
    for (name, mode, hidden) in [
        ("dp_flip_10k", KeyMode::K10, [Lane::Key9, Lane::Key5]),
        ("dp_flip_14k", KeyMode::K14, [Lane::Key7, Lane::Key12]),
    ] {
        let dir = root.join(name);
        let text = std::fs::read_to_string(dir.join("chart.bms")).unwrap();
        let table = std::fs::read_to_string(dir.join("placements.csv")).unwrap();
        let mut rows = table.lines();
        let times: Vec<i64> =
            rows.next().unwrap().split(',').skip(6).map(|ms| ms.parse().unwrap()).collect();
        let mut settings = HashSet::new();
        for row in rows {
            let cells: Vec<i64> = row.split(',').map(|n| n.parse().unwrap()).collect();
            let [seed, first, second, sc1, sc2, flip, lanes @ ..] = cells.as_slice() else {
                panic!("short placement row {row}");
            };
            assert!(settings.insert([*first, *second, *sc1, *sc2, *flip]));
            assert_eq!(lanes.len(), times.len());
            let options = PlaySessionOptions {
                arrange_2p: option(*second, *sc2),
                bms_random_seed: Some(*seed as u64),
                double_option: if *flip == 1 { DoubleOption::Flip } else { DoubleOption::Off },
                ..fresh(option(*first, *sc1))
            };
            let placed = read(&text, &options).unwrap();
            let applied = &placed.applied_arrange;
            assert_eq!(placed.chart.layout_key_mode().raw(), mode);
            assert_eq!(applied.double_option, options.double_option, "{name} {row}");
            assert_eq!(applied.lr2_seed, Some(*seed as u32));
            if *first == 3 {
                assert_eq!(applied.s_random_scheme, SRandomScheme::OpenLr2V1, "{name} {row}");
            }
            if *second == 3 {
                assert_eq!(
                    applied.s_random_scheme_2p,
                    Some(SRandomScheme::OpenLr2V1),
                    "{name} {row}"
                );
            }
            let mut expected = Vec::new();
            let mut holds = Vec::new();
            for (&ms, &number) in times.iter().zip(lanes) {
                let (kind, damage) = match ms {
                    4000 | 6500 => (NoteKind::LongStart, None),
                    7000 => (NoteKind::Mine, Some(6.0)),
                    8500 => (NoteKind::Mine, Some(4.0)),
                    _ => (NoteKind::Tap, None),
                };
                expected.push((TimeUs(ms * 1000), lane(number), kind, damage));
                if kind == NoteKind::LongStart {
                    let end = TimeUs((ms + 1500) * 1000);
                    holds.push((TimeUs(ms * 1000), end, lane(number)));
                    expected.push((end, lane(number), NoteKind::LongEnd, None));
                }
            }
            expected.push((TimeUs(5_250_000), hidden[0], NoteKind::Invisible, None));
            expected.push((TimeUs(7_500_000), hidden[1], NoteKind::Invisible, None));
            expected.sort_by_key(|n| (n.1.index(), n.0));
            let actual: Vec<_> = placed
                .chart
                .lane_notes
                .iter()
                .enumerate()
                .flat_map(|(index, notes)| {
                    notes.iter().map(move |n| {
                        assert_eq!(n.lane.index(), index, "{name} {row}");
                        (n.time, n.lane, n.kind, n.damage)
                    })
                })
                .collect();
            assert_eq!(actual, expected, "{name} {row}");
            let mut pairs: Vec<_> = placed
                .chart
                .long_notes
                .iter()
                .map(|ln| (ln.start_time, ln.end_time, ln.lane))
                .collect();
            pairs.sort_by_key(|p| p.0);
            assert_eq!(pairs, holds, "{name} {row}");
        }
        assert_eq!(settings.len(), 50);
    }
}

#[test]
fn dp_flip_session_scores_the_shared_inputs_on_the_oracle_lanes() {
    use bmz_core::clear::ClearType;
    use bmz_core::input::{InputDeviceKind, InputEvent, InputKind, InputSource};
    use bmz_gameplay::score::compute_clear_type_for_rule;
    use bmz_gameplay::session::advance_session_frame;

    #[derive(serde::Deserialize)]
    struct Case {
        seed: u64,
        arrange: i64,
        arrange_2p: i64,
        #[serde(default)]
        randsc: i64,
        #[serde(default)]
        randsc_2p: i64,
        dpflip: i64,
        edges: Vec<[i64; 3]>,
    }

    let root =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/legacy-compare/cases");
    for name in ["dp_flip_10k", "dp_flip_14k"] {
        let dir = root.join(name);
        let case: Case =
            serde_json::from_slice(&std::fs::read(dir.join("case.json")).unwrap()).unwrap();
        assert_eq!(case.dpflip, 1);
        let options = PlaySessionOptions {
            arrange_2p: option(case.arrange_2p, case.randsc_2p),
            double_option: DoubleOption::Flip,
            bms_random_seed: Some(case.seed),
            gauge_override: Some(GaugeType::Normal),
            ..fresh(option(case.arrange, case.randsc))
        };
        let (_temp, db, id) =
            registered_bms(&std::fs::read_to_string(dir.join("chart.bms")).unwrap());
        let mut profile = ProfileConfig::new_default("default", "Default", 1);
        profile.play.rule_mode = RuleMode::Lr2;
        let mut session = load_game_session_for_chart(&db, id, &profile, options).unwrap();
        let mut audio = bmz_audio::queue::ScheduledSoundQueue::new();
        session.audio_clock.pause_at(TimeUs(0));
        advance_session_frame(&mut session, &mut audio);
        let mut events = Vec::new();
        for [ms, key, pressed] in case.edges {
            let time = TimeUs(ms * 1000);
            // Replay inputs use keys 20..27 for the second side, chart lanes use 10..17.
            session.conditional.pending_inputs.push(InputEvent {
                lane: lane(if key >= 20 { key - 10 } else { key }),
                kind: if pressed == 1 { InputKind::Press } else { InputKind::Release },
                time,
                source: InputSource::Human,
                device_kind: InputDeviceKind::Keyboard,
                scratch_direction: None,
            });
            session.audio_clock.pause_at(time);
            let frame = advance_session_frame(&mut session, &mut audio);
            for e in frame.judgements.iter().filter(|e| e.affects_score) {
                events.push(("J", e.time, e.lane, 5.0 - f64::from(e.judge.bucket() as u8)));
            }
            for hit in frame.mine_hits {
                events.push(("M", hit.time, hit.lane, hit.damage));
            }
        }
        let csv = std::fs::read_to_string(dir.join("expected.csv")).unwrap();
        let expected: Vec<_> = csv
            .lines()
            .map(|line| {
                let mut fields = line.split(',');
                let kind = fields.next().unwrap();
                let time = TimeUs(fields.next().unwrap().parse::<i64>().unwrap() * 1000);
                let lane = lane(fields.next().unwrap().parse().unwrap());
                let value = fields.next().unwrap().parse::<f64>().unwrap();
                (kind, time, lane, value)
            })
            .collect();
        assert_eq!(events, expected, "{name}");
        assert_eq!(session.score.ex_score(), 20);
        assert_eq!(session.score.max_combo, 11);
        assert_eq!(session.score.bp(), 2);
        assert_eq!(session.gauge.current().legacy_hp, Some(100.0));
        // OpenLR2's CheckClear precedes BMZ's separate assist restrictions.
        assert_eq!(
            compute_clear_type_for_rule(
                session.rule_mode,
                session.scored_total_notes,
                false,
                &session.score,
                &session.gauge
            ),
            ClearType::FullCombo
        );
    }
}

#[test]
fn flip_is_resolved_for_the_played_mode_before_placing_a_single_play() {
    let normal = fresh(ArrangeOption::SRandom);
    let expected = read(TEXT, &normal).unwrap();
    let requested = PlaySessionOptions { double_option: DoubleOption::Flip, ..normal };
    let played = read(TEXT, &requested).unwrap();
    assert_eq!(played.applied_arrange.double_option, DoubleOption::Off);
    assert_eq!(played.applied_arrange.s_random_scheme, SRandomScheme::OpenLr2V1);
    assert_eq!(lanes(&played.chart), lanes(&expected.chart));
}

#[test]
fn a_failed_placement_discards_the_partial_flip_and_runs_bmz_flip_once() {
    // All five destination keys are held when the next 2P note asks for a lane.
    let blocked = "#PLAYER 3\n#BPM 120\n#WAV01 a.wav\n#00161:01000001\n#00162:01000001\n\
        #00163:01000001\n#00164:01000001\n#00165:01000001\n#00121:00000100\n\
        #00211:01\n#00331:01\n";
    let extension =
        "#PLAYER 3\n#BPM 120\n#WAV01 a.wav\n#00121:01\n#001F1:01\n#00211:01\n#00331:01\n";
    for (text, reason) in [(blocked, "WouldNotTerminate"), (extension, "NotPlaced")] {
        let fresh = PlaySessionOptions {
            double_option: DoubleOption::Flip,
            arrange_seed: Some(7),
            ..fresh(ArrangeOption::SRandom)
        };
        let bmz = PlaySessionOptions { lr2_placement: Lr2PlacementMode::Recorded, ..fresh.clone() };
        let expected = read(text, &bmz).unwrap();
        let recorded = PlaySessionOptions {
            lr2_seed: Some(1234),
            s_random_scheme: SRandomScheme::OpenLr2V1,
            ..bmz
        };
        let err = read(text, &recorded).err().expect("strict replay must fail");
        assert!(err.to_string().contains(reason), "{err:#}");
        let copy = PlaySessionOptions { lr2_placement: Lr2PlacementMode::Copied, ..recorded };
        for options in [fresh, copy] {
            let played = read(text, &options).unwrap();
            assert_eq!(played.applied_arrange.double_option, DoubleOption::Flip);
            assert_ne!(played.applied_arrange.s_random_scheme, SRandomScheme::OpenLr2V1);
            assert_eq!(lanes(&played.chart), lanes(&expected.chart));
            assert!(
                played.chart.lane_notes[Lane::Key8.index()]
                    .iter()
                    .any(|n| n.kind == NoteKind::Tap && n.time == TimeUs(4_000_000))
            );
            assert!(
                played.chart.lane_notes[Lane::Key1.index()]
                    .iter()
                    .any(|n| n.kind == NoteKind::Invisible && n.time == TimeUs(6_000_000))
            );
        }
    }
}
