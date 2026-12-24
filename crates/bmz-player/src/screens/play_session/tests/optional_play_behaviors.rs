use super::*;
use bmz_chart::model::{BgaEvent, BgaEventKind};
use bmz_core::time::ChartTick;

#[test]
fn mixed_course_uses_the_stage_judge_algorithm_without_changing_the_course_rule() {
    use crate::config::profile_config::JudgeAlgorithmConfig;
    use bmz_core::key_mode::{InputKeyMode, PlayKeyModes, SourceKeyMode};
    let mut profile = ProfileConfig::new_default("test", "Test", 1);
    profile.normalize_play_mode_configs();
    profile.play.rule_mode = RuleMode::Beatoraja;
    profile.judge.judge_algorithm = JudgeAlgorithmConfig::Combo;
    profile.activate_play_mode(InputKeyMode::K9);
    profile.play.rule_mode = RuleMode::Dx;
    profile.judge.judge_algorithm = JudgeAlgorithmConfig::Lowest;
    profile.activate_chart_modes(SourceKeyMode::K7, InputKeyMode::K9);
    let mut stage = chart();
    stage.metadata.key_modes = PlayKeyModes::native(SourceKeyMode::K9);
    let session = build_game_session(Arc::new(stage), &profile, PlaySessionOptions::default());
    assert_eq!(session.rule_mode, RuleMode::Beatoraja);
    assert_eq!(
        session.judge.core.algorithm,
        judge_algorithm_from_config(JudgeAlgorithmConfig::Lowest)
    );
}

#[test]
fn comparisons_follow_the_source_chart_across_key_conversion() {
    use bmz_core::key_mode::{InputKeyMode, KeyTransformation, PlayKeyModes, SourceKeyMode};
    let mut profile = ProfileConfig::new_default("test", "Test", 1);
    profile.normalize_play_mode_configs();
    profile.play.additional_rules = vec![RuleMode::Beatoraja, RuleMode::Dx];
    profile.activate_play_mode(InputKeyMode::K9);
    profile.play.additional_rules = vec![RuleMode::Lr2Oraja];
    let mut chart = chart();
    chart.metadata.key_modes = PlayKeyModes::try_new(
        SourceKeyMode::K7,
        KeyTransformation::SevenToNine { keep_seven_key_rules: false },
    )
    .unwrap();
    let session = build_game_session(
        Arc::new(chart),
        &profile,
        PlaySessionOptions { compare_rules: true, ..Default::default() },
    );
    assert_eq!(session.comparisons.len(), 1);
    assert_eq!(session.comparisons[0].session.rule_mode, RuleMode::Dx);
}

#[test]
fn assist_easy_equal_damage_is_applied_to_beatoraja_comparison_only() {
    let mut profile = ProfileConfig::new_default("default", "Default", 0);
    profile.play.rule_mode = RuleMode::Lr2Oraja;
    profile.play.additional_rules = vec![RuleMode::Beatoraja, RuleMode::Dx];
    profile.play.assist_easy_equal_damage = true;
    let session = build_game_session(
        Arc::new(chart()),
        &profile,
        PlaySessionOptions { compare_rules: true, ..Default::default() },
    );
    assert!(!session.gauge.assist_easy_equal_damage);
    assert_eq!(session.comparisons.len(), 2);
    for comparison in session.comparisons {
        assert_eq!(
            comparison.session.gauge.assist_easy_equal_damage,
            comparison.session.rule_mode == RuleMode::Beatoraja,
        );
    }
}

#[test]
fn assist_easy_equal_damage_replays_use_recorded_not_current_profile() {
    use crate::config::profile_config::{GaugeAutoShiftConfig, GaugeTypeConfig};
    use crate::storage::replay::{ReplayFile, load_replay, save_replay};
    use bmz_core::judge::Judge;
    let chart = Arc::new(chart());
    let mut profile = ProfileConfig::new_default("default", "Default", 0);
    profile.play.gauge = GaugeTypeConfig::AssistEasy;
    profile.play.gauge_auto_shift = GaugeAutoShiftConfig::Off;
    let temp = tempfile::tempdir().unwrap();
    for enabled in [false, true] {
        profile.play.assist_easy_equal_damage = enabled;
        let options = PlaySessionOptions { initial_gauge_value: Some(64.0), ..Default::default() };
        let mut live = build_game_session(chart.clone(), &profile, options.clone());
        live.gauge.apply_judge(Judge::Poor, 1.0);
        assert_eq!(live.gauge.current().value, if enabled { 59.5 } else { 61.0 });
        let file = ReplayFile::new(
            chart.identity.file_sha256,
            1,
            None,
            ArrangeOption::Normal,
            None,
            None,
            Vec::new(),
        )
        .with_playback_metadata(DoubleOption::Off, GaugeType::AssistEasy, None)
        .with_assist_easy_equal_damage(enabled);
        let path = temp.path().join("saved.bmzreplay");
        save_replay(&path, &file).unwrap();
        let saved = load_replay(&path).unwrap();
        assert!(saved.supported_version());
        assert_eq!(saved.assist_easy_equal_damage, enabled);
        profile.play.assist_easy_equal_damage = !enabled;
        let mut replay = build_game_session(
            chart.clone(),
            &profile,
            PlaySessionOptions { replay_player: Some(saved.player()), ..options },
        );
        replay.gauge.apply_judge(Judge::Poor, 1.0);
        assert_eq!(replay.gauge, live.gauge);
    }
}

#[test]
fn optional_play_behaviors_reach_session_without_changing_score_chart_or_practice_range() {
    let mut chart = chart();
    chart.bgm_events.push(SoundEvent {
        tick: ChartTick(0),
        sub_tick: 0,
        time: TimeUs(7_000_000),
        sound: SoundId(1),
    });
    chart.bga_events = vec![
        BgaEvent {
            tick: ChartTick(0),
            time: TimeUs(8_000_000),
            asset: None,
            kind: BgaEventKind::Base,
        },
        BgaEvent {
            tick: ChartTick(0),
            time: TimeUs(9_000_000),
            asset: None,
            kind: BgaEventKind::Layer,
        },
        BgaEvent {
            tick: ChartTick(0),
            time: TimeUs(10_000_000),
            asset: None,
            kind: BgaEventKind::Layer2,
        },
        BgaEvent {
            tick: ChartTick(0),
            time: TimeUs(99_000_000),
            asset: None,
            kind: BgaEventKind::Poor,
        },
    ];
    let chart = Arc::new(chart);
    for enabled in [false, true] {
        let mut profile = ProfileConfig::new_default("default", "Default", 0);
        profile.play.wait_all_notes_result = enabled;
        profile.play.hide_misslayer_on_good = enabled;
        profile.play.play_keysound_on_miss = enabled;
        for practice in [false, true] {
            for replay in [false, true] {
                for autoplay in [false, true] {
                    let options = PlaySessionOptions {
                        session_mode: if practice {
                            SessionMode::Practice
                        } else {
                            SessionMode::Normal
                        },
                        autoplay,
                        replay_player: replay.then(ReplayPlayer::default),
                        initial_gauge_value: Some(50.0),
                        ..Default::default()
                    };
                    let session = build_game_session(chart.clone(), &profile, options);
                    assert_eq!(
                        session.result_wait_end_time,
                        (enabled && !practice).then_some(TimeUs(10_000_000))
                    );
                    assert_eq!(session.hide_misslayer_on_good, enabled);
                    assert_eq!(session.play_keysound_on_miss, enabled);
                    assert_eq!(session.chart.identity, chart.identity);
                    assert_eq!(session.chart.end_time, chart.end_time);
                    assert_eq!(session.assist.level, bmz_gameplay::session::AssistLevel::None);
                    assert_eq!(session.gauge.current().value, 50.0);
                }
            }
        }
    }
}

#[test]
fn result_wait_uses_bgm_and_hidden_notes_and_handles_empty_chart() {
    let mut profile = ProfileConfig::new_default("default", "Default", 0);
    profile.play.wait_all_notes_result = true;
    let mut chart = chart();
    assert_eq!(
        build_game_session(Arc::new(chart.clone()), &profile, Default::default())
            .result_wait_end_time,
        Some(TimeUs(0))
    );
    chart.bgm_events.push(SoundEvent {
        tick: ChartTick(0),
        sub_tick: 0,
        time: TimeUs(7_000_000),
        sound: SoundId(1),
    });
    assert_eq!(
        build_game_session(Arc::new(chart.clone()), &profile, Default::default())
            .result_wait_end_time,
        Some(TimeUs(7_000_000))
    );
    chart.lane_notes[Lane::Key1.index()].push(NoteEvent {
        id: NoteId(99),
        lane: Lane::Key1,
        kind: NoteKind::Invisible,
        tick: ChartTick(0),
        sub_tick: 0,
        time: TimeUs(9_000_000),
        sound: None,
        layered_sounds: Vec::new(),
        damage: None,
    });
    assert_eq!(
        build_game_session(Arc::new(chart), &profile, Default::default()).result_wait_end_time,
        Some(TimeUs(9_000_000))
    );
}
