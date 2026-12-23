use super::*;
use crate::screens::play_finish::play_result_from_session;
use crate::screens::result_model::ResultSummary;
use crate::storage::play_result::StoredPlayResult;
use bmz_gameplay::rule::RuleMode;
use bmz_gameplay::session::advance_session_frame;

fn summary(s: &GameSession) -> ResultSummary {
    ResultSummary::from_play_result(
        &play_result_from_session(s),
        &StoredPlayResult::default(),
        &s.chart,
        bmz_gameplay::session::skin_judge_percent(
            &s.chart,
            s.replay_player.as_ref(),
            s.primary_key_mode,
            s.rule_mode,
        ),
    )
}

#[test]
fn scoring_rules_resume_after_reloading_an_lr2_profile() {
    use crate::config::profile_config::ProfileConfig;
    let mut profile = ProfileConfig::new_default("test", "Test", 1);
    profile.play.additional_rules.push(RuleMode::Dx);
    profile.play.rule_mode = RuleMode::Lr2;
    let mut loaded: ProfileConfig = toml::from_str(&toml::to_string(&profile).unwrap()).unwrap();
    assert_eq!(loaded.play.rule_mode, RuleMode::Lr2);
    assert_eq!(loaded.play.additional_rules, [RuleMode::Dx]);
    for primary in [RuleMode::Lr2, RuleMode::Dx, RuleMode::Lr2Oraja, RuleMode::Beatoraja] {
        loaded.play.rule_mode = primary;
        let session = prepared_for_rules(
            SharedInputBackend::default(),
            super::result_settlement::single_note_chart(),
            &loaded,
        );
        assert_eq!(session.rule_mode, primary);
        if matches!(primary, RuleMode::Lr2 | RuleMode::Dx) {
            assert!(session.comparisons.is_empty());
        } else {
            assert_eq!(session.comparisons.len(), 1);
            assert_eq!(session.comparisons[0].session.rule_mode, RuleMode::Dx);
        }
    }
}

#[test]
fn finish_after_last_note_settles_comparisons_instead_of_interrupting_them() {
    use super::result_settlement::{key, single_note_chart};
    let mut profile = crate::config::profile_config::ProfileConfig::new_default("test", "Test", 1);
    profile.play.additional_rules = vec![RuleMode::Lr2Oraja, RuleMode::Dx];
    let input = SharedInputBackend::default();
    let mut session = prepared_for_rules(input.clone(), single_note_chart(), &profile);
    // Leave one comparison with its final note still pending at the stop.
    let pending = session.comparisons.pop().unwrap();
    let mut audio = AudioEngine::new(1_000_000);
    session.audio_clock.current_frame.store(1_000_000, Ordering::Relaxed);
    input.push_shared_event(key(InputKind::Press, 1000));
    advance_session_frame(&mut session, &mut audio);
    assert_eq!(session.score.ex_score(), 2);
    session.comparisons.push(pending);
    assert!(session.request_finish());
    session.audio_clock.current_frame.store(1_100_000, Ordering::Relaxed);
    advance_session_frame(&mut session, &mut audio);
    let comparison = &session.comparisons[0];
    assert!(!comparison.interrupted);
    assert_eq!(summary(&comparison.session).clear_type, bmz_core::clear::ClearType::Max);
    assert!(comparison.session.scoring_closed_at.is_some());
    let pending = &session.comparisons[1];
    assert!(!pending.interrupted);
    assert_eq!(pending.session.score.past_notes, 1);
    assert_eq!(pending.session.score.bp(), 1);
}

#[test]
fn independent_settlement_and_interruption_use_the_primary_stop_boundary() {
    let input = SharedInputBackend::default();
    let mut profile = crate::config::profile_config::ProfileConfig::new_default("test", "Test", 1);
    profile.play.additional_rules = vec![RuleMode::Dx, RuleMode::Lr2Oraja];
    let mut session =
        prepared_for_rules(input.clone(), super::result_settlement::single_note_chart(), &profile);
    let mut audio = AudioEngine::new(1_000_000);
    let advance = |s: &mut GameSession, audio: &mut AudioEngine, time: u64| {
        s.audio_clock.current_frame.store(time, Ordering::Relaxed);
        advance_session_frame(s, audio);
    };
    advance(&mut session, &mut audio, 1);
    // A secondary HARD failure freezes that result while the others keep playing.
    let other = &mut session.comparisons[0].session;
    other.gauge = bmz_gameplay::gauge::GaugeState::new(bmz_core::clear::GaugeType::Hard, 160.0, 1);
    other.gauge.set_initial_value(0.0);
    advance(&mut session, &mut audio, 500_000);
    let early = &session.comparisons[0];
    assert_eq!(early.session.state, PlayState::Failed);
    assert!(!early.interrupted);
    assert_eq!(early.session.scoring_closed_at, Some(TimeUs(500_000)));
    assert_eq!(session.scoring_closed_at, None);
    assert!(session.request_manual_stop());
    advance(&mut session, &mut audio, 510_000);
    let remaining = &session.comparisons[1];
    assert!(remaining.interrupted);
    assert_eq!(remaining.session.scoring_closed_at, session.scoring_closed_at);
    assert_eq!(session.comparisons[0].session.scoring_closed_at, Some(TimeUs(500_000)));
}

#[test]
fn later_rule_keeps_receiving_inputs_after_primary_settlement() {
    use super::result_settlement::{key, single_note_chart};
    let chart = single_note_chart();
    let mut profile = crate::config::profile_config::ProfileConfig::new_default("test", "Test", 1);
    let mut margins = RuleMode::ALL.map(|rule| {
        profile.play.rule_mode = rule;
        let session = prepared_for_rules(SharedInputBackend::default(), chart.clone(), &profile);
        (session.judge.core.window_set.result_settle_margin_us(), rule)
    });
    margins.sort_by_key(|(margin, _)| *margin);
    let [(short, primary), _, (long, secondary)] = margins;
    assert!(short < long);
    let make_run = |rule, additional_rules| {
        let mut profile = profile.clone();
        profile.play.rule_mode = rule;
        profile.play.additional_rules = additional_rules;
        let input = SharedInputBackend::default();
        let mut s = prepared_for_rules(input.clone(), chart.clone(), &profile);
        s.offsets.input_offset_us = -10_000;
        let mut audio = AudioEngine::new(1_000_000);
        let mut saw_primary_closed = false;
        for ms in 0..2000 {
            let at = ms * 1000;
            s.audio_clock.current_frame.store(at as u64, Ordering::Relaxed);
            if ms == 1010 || ms == 1020 {
                input.push_shared_event(key(
                    if ms == 1010 { InputKind::Press } else { InputKind::Release },
                    ms,
                ));
            }
            let between = 1_000_000 + short + 15_000;
            if at >= between && at < between + 1000 {
                if !s.comparisons.is_empty() {
                    assert!(s.scoring_closed_at.is_some());
                    assert!(s.comparisons[0].session.scoring_closed_at.is_none());
                    saw_primary_closed = true;
                }
                input.push_shared_event(key(InputKind::Press, ms));
            }
            advance_session_frame(&mut s, &mut audio);
        }
        assert!(s.comparisons.is_empty() || saw_primary_closed);
        s
    };
    let single = make_run(secondary, vec![]);
    let multi = make_run(primary, vec![secondary]);
    let comparison = &multi.comparisons[0].session;
    assert_eq!(summary(comparison), summary(&single));
    assert_eq!(comparison.gauge, single.gauge);
    assert_eq!(comparison.scoring_closed_at, single.scoring_closed_at);
    assert!(multi.scoring_closed_at < comparison.scoring_closed_at);
    assert_eq!(multi.replay_recorder.events.len(), 2);
}

fn run_rules(
    chart: Arc<PlayableChart>,
    primary: RuleMode,
    additional: &[RuleMode],
) -> (GameSession, Vec<bmz_render::snapshot::ResultGraphSnapshot>) {
    let input = SharedInputBackend::default();
    let mut profile = crate::config::profile_config::ProfileConfig::new_default("test", "Test", 1);
    profile.play.rule_mode = primary;
    profile.play.additional_rules = additional.to_vec();
    let mut session = prepared_for_rules(input.clone(), chart.clone(), &profile);
    let mut audio = AudioEngine::new(1_000_000);
    let mut graphs = vec![ResultGraphCollector::for_runtime(&chart); 1 + session.comparisons.len()];
    for tick in (0..=2500).step_by(10) {
        session.audio_clock.current_frame.store(tick as u64 * 1000, Ordering::Relaxed);
        for event in events(tick) {
            input.push_shared_event(event);
        }
        let frame = advance_session_frame(&mut session, &mut audio);
        graphs[0].record_runtime_frame(&session, &frame);
        if let Some(end) = session.scoring_closed_at {
            graphs[0].record_terminal_gauges(&session.gauge, end);
        }
        for (graph, rule) in graphs[1..].iter_mut().zip(&session.comparisons) {
            graph.record_scoring_frame(
                &rule.session,
                frame.times.audio_now,
                &rule.frame_judgements,
            );
            if let Some(end) = rule.session.scoring_closed_at {
                graph.record_terminal_gauges(&rule.session.gauge, end);
            }
        }
    }
    let graphs = graphs
        .into_iter()
        .zip(std::iter::once(&session).chain(session.comparisons.iter().map(|c| &c.session)))
        .map(|(g, s)| g.snapshot_for_session(s))
        .collect();
    (session, graphs)
}

#[test]
#[ignore = "manual CPU measurement; run alone with --ignored --nocapture"]
fn measure_dense_chart_rule_scoring() {
    let mut chart = super::result_settlement::single_note_chart();
    let dense = Arc::make_mut(&mut chart);
    let tap = dense.lane_notes[Lane::Key1.index()][0].clone();
    dense.lane_notes = std::array::from_fn(|_| Vec::new());
    dense.total_notes = 1600;
    dense.end_time = TimeUs(10_000_000);
    for chord in 0..400 {
        for (index, lane) in
            [Lane::Key1, Lane::Key2, Lane::Key3, Lane::Key4].into_iter().enumerate()
        {
            let time = (chord + 1) * 25_000;
            dense.lane_notes[lane.index()].push(NoteEvent {
                lane,
                time: TimeUs(time),
                tick: ChartTick(bmz_chart::timing::us_to_ticks(time, 120.0)),
                id: NoteId((chord * 4 + index as i64) as u32),
                ..tap.clone()
            });
        }
    }
    let mut frames = [vec![], vec![], vec![]];
    let mut input_frames = frames.clone();
    for pass in 0..4 {
        for step in 0..3 {
            let count = (step + pass) % 3;
            let mut profile =
                crate::config::profile_config::ProfileConfig::new_default("test", "Test", 1);
            profile.play.additional_rules = RuleMode::ALL[1..=count].to_vec();
            let input = SharedInputBackend::default();
            let mut session = prepared_for_rules(input.clone(), chart.clone(), &profile);
            let mut audio = bmz_audio::queue::ScheduledSoundQueue::new();
            for ms in 1..=10_020 {
                session.audio_clock.current_frame.store(ms * 1000, Ordering::Relaxed);
                let edge = match ms % 25 {
                    0 if ms <= 10_000 => Some(InputKind::Press),
                    10 if ms >= 25 => Some(InputKind::Release),
                    _ => None,
                };
                if let Some(kind) = edge {
                    for control in ["Z", "S", "X", "D"] {
                        let mut event = super::result_settlement::key(kind, ms as i64);
                        event.control = keyboard_control(control);
                        input.push_shared_event(event);
                    }
                }
                let start = Instant::now();
                advance_session_frame(&mut session, &mut audio);
                let nanos = start.elapsed().as_nanos();
                if pass > 0 {
                    frames[count].push(nanos);
                    if edge.is_some() {
                        input_frames[count].push(nanos);
                    }
                }
            }
            assert_eq!(session.score.past_notes, 1600);
        }
    }
    for (i, (all, input)) in frames.iter_mut().zip(&mut input_frames).enumerate() {
        let stats = |values: &mut Vec<u128>| {
            values.sort_unstable();
            [50, 95, 99].map(|p| values[values.len() * p / 100] as f64 / 1000.0)
        };
        println!(
            "{} rules, update us p50/p95/p99 {:?}, updates with input {:?}",
            i + 1,
            stats(all),
            stats(input)
        );
    }
}

#[test]
fn simultaneous_rules_match_single_runs_including_ln_cn_hcn_mines_and_all_gauges() {
    for mode in [KeyMode::K7, KeyMode::K9] {
        let mut chart = chart();
        Arc::make_mut(&mut chart).metadata.key_modes =
            bmz_core::key_mode::PlayKeyModes::from_import(mode);
        let singles = RuleMode::ALL.map(|rule| run_rules(chart.clone(), rule, &[]));
        for primary in RuleMode::ALL {
            let (multi, graphs) = run_rules(chart.clone(), primary, &RuleMode::ALL);
            assert_eq!(multi.comparisons.len(), 2);
            for (i, s) in std::iter::once(&multi)
                .chain(multi.comparisons.iter().map(|c| &c.session))
                .enumerate()
            {
                let (single, baseline) =
                    singles.iter().find(|(b, _)| b.rule_mode == s.rule_mode).unwrap();
                assert_eq!(summary(s), summary(single), "{mode:?} {primary:?} {:?}", s.rule_mode);
                assert_eq!(s.score.ghost, single.score.ghost);
                assert_eq!(s.gauge, single.gauge);
                assert_eq!(s.scoring_closed_at, single.scoring_closed_at);
                assert_eq!(graphs[i], baseline[0]);
                if i == 0 {
                    assert_eq!(s.replay_recorder.events, single.replay_recorder.events);
                } else {
                    assert!(s.replay_recorder.events.is_empty());
                    assert!(Arc::ptr_eq(&s.chart, &multi.chart));
                    assert!(Arc::ptr_eq(
                        s.judge.chart_index().unwrap(),
                        multi.judge.chart_index().unwrap()
                    ));
                }
            }
        }
    }
}
