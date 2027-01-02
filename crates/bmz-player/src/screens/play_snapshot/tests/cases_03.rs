use super::*;

#[test]
fn speed_at_uses_the_first_factor_from_the_start() {
    let events = [speed_event(1920, 1_000_000, 2.0), speed_event(3840, 2_000_000, 3.0)];
    for time in [-500_000, 0, 500_000, 1_000_000] {
        let tick = time as f64 * 1920.0 / 1_000_000.0;
        assert_eq!(super::speed_at(&events, TimeUs(time), tick, false), 2.0);
        assert_eq!(super::speed_at(&events, TimeUs(time), tick, true), 1.0);
    }
    assert_eq!(super::speed_at(&[], TimeUs(0), 0.0, false), 1.0);
}

#[test]
fn speed_at_keeps_last_factor_at_duplicate_tick() {
    let events = [
        speed_event(0, 0, 1.0),
        speed_event(1920, 1_000_000, 2.0),
        speed_event(1920, 1_000_000, 3.0),
        speed_event(3840, 2_000_000, 5.0),
    ];
    let at = |us, tick| super::speed_at(&events, TimeUs(us), tick, false);
    assert_eq!(at(500_000, 960.0), 1.5);
    assert_eq!(at(1_000_000, 1920.0), 3.0);
    assert_eq!(at(1_500_000, 2880.0), 4.0);
    // Same chart position at distinct times cannot define a slope.
    let collapsed = [speed_event(100, 100, 2.0), speed_event(100, 200, 4.0)];
    assert_eq!(super::speed_at(&collapsed, TimeUs(150), 100.0, false), 4.0);
}

#[test]
fn accumulate_scroll_preserves_boundaries_reverse_and_negative_factors() {
    let segments = [(0.0, 2.0), (100.0, 0.5), (200.0, -1.0)];
    let integral = ScrollIntegralCache::from_segments(segments);

    assert!((super::accumulate_scroll(&segments, 0.0, 50.0) - 100.0).abs() < 1e-6);
    assert!((super::accumulate_scroll(&segments, 0.0, 150.0) - 225.0).abs() < 1e-6);
    assert!((super::accumulate_scroll(&segments, 0.0, 250.0) - 200.0).abs() < 1e-6);
    assert!((super::accumulate_scroll(&segments, 50.0, 250.0) - 100.0).abs() < 1e-6);
    assert!((super::accumulate_scroll(&segments, 250.0, 50.0) + 100.0).abs() < 1e-6);
    assert_eq!(super::accumulate_scroll(&segments, 50.0, 50.0), 0.0);
    for (from_tick, to_tick) in
        [(0.0, 50.0), (0.0, 150.0), (0.0, 250.0), (50.0, 250.0), (250.0, 50.0), (50.0, 50.0)]
    {
        let expected = super::accumulate_scroll(&segments, from_tick, to_tick);
        assert!((integral.delta(from_tick, to_tick) - expected).abs() < 1e-6);
    }

    let duplicate_tick = [(0.0, 2.0), (0.0, 3.0), (100.0, 1.0)];
    assert!((super::accumulate_scroll(&duplicate_tick, 0.0, 50.0) - 150.0).abs() < 1e-6);
    let duplicate_integral = ScrollIntegralCache::from_segments(duplicate_tick);
    assert!((duplicate_integral.delta(0.0, 50.0) - 150.0).abs() < 1e-6);

    let delayed_event = [(100.0, 2.0), (200.0, 0.5)];
    let delayed_integral = ScrollIntegralCache::from_segments(delayed_event);
    for (from_tick, to_tick) in [(0.0, 50.0), (0.0, 100.0), (50.0, 150.0), (250.0, 50.0)] {
        let expected = super::accumulate_scroll(&delayed_event, from_tick, to_tick);
        assert!((delayed_integral.delta(from_tick, to_tick) - expected).abs() < 1e-6);
    }
    assert_eq!(delayed_integral.delta(0.0, f64::EPSILON / 2.0), 0.0);
}

#[test]
fn build_render_snapshot_applies_speed_factor() {
    let mut chart = chart();
    chart.speed_events = vec![speed_event(0, 0, 2.0)];
    let profile = ProfileConfig::new_default("default", "Default", 1);
    let mut session = build_game_session(Arc::new(chart), &profile, PlaySessionOptions::default());
    session.hispeed = 1.0;

    let snapshot = build_render_snapshot(&session, TimeUs(0), &[], None);
    let y = snapshot.visible_notes[Lane::Key1.index()][0].y;
    assert!((y - 1.0).abs() < 1e-3, "expected ~1.0 with SPEED 2.0, got {y}");
    assert_eq!(snapshot.note_display_duration_ms, 1000);

    // beatoraja の enableConstant と同じく、CONSTANT 中は SPEED を無視する。
    session.constant_enabled = true;
    let snapshot = build_render_snapshot(&session, TimeUs(0), &[], None);
    assert_eq!(snapshot.note_display_duration_ms, 2000);
}

#[test]
fn build_render_snapshot_applies_current_speed_to_whole_lane() {
    let mut chart = chart();
    // 最初の指定は 0.5s。1s のノーツにもカーソル位置の SPEED を掛ける。
    chart.speed_events = vec![speed_event(960, 500_000, 1.5), speed_event(1920, 1_000_000, 3.0)];
    let profile = ProfileConfig::new_default("default", "Default", 1);
    let mut session = build_game_session(Arc::new(chart), &profile, PlaySessionOptions::default());
    session.hispeed = 1.0;

    let snapshot = build_render_snapshot(&session, TimeUs(0), &[], None);
    let y = snapshot.visible_notes[Lane::Key1.index()][0].y;
    assert!(approx_eq(y, 0.75));
    assert_eq!(snapshot.note_display_duration_ms, 1333);

    // 0.75s 地点の SPEED は 2.25。残り距離 0.125 × 2.25。
    let snapshot = build_render_snapshot(&session, TimeUs(750_000), &[], None);
    let y = snapshot.visible_notes[Lane::Key1.index()][0].y;
    assert!(approx_eq(y, 0.28125));
    assert_eq!(snapshot.note_display_duration_ms, 889);
}

#[test]
fn speed_interpolates_by_beat_across_bpm_change() {
    use bmz_chart::model::{TimingEvent, TimingEventKind};
    let mut chart = chart();
    // 1s (1920 ticks) で BPM 120→240。SPEED は 0s=1.0 → 1.5s(3840 ticks)=3.0。
    chart.timing_events = vec![TimingEvent {
        tick: ChartTick(1920),
        sub_tick: 0,
        time: TimeUs(1_000_000),
        kind: TimingEventKind::BpmChange { bpm: 240.0 },
    }];
    chart.speed_events = vec![speed_event(0, 0, 1.0), speed_event(3840, 1_500_000, 3.0)];
    let profile = ProfileConfig::new_default("default", "Default", 1);
    let session = build_game_session(Arc::new(chart), &profile, PlaySessionOptions::default());

    // 1s で2拍、そこからは0.25sごとに1拍進む。
    for (us, expected) in [(500_000, 1.5), (1_000_000, 2.0), (1_250_000, 2.5), (1_500_000, 3.0)] {
        assert_eq!(super::current_scroll_multiplier_for_session(&session, TimeUs(us)), expected);
    }
}

#[test]
fn speed_uses_the_unreflected_beat_even_when_scroll_reverses_or_stops() {
    use bmz_chart::model::{ScrollEvent, TimingEvent};

    let mut chart = chart();
    chart.timing_events =
        [TimingEventKind::BpmReflection, TimingEventKind::BpmChange { bpm: 240.0 }]
            .map(|kind| TimingEvent {
                tick: ChartTick(1920),
                sub_tick: 0,
                time: TimeUs(1_000_000),
                kind,
            })
            .into();
    chart.speed_events = vec![speed_event(0, 0, 1.0), speed_event(3840, 1_500_000, 3.0)];
    chart.scroll_events = vec![
        ScrollEvent { tick: ChartTick(1920), sub_tick: 0, time: TimeUs(1_000_000), factor: -0.5 },
        ScrollEvent { tick: ChartTick(3360), sub_tick: 0, time: TimeUs(1_375_000), factor: 0.0 },
    ];
    let timing = TimingMap::from_chart_timing_events(120.0, &chart.timing_events);
    let now = TimeUs(1_250_000);
    assert_eq!(timing.reflected_judge_time(now), TimeUs(750_000));
    assert_eq!(super::current_scroll_multiplier(&chart, &timing, now, false), -1.25);
    assert_eq!(super::current_scroll_multiplier(&chart, &timing, now, true), -0.5);
    let at_zero = ScrollPosition::new(&chart, &timing, TimeUs(1_375_000), false);
    assert_eq!(at_zero.speed, 2.75);
    assert_eq!(super::current_scroll_multiplier(&chart, &timing, at_zero.lane_now, false), 0.0);
}

#[test]
fn speed_keeps_sub_tick_boundaries_for_rendering_and_main_bpm() {
    use crate::screens::play_session::main_bpm_for_chart;
    use bmz_chart::import::{AssetLookup, BmsRandomSource, import_chart_bytes_with_assets};

    // The entire first measure lasts 250 µs (0.48 ticks).
    let mut chart = import_chart_bytes_with_assets(
        std::path::Path::new("speed-sub-tick.bms"),
        b"#TITLE SPEED\n#BPM 120\n#WAV01 a.wav\n#00002:0.000125\n#00011:0001\n\
          #SPEED01 1\n#SPEED02 3\n#000SP:01\n#001SP:02\n",
        BmsRandomSource::Seed(Some(1)),
        AssetLookup::Declared,
    )
    .unwrap()
    .chart;
    assert_eq!(chart.speed_events[1].scroll_tick(), 0.48);
    let timing = TimingMap::from_chart_timing_events(120.0, &chart.timing_events);
    assert_eq!(super::current_scroll_multiplier(&chart, &timing, TimeUs(125), false), 2.0);
    assert_eq!(main_bpm_for_chart(&chart, &timing, false), 240.0);
    assert_eq!(main_bpm_for_chart(&chart, &timing, true), 120.0);

    // 通常プレイでは初打を1秒へ移動する。余白の1919.76 tickが補間の進捗に混ざらない。
    assert_eq!(bmz_chart::start_margin::apply_start_note_margin(&mut chart), TimeUs(999_875));
    let profile = ProfileConfig::new_default("default", "Default", 1);
    let mut session = build_game_session(Arc::new(chart), &profile, PlaySessionOptions::default());
    session.hispeed = 1.0;
    let now = TimeUs(1_000_000);
    assert_eq!(super::current_scroll_multiplier_for_session(&session, now), 2.0);
    assert_eq!(main_bpm_for_chart(&session.chart, &session.timing_map, false), 240.0);
    assert_eq!(build_render_snapshot(&session, now, &[], None).note_display_duration_ms, 1000);
}

#[test]
fn speed_margin_aligns_replay_seconds_judge_area_and_constant_tail() {
    use bmz_gameplay::replay::{ReplayPlayer, ReplayPress};

    let mut chart = chart_with_long_note();
    chart.speed_events = vec![speed_event(0, 0, 2.0)];
    // At 120 BPM this shifts every object by 1900.8 ticks, truncated to 1900.
    bmz_chart::start_margin::apply_fixed_start_margin(&mut chart, TimeUs(990_000));
    let profile = ProfileConfig::new_default("default", "Default", 1);
    let mut session = build_game_session(Arc::new(chart), &profile, Default::default());
    session.hispeed = 1.0;
    session.assist.judge_area = true;
    let now = TimeUs(1_000_000);
    session.show_replay_inputs = true;
    session.replay_player = Some(ReplayPlayer {
        display_presses: Some(Arc::from([ReplayPress {
            lane: Lane::Key1,
            time: now,
            judgement: None,
        }])),
        ..Default::default()
    });

    let frame = build_render_snapshot(&session, now, &[], None);
    let [press] = frame.visible_notes[Lane::Key1.index()].as_slice() else {
        panic!("expected the replay press at the judge line");
    };
    assert_eq!(press.y, 0.0);
    let second = frame.time_lines.iter().find(|line| line.time == now).unwrap();
    assert_eq!(second.y, 0.0);
    let last = frame.time_lines.iter().find(|line| line.time == TimeUs(2_000_000));
    assert_eq!(last.unwrap().y, 1.0);
    let pgreat_us = session.judge.core.window_set.note.bands(true)[0];
    assert!(approx_eq(frame.judge_area_key_y[0], pgreat_us as f32 / 1_000_000.0));

    session.constant_enabled = true;
    session.hispeed = 2.0;
    session.target_green_number = 300;
    let frame = build_render_snapshot(&session, now, &[], None);
    let [long] = frame.visible_long_notes.as_slice() else { panic!("expected one LN") };
    assert!(long.tail_clipped);
    assert!(approx_eq(long.tail_y, 0.5));
}

#[test]
fn speed_margin_does_not_shift_the_cursor_again_after_a_stop() {
    use bmz_chart::model::TimingEvent;

    let mut chart = chart();
    chart.timing_events = vec![TimingEvent {
        tick: ChartTick(960),
        sub_tick: 0,
        time: TimeUs(500_000),
        kind: TimingEventKind::Stop { duration_us: 500_000 },
    }];
    chart.speed_events = vec![speed_event(0, 0, 1.0), speed_event(1920, 1_500_000, 3.0)];
    // 小節線のない譜面に1900.8 tick分の余白を設ける。
    let margin = TimeUs(990_000);
    bmz_chart::start_margin::apply_fixed_start_margin(&mut chart, margin);
    let timing = TimingMap::from_chart_timing_events(120.0, &chart.timing_events);
    for (us, expected) in [(250_000, 1.5), (750_000, 2.0), (1_250_000, 2.5)] {
        let now = TimeUs(margin.0 + us);
        assert_eq!(super::current_scroll_multiplier(&chart, &timing, now, false), expected);
    }
}

#[test]
fn speed_repeated_fractions_share_main_bpm() {
    use crate::screens::play_session::main_bpm_for_chart;
    use bmz_chart::import::{AssetLookup, BmsRandomSource, import_chart_bytes_with_assets};

    // 小節の1/7に3打、各小節の先頭に計2打。同じ位置の3打は小節番号によらず同じ倍率。
    let chart = import_chart_bytes_with_assets(
        std::path::Path::new("speed-repeated-fractions.bms"),
        b"#TITLE SPEED\n#BPM 120\n#WAV01 a.wav\n#SPEED01 1\n#SPEED02 3\n\
          #001SP:0102\n#002SP:0102\n#009SP:0102\n\
          #00111:01010000000000\n#00211:01010000000000\n#00911:00010000000000\n",
        BmsRandomSource::Seed(Some(1)),
        AssetLookup::Declared,
    )
    .unwrap()
    .chart;
    let timing = TimingMap::from_chart_timing_events(120.0, &chart.timing_events);
    let main_bpm = main_bpm_for_chart(&chart, &timing, false);
    assert!((main_bpm - 120.0 * (1.0 + 4.0 / 7.0)).abs() < 1e-6, "{main_bpm}");
    assert_eq!(main_bpm_for_chart(&chart, &timing, true), 120.0);
}

#[test]
fn build_render_snapshot_compresses_distance_with_scroll_factor_half() {
    use bmz_chart::model::ScrollEvent;
    let mut chart = chart();
    chart.scroll_events =
        vec![ScrollEvent { tick: ChartTick(0), sub_tick: 0, time: TimeUs(0), factor: 0.5 }];
    let profile = ProfileConfig::new_default("default", "Default", 1);
    let mut session = build_game_session(Arc::new(chart), &profile, PlaySessionOptions::default());
    session.hispeed = 1.0;

    // 1/2 進捗 × SCROLL 0.5 = 1/4 進捗。
    let snapshot = build_render_snapshot(&session, TimeUs(0), &[], None);
    let y = snapshot.visible_notes[Lane::Key1.index()][0].y;
    assert!((y - 0.25).abs() < 1e-3, "expected ~0.25 with SCROLL 0.5, got {y}");
}

#[test]
fn build_render_snapshot_hides_note_with_negative_scroll() {
    use bmz_chart::model::ScrollEvent;
    let mut chart = chart();
    // factor < 0 は逆スクロール。delta が負になり描画対象外。
    chart.scroll_events =
        vec![ScrollEvent { tick: ChartTick(0), sub_tick: 0, time: TimeUs(0), factor: -1.0 }];
    let profile = ProfileConfig::new_default("default", "Default", 1);
    let mut session = build_game_session(Arc::new(chart), &profile, PlaySessionOptions::default());
    session.hispeed = 1.0;

    let snapshot = build_render_snapshot(&session, TimeUs(0), &[], None);
    assert!(snapshot.visible_notes[Lane::Key1.index()].is_empty());
}

#[test]
fn build_render_snapshot_reports_lane_cover_changing_and_note_display_duration() {
    let profile = ProfileConfig::new_default("default", "Default", 1);
    let mut session =
        build_game_session(Arc::new(chart()), &profile, PlaySessionOptions::default());
    session.hispeed = 2.0;
    session.lane_cover = 0.25;
    session.lanecover_enabled = true;
    session.lane_cover_visible = true;
    session.lane_cover_changing = true;

    let snapshot = build_render_snapshot(&session, TimeUs(0), &[], None);

    assert!(snapshot.lane_cover_changing);
    assert_eq!(snapshot.note_display_duration_ms, 750);
}

#[test]
fn build_render_snapshot_reports_gauge_skin_timer_elapsed() {
    let profile = ProfileConfig::new_default("default", "Default", 1);
    let mut session =
        build_game_session(Arc::new(chart()), &profile, PlaySessionOptions::default());
    session.gauge_increase_started_at = Some(TimeUs(100_000));
    session.gauge_max_started_at = Some(TimeUs(250_000));

    let snapshot = build_render_snapshot(&session, TimeUs(400_000), &[], None);

    assert_eq!(snapshot.gauge_increase_elapsed_ms, Some(300));
    assert_eq!(snapshot.gauge_max_elapsed_ms, Some(150));
}

fn battle_opponent_options() -> BattleOpponentOptions {
    BattleOpponentOptions {
        ghost: None,
        replay_player: None,
        replay_judge_rate_percent: 100,
        gauge: None,
        arrange: ArrangeOption::Normal,
        arrange_2p: ArrangeOption::Normal,
        double_option: DoubleOption::Off,
        arrange_seed: None,
        arrange_seed_2p: None,
        legacy_arrange_seed: false,
        packed_seed: None,
        lr2_seed: None,
        bms_random_choices: None,
        bms_switch_choices: None,
        arrange_pattern: None,
        s_random_scheme: SRandomScheme::default(),
        s_random_scheme_2p: None,
        h_random_threshold_ms: None,
        lr2_read_version: Default::default(),
        bmz_chart_modifiers: None,
    }
}

#[test]
fn build_render_snapshot_reports_independent_opponent_skin_timers() {
    let profile = ProfileConfig::new_default("default", "Default", 1);
    let mut session = build_game_session(
        Arc::new(chart()),
        &profile,
        PlaySessionOptions {
            session_mode: SessionMode::GBattle,
            battle_opponent: Some(battle_opponent_options()),
            opponent_chart: Some(Arc::new(chart())),
            ..PlaySessionOptions::default()
        },
    );
    let opponent = session.opponent.independent.as_mut().unwrap();
    opponent.full_combo_started_at = Some(TimeUs(100_000));
    opponent.gauge_increase_started_at = Some(TimeUs(150_000));
    opponent.gauge_max_started_at = Some(TimeUs(250_000));

    let snapshot = build_render_snapshot(&session, TimeUs(400_000), &[], None);
    let opponent = snapshot.opponent.as_ref().unwrap();

    assert_eq!(opponent.full_combo_elapsed_ms, Some(300));
    assert_eq!(opponent.gauge_increase_elapsed_ms, Some(250));
    assert_eq!(opponent.gauge_max_elapsed_ms, Some(150));

    // A retained display-only opponent must never override the independent one.
    session.opponent.score = Some(session.score.clone());
    session.opponent.score.as_mut().unwrap().combo = 999;
    session.opponent.gauge = Some(session.gauge.clone());
    session.opponent.full_combo_started_at = Some(TimeUs(900_000));
    let independent = session.opponent.independent.as_mut().unwrap();
    independent.scored_total_notes = 13;
    independent.full_combo_started_at = Some(TimeUs(900_000));
    let snapshot = build_render_snapshot(&session, TimeUs(400_000), &[], None);
    let opponent = snapshot.opponent.unwrap();
    assert_eq!(opponent.total_notes, 13);
    assert_ne!(opponent.combo, 999);
    assert_eq!(opponent.full_combo_elapsed_ms, Some(0));

    session.opponent.independent = None;
    let snapshot = build_render_snapshot(&session, TimeUs(400_000), &[], None);
    let opponent = snapshot.opponent.unwrap();
    assert_eq!(opponent.combo, 999);
    assert_eq!(opponent.total_notes, session.scored_total_notes);
    assert_eq!(opponent.full_combo_elapsed_ms, None);
}

#[test]
fn battle_ghost_shares_play_and_result_scores_without_inventing_timing_or_miss_bga() {
    use crate::config::profile_config::FastSlowDisplayScope;

    let mut opponent = chart();
    opponent.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7);
    for (id, lane) in [(2, Lane::Key2), (3, Lane::Key3), (4, Lane::Key4), (5, Lane::Key5)] {
        opponent.lane_notes[lane.index()].push(tap_note(id, lane, 1920, 1_000_000));
    }
    opponent.total_notes = 5;
    let mut primary = opponent.clone();
    crate::screens::play_session::expand_opponent_for_test(&mut primary);
    primary.bga_events.push(BgaEvent {
        tick: ChartTick(0),
        time: TimeUs(0),
        asset: Some(BgaAssetId(0)),
        kind: BgaEventKind::Poor,
    });
    let judges =
        [Judge::PGreat, Judge::Great, Judge::Good, Judge::Bad, Judge::Poor, Judge::EmptyPoor];
    let mut session = build_game_session(
        Arc::new(primary),
        &ProfileConfig::new_default("default", "Default", 1),
        PlaySessionOptions {
            session_mode: SessionMode::GBattle,
            battle_opponent: Some(BattleOpponentOptions {
                ghost: Some(Arc::from(judges)),
                ..battle_opponent_options()
            }),
            opponent_chart: Some(Arc::new(opponent)),
            ..PlaySessionOptions::default()
        },
    );
    let now = TimeUs(1_000_000);
    session.audio_clock.pause_at(now);
    bmz_gameplay::session::advance_session_frame(
        &mut session,
        &mut bmz_audio::queue::ScheduledSoundQueue::new(),
    );
    let frames =
        BgaFrameCatalog::from([(BgaAssetId(0), display_bga_frame(BgaAssetId(0), 320, 240))]);
    let snapshot = build_render_snapshot_with_target_and_bga_frames(
        &session,
        now,
        &session.recent_judgements,
        None,
        None,
        Some(9),
        &frames,
    );
    assert_eq!(snapshot.ex_score, 0);
    assert_eq!(snapshot.target_ex_score, Some(9));
    assert!(snapshot.bga_poor.is_none());
    assert_eq!(snapshot.keyon_ms[Lane::Key8.index()], Some(0));
    assert_eq!(snapshot.keyon_ms[Lane::Key12.index()], None);
    let play = snapshot.opponent.as_ref().unwrap();
    let result = final_opponent_render_snapshot(&session).unwrap();
    assert_eq!((play.ex_score, play.past_notes, play.max_combo), (3, 5, 3));
    assert_eq!(play.judge_counts.empty_poor, 1);
    assert_eq!(result.ex_score, play.ex_score);
    assert_eq!(result.judge_counts, play.judge_counts);
    assert_eq!(result.gauge, play.gauge);
    assert_eq!(result.max_combo, play.max_combo);

    for scope in [FastSlowDisplayScope::Auto, FastSlowDisplayScope::ThresholdMs] {
        let mut filtered = snapshot.clone();
        apply_fast_slow_display_filter(&mut filtered, 4, scope);
        assert_eq!(filtered.recent_judgements.len(), judges.len());
        for (event, judge) in filtered.recent_judgements.iter().zip(judges) {
            assert_eq!(event.judge, judge);
            assert_eq!(event.text, judge_text(judge));
            assert_eq!(event.side, None);
            assert!(event.timing_ms_suppressed);
            assert_eq!(event.is_miss, matches!(judge, Judge::Poor | Judge::EmptyPoor));
        }
    }
}

#[test]
fn ghost_miss_fall_uses_the_display_placement_after_judgement_history_expires() {
    let mut opponent = chart();
    opponent.lane_notes[Lane::Key2.index()].push(tap_note(2, Lane::Key2, 1920, 1_000_000));
    opponent.total_notes = 2;
    opponent.end_time = TimeUs(4_000_000);
    let mut primary = opponent.clone();
    primary.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::try_new(
        opponent.source_key_mode(),
        bmz_core::key_mode::KeyTransformation::OpponentBattle,
    )
    .unwrap();
    // The first ghost note is a hit on key 1, moved to key 2 on the player's chart.
    primary.lane_notes[Lane::Key1.index()][0].id = NoteId(2);
    primary.lane_notes[Lane::Key2.index()][0].id = NoteId(1);
    primary.lane_notes[Lane::Key8.index()].push(tap_note(3, Lane::Key8, 1920, 1_000_000));
    primary.lane_notes[Lane::Key9.index()].push(tap_note(4, Lane::Key9, 1920, 1_000_000));
    let mut session = build_game_session(
        Arc::new(primary),
        &ProfileConfig::new_default("default", "Default", 1),
        PlaySessionOptions {
            session_mode: SessionMode::GBattle,
            battle_opponent: Some(BattleOpponentOptions {
                ghost: Some(Arc::from([Judge::Great, Judge::EmptyPoor, Judge::Bad])),
                ..battle_opponent_options()
            }),
            opponent_chart: Some(Arc::new(opponent)),
            ..PlaySessionOptions::default()
        },
    );
    session.note_retention = true;
    let mut audio = bmz_audio::queue::ScheduledSoundQueue::new();
    let at_line = build_render_snapshot(&session, TimeUs(1_000_000), &[], None);
    assert_eq!(at_line.visible_notes[Lane::Key9.index()].len(), 1);
    for now in [TimeUs(1_001_000), TimeUs(2_000_000)] {
        session.audio_clock.pause_at(now);
        bmz_gameplay::session::advance_session_frame(&mut session, &mut audio);
        assert_eq!(
            session.recent_judgements.iter().any(|event| event.lane == Lane::Key9),
            now == TimeUs(1_001_000)
        );
        for fall in [false, true] {
            session.missed_note_fall = fall;
            let snapshot = build_render_snapshot(&session, now, &session.recent_judgements, None);
            assert!(snapshot.visible_notes[Lane::Key9.index()].is_empty());
            let missed = &snapshot.visible_notes[Lane::Key8.index()];
            assert_eq!(missed.len(), usize::from(fall));
            if fall {
                assert_eq!(missed[0].processed_judge, Some(Judge::Bad));
                assert!(missed[0].pms_miss_fall.is_some());
            }
        }
    }
}

#[test]
fn update_render_snapshot_play_options_refreshes_ready_snapshot_values() {
    let profile = ProfileConfig::new_default("default", "Default", 1);
    let mut session =
        build_game_session(Arc::new(chart()), &profile, PlaySessionOptions::default());
    let mut snapshot = build_render_snapshot(&session, TimeUs(0), &[], None);

    session.hispeed = 2.0;
    session.lane_cover = 0.25;
    session.lanecover_enabled = true;
    session.lane_cover_visible = true;
    session.lane_cover_changing = true;
    session.offsets.visual_offset_us = -12_000;
    session.input_offset_auto_adjust_enabled = true;
    update_render_snapshot_play_options(&mut snapshot, &session, TimeUs(0));

    assert_eq!(snapshot.hispeed, 2.0);
    assert_eq!(snapshot.judge_timing_offset_ms, -12);
    assert!(snapshot.judge_timing_auto_adjust);
    assert_eq!(snapshot.lane_cover, 0.25);
    assert!(snapshot.lane_cover_changing);
    assert_eq!(snapshot.note_display_duration_ms, 750);
}

#[test]
fn build_render_snapshot_keeps_notes_after_judge_cursor_advances() {
    let profile = ProfileConfig::new_default("default", "Default", 1);
    let mut session =
        build_game_session(Arc::new(chart()), &profile, PlaySessionOptions::default());
    session.judge.core.lanes[Lane::Key1.index()].next_note_index = 1;

    let snapshot = build_render_snapshot(&session, TimeUs(0), &[], None);

    assert_eq!(snapshot.visible_notes[Lane::Key1.index()].len(), 1);
    assert_eq!(snapshot.visible_notes[Lane::Key1.index()][0].processed_judge, None);
}

#[test]
fn build_render_snapshot_routes_invisible_and_mine_correctly() {
    let mut chart = chart();
    chart.lane_notes[Lane::Key2.index()].push(NoteEvent {
        id: NoteId(2),
        lane: Lane::Key2,
        kind: NoteKind::Invisible,
        tick: ChartTick(1920),
        sub_tick: 0,
        time: TimeUs(1_000_000),
        sound: None,
        layered_sounds: Vec::new(),
        damage: None,
    });
    chart.lane_notes[Lane::Key3.index()].push(NoteEvent {
        id: NoteId(3),
        lane: Lane::Key3,
        kind: NoteKind::Mine,
        tick: ChartTick(1920),
        sub_tick: 0,
        time: TimeUs(1_000_000),
        sound: None,
        layered_sounds: Vec::new(),
        damage: Some(8.0),
    });
    let mut profile = ProfileConfig::new_default("default", "Default", 1);
    let chart = Arc::new(chart);
    let session = build_game_session(Arc::clone(&chart), &profile, PlaySessionOptions::default());

    let snapshot = build_render_snapshot(&session, TimeUs(0), &[], None);

    assert_eq!(snapshot.visible_notes[Lane::Key1.index()].len(), 1);
    assert!(snapshot.visible_notes[Lane::Key2.index()].is_empty());
    assert!(snapshot.visible_notes[Lane::Key3.index()].is_empty());
    // Mine は visible_mines 側に振り分けられる。damage も保持。
    assert_eq!(snapshot.visible_mines[Lane::Key3.index()].len(), 1);
    assert_eq!(snapshot.visible_mines[Lane::Key3.index()][0].damage, 8.0);
    assert!(snapshot.visible_mines[Lane::Key1.index()].is_empty());
    assert!(snapshot.visible_mines[Lane::Key2.index()].is_empty());

    profile.play.show_hidden_notes = true;
    let session = build_game_session(chart, &profile, PlaySessionOptions::default());
    let shown = build_render_snapshot(&session, TimeUs(0), &[], None);
    let hidden = &shown.visible_notes[Lane::Key2.index()];
    assert_eq!(hidden.len(), 1);
    assert_eq!(hidden[0].kind, NoteVisualKind::Invisible);
    assert_eq!(hidden[0].y, shown.visible_notes[Lane::Key1.index()][0].y);
    assert_eq!(hidden[0].processed_judge, None);
    assert_eq!(shown.visible_notes[Lane::Key1.index()], snapshot.visible_notes[Lane::Key1.index()]);
    assert_eq!(shown.visible_mines, snapshot.visible_mines);

    let at_line = build_render_snapshot(&session, TimeUs(1_000_000), &[], None);
    assert_eq!(at_line.visible_notes[Lane::Key2.index()].len(), 1);
    let passed = build_render_snapshot(&session, TimeUs(1_000_001), &[], None);
    assert!(passed.visible_notes[Lane::Key2.index()].is_empty());
}

#[test]
fn build_render_snapshot_copies_recent_inputs() {
    use bmz_core::input::{InputDeviceKind, InputEvent, InputKind, InputSource};

    let profile = ProfileConfig::new_default("default", "Default", 1);
    let mut session =
        build_game_session(Arc::new(chart()), &profile, PlaySessionOptions::default());
    session.recent_inputs.push(InputEvent {
        lane: Lane::Key3,
        kind: InputKind::Press,
        time: TimeUs(42_000),
        source: InputSource::Human,
        device_kind: InputDeviceKind::Keyboard,
        scratch_direction: None,
    });

    let snapshot = build_render_snapshot(&session, TimeUs(50_000), &[], None);

    assert_eq!(snapshot.recent_inputs.len(), 1);
    assert_eq!(snapshot.recent_inputs[0].lane, Lane::Key3);
    assert_eq!(snapshot.recent_inputs[0].time, TimeUs(42_000));
}

#[test]
fn build_render_snapshot_sums_judge_counts() {
    let profile = ProfileConfig::new_default("default", "Default", 1);
    let mut session =
        build_game_session(Arc::new(chart()), &profile, PlaySessionOptions::default());
    session.score.apply(&JudgementEvent {
        note_id: Some(NoteId(1)),
        lane: Lane::Key1,
        judge: Judge::PGreat,
        side: TimingSide::Fast,
        delta: TimeUs(-1_000),
        time: TimeUs(1_000),
        affects_score: true,
        advances_score: true,
    });
    session.score.apply(&JudgementEvent {
        note_id: None,
        lane: Lane::Key1,
        judge: Judge::EmptyPoor,
        side: TimingSide::Slow,
        delta: TimeUs(40_000),
        time: TimeUs(2_000),
        affects_score: true,
        advances_score: true,
    });

    let snapshot = build_render_snapshot(&session, TimeUs(0), &[], None);

    assert_eq!(snapshot.judge_counts.pgreat, 1);
    assert_eq!(snapshot.judge_counts.empty_poor, 1);
    assert_eq!(snapshot.fast_slow_counts.fast_pgreat, 1);
    assert_eq!(snapshot.fast_slow_counts.slow_empty_poor, 1);
}

#[test]
fn build_render_snapshot_marks_replay_playback() {
    let profile = ProfileConfig::new_default("default", "Default", 1);
    let normal = build_game_session(Arc::new(chart()), &profile, PlaySessionOptions::default());
    let replay = build_game_session(
        Arc::new(chart()),
        &profile,
        PlaySessionOptions {
            replay_player: Some(bmz_gameplay::replay::ReplayPlayer::default()),
            ..PlaySessionOptions::default()
        },
    );

    assert!(!build_render_snapshot(&normal, TimeUs(0), &[], None).replay_playback);
    assert!(build_render_snapshot(&replay, TimeUs(0), &[], None).replay_playback);
}

#[test]
fn build_render_snapshot_carries_chart_total_gauge() {
    let profile = ProfileConfig::new_default("default", "Default", 1);
    let mut source = chart();
    source.metadata.total = Some(350.0);
    let session = build_game_session(Arc::new(source), &profile, PlaySessionOptions::default());

    assert_eq!(build_render_snapshot(&session, TimeUs(0), &[], None).chart_total_gauge, 350.0);
}
