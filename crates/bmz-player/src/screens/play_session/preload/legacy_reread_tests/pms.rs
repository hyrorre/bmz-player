use super::*;
use bmz_chart::import::Lr2ReadVersion;
use bmz_gameplay::gauge::{gauge_total_for_play, legacy_gauge_rule};

const HEAD: &str = "#PLAYER 1\n#BPM 120\n#WAV01 a.wav\n";
const DSC: &str = "#PLAYER 1\n#BPM 120\n#WAV01 a.wav\n#FP/DSC\n#00111:01\n#00216:01\n#00326:01\n";

#[test]
fn pms_uses_lr2_rank_including_the_boundary_on_the_last_two_keys() {
    let text = format!("{HEAD}#RANK 0\n#DEFEXRANK 100\n#00124:01\n#00125:01\n");
    let options = no_assist_options(RuleMode::Lr2);
    let play = read_as("rank.pms", &text, &options);
    let keys = [Lane::Key8, Lane::Key9];
    for (offset, judge, expected_ex) in
        [(8_000, Judge::PGreat, 4), (9_000, Judge::Great, 2), (12_000, Judge::Great, 2)]
    {
        let hits = keys.map(|lane| (lane, 2_000_000 + offset));
        let (events, ex, bp) = play_v_in_three_updates(&play.chart, &hits);
        assert_eq!(
            events.iter().map(|e| (e.0, e.1)).collect::<Vec<_>>(),
            keys.map(|lane| (lane, judge))
        );
        assert_eq!((ex, bp), (expected_ex, 0));
    }
    let old = read_as(
        "rank.pms",
        &text,
        &PlaySessionOptions { lr2_read_version: Lr2ReadVersion::BeforeNineKeys, ..options },
    );
    let (_, ex, bp) = play_v_in_three_updates(&old.chart, &keys.map(|lane| (lane, 2_012_000)));
    assert_eq!((ex, bp), (4, 0));
}

#[test]
fn pms_origin_and_margin_follow_the_reader_on_both_sides_of_revision_ten() {
    for (data, expected) in [("01", 2_000_000), ("00010000", 500_000)] {
        let text = format!("{HEAD}#00011:{data}\n");
        for (rule, version, start) in [
            (RuleMode::Lr2, Lr2ReadVersion::Current, expected),
            (RuleMode::Lr2, Lr2ReadVersion::BeforeNineKeys, 1_000_000),
            (RuleMode::Lr2, Lr2ReadVersion::BeforeConditionalClock, 1_000_000),
            (RuleMode::Beatoraja, Lr2ReadVersion::Current, 1_000_000),
            (RuleMode::Lr2Oraja, Lr2ReadVersion::Current, 1_000_000),
        ] {
            let options =
                PlaySessionOptions { lr2_read_version: version, ..no_assist_options(rule) };
            let play = read_as("first.PMS", &text, &options);
            let head = &play.chart.notes_for_lane(Lane::Key1)[0];
            assert_eq!(head.time, TimeUs(start), "{data} {rule:?} {version:?}");
            assert_eq!(play.chart.metadata.legacy_note_ms.is_some(), start == expected);
        }
    }
}

const NINE_TAPS: &str = "#BPM 120\n#WAV01 a.wav\n#00111:01\n#00212:01\n#00313:01\n#00414:01\n#00515:01\n#00622:01\n#00723:01\n#00824:01\n#00925:01\n";

fn tap_keys(chart: &PlayableChart) -> Vec<usize> {
    let mut notes: Vec<_> = chart
        .lane_notes
        .iter()
        .flatten()
        .filter(|n| n.kind == NoteKind::Tap)
        .map(|n| (n.time, n.lane.index()))
        .collect();
    notes.sort_unstable();
    notes.into_iter().map(|(_, lane)| lane).collect()
}

#[test]
fn pms_both_options_update_one_table_in_order() {
    use ArrangeOption::{Mirror as M, Normal as N, Random as R};
    let normal = [1, 2, 3, 4, 5, 6, 7, 8, 9];
    let mirror = [9, 8, 7, 6, 5, 4, 3, 2, 1];
    for (seed, random, mr, rr) in [
        (1, [8, 9, 3, 4, 1, 7, 2, 6, 5], [2, 1, 7, 6, 9, 3, 8, 4, 5], [3, 5, 7, 4, 2, 8, 9, 1, 6]),
        (
            313,
            [7, 5, 2, 8, 3, 1, 4, 6, 9],
            [3, 5, 8, 2, 7, 9, 6, 4, 1],
            [7, 6, 1, 8, 5, 3, 2, 9, 4],
        ),
    ] {
        for (first, second, expected) in [
            (N, N, normal),
            (N, M, mirror),
            (N, R, random),
            (M, N, mirror),
            (M, M, mirror),
            (M, R, mr),
            (R, N, random),
            (R, M, mirror),
            (R, R, rr),
        ] {
            let options = PlaySessionOptions {
                arrange: first,
                arrange_2p: second,
                lr2_seed: Some(seed),
                ..no_assist_options(RuleMode::Lr2)
            };
            let play = read_as("nine.pms", NINE_TAPS, &options);
            assert_eq!(tap_keys(&play.chart), expected, "{first:?} {second:?}, seed {seed}");
            let applied = &play.applied_arrange;
            assert_eq!((applied.arrange, applied.arrange_2p), (first, second));
            assert_eq!(applied.lr2_seed, Some(seed));
            assert_eq!(applied.seed_2p, None);
            assert!(!play.score_save_disabled);
        }
    }
}

#[test]
fn pms_shared_table_follows_chart_draws_and_respects_old_replay_placement() {
    use ArrangeOption::{Normal, Random};
    let text = format!("#RANDOM 1\n#IF 1\n{NINE_TAPS}#ENDIF\n#ENDRANDOM\n");
    let options = PlaySessionOptions {
        arrange: Random,
        arrange_2p: Random,
        lr2_seed: Some(313),
        ..no_assist_options(RuleMode::Lr2)
    };
    let play = read_as("draw.pms", &text, &options);
    assert_eq!(tap_keys(&play.chart), [4, 6, 8, 5, 3, 2, 9, 1, 7]);
    let old = read_as(
        "draw.pms",
        &text,
        &PlaySessionOptions { lr2_read_version: Lr2ReadVersion::BeforeNineKeys, ..options.clone() },
    );
    assert_eq!(tap_keys(&old.chart), [5, 1, 8, 2, 6, 7, 3, 4, 9]);
    let other_rule = |arrange_2p| {
        read_as(
            "draw.pms",
            NINE_TAPS,
            &PlaySessionOptions {
                arrange: Normal,
                arrange_2p,
                ..no_assist_options(RuleMode::Beatoraja)
            },
        )
    };
    assert_eq!(tap_keys(&other_rule(Random).chart), tap_keys(&other_rule(Normal).chart));
}

#[test]
fn pms_grade_checks_the_second_option_and_restores_the_played_layout_on_retry() {
    use crate::screens::play_start::{
        PlayStartOptions, apply_arrange_override, apply_course_constraints,
        play_session_options_from_start,
    };
    use ArrangeOption::{Mirror, Normal, Random};
    use bmz_core::course::{CourseClassConstraint::*, CourseConstraints};
    let read_stage = |start| {
        let mut options = play_session_options_from_start(&Default::default(), start);
        options.rule_mode = RuleMode::Lr2;
        read_as("grade.pms", NINE_TAPS, &options)
    };
    for (class, second, expected) in [
        (Grade, Mirror, Normal),
        (Grade, Random, Normal),
        (GradeMirrorAllowed, Random, Normal),
        (GradeMirrorAllowed, Mirror, Mirror),
        (GradeRandomAllowed, Random, Random),
    ] {
        let mut start = PlayStartOptions {
            arrange: Normal,
            arrange_2p: second,
            bms_random_seed: Some(313),
            ..Default::default()
        };
        let constraints = CourseConstraints { class, ..Default::default() };
        apply_course_constraints(&mut start, &constraints);
        let played = read_stage(start);
        assert_eq!(played.applied_arrange.arrange_2p, expected);
        let keys = tap_keys(&played.chart);
        assert_eq!(
            keys[0],
            match expected {
                Mirror => 9,
                Random => 7,
                _ => 1,
            }
        );
        let mut retry = PlayStartOptions { arrange_2p: Random, ..Default::default() };
        apply_course_constraints(&mut retry, &constraints);
        apply_arrange_override(&mut retry, &played.applied_arrange);
        let again = read_stage(retry);
        assert_eq!(tap_keys(&again.chart), keys);
        assert_eq!(again.applied_arrange.arrange_2p, expected);
    }
}

#[test]
fn pms_second_setting_from_profile_moves_visible_notes_only() {
    use crate::config::profile_config::{ProfileConfig, RandomOptionConfig};
    let mut profile = ProfileConfig::new_default("pms", "Test", 1);
    profile.activate_play_mode(bmz_core::key_mode::InputKeyMode::K9);
    profile.play.rule_mode = RuleMode::Lr2;
    profile.play.random = RandomOptionConfig::Off;
    profile.play.random2 = RandomOptionConfig::Mirror;
    let options = crate::app::offline_play_options(&profile);
    let text = format!("{HEAD}#00111:01\n#00231:01\n#00351:01\n#00451:01\n#005D1:20\n");
    for random_trainer_seed in [None, Some(4321)] {
        let settings = PlaySessionOptions { random_trainer_seed, ..options.clone() };
        let play = read_as("settings.pms", &text, &settings);
        assert_eq!(play.applied_arrange.arrange_2p, ArrangeOption::Mirror);
        let chart = &play.chart;
        assert_eq!(tap_keys(chart), [9]);
        assert_eq!(chart.long_notes[0].lane, Lane::Key9);
        assert!(chart.notes_for_lane(Lane::Key9).iter().any(|n| n.kind == NoteKind::Mine));
        assert_eq!(chart.notes_for_lane(Lane::Key1).len(), 1);
        assert_eq!(chart.notes_for_lane(Lane::Key1)[0].kind, NoteKind::Invisible);
    }
}

#[test]
fn pms_dsc_omitted_by_the_branch_keeps_the_scratch_on_key_nine() {
    use ArrangeOption::{Mirror, Normal, Random};
    let text = format!(
        "{HEAD}#RANDOM 2\n#IF 1\n#FP/DSC\n#ENDIF\n#ENDRANDOM\n\
        #00116:01\n#00211:01\n#00319:01\n"
    );
    for (first, second, expected) in
        [(Normal, Random, [9, 5, 3]), (Mirror, Normal, [9, 1, 3]), (Normal, Mirror, [9, 1, 3])]
    {
        let play = read(
            &text,
            &PlaySessionOptions {
                lr2_seed: Some(313),
                arrange: first,
                arrange_2p: second,
                ..no_assist_options(RuleMode::Lr2)
            },
        );
        assert_eq!(tap_keys(&play.chart), expected);
        assert!(play.chart.notes_for_lane(Lane::Scratch).is_empty());
        assert_eq!(play.chart.total_notes, 3);
    }
}

#[test]
fn pms_dynamic_branches_keep_clock_and_source_for_each_replay_revision() {
    use Lr2ReadVersion::{BeforeConditionalClock, BeforeNineKeys, Current};
    for (name, marker) in [("branch.pms", ""), ("branch.bms", "#FP/DSC\n")] {
        let text = format!(
            "{HEAD}{marker}#00011:00010000\n#CONDITIONAL 1\n#WHEN AUTO==0\n\
             #00112:01\n#DEFAULT\n#00113:01\n#ENDCONDITIONAL\n"
        );
        for version in [BeforeConditionalClock, BeforeNineKeys, Current] {
            let options = PlaySessionOptions {
                lr2_read_version: version,
                ..no_assist_options(RuleMode::Lr2)
            };
            let play = read_as(name, &text, &options);
            let program = play.chart.metadata.conditional.as_ref().unwrap();
            let dsc = !marker.is_empty();
            let clock = version == Current || (version == BeforeNineKeys && dsc);
            let margin = TimeUs(if clock { 0 } else { 500_000 });
            let source =
                if dsc && version != Current { SourceKeyMode::K5 } else { SourceKeyMode::K9 };
            let first = if dsc && version == Current { Lane::Key2 } else { Lane::Key1 };
            assert_eq!(program.uses_openlr2_clock(), clock);
            assert_eq!(program.margin, margin);
            let selected = program.materialize(&[Some(0)]).unwrap();
            for chart in [&play.chart, &selected] {
                assert_eq!(chart.source_key_mode(), source, "{name} {version:?}");
                // Revisions 8–9 used the LR2 clock for DSC but retained the BMS notes.
                assert_eq!(
                    chart.metadata.legacy_note_ms.is_some(),
                    version == Current,
                    "{name} {version:?}"
                );
                assert_eq!(chart.metadata.start_note_margin, margin);
                assert_eq!(chart.notes_for_lane(first)[0].time, TimeUs(500_000 + margin.0));
            }
            assert_eq!(
                selected
                    .notes_for_lane(if dsc && version == Current { Lane::Key3 } else { Lane::Key2 })
                    .len(),
                1
            );
        }
    }
}

#[test]
fn pms_normal_gauge_uses_the_integer_prefix_of_total() {
    for (value, expected) in [("1e2", 0.5), ("160.5", 80.0)] {
        let text = format!("{HEAD}#TOTAL {value}\n#00124:01\n#00125:01\n");
        let chart = read_as("total.pms", &text, &no_assist_options(RuleMode::Lr2)).chart;
        assert_eq!(chart.total_notes, 2);
        let total = gauge_total_for_play(&chart.metadata, chart.total_notes, RuleMode::Lr2);
        let normal =
            legacy_gauge_rule(bmz_core::clear::GaugeType::Normal, total, chart.total_notes)
                .unwrap();
        assert_eq!(normal.damage[5], expected);
    }
}

#[test]
fn pms_dsc_in_an_unselected_branch_still_plays_an_old_five_key_shuffle() {
    let text =
        format!("{HEAD}#RANDOM 2\n#IF 1\n#FP/DSC\n#ENDIF\n#ENDRANDOM\n#00111:01\n#00216:01\n");
    let options = PlaySessionOptions {
        lr2_read_version: Lr2ReadVersion::BeforeNineKeys,
        lr2_seed: Some(1),
        arrange: ArrangeOption::SRandom,
        s_random_scheme: SRandomScheme::OpenLr2V1,
        lr2_placement: Lr2PlacementMode::Recorded,
        ..no_assist_options(RuleMode::Lr2)
    };
    let play = read(&text, &options);
    let original = read(&text.replace("#FP/DSC\n", ""), &options);
    assert_eq!(play.chart.source_key_mode(), SourceKeyMode::K5);
    assert_eq!(play.chart.notes_for_lane(Lane::Scratch).len(), 1);
    assert_eq!(lane_of(&play.chart, NoteKind::Tap), lane_of(&original.chart, NoteKind::Tap));
    assert_eq!(play.applied_arrange.s_random_scheme, SRandomScheme::OpenLr2V1);
}

#[test]
fn pms_dsc_does_not_save_a_nine_key_play_in_the_five_key_battle_bucket() {
    let text = format!("{HEAD}#FP/DSC\n#00111:01\n#00216:01\n");
    assert_eq!(library_chart(&text).source_key_mode(), Some(SourceKeyMode::K5));
    for (rule, version, bucket, layout) in [
        (RuleMode::Lr2, Lr2ReadVersion::Current, DoubleOptionScoreBucket::Off, KeyMode::K9),
        (
            RuleMode::Lr2,
            Lr2ReadVersion::BeforeNineKeys,
            DoubleOptionScoreBucket::Battle,
            KeyMode::K10,
        ),
        (
            RuleMode::Beatoraja,
            Lr2ReadVersion::Current,
            DoubleOptionScoreBucket::Battle,
            KeyMode::K10,
        ),
    ] {
        let options = PlaySessionOptions {
            rule_mode: rule,
            lr2_read_version: version,
            ..legacy(LnPolicySetting::AutoLn, DoubleOption::Battle)
        };
        let play = read(&text, &options);
        assert_eq!(play.score_key.double_option, bucket);
        assert_eq!(play.chart.layout_key_mode().raw(), layout);
        assert!(!play.score_save_disabled);
        if version == Lr2ReadVersion::Current {
            assert_eq!(play.score_key, select_key(&text, &options));
        }
    }
}

#[test]
fn pms_dsc_preserves_the_library_source_and_resolves_a_nine_key_play_and_score() {
    let row = library_chart(DSC);
    assert_eq!(row.source_key_mode(), Some(SourceKeyMode::K10));
    assert_eq!(row.mode_for_rule(RuleMode::Lr2), Some(SourceKeyMode::K9));
    assert_eq!(row.mode_for_rule(RuleMode::Beatoraja), Some(SourceKeyMode::K10));
    let options = legacy(LnPolicySetting::AutoLn, DoubleOption::Flip);
    let play = read(DSC, &options);
    assert_eq!(play.chart.source_key_mode(), SourceKeyMode::K9);
    assert_eq!(play.chart.metadata.key_modes.input().raw(), KeyMode::K9);
    assert_eq!(play.score_key, select_key(DSC, &options));
    assert!(!play.score_save_disabled);
    for (lane, ms) in [(Lane::Key2, 2000), (Lane::Key1, 4000), (Lane::Key9, 6000)] {
        assert_eq!(play.chart.notes_for_lane(lane)[0].time, TimeUs(ms * 1000));
    }
    for rule in [RuleMode::Lr2, RuleMode::Beatoraja] {
        let old = read(
            DSC,
            &PlaySessionOptions {
                lr2_read_version: Lr2ReadVersion::BeforeNineKeys,
                ..no_assist_options(rule)
            },
        );
        assert_eq!(old.chart.source_key_mode(), SourceKeyMode::K10);
        for lane in [Lane::Key1, Lane::Scratch, Lane::Scratch2] {
            assert_eq!(old.chart.notes_for_lane(lane).len(), 1);
        }
    }
}
