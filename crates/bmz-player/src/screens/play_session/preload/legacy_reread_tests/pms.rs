use super::*;
use bmz_chart::import::Lr2ReadVersion;
use bmz_core::input::InputKind;
use bmz_core::replay::ReplayEvent;
use bmz_gameplay::gauge::{gauge_total_for_play, legacy_gauge_rule};
use bmz_gameplay::session::advance_session_frame;

const HEAD: &str = "#PLAYER 1\n#BPM 120\n#WAV01 a.wav\n";

fn edge(lane: Lane, kind: InputKind, time: i64) -> ReplayEvent {
    ReplayEvent {
        applied_after: None,
        lane,
        kind,
        time: TimeUs(time),
        device_kind: Default::default(),
        scratch_direction: None,
    }
}

fn comparison_session(
    text: &str,
    mut options: PlaySessionOptions,
    player: ReplayPlayer,
) -> GameSession {
    let mut profile = ProfileConfig::new_default("test", "Test", 1);
    profile.play.rule_mode = options.rule_mode;
    profile.play.additional_rules = RuleMode::ALL.to_vec();
    options.compare_rules = true;
    options.gauge_override = Some(GaugeType::Normal);
    let chart = read(text, &options).chart;
    options.replay_player = Some(player);
    build_game_session(Arc::new(chart), &profile, options)
}

fn comparison_for(session: &GameSession, rule: RuleMode) -> &GameSession {
    &session.comparisons.iter().find(|c| c.session.rule_mode == rule).unwrap().session
}

fn advance_to(session: &mut GameSession, time: i64) {
    session.audio_clock.pause_at(TimeUs(time));
    advance_session_frame(session, &mut bmz_audio::queue::ScheduledSoundQueue::new());
}

#[test]
fn comparisons_score_the_shared_heads_and_charge_ends_beyond_the_lr2_cap() {
    use crate::screens::play_finish::play_result_from_session;
    use LnPolicySetting::{AutoCn, AutoHcn, AutoLn};
    // The mine at the LN start subtracts one from LR2's total only.
    let text = format!("#TOTAL 60.5\n{M_TEXT}");
    for (policy, notes) in [(AutoLn, 2), (AutoCn, 3), (AutoHcn, 3)] {
        let mut options = no_assist_options(RuleMode::Lr2);
        options.ln_policy_setting = policy;
        let player = ReplayPlayer::new(vec![
            edge(Lane::Key1, InputKind::Press, 2_500_000),
            edge(Lane::Key1, InputKind::Release, 3_000_000),
            edge(Lane::Key2, InputKind::Press, 4_000_000),
        ]);
        let mut session = comparison_session(&text, options, player);
        assert_eq!(session.scored_total_notes, notes - 1);
        assert_eq!(session.comparisons.len(), 3);
        advance_to(&mut session, 5_500_000);
        if policy == AutoLn {
            assert_eq!((session.score.past_notes, session.score.ex_score()), (1, 2));
        }
        for comparison in &session.comparisons {
            let other = &comparison.session;
            let result = play_result_from_session(other);
            assert_eq!((result.total_notes, result.score.past_notes), (notes, notes));
            assert_eq!((result.score.ex_score(), result.score.max_combo), (2 * notes, notes));
            if other.rule_mode != RuleMode::Dx {
                assert_eq!(other.gauge.current().definition.values[0], 60.5 / notes as f32);
            }
        }
    }
}

#[test]
fn comparisons_count_only_active_lanes_on_the_lr2_layout() {
    // The scan skips #IF 2 and chooses 7K. The selected branch keeps the 2P CN.
    let text = format!("{HEAD}#RANDOM 2\n#IF 2\n#00161:0101\n#ENDIF\n#ENDRANDOM\n#00219:01\n");
    let options = PlaySessionOptions {
        lr2_seed: Some(1),
        ln_policy_setting: LnPolicySetting::AutoCn,
        ..no_assist_options(RuleMode::Lr2)
    };
    let mut session = comparison_session(&text, options, ReplayPlayer::default());
    assert_eq!(session.chart.layout_key_mode().raw(), KeyMode::K7);
    assert_eq!(session.scored_total_notes, 3);
    advance_to(&mut session, 5_000_000);
    for c in &session.comparisons {
        assert_eq!((c.session.scored_total_notes, c.session.score.past_notes), (1, 1));
    }
}

#[test]
fn comparisons_recount_shared_branches_but_keep_the_default_gauge() {
    let text = format!(
        "#TOTAL 60.5\n{M_TEXT}#CONDITIONAL 1\n#WHEN AUTO==0\n#00313:01\n#DEFAULT\n#ENDCONDITIONAL\n"
    );
    let replay = ReplayPlayer { conditional_branches: Some(vec![0]), ..Default::default() };
    let mut session = comparison_session(&text, no_assist_options(RuleMode::Lr2), replay);
    assert_eq!(session.scored_total_notes, 1);
    advance_to(&mut session, 6_500_000);
    assert_eq!(session.conditional.decisions[0].branch, 0);
    assert_eq!(session.scored_total_notes, 2);
    for comparison in &session.comparisons {
        let other = &comparison.session;
        assert!(Arc::ptr_eq(&other.chart, &session.chart));
        assert_eq!(other.conditional.reference_total, Some(2));
        assert_eq!((other.scored_total_notes, other.score.past_notes), (3, 3));
        if other.rule_mode != RuleMode::Dx {
            assert_eq!(other.gauge.current().definition.values[0], 30.25);
        }
    }
}

#[test]
fn comparisons_keep_the_effective_rank_across_lr2_rereads_and_branches() {
    let branch =
        "#CONDITIONAL 1\n#WHEN SCORE>=1\n#00212:01\n#DEFAULT\n#00213:01\n#ENDCONDITIONAL\n";
    for (legacy, ranks, suffix) in [
        (false, "#RANK 0\n#DEFEXRANK 100", branch),
        // Pre-revision 7 used the last raw DEFEXRANK regardless of order.
        (true, "#DEFEXRANK 100\n#RANK 0", ""),
    ] {
        let text = format!("{HEAD}{ranks}\n#00111:01\n#00219:01\n{suffix}");
        let mut options = no_assist_options(RuleMode::Lr2);
        if legacy {
            options.lr2_read_version = Lr2ReadVersion::BeforeConditionalClock;
        }
        let mut player = ReplayPlayer::new(vec![edge(Lane::Key1, InputKind::Press, 2_012_000)]);
        player.legacy_rank_headers = legacy;
        let mut session = comparison_session(&text, options, player);
        let check = |s: &GameSession, ex| {
            assert_eq!(s.skin_judge_percent(), 25);
            let dx = comparison_for(s, RuleMode::Dx);
            assert_eq!(dx.skin_judge_percent(), if legacy { 25 } else { 75 });
            for (rule, width) in [(RuleMode::Beatoraja, 15_000), (RuleMode::Lr2Oraja, 18_000)] {
                let other = comparison_for(s, rule);
                assert_eq!(other.skin_judge_percent(), 75);
                assert_eq!(other.judge.core.window_set.note.pgreat_us, width);
                assert_eq!(other.score.ex_score(), ex);
            }
        };
        check(&session, 0);
        advance_to(&mut session, 2_112_000);
        assert_eq!(session.conditional.decisions.len(), usize::from(!legacy));
        check(&session, 2);
        assert_eq!(session.score.ex_score(), 1);
    }
}

#[test]
fn lr2_comparison_reads_the_integer_total_from_the_selected_branch() {
    for (header, total) in [
        ("#TOTAL 1e2\n", 1.0),
        ("\u{feff}#TOTAL 88\n", 160.0),
        ("#TOTAL 42\n#RANDOM 1\n#IF 2\n#TOTAL 99\n#ENDIF\n#ENDRANDOM\n", 42.0),
    ] {
        let text = format!("{header}{HEAD}#00111:01\n#00219:01\n");
        let options = no_assist_options(RuleMode::Beatoraja);
        let session = comparison_session(&text, options, ReplayPlayer::default());
        let gauge = &comparison_for(&session, RuleMode::Lr2).gauge.current().definition;
        assert_eq!(gauge.legacy.unwrap().damage[5], total / 2.0);
    }
}

#[test]
fn lr2_comparison_uses_bmz_totals_when_the_lr2_reader_cannot_read_the_chart() {
    use bmz_gameplay::gauge::gauge_total_for_comparison;

    let options = no_assist_options(RuleMode::Beatoraja);
    // The BOM hides #CONDITIONAL. BMZ reads 1e2 as 100, OpenLR2 would read 1.
    let text = format!(
        "\u{feff}#CONDITIONAL 1\n#WHEN SCORE>=1\n#00211:01\n#DEFAULT\n#00212:01\n#ENDCONDITIONAL\n\
         {HEAD}#TOTAL 1e2\n#00111:01\n"
    );
    let chart = read(&text, &options).chart;
    assert_eq!(gauge_total_for_comparison(&chart, 2, RuleMode::Lr2), 100.0);

    // BMSON specifies a percentage of the rule's default TOTAL.
    let bmson = r#"{"version":"1.0.0","info":{"title":"Test","artist":"","genre":"",
        "level":1,"init_bpm":120,"total":150},"sound_channels":[
        {"name":"k.wav","notes":[{"x":1,"y":240,"l":0,"c":false}]}]}"#;
    let chart = read_as("test.bmson", bmson, &options).chart;
    assert_eq!(gauge_total_for_comparison(&chart, 1, RuleMode::Lr2), 240.0);
}

#[test]
fn lr2_comparison_uses_the_same_rank_before_play_during_play_and_on_result() {
    let branch =
        "#CONDITIONAL 1\n#WHEN SCORE>=1\n#00211:01\n#DEFAULT\n#00212:01\n#ENDCONDITIONAL\n";
    for (name, text, percent, width, ex) in [
        ("rank.pms", format!("{HEAD}#RANK 0\n#DEFEXRANK 100\n#00111:01\n"), 25, 8_000, 1),
        ("normal.bms", format!("{HEAD}#DEFEXRANK 25\n#00111:01\n"), 75, 18_000, 2),
        // The BOM hides only the first line from OpenLR2. A hidden
        // #CONDITIONAL retains BMZ's headers, a hidden #RANK stays absent.
        ("hidden.bms", format!("\u{feff}{branch}{HEAD}#DEFEXRANK 67\n#00111:01\n"), 50, 15_000, 2),
        ("hidden-rank.bms", format!("\u{feff}#RANK 1\n{HEAD}#00111:01\n{branch}"), 75, 18_000, 2),
    ] {
        for primary in [RuleMode::Lr2, RuleMode::Beatoraja] {
            let mut profile = ProfileConfig::new_default("test", "Test", 1);
            profile.play.rule_mode = primary;
            profile.play.additional_rules = vec![RuleMode::Lr2, RuleMode::Beatoraja];
            let mut options = no_assist_options(primary);
            options.compare_rules = true;
            let chart = read_as(name, &text, &options).chart;
            let time = TimeUs(chart.notes_for_lane(Lane::Key1)[0].time.0 + 12_000);
            options.replay_player =
                Some(ReplayPlayer::new(vec![edge(Lane::Key1, InputKind::Press, time.0)]));
            let mut session = build_game_session(Arc::new(chart), &profile, options);
            let check = |session: &GameSession| {
                let lr2 = if primary == RuleMode::Lr2 {
                    session
                } else {
                    &session.comparisons[0].session
                };
                assert_eq!(lr2.rule_mode, RuleMode::Lr2);
                assert_eq!(lr2.skin_judge_percent(), percent, "{name} {primary:?}");
                assert_eq!(lr2.judge.core.window_set.note.pgreat_us, width, "{name} {primary:?}");
                lr2.score.ex_score()
            };
            assert_eq!(check(&session), 0);
            advance_to(&mut session, time.0 + 100_000);
            if text.contains("#CONDITIONAL") {
                assert_eq!(session.conditional.decisions.len(), 1);
            }
            assert_eq!(check(&session), ex, "{name} {primary:?}");
        }
    }
}

#[test]
fn comparisons_and_judge_algorithm_follow_the_library_mode_across_an_lr2_reread() {
    use bmz_core::key_mode::InputKeyMode;
    let source = library_chart(DSC).source_key_mode().unwrap();
    assert_eq!(source, SourceKeyMode::K10);
    let mut profile = ProfileConfig::new_default("test", "Test", 1);
    profile.normalize_play_mode_configs();
    profile.activate_play_mode(InputKeyMode::K9);
    profile.play.additional_rules.clear();
    profile.judge.judge_algorithm = JudgeAlgorithmConfig::Lowest;
    profile.activate_chart_modes(source, InputKeyMode::K9);
    profile.play.rule_mode = RuleMode::Lr2;
    profile.play.additional_rules = vec![RuleMode::Dx];
    profile.judge.judge_algorithm = JudgeAlgorithmConfig::Combo;
    for replay in [false, true] {
        let mut options = no_assist_options(RuleMode::Lr2);
        options.compare_rules = true;
        if replay {
            options.replay_player = Some(ReplayPlayer {
                judge_algorithm: Some(JudgeAlgorithm::Duration),
                ..Default::default()
            });
        }
        let chart = read_as("dsc.bms", DSC, &options).chart;
        assert_eq!(chart.source_key_mode(), SourceKeyMode::K9);
        let session = build_game_session(Arc::new(chart), &profile, options);
        assert_eq!(session.rule_mode, RuleMode::Lr2);
        assert_eq!(session.comparisons.len(), 1);
        let other = &session.comparisons[0].session;
        assert_eq!(other.rule_mode, RuleMode::Dx);
        let expected = if replay { JudgeAlgorithm::Duration } else { JudgeAlgorithm::Combo };
        assert_eq!(session.judge.core.algorithm, expected);
        assert_eq!(other.judge.core.algorithm, expected);
    }
}

#[test]
fn a_five_key_random_branch_keeps_the_seven_key_lr2_comparison() {
    use bmz_core::key_mode::InputKeyMode;
    // The library's default seed selects branch 2. Play branch 1.
    let text =
        "#BPM 120\n#WAV01 a.wav\n#00111:01\n#RANDOM 2\n#IF 2\n#00118:01\n#ENDIF\n#ENDRANDOM\n";
    assert_eq!(library_chart(text).source_key_mode(), Some(SourceKeyMode::K7));
    let mut profile = ProfileConfig::new_default("test", "Test", 1);
    profile.normalize_play_mode_configs();
    profile.activate_play_mode(InputKeyMode::K5);
    profile.play.additional_rules.clear();
    profile.activate_play_mode(InputKeyMode::K7);
    profile.play.rule_mode = RuleMode::Beatoraja;
    profile.play.additional_rules = vec![RuleMode::Lr2];
    let options = PlaySessionOptions {
        bms_random_choices: Some(vec![1]),
        compare_rules: true,
        ..no_assist_options(RuleMode::Beatoraja)
    };
    let chart = read(text, &options).chart;
    assert_eq!(chart.profile_key_mode(), SourceKeyMode::K7);
    assert_eq!(chart.source_key_mode(), SourceKeyMode::K5);
    let session = build_game_session(Arc::new(chart), &profile, options);
    assert_eq!(session.comparisons.len(), 1);
    assert_eq!(session.comparisons[0].session.rule_mode, RuleMode::Lr2);
}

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

fn pms_s_random(seed: u64, second: ArrangeOption) -> PlaySessionOptions {
    PlaySessionOptions {
        arrange: ArrangeOption::SRandom,
        arrange_2p: second,
        bms_random_seed: Some(seed),
        arrange_seed: Some(93),
        lr2_placement: Lr2PlacementMode::Auto,
        ..no_assist_options(RuleMode::Lr2)
    }
}

/// Destination keys sorted by time and lane. The reference draws again on 10,
/// before reading the mark array. Each row has 2P NORMAL, MIRROR, RANDOM and
/// S-RANDOM, respectively. The opening draw of seed 16 is 10.
#[test]
fn pms_s_random_draws_after_chart_choices_and_the_shared_table() {
    use ArrangeOption::{Mirror, Normal, Random, SRandom};
    for (name, text, rows) in [
        (
            "pms.pms",
            "#PLAYER 1\n#BPM 120\n#WAV01 a.wav\n#00111:01\n#00222:01\n#00325:01\n#00418:01\n#00519:01\n#00617:01\n",
            [
                ["912849", "198261", "319195", "912849"],
                ["966576", "144534", "625462", "966576"],
                ["854923", "256187", "763741", "854923"],
            ],
        ),
        (
            "held.pms",
            "#PLAYER 1\n#BPM 120\n#WAV01 a.wav\n#00151:01\n#00351:01\n#00112:01\n#00124:01\n#00213:01\n#00223:01\n#00314:01\n#00325:01\n#004D1:20\n#00416:01\n#00537:01\n#00517:01\n",
            [
                ["1294839255", "1681758581", "139126479", "1294839255"],
                ["5696737683", "1453447273", "2462628697", "5696737683"],
                ["4582935185", "256187592", "3671719574", "4582935185"],
            ],
        ),
        (
            "rand.pms",
            "#PLAYER 1\n#BPM 120\n#WAV01 a.wav\n#RANDOM 1\n#IF 1\n#00111:01\n#00224:01\n#00325:01\n#ENDIF\n#ENDRANDOM\n",
            [
                ["128", "982", "626", "128"],
                ["966", "144", "215", "966"],
                ["549", "561", "465", "549"],
            ],
        ),
        (
            "nine.bms",
            "#PLAYER 1\n#BPM 120\n#WAV01 a.wav\n#FP/DSC\n#00116:01\n#00211:01\n#00326:01\n#00417:01\n",
            [
                ["9128", "1982", "3191", "9128"],
                ["9665", "1445", "6254", "9665"],
                ["8549", "2561", "7637", "8549"],
            ],
        ),
    ] {
        for (seed, row) in [1, 16, 313].into_iter().zip(rows) {
            for (second, expected) in [Normal, Mirror, Random, SRandom].into_iter().zip(row) {
                let play = read_as(name, text, &pms_s_random(seed, second));
                assert_eq!(play.applied_arrange.s_random_scheme, SRandomScheme::OpenLr2V1);
                let mut heads: Vec<_> = play
                    .chart
                    .lane_notes
                    .iter()
                    .flatten()
                    .filter(|n| {
                        matches!(n.kind, NoteKind::Tap | NoteKind::LongStart | NoteKind::Mine)
                    })
                    .map(|n| (n.time, n.lane.index()))
                    .collect();
                heads.sort_unstable();
                let keys: String =
                    heads.iter().map(|&(_, lane)| char::from(b'0' + lane as u8)).collect();
                assert_eq!(keys, expected, "{name}, {seed}, {second:?}");
                assert_eq!(
                    play.chart.total_notes as usize,
                    heads.len() - usize::from(name == "held.pms")
                );
                if name == "held.pms" {
                    assert_eq!(play.chart.long_notes.len(), 1);
                    let lane = play.chart.long_notes[0].lane;
                    assert!(
                        play.chart
                            .notes_for_lane(lane)
                            .iter()
                            .any(|n| n.time == TimeUs(6_000_000) && n.kind == NoteKind::LongEnd)
                    );
                    assert!(
                        play.chart
                            .notes_for_lane(Lane::Key9)
                            .iter()
                            .any(|n| n.kind == NoteKind::Invisible)
                    );
                }
            }
        }
    }
}

#[test]
fn pms_s_random_is_independent_of_the_correction_and_seven_key_trainer() {
    let primary = pms_s_random(16, ArrangeOption::Normal);
    let expected = read_as("taps.pms", NINE_TAPS, &primary);
    assert_eq!(tap_keys(&expected.chart)[0], 9);
    for scheme in
        [SRandomScheme::NoThresholdV1, SRandomScheme::Legacy40MsV1, SRandomScheme::Lm120HzV1]
    {
        let options = PlaySessionOptions {
            random_trainer_seed: Some(7),
            s_random_scheme: scheme,
            ..primary.clone()
        };
        let new_play = read_as("taps.pms", NINE_TAPS, &options);
        assert_eq!(new_play.applied_arrange.s_random_scheme, SRandomScheme::OpenLr2V1);
        assert_eq!(tap_keys(&new_play.chart), tap_keys(&expected.chart));
        for version in [Lr2ReadVersion::BeforeNineKeys, Lr2ReadVersion::Current] {
            let bmz = read_as(
                "taps.pms",
                NINE_TAPS,
                &PlaySessionOptions {
                    lr2_read_version: version,
                    lr2_placement: Lr2PlacementMode::Recorded,
                    s_random_scheme: scheme,
                    ..primary.clone()
                },
            );
            assert_eq!(bmz.applied_arrange.s_random_scheme, scheme);
            assert_eq!(bmz.applied_arrange.seed, Some(93));
        }
    }
    let other = read_as(
        "taps.pms",
        NINE_TAPS,
        &PlaySessionOptions { rule_mode: RuleMode::Beatoraja, ..primary },
    );
    assert_ne!(other.applied_arrange.s_random_scheme, SRandomScheme::OpenLr2V1);
}

#[test]
fn pms_s_random_respects_dsc_after_the_seed_selects_an_ordinary_branch() {
    let text = format!(
        "{HEAD}#RANDOM 2\n#IF 1\n#FP/DSC\n#ENDIF\n#ENDRANDOM\n#00116:01\n#00211:01\n#00319:01\n"
    );
    for second in [ArrangeOption::Normal, ArrangeOption::Random, ArrangeOption::Mirror] {
        let play = read(&text, &pms_s_random(313, second));
        let keys = tap_keys(&play.chart);
        assert_eq!(play.applied_arrange.s_random_scheme, SRandomScheme::OpenLr2V1);
        assert_eq!(keys.len(), 3);
        assert_eq!(keys[0], 9);
        assert!(keys[1..].iter().all(|key| (1..=8).contains(key)));
    }
}

#[test]
fn pms_s_random_keeps_bmz_placement_for_dynamic_and_extended_charts() {
    let opts = pms_s_random(16, ArrangeOption::Random);
    for body in [
        "#CONDITIONAL 1\n#WHEN AUTO==0\n#00112:01\n#DEFAULT\n#00113:01\n#ENDCONDITIONAL\n",
        "#00111:01\n#002F1:01\n",
    ] {
        let text = format!("{HEAD}{body}");
        let play = read_as("branch.pms", &text, &opts);
        assert_ne!(play.applied_arrange.s_random_scheme, SRandomScheme::OpenLr2V1);
        assert_eq!(play.applied_arrange.seed, Some(93));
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

#[test]
fn bom_random_uses_only_the_headers_of_the_played_branch_for_lr2_comparison() {
    use bmz_gameplay::gauge::gauge_total_for_comparison;
    let text = format!(
        "\u{feff}#RANDOM 2\n#IF 1\n#RANK 0\n#TOTAL 42\n#00111:01\n#ENDIF\n\
         #IF 2\n#RANK 3\n#TOTAL 86\n#00112:01\n#ENDIF\n#ENDRANDOM\n{HEAD}#00219:01\n"
    );
    let options = PlaySessionOptions {
        bms_random_choices: Some(vec![1]),
        ..no_assist_options(RuleMode::Beatoraja)
    };
    let session = comparison_session(&text, options, ReplayPlayer::default());
    let lr2 = comparison_for(&session, RuleMode::Lr2);
    assert_eq!(session.chart.notes_for_lane(Lane::Key1).len(), 1);
    assert_eq!(session.chart.notes_for_lane(Lane::Key2).len(), 0);
    assert_eq!(session.skin_judge_percent(), 25);
    assert_eq!(session.chart.metadata.total, Some(42.0));
    assert_eq!(
        (lr2.skin_judge_percent(), gauge_total_for_comparison(&lr2.chart, 2, RuleMode::Lr2)),
        (25, 42.0)
    );
}

#[test]
fn bom_random_uses_only_the_headers_of_the_played_branch_for_conventional_comparison() {
    use bmz_gameplay::gauge::{gauge_total_for_chart, gauge_total_for_comparison};
    // OpenLR2 never sees the first #RANDOM. Neither #IF arm is played.
    let text = format!(
        "\u{feff}#RANDOM 2\n#IF 1\n#RANK 0\n#TOTAL 42\n#00111:01\n#ENDIF\n\
         #IF 2\n#RANK 3\n#TOTAL 86\n#00112:01\n#ENDIF\n#ENDRANDOM\n{HEAD}#00219:01\n"
    );
    let options = PlaySessionOptions { lr2_seed: Some(1), ..no_assist_options(RuleMode::Lr2) };
    let session = comparison_session(&text, options, ReplayPlayer::default());
    let beat = comparison_for(&session, RuleMode::Beatoraja);
    assert!(session.chart.notes_for_lane(Lane::Key1).is_empty());
    assert!(session.chart.notes_for_lane(Lane::Key2).is_empty());
    assert_eq!(session.skin_judge_percent(), 75);
    assert_eq!(session.chart.metadata.total, None);
    assert_eq!(
        (
            beat.skin_judge_percent(),
            gauge_total_for_comparison(&beat.chart, 1, RuleMode::Beatoraja)
        ),
        (75, gauge_total_for_chart(None, 1))
    );
}

#[test]
fn conventional_comparisons_share_one_chronological_copy_of_an_lr2_lane() {
    let text = format!("{HEAD}#00102:0.001\n#00111:00000101\n");
    let session =
        comparison_session(&text, no_assist_options(RuleMode::Lr2), ReplayPlayer::default());
    let original = session.chart.notes_for_lane(Lane::Key1);
    assert!(original[0].time > original[1].time);
    let first = comparison_for(&session, RuleMode::Beatoraja);
    assert_eq!(session.comparisons.len(), 3);
    for comparison in &session.comparisons {
        let other = &comparison.session;
        let ordered = other.chart.notes_for_lane(Lane::Key1);
        assert_eq!((ordered[0].id, ordered[1].id), (original[1].id, original[0].id));
        assert!(Arc::ptr_eq(&first.chart, &other.chart));
        let index = other.judge.chart_index().unwrap();
        assert!(index.matches(&other.chart));
        assert!(Arc::ptr_eq(first.judge.chart_index().unwrap(), index));
    }
}

#[test]
fn comparisons_ignore_inactive_hln_on_the_lr2_layout() {
    let text =
        format!("{HEAD}#HLNOBJ ZZ\n#RANDOM 2\n#IF 2\n#00121:01ZZ\n#ENDIF\n#ENDRANDOM\n#00219:01\n");
    let options = PlaySessionOptions { lr2_seed: Some(1), ..no_assist_options(RuleMode::Lr2) };
    let mut session = comparison_session(&text, options, ReplayPlayer::default());
    assert_eq!(session.chart.layout_key_mode().raw(), KeyMode::K7);
    assert!(session.chart.long_notes.iter().any(|pair| {
        !session.chart.layout_key_mode().active_lanes().contains(&pair.lane)
            && pair.mode.unwrap_or(session.chart.metadata.long_note_mode)
                == bmz_chart::model::LongNoteMode::Hln
    }));
    advance_to(&mut session, 3_500_000);
    for c in &session.comparisons {
        assert_eq!(c.session.scored_total_notes, 1);
        assert_eq!(c.session.score.past_notes, 0, "{:?}", c.session.rule_mode);
    }
    advance_to(&mut session, 5_000_000);
    for c in &session.comparisons {
        assert_eq!((c.session.scored_total_notes, c.session.score.past_notes), (1, 1));
    }
}

#[test]
fn comparisons_ignore_inactive_free_zones_on_the_lr2_layout() {
    for scratch in ["#00126:01\n", ""] {
        let text =
            format!("{HEAD}#001SH:01\n#RANDOM 2\n#IF 2\n{scratch}#ENDIF\n#ENDRANDOM\n#00219:01\n");
        let options = PlaySessionOptions { lr2_seed: Some(1), ..no_assist_options(RuleMode::Lr2) };
        let player = ReplayPlayer::new(vec![edge(Lane::Key7, InputKind::Press, 4_000_000)]);
        let mut session = comparison_session(&text, options, player);
        assert_eq!(session.chart.layout_key_mode().raw(), KeyMode::K7);
        let zone = session.chart.metadata.free_zones.first().expect("2P zone");
        assert_eq!(zone.lane, Lane::Scratch2);
        assert_eq!(zone.inner_notes.len(), usize::from(!scratch.is_empty()));
        advance_to(&mut session, 5_000_000);
        for c in &session.comparisons {
            let other = &c.session;
            assert_eq!((other.scored_total_notes, other.score.past_notes), (1, 1), "{scratch:?}");
            assert_eq!(other.score.ex_score(), 2);
            assert!(other.judge.is_exhausted(&other.chart), "{scratch:?}");
        }
    }
}
