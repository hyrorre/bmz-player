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
