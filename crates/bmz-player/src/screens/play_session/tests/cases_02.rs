use super::*;

#[test]
fn course_hcn_constraint_suppresses_empty_poor_for_an_undefined_long_note() {
    use crate::screens::play_start::{
        PlayStartOptions, apply_course_constraints, play_session_options_from_start,
    };
    use bmz_chart::model::{LongNoteMode, LongNotePair, LongNoteStyle};
    use bmz_core::course::{CourseConstraints, CourseLnConstraint};
    use bmz_core::judge::Judge;
    use bmz_core::replay::ReplayEvent;
    use bmz_gameplay::session::{PlayState, process_replay_inputs};

    let mut chart = chart();
    let head = NoteEvent { kind: NoteKind::LongStart, ..note(1, Lane::Key1, 1_000_000) };
    let tail = NoteEvent { kind: NoteKind::LongEnd, ..note(2, Lane::Key1, 2_000_000) };
    chart.long_notes.push(LongNotePair {
        lane: Lane::Key1,
        style: LongNoteStyle::ChannelPair,
        mode: None,
        start_note_id: head.id,
        end_note_id: tail.id,
        start_tick: head.tick,
        start_sub_tick: 0,
        end_tick: tail.tick,
        end_sub_tick: 0,
        start_time: head.time,
        end_time: tail.time,
        sound: None,
    });
    chart.lane_notes[Lane::Key1.index()] = vec![head, tail, note(3, Lane::Key1, 2_100_000)];
    chart.total_notes = 2;
    chart.end_time = TimeUs(2_100_000);
    let mut start = PlayStartOptions::default();
    apply_course_constraints(
        &mut start,
        &CourseConstraints { ln: CourseLnConstraint::Hcn, ..Default::default() },
    );
    let mut options = play_session_options_from_start(&Default::default(), start);
    let policy = crate::ln_policy::course_score_ln_policy(
        options.ln_policy_setting,
        options.ln_mode_override,
        ChartLnProfile::from_chart(&chart),
    );
    crate::ln_policy::apply_score_ln_policy_to_chart(policy, &mut chart);
    assert_eq!(chart.long_notes[0].mode, Some(LongNoteMode::Hcn));

    options.replay_player = Some(ReplayPlayer::new(
        [
            (1_000_000, InputKind::Press),
            (1_200_000, InputKind::Release),
            (1_700_000, InputKind::Press),
        ]
        .into_iter()
        .map(|(time, kind)| ReplayEvent {
            applied_after: None,
            time: TimeUs(time),
            kind,
            lane: Lane::Key1,
            device_kind: bmz_core::input::InputDeviceKind::Keyboard,
            scratch_direction: None,
        })
        .collect(),
    ));
    let mut profile = ProfileConfig::new_default("default", "Default", 1);
    for rule in [RuleMode::Beatoraja, RuleMode::Lr2Oraja, RuleMode::Dx] {
        profile.play.rule_mode = rule;
        let mut session = build_game_session(Arc::new(chart.clone()), &profile, options.clone());
        session.state = PlayState::Playing;
        process_replay_inputs(&mut session, TimeUs(1_000_000));
        let release = process_replay_inputs(&mut session, TimeUs(1_200_000));
        assert_eq!(release[0].judge, Judge::Poor);
        assert!(session.judge.core.lanes[Lane::Key1.index()].active_long.is_none());
        assert!(process_replay_inputs(&mut session, TimeUs(1_700_000)).is_empty());
        assert_eq!((session.score.bp(), session.score.past_notes), (1, 2));
        assert!(!session.judge.core.judged_notes.contains_key(&NoteId(3)));
    }
}

#[test]
fn battle_presentation_uses_opponent_arrangement_on_2p_lanes() {
    let mut primary = chart();
    primary.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7);
    primary.lane_notes[Lane::Key1.index()].push(NoteEvent {
        id: NoteId(1),
        lane: Lane::Key1,
        kind: NoteKind::Tap,
        tick: bmz_core::time::ChartTick(0),
        sub_tick: 0,
        time: TimeUs(0),
        sound: None,
        layered_sounds: Vec::new(),
        damage: None,
    });
    let mut opponent = primary.clone();
    opponent.lane_notes[Lane::Key2.index()] =
        std::mem::take(&mut opponent.lane_notes[Lane::Key1.index()]);
    for note in &mut opponent.lane_notes[Lane::Key2.index()] {
        note.lane = Lane::Key2;
    }

    apply_battle_opponent_chart(&mut primary, &opponent);

    assert_eq!(primary.layout_key_mode().raw(), KeyMode::K14);
    assert_eq!(primary.total_notes, 1);
    assert!(primary.lane_notes[Lane::Key8.index()].is_empty());
    assert_eq!(primary.lane_notes[Lane::Key9.index()].len(), 1);
    assert_eq!(primary.lane_notes[Lane::Key9.index()][0].lane, Lane::Key9);
}

#[test]
fn build_game_session_applies_dx_9key_pop_rules() {
    let mut profile = ProfileConfig::new_default("default", "Default", 1);
    profile.play.rule_mode = RuleMode::Dx;
    let mut chart = chart();
    chart.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K9);

    let session = build_game_session(Arc::new(chart), &profile, PlaySessionOptions::default());

    assert_eq!(session.base_judge_window.pgreat_us, 25_000);
    assert_eq!(session.base_judge_window.good_us, 116_667);
    assert_eq!(session.judge.core.window_set.long_note_end.good_us, 116_667);
    assert_eq!(
        session.judge.core.window_set.long_note_end_fast.map(|window| window.good_us),
        Some(281_667)
    );
    assert_eq!(session.judge.core.window_set.long_note_release_margin_us, 165_000);
    assert!(session.score.empty_poor_breaks_combo);
    let normal = session
        .gauge
        .gauges
        .iter()
        .find(|g| g.definition.gauge_type == GaugeType::Normal)
        .expect("Normal gauge present");
    assert_eq!((normal.definition.min, normal.definition.max), (2.0, 120.0));
    assert_eq!((normal.definition.init, normal.definition.border), (30.0, 85.0));
    assert_eq!(normal.definition.values[3..], [-1.992, -5.976, -5.976]);
}

#[test]
fn dx_9key_replay_judgements_apply_current_pop_damage() {
    use bmz_core::judge::Judge;
    use bmz_core::replay::ReplayEvent;
    use bmz_gameplay::session::{process_misses, process_replay_inputs};

    let mut profile = ProfileConfig::new_default("default", "Default", 1);
    profile.play.rule_mode = RuleMode::Dx;
    for (input_time, expected_judge, expected_gauge) in [
        (Some(850_000), Judge::Bad, 28.008),
        (Some(800_000), Judge::EmptyPoor, 24.024),
        (None, Judge::Poor, 24.024),
    ] {
        let mut chart = chart();
        chart.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K9);
        chart.lane_notes[Lane::Key1.index()].push(note(1, Lane::Key1, 1_000_000));
        let mut session = build_game_session(
            Arc::new(chart),
            &profile,
            PlaySessionOptions {
                gauge_override: Some(GaugeType::Normal),
                replay_player: Some(ReplayPlayer {
                    events: input_time
                        .map(|time| ReplayEvent {
                            applied_after: None,
                            lane: Lane::Key1,
                            kind: InputKind::Press,
                            time: TimeUs(time),
                            device_kind: bmz_core::input::InputDeviceKind::Keyboard,
                            scratch_direction: None,
                        })
                        .into_iter()
                        .collect(),
                    ..ReplayPlayer::default()
                }),
                ..PlaySessionOptions::default()
            },
        );

        let judgements = if let Some(time) = input_time {
            process_replay_inputs(&mut session, TimeUs(time))
        } else {
            process_misses(&mut session, TimeUs(1_200_000))
        };
        assert_eq!(judgements.len(), 1);
        assert_eq!(judgements[0].judge, expected_judge);
        assert!((session.gauge.current().value - expected_gauge).abs() < 0.000_1);
    }
}

#[test]
fn legacy_dx_pop_replay_uses_its_original_bands_and_margin() {
    use bmz_gameplay::judge::window::DxPopJudgeRevision;

    let mut profile = ProfileConfig::new_default("default", "Default", 1);
    profile.play.rule_mode = RuleMode::Dx;
    let mut chart = chart();
    chart.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K9);
    let session = build_game_session(
        Arc::new(chart),
        &profile,
        PlaySessionOptions {
            replay_player: Some(ReplayPlayer {
                dx_pop_judge_revision: DxPopJudgeRevision::Legacy,
                ..Default::default()
            }),
            ..Default::default()
        },
    );
    assert_eq!(session.judge.core.windows.good_us, 87_500);
    assert_eq!(session.judge.core.window_set.long_note_release_margin_us, 200_000);
}

#[test]
fn build_game_session_sets_empty_poor_combo_policy_from_keymode() {
    let profile = ProfileConfig::new_default("default", "Default", 1);
    let mut chart_k5 = chart();
    chart_k5.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K5);
    let mut chart_k7 = chart();
    chart_k7.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7);

    let session_k5 =
        build_game_session(Arc::new(chart_k5), &profile, PlaySessionOptions::default());
    let session_k7 =
        build_game_session(Arc::new(chart_k7), &profile, PlaySessionOptions::default());

    assert!(session_k5.score.empty_poor_breaks_combo);
    assert!(!session_k7.score.empty_poor_breaks_combo);
}

#[test]
fn mirror_permutation_k9_reverses_all_nine_keys() {
    let perm = mirror_permutation(KeyMode::K9);
    assert_eq!(perm[Lane::Key1 as usize], Lane::Key9 as usize);
    assert_eq!(perm[Lane::Key9 as usize], Lane::Key1 as usize);
    assert_eq!(perm[Lane::Key5 as usize], Lane::Key5 as usize);
}

#[test]
fn arrange_lane_groups_cover_no_scratch_keymodes() {
    for key_mode in [KeyMode::K4, KeyMode::K6, KeyMode::K8, KeyMode::K9] {
        let expected: Vec<usize> =
            key_mode.active_lanes().iter().map(|&lane| lane.index()).collect();

        assert_eq!(arrange_lane_groups(key_mode, false), vec![expected.clone()]);
        assert_eq!(arrange_lane_groups(key_mode, true), vec![expected]);
    }
}

#[test]
fn mirror_permutation_reverses_no_scratch_keymodes() {
    for key_mode in [KeyMode::K4, KeyMode::K6, KeyMode::K8, KeyMode::K9] {
        let perm = mirror_permutation(key_mode);
        let active = key_mode.active_lanes();

        for (source, dest) in active.iter().zip(active.iter().rev()) {
            assert_eq!(
                perm[source.index()],
                dest.index(),
                "mirror should reverse {} lane {:?}",
                key_mode.as_str(),
                source
            );
        }
    }
}

#[test]
fn random_lane_permutation_k9_preserves_active_lanes() {
    let perm = random_lane_permutation(42, KeyMode::K9, false, false);
    let active: HashSet<_> = KeyMode::K9.active_lanes().iter().map(|&lane| lane as usize).collect();
    let mapped: HashSet<_> =
        KeyMode::K9.active_lanes().iter().map(|&lane| perm[lane as usize]).collect();
    assert_eq!(active, mapped);
}

#[test]
fn random_permutations_preserve_no_scratch_active_lanes() {
    for key_mode in [KeyMode::K4, KeyMode::K6, KeyMode::K8, KeyMode::K9] {
        let active: HashSet<_> = key_mode.active_lanes().iter().map(|&lane| lane.index()).collect();
        for perm in [
            random_lane_permutation(42, key_mode, false, false),
            random_lane_permutation(42, key_mode, true, false),
            rotate_lane_permutation(42, key_mode, false, false),
            rotate_lane_permutation(42, key_mode, true, false),
        ] {
            let mapped: HashSet<_> =
                key_mode.active_lanes().iter().map(|&lane| perm[lane.index()]).collect();
            assert_eq!(
                active,
                mapped,
                "random permutation should stay inside {} active lanes",
                key_mode.as_str()
            );
        }
    }
}

#[test]
fn f_random_groups_keep_odd_center_lane_fixed() {
    assert_eq!(
        f_random_lane_groups(KeyMode::K7),
        vec![
            vec![Lane::Key1.index(), Lane::Key2.index(), Lane::Key3.index()],
            vec![Lane::Key5.index(), Lane::Key6.index(), Lane::Key7.index()],
        ]
    );
    assert_eq!(
        f_random_lane_groups(KeyMode::K5),
        vec![
            vec![Lane::Key1.index(), Lane::Key2.index()],
            vec![Lane::Key4.index(), Lane::Key5.index()],
        ]
    );
    assert_eq!(
        f_random_lane_groups(KeyMode::K9),
        vec![
            vec![Lane::Key1.index(), Lane::Key2.index(), Lane::Key3.index(), Lane::Key4.index(),],
            vec![Lane::Key6.index(), Lane::Key7.index(), Lane::Key8.index(), Lane::Key9.index(),],
        ]
    );
}

#[test]
fn f_random_groups_split_even_key_modes_into_halves() {
    assert_eq!(
        f_random_lane_groups(KeyMode::K4),
        vec![
            vec![Lane::Key1.index(), Lane::Key2.index()],
            vec![Lane::Key3.index(), Lane::Key4.index()],
        ]
    );
    assert_eq!(
        f_random_lane_groups(KeyMode::K8),
        vec![
            vec![Lane::Key1.index(), Lane::Key2.index(), Lane::Key3.index(), Lane::Key4.index(),],
            vec![Lane::Key5.index(), Lane::Key6.index(), Lane::Key7.index(), Lane::Key8.index(),],
        ]
    );
}

#[test]
fn f_random_keeps_7k_center_lane_in_place() {
    let mut chart = chart();
    chart.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7);
    chart.lane_notes[Lane::Key4.index()].push(note(1, Lane::Key4, 1_000_000));

    let applied = apply_arrange(&mut chart, ArrangeOption::FRandom, Some(42), None);

    assert_eq!(applied.arrange, ArrangeOption::FRandom);
    assert_eq!(applied.seed, Some(42));
    assert_eq!(chart.lane_notes[Lane::Key4.index()][0].lane, Lane::Key4);
    assert_eq!(chart.lane_notes[Lane::Key4.index()][0].id, NoteId(1));
}

#[test]
fn mf_random_applies_mirror_after_f_random() {
    let f_random = f_random_lane_permutation(42, KeyMode::K7, ArrangeOption::FRandom, false);
    let mf_random = f_random_lane_permutation(42, KeyMode::K7, ArrangeOption::MFRandom, false);
    let mirror = mirror_permutation(KeyMode::K7);

    assert_eq!(mf_random, compose_lane_permutations(&f_random, &mirror));
    assert_eq!(mf_random[Lane::Key4.index()], Lane::Key4.index());
}

#[test]
fn scratch_required_arrange_falls_back_to_normal_without_scratch_lane() {
    for key_mode in [KeyMode::K4, KeyMode::K6, KeyMode::K8, KeyMode::K9] {
        for arrange in
            [ArrangeOption::AllScratch, ArrangeOption::RandomEx, ArrangeOption::SRandomEx]
        {
            let mut chart = chart();
            chart.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(key_mode);
            chart.lane_notes[Lane::Key1.index()].push(note(1, Lane::Key1, 1_000_000));
            let before = lanes_for_notes(&chart);

            let applied = apply_arrange(&mut chart, arrange, Some(7), None);

            assert_eq!(applied.arrange, ArrangeOption::Normal);
            assert_eq!(applied.seed, Some(7));
            assert_eq!(applied.pattern, None);
            assert_eq!(lanes_for_notes(&chart), before);
        }
    }
}

#[test]
fn scratch_required_arrange_ignores_replay_pattern_without_scratch_lane() {
    for key_mode in [KeyMode::K4, KeyMode::K6, KeyMode::K8, KeyMode::K9] {
        let mut chart = chart();
        chart.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(key_mode);
        chart.lane_notes[Lane::Key1.index()].push(note(1, Lane::Key1, 1_000_000));
        let before = lanes_for_notes(&chart);

        let mut pattern: Vec<u8> = (0u8..LANE_COUNT as u8).collect();
        pattern[Lane::Key1.index()] = Lane::Key2.index() as u8;
        pattern[Lane::Key2.index()] = Lane::Key1.index() as u8;

        let applied = apply_arrange(&mut chart, ArrangeOption::RandomEx, Some(7), Some(&pattern));

        assert_eq!(applied.arrange, ArrangeOption::Normal);
        assert_eq!(applied.seed, Some(7));
        assert_eq!(applied.pattern, None);
        assert_eq!(lanes_for_notes(&chart), before);
    }
}

#[test]
fn note_arrange_keeps_no_scratch_modes_inside_active_lanes() {
    for key_mode in [KeyMode::K4, KeyMode::K6, KeyMode::K8, KeyMode::K9] {
        for arrange in [ArrangeOption::SRandom, ArrangeOption::Spiral, ArrangeOption::HRandom] {
            let mut chart = chart();
            chart.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(key_mode);
            for (index, &lane) in key_mode.active_lanes().iter().enumerate() {
                chart.lane_notes[lane.index()].push(note(
                    (index + 1) as u32,
                    lane,
                    1_000_000 + index as i64 * 1_000,
                ));
            }

            apply_arrange(&mut chart, arrange, Some(7), None);

            let active: HashSet<_> =
                key_mode.active_lanes().iter().map(|&lane| lane.index()).collect();
            for note in chart.lane_notes.iter().flatten() {
                assert!(
                    active.contains(&note.lane.index()),
                    "{arrange:?} should keep {} note {:?} inside active lanes",
                    key_mode.as_str(),
                    note.id
                );
            }
        }
    }
}

/// 3-note chords every 110ms: inside the 125ms H-RANDOM default, but outside
/// the 100ms value older BMZ releases used without a recorded threshold.
fn h_random_chord_stream() -> PlayableChart {
    let mut chart = chart();
    chart.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7);
    let mut id = 0;
    for step in 0..40 {
        let time = 1_000_000 + step * 110_000;
        for lane in [Lane::Key1, Lane::Key2, Lane::Key3] {
            id += 1;
            chart.lane_notes[lane.index()].push(note(id, lane, time));
        }
    }
    chart
}

fn shortest_same_lane_gap_us(chart: &PlayableChart) -> i64 {
    let mut times: [Vec<i64>; LANE_COUNT] = std::array::from_fn(|_| Vec::new());
    for note in chart.lane_notes.iter().flatten() {
        times[note.lane.index()].push(note.time.0);
    }
    times
        .iter_mut()
        .flat_map(|lane| {
            lane.sort_unstable();
            lane.windows(2).map(|pair| pair[1] - pair[0]).collect::<Vec<_>>()
        })
        .min()
        .unwrap_or(i64::MAX)
}

#[test]
fn h_random_avoids_same_lane_repeats_within_the_threshold() {
    for seed in 0..64 {
        let mut chart = h_random_chord_stream();
        let applied = apply_arrange_pair(
            &mut chart,
            ArrangeOption::HRandom,
            ArrangeOption::Normal,
            Some(seed),
            None,
            false,
            SRandomScheme::Lm120HzV1,
            None,
            Some(DEFAULT_H_RANDOM_THRESHOLD_MS),
            None,
        );
        assert_eq!(applied.h_random_threshold_ms, Some(DEFAULT_H_RANDOM_THRESHOLD_MS));
        assert_eq!(chart.lane_notes.iter().flatten().count(), 120);
        let gap = shortest_same_lane_gap_us(&chart);
        assert!(gap > 125_000, "seed {seed} produced a {gap}us repeat");
    }
}

#[test]
fn h_random_without_recorded_threshold_keeps_the_legacy_100ms_guard() {
    // Replays saved before the threshold was recorded must still unfold with
    // 100ms, which allows the 110ms repeats the 125ms default forbids.
    let repeated = (0..64).any(|seed| {
        let mut chart = h_random_chord_stream();
        apply_arrange_pair(
            &mut chart,
            ArrangeOption::HRandom,
            ArrangeOption::Normal,
            Some(seed),
            None,
            false,
            SRandomScheme::Lm120HzV1,
            None,
            None,
            None,
        );
        shortest_same_lane_gap_us(&chart) == 110_000
    });
    assert!(repeated);
}

/// Single notes every 10ms on Key1, so every lane could repeat within 40ms.
fn s_random_single_note_stream() -> PlayableChart {
    let mut chart = chart();
    chart.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7);
    for step in 0..60 {
        chart.lane_notes[Lane::Key1.index()].push(note(
            step + 1,
            Lane::Key1,
            1_000_000 + i64::from(step) * 10_000,
        ));
    }
    chart
}

fn s_random_shortest_gap(scheme: SRandomScheme, seed: i64) -> i64 {
    let mut chart = s_random_single_note_stream();
    let applied = apply_arrange_pair(
        &mut chart,
        ArrangeOption::SRandom,
        ArrangeOption::Normal,
        Some(seed),
        None,
        false,
        scheme,
        None,
        None,
        None,
    );
    assert_eq!(applied.s_random_scheme, scheme);
    assert_eq!(chart.lane_notes.iter().flatten().count(), 60);
    shortest_same_lane_gap_us(&chart)
}

#[test]
fn s_random_beatoraja_scheme_avoids_repeats_within_40ms() {
    for seed in 0..32 {
        let gap = s_random_shortest_gap(SRandomScheme::Legacy40MsV1, seed);
        assert!(gap > 40_000, "seed {seed} produced a {gap}us repeat");
    }
}

#[test]
fn s_random_lr2_scheme_has_no_interval_correction() {
    // Without a threshold a lane used 10ms earlier stays a candidate.
    assert!(
        (0..32).any(|seed| s_random_shortest_gap(SRandomScheme::NoThresholdV1, seed) == 10_000)
    );
}

#[test]
fn s_random_lr2_scheme_still_keeps_simultaneous_notes_and_held_lns_apart() {
    for seed in 0..32 {
        let mut chart = chart();
        chart.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7);
        let mut start = note(1, Lane::Key1, 1_000_000);
        start.kind = NoteKind::LongStart;
        let mut end = note(2, Lane::Key1, 1_500_000);
        end.kind = NoteKind::LongEnd;
        chart.lane_notes[Lane::Key1.index()].extend([start, end]);
        chart.long_notes.push(LongNotePair {
            lane: Lane::Key1,
            style: bmz_chart::model::LongNoteStyle::ChannelPair,
            mode: Some(LongNoteMode::Ln),
            sound: None,
            start_note_id: NoteId(1),
            end_note_id: NoteId(2),
            start_tick: bmz_core::time::ChartTick(1_000),
            start_sub_tick: 0,
            end_tick: bmz_core::time::ChartTick(1_500),
            end_sub_tick: 0,
            start_time: TimeUs(1_000_000),
            end_time: TimeUs(1_500_000),
        });
        let mut id = 2;
        for step in 0..10 {
            let time = 1_010_000 + step * 10_000;
            for lane in [Lane::Key2, Lane::Key3] {
                id += 1;
                chart.lane_notes[lane.index()].push(note(id, lane, time));
            }
        }
        apply_arrange_pair(
            &mut chart,
            ArrangeOption::SRandom,
            ArrangeOption::Normal,
            Some(seed),
            None,
            false,
            SRandomScheme::NoThresholdV1,
            None,
            None,
            None,
        );
        let ln_lane = chart.lane_notes.iter().flatten().find(|n| n.id == NoteId(1)).unwrap().lane;
        let mut seen = HashSet::new();
        for note in chart.lane_notes.iter().flatten() {
            assert!(seen.insert((note.lane, note.time)), "seed {seed} stacked {note:?}");
            if note.kind == NoteKind::Tap {
                assert_ne!(note.lane, ln_lane, "seed {seed} placed a note inside the held LN");
            }
        }
    }
}

#[test]
fn s_random_correction_maps_to_persistent_schemes() {
    use crate::config::profile_config::SRandomCorrectionConfig;
    for (correction, scheme, persistent) in [
        (SRandomCorrectionConfig::Lr2, SRandomScheme::NoThresholdV1, "no_threshold_v1"),
        (SRandomCorrectionConfig::Beatoraja, SRandomScheme::Legacy40MsV1, "legacy_40ms_v1"),
        (SRandomCorrectionConfig::Lm120Hz, SRandomScheme::Lm120HzV1, "lm_120hz_v1"),
    ] {
        assert_eq!(SRandomScheme::from_correction(correction), scheme);
        assert_eq!(scheme.as_str(), persistent);
        assert_eq!(SRandomScheme::from_persistent_str(persistent).unwrap(), scheme);
    }
    assert_eq!(SRandomCorrectionConfig::default(), SRandomCorrectionConfig::Lm120Hz);
}

#[test]
fn fresh_play_options_record_the_beatoraja_h_random_default() {
    assert_eq!(
        PlaySessionOptions::default().h_random_threshold_ms,
        Some(DEFAULT_H_RANDOM_THRESHOLD_MS)
    );
    assert_eq!(DEFAULT_H_RANDOM_THRESHOLD_MS, 15_000_u32.div_ceil(120));
}

#[test]
fn splitmix64_matches_known_seed_zero_outputs() {
    let mut rng = SplitMix64::new(0);

    assert_eq!(rng.next_u64(), 0xE220_A839_7B1D_CDAF);
    assert_eq!(rng.next_u64(), 0x6E78_9E6A_A1B9_65F4);
    assert_eq!(rng.next_u64(), 0x06C4_5D18_8009_454F);
}

#[test]
fn random_lane_shuffle_matches_beatoraja_java_fixture() {
    // java.util.Random(42) + LaneRandomShuffleModifier's remove-at-index loop.
    let lanes = vec![0, 1, 2, 3, 4, 5, 6];
    let mut perm: Vec<usize> = (0..LANE_COUNT).collect();
    let mut rng = ArrangeRng::new(42, false);

    shuffle_lane_group(&mut rng, &lanes, &mut perm, false);

    assert_eq!(&perm[..7], &[1, 4, 5, 0, 2, 6, 3]);
}

fn lr2_course_start(
    selected: crate::config::profile_config::GaugeTypeConfig,
    class: bmz_core::course::CourseClassConstraint,
) -> crate::screens::play_start::PlayStartOptions {
    let mut start = crate::screens::play_start::PlayStartOptions {
        gauge: Some(selected),
        ..Default::default()
    };
    crate::screens::play_start::apply_course_constraints(
        &mut start,
        &bmz_core::course::CourseConstraints { class, ..Default::default() },
    );
    start
}

fn lr2_course_chart() -> PlayableChart {
    let mut chart = chart();
    chart.lane_notes[Lane::Key1.index()] = vec![note(1, Lane::Key1, 1_000_000)];
    chart
}

fn lr2_course_session(
    rule: RuleMode,
    start: crate::screens::play_start::PlayStartOptions,
) -> GameSession {
    let mut profile = ProfileConfig::new_default("default", "Default", 1);
    profile.play.rule_mode = rule;
    let mut options =
        crate::screens::play_start::play_session_options_from_start(&Default::default(), start);
    options.rule_mode = rule;
    build_game_session(Arc::new(lr2_course_chart()), &profile, options)
}

#[test]
fn lr2_course_session_uses_openlr2_gauges() {
    use crate::config::profile_config::GaugeTypeConfig;
    use bmz_core::course::CourseClassConstraint;
    use bmz_gameplay::gauge::LegacyCourseType;

    for (class, selected, gauge, course) in [
        (
            CourseClassConstraint::Grade,
            GaugeTypeConfig::Easy,
            GaugeType::Normal,
            LegacyCourseType::Grade,
        ),
        (
            CourseClassConstraint::None,
            GaugeTypeConfig::AssistEasy,
            GaugeType::Easy,
            LegacyCourseType::Other,
        ),
    ] {
        let session = lr2_course_session(RuleMode::Lr2, lr2_course_start(selected, class));
        assert_eq!(session.gauge.selected, gauge);
        assert_eq!(session.gauge.legacy_course, Some(course));
        assert_eq!(session.gauge.current().legacy_hp, Some(100.0));

        // The placeholder shown while loading picks the same gauge.
        let mut profile = ProfileConfig::new_default("default", "Default", 1);
        profile.play.rule_mode = RuleMode::Lr2;
        let options = crate::screens::play_start::play_session_options_from_start(
            &Default::default(),
            lr2_course_start(selected, class),
        );
        let mut snapshot = bmz_render::snapshot::RenderSnapshot::default();
        apply_placeholder_session_visuals(
            &mut snapshot,
            &profile,
            PlayKeyModes::native(bmz_core::key_mode::SourceKeyMode::K7),
            &options,
        );
        assert_eq!(snapshot.gauge_type, gauge as i32);
        assert_eq!((snapshot.gauge, snapshot.gauge_border), (100.0, 2.0));
    }

    for rule in [RuleMode::Lr2Oraja, RuleMode::Beatoraja, RuleMode::Dx] {
        let start = lr2_course_start(GaugeTypeConfig::Easy, CourseClassConstraint::Grade);
        let session = lr2_course_session(rule, start);
        assert_eq!(session.gauge.selected, GaugeType::Class, "{rule:?}");
        assert_eq!(session.gauge.legacy_course, None);
    }
}

#[test]
fn old_lr2_course_replay_keeps_class_gauge() {
    use crate::config::profile_config::GaugeTypeConfig;
    use crate::select_options::DoubleOption;
    use crate::storage::replay::{REPLAY_JUDGE_REVISION, ReplayFile};
    use bmz_core::course::CourseClassConstraint;

    for (revision, recorded, expected, legacy) in [
        (10, GaugeType::ExClass, GaugeType::ExClass, false),
        (0, GaugeType::ExHardClass, GaugeType::ExHardClass, false),
        // Without a recorded class gauge, the old choice from the settings stays.
        (10, GaugeType::Hard, GaugeType::Class, false),
        (REPLAY_JUDGE_REVISION, GaugeType::Hard, GaugeType::Hard, true),
        (REPLAY_JUDGE_REVISION, GaugeType::ExHard, GaugeType::Normal, true),
    ] {
        let mut replay =
            ReplayFile::new([1; 32], 1, None, ArrangeOption::Normal, None, None, vec![])
                .with_playback_metadata(DoubleOption::Off, recorded, None);
        replay.rule_mode = Some(RuleMode::Lr2);
        replay.judge_revision = revision;
        let mut start = lr2_course_start(GaugeTypeConfig::Normal, CourseClassConstraint::Grade);
        crate::screens::play_start::apply_replay(&mut start, &replay).unwrap();

        let session = lr2_course_session(RuleMode::Lr2, start);

        assert_eq!(session.gauge.selected, expected, "revision {revision} {recorded:?}");
        assert_eq!(session.gauge.legacy_course.is_some(), legacy);
        assert_eq!(session.gauge.current().legacy_hp.is_some(), legacy);
    }
}

#[test]
fn lr2_course_hp_is_carried_to_the_next_stage_as_a_double() {
    use crate::config::profile_config::GaugeTypeConfig;
    use bmz_core::course::CourseClassConstraint;
    use bmz_core::judge::Judge;

    let start = lr2_course_start(GaugeTypeConfig::Normal, CourseClassConstraint::Grade);
    let mut first = lr2_course_session(RuleMode::Lr2, start.clone());
    for _ in 0..32 {
        first.gauge.apply_judge(Judge::Poor, 1.0);
    }
    for _ in 0..7 {
        first.gauge.apply_judge(Judge::Good, 1.0);
    }
    let hp = first.gauge.current().legacy_hp.unwrap();
    assert_ne!(hp, f64::from(hp as f32));

    let mut next = start;
    next.initial_gauge_values = Some(first.gauge.carry_values());
    let mut second = lr2_course_session(RuleMode::Lr2, next);
    assert_eq!(second.gauge.current().legacy_hp.map(f64::to_bits), Some(hp.to_bits()));

    while !second.gauge.current_closes_play_on_zero() {
        second.gauge.apply_judge(Judge::Bad, 1.0);
    }
    assert!(second.gauge.current().legacy_hp.unwrap() < 2.0);
}

/// A grade stage replay, as the between-stage result saves it to a song slot.
fn lr2_grade_stage_replay() -> crate::storage::replay::ReplayFile {
    let mut replay = crate::storage::replay::ReplayFile::new(
        [1; 32],
        1,
        None,
        ArrangeOption::Normal,
        None,
        None,
        vec![],
    )
    .with_playback_metadata(crate::select_options::DoubleOption::Off, GaugeType::Hard, None)
    .with_lr2_course_gauge(Some(bmz_gameplay::gauge::LegacyCourseType::Grade));
    replay.rule_mode = Some(RuleMode::Lr2);
    replay
}

#[test]
fn lr2_course_stage_replay_is_a_g_battle_opponent_on_its_course_gauge() {
    use crate::screens::play_start::{
        BattleTarget, BattleTargetPlayback, PlayStartOptions, play_session_options_from_start,
    };

    let mut profile = ProfileConfig::new_default("default", "Default", 1);
    profile.play.rule_mode = RuleMode::Lr2;
    let mut chart = lr2_course_chart();
    chart.total_notes = 300;
    let chart = Arc::new(chart);
    let start = PlayStartOptions {
        session_mode: SessionMode::GBattle,
        battle_target: Some(BattleTarget {
            provider: "local".to_string(),
            score_id: String::new(),
            player_id: String::new(),
            player_name: "REPLAY 1".to_string(),
            rank: 0,
            ex_score: 0,
            gauge: None,
            playback: BattleTargetPlayback::Replay(Box::new(lr2_grade_stage_replay())),
        }),
        gauge: Some(crate::config::profile_config::GaugeTypeConfig::ExHard),
        ..Default::default()
    };
    let mut options = play_session_options_from_start(&Default::default(), start);
    options.opponent_chart = Some(chart.clone());

    let session = build_game_session(chart, &profile, options);

    let opponent = session.opponent.independent.as_ref().unwrap();
    assert_eq!(opponent.gauge.legacy_course, Some(bmz_gameplay::gauge::LegacyCourseType::Grade));
    assert_eq!(opponent.gauge.selected, GaugeType::Hard);
    // The player's own gauge is the selected single gauge.
    assert_eq!(session.gauge.legacy_course, None);
    assert_eq!(session.gauge.selected, GaugeType::ExHard);
}

#[test]
fn lr2_course_stage_replay_inside_a_course_uses_the_course_of_the_attempt() {
    use crate::config::profile_config::GaugeTypeConfig;
    use bmz_core::course::CourseClassConstraint;
    use bmz_gameplay::gauge::LegacyCourseType;

    let mut start = lr2_course_start(GaugeTypeConfig::Normal, CourseClassConstraint::Grade);
    crate::screens::play_start::apply_replay(&mut start, &lr2_grade_stage_replay()).unwrap();

    let session = lr2_course_session(RuleMode::Lr2, start);

    assert_eq!(session.gauge.legacy_course, Some(LegacyCourseType::Grade));
    assert_eq!(session.gauge.selected, GaugeType::Hard);
    assert_eq!(session.gauge.current().legacy_hp, Some(100.0));
}

/// Play the same course stage replay normally and as a G-BATTLE opponent of a
/// player on NORMAL with GAS off. Returns both as EX score, gauge, value and
/// BAD count.
fn lr2_stage_replay_played_and_as_opponent(
    chart: PlayableChart,
    gauge: GaugeType,
    mode: GaugeAutoShiftMode,
    bottom: GaugeType,
    inputs: &[(Lane, InputKind, i64)],
) -> [(u32, GaugeType, f32, u32); 2] {
    use crate::screens::play_start::{
        BattleTarget, BattleTargetPlayback, PlayStartOptions, apply_replay,
        play_session_options_from_start,
    };
    use crate::storage::replay::RecordedGaugeAutoShift;

    let events = inputs
        .iter()
        .map(|&(lane, kind, time)| bmz_core::replay::ReplayEvent {
            applied_after: None,
            lane,
            kind,
            time: TimeUs(time),
            device_kind: Default::default(),
            scratch_direction: None,
        })
        .collect();
    let mut replay = crate::storage::replay::ReplayFile::new(
        [1; 32],
        1,
        None,
        ArrangeOption::Normal,
        None,
        None,
        events,
    )
    .with_playback_metadata(crate::select_options::DoubleOption::Off, gauge, None)
    .with_gauge_auto_shift(RecordedGaugeAutoShift { mode, bottom_shiftable_gauge: bottom })
    .with_lr2_course_gauge(Some(bmz_gameplay::gauge::LegacyCourseType::Other));
    replay.rule_mode = Some(RuleMode::Lr2);
    replay.judge_revision = crate::storage::replay::REPLAY_JUDGE_REVISION;

    let mut profile = ProfileConfig::new_default("default", "Default", 1);
    profile.play.rule_mode = RuleMode::Lr2;
    let chart = Arc::new(chart);
    let advance = |session: &mut bmz_gameplay::session::GameSession| {
        let mut queue = bmz_audio::queue::ScheduledSoundQueue::new();
        for time in (0..=20_000_000).step_by(16_000) {
            session.audio_clock.pause_at(TimeUs(time));
            bmz_gameplay::session::advance_session_frame(session, &mut queue);
        }
    };

    let mut start = PlayStartOptions::default();
    apply_replay(&mut start, &replay).unwrap();
    let options = play_session_options_from_start(&Default::default(), start);
    let mut played = build_game_session(chart.clone(), &profile, options);
    advance(&mut played);

    let start = PlayStartOptions {
        session_mode: SessionMode::GBattle,
        gauge: Some(crate::config::profile_config::GaugeTypeConfig::Normal),
        battle_target: Some(BattleTarget {
            provider: "local".to_string(),
            score_id: String::new(),
            player_id: String::new(),
            player_name: "REPLAY 1".to_string(),
            rank: 0,
            ex_score: 0,
            gauge: None,
            playback: BattleTargetPlayback::Replay(Box::new(replay)),
        }),
        ..Default::default()
    };
    let mut options = play_session_options_from_start(&Default::default(), start);
    options.opponent_chart = Some(chart.clone());
    let mut battle = build_game_session(chart, &profile, options);
    advance(&mut battle);

    let opponent = battle.opponent.independent.as_ref().unwrap();
    [
        (
            played.score.ex_score(),
            played.gauge.selected,
            played.gauge.current().value,
            played.score.judges.fast_bad + played.score.judges.slow_bad,
        ),
        (
            opponent.score.ex_score(),
            opponent.gauge.selected,
            opponent.gauge.current().value,
            opponent.score.judges.fast_bad + opponent.score.judges.slow_bad,
        ),
    ]
}

/// `count` notes on KEY1, one every 250 ms (wider than the LR2 BAD window) from 1 s.
fn lr2_stream_chart(count: u32) -> PlayableChart {
    let mut chart = lr2_course_chart();
    chart.lane_notes[Lane::Key1.index()] =
        (0..count).map(|i| note(i + 1, Lane::Key1, 1_000_000 + i64::from(i) * 250_000)).collect();
    chart.total_notes = count;
    chart.end_time = TimeUs(18_000_000);
    chart
}

fn with_mine(mut chart: PlayableChart, time: i64) -> PlayableChart {
    let mut mine = note(1000, Lane::Key2, time);
    mine.kind = NoteKind::Mine;
    mine.damage = Some(1.0);
    chart.lane_notes[Lane::Key2.index()] = vec![mine];
    chart
}

#[test]
fn lr2_stage_replay_opponent_keeps_the_recorded_hard_to_groove() {
    let presses: Vec<_> = (20..30)
        .flat_map(|i| {
            let time = 1_000_000 + i * 250_000;
            [(Lane::Key1, InputKind::Press, time), (Lane::Key1, InputKind::Release, time + 40_000)]
        })
        .collect();

    let [played, opponent] = lr2_stage_replay_played_and_as_opponent(
        lr2_stream_chart(30),
        GaugeType::Hard,
        GaugeAutoShiftMode::HardToGroove,
        GaugeType::AssistEasy,
        &presses,
    );

    assert_eq!((played.0, played.1), (20, GaugeType::Normal));
    assert_eq!(opponent, played);
}

#[test]
fn lr2_stage_replay_opponent_keeps_a_dead_course_gauge_dead() {
    // 59 misses leave GROOVE below 2 and EASY alive; the mine comes later.
    let [played, opponent] = lr2_stage_replay_played_and_as_opponent(
        with_mine(lr2_stream_chart(59), 17_000_000),
        GaugeType::Normal,
        GaugeAutoShiftMode::BestClear,
        GaugeType::Easy,
        &[(Lane::Key2, InputKind::Press, 16_900_000)],
    );

    assert_eq!(played.1, GaugeType::Easy);
    assert_eq!(opponent, played);
}

#[test]
fn lr2_stage_replay_opponent_keeps_a_mine_of_the_killing_poll() {
    // 58 misses leave GROOVE above 2. The last note's BAD takes it below, and
    // the mine of the same poll lifts it back to 2.
    let chart = with_mine(lr2_stream_chart(59), 15_649_000);

    let [played, opponent] = lr2_stage_replay_played_and_as_opponent(
        chart,
        GaugeType::Normal,
        GaugeAutoShiftMode::BestClear,
        GaugeType::Easy,
        &[(Lane::Key2, InputKind::Press, 15_300_000), (Lane::Key1, InputKind::Press, 15_650_000)],
    );

    assert_eq!((played.1, played.2, played.3), (GaugeType::Normal, 2.0, 1));
    assert_eq!(opponent, played);
}
