use super::*;

#[test]
fn speed_at_ramps_from_one_at_zero_before_first_event() {
    // beatoraja は初期値省略時、時刻 0 の 1.0 から最初の SPEED まで補間する。
    let segments = [(1000.0, 2.0)];
    assert!((super::speed_at(&segments, 0.0) - 1.0).abs() < 1e-6);
    assert!((super::speed_at(&segments, 500.0) - 1.5).abs() < 1e-6);
    assert!((super::speed_at(&segments, 1000.0) - 2.0).abs() < 1e-6);
    assert!((super::speed_at(&segments, 2000.0) - 2.0).abs() < 1e-6);
}

#[test]
fn speed_at_keeps_last_factor_at_duplicate_tick() {
    let segments = [(0.0, 1.0), (1000.0, 2.0), (1000.0, 3.0), (2000.0, 5.0)];

    assert!((super::speed_at(&segments, 1000.0) - 3.0).abs() < 1e-6);
    assert!((super::speed_at(&segments, 1500.0) - 4.0).abs() < 1e-6);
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
    use bmz_chart::model::SpeedEvent;
    let mut chart = chart();
    chart.speed_events = vec![SpeedEvent { tick: ChartTick(0), time: TimeUs(0), factor: 2.0 }];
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
    use bmz_chart::model::SpeedEvent;
    let mut chart = chart();
    // 初期値を省略し、ノートと同じ 1s 地点に SPEED 3.0 だけを置く。
    // beatoraja は現在時刻の SPEED をレーン全体に掛けるため、時刻 0 では 1.0。
    chart.speed_events =
        vec![SpeedEvent { tick: ChartTick(1920), time: TimeUs(1_000_000), factor: 3.0 }];
    let profile = ProfileConfig::new_default("default", "Default", 1);
    let mut session = build_game_session(Arc::new(chart), &profile, PlaySessionOptions::default());
    session.hispeed = 1.0;

    let snapshot = build_render_snapshot(&session, TimeUs(0), &[], None);
    let y = snapshot.visible_notes[Lane::Key1.index()][0].y;
    assert!((y - 0.5).abs() < 1e-3, "expected ~0.5 with SPEED 1.0 at time 0, got {y}");
    assert_eq!(snapshot.note_display_duration_ms, 2000);

    // 0.5s 地点は 1.0→3.0 の中間 2.0。残り距離 0.25 × 2.0 = 0.5。
    let snapshot = build_render_snapshot(&session, TimeUs(500_000), &[], None);
    let y = snapshot.visible_notes[Lane::Key1.index()][0].y;
    assert!((y - 0.5).abs() < 1e-3, "expected ~0.5 with interpolated SPEED 2.0, got {y}");
    assert_eq!(snapshot.note_display_duration_ms, 1000);
}

#[test]
fn speed_interpolates_by_time_across_bpm_change() {
    use bmz_chart::model::{SpeedEvent, TimingEvent, TimingEventKind};
    let mut chart = chart();
    // 1s (1920 ticks) で BPM 120→240。SPEED は 0s=1.0 → 1.5s(3840 ticks)=3.0。
    chart.timing_events = vec![TimingEvent {
        tick: ChartTick(1920),
        sub_tick: 0,
        time: TimeUs(1_000_000),
        kind: TimingEventKind::BpmChange { bpm: 240.0 },
    }];
    chart.speed_events = vec![
        SpeedEvent { tick: ChartTick(0), time: TimeUs(0), factor: 1.0 },
        SpeedEvent { tick: ChartTick(3840), time: TimeUs(1_500_000), factor: 3.0 },
    ];
    let profile = ProfileConfig::new_default("default", "Default", 1);
    let session = build_game_session(Arc::new(chart), &profile, PlaySessionOptions::default());

    // 時間比 2/3 で 1.0 + 2.0 × 2/3。tick 比 (1/2) の 2.0 にはならない。
    let multiplier = super::current_scroll_multiplier(
        &session.chart,
        &session.timing_map,
        TimeUs(1_000_000),
        false,
    );
    assert!((multiplier - 7.0 / 3.0).abs() < 1e-4, "got {multiplier}");
}

#[test]
fn build_render_snapshot_compresses_distance_with_scroll_factor_half() {
    use bmz_chart::model::ScrollEvent;
    let mut chart = chart();
    chart.scroll_events = vec![ScrollEvent { tick: ChartTick(0), time: TimeUs(0), factor: 0.5 }];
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
    chart.scroll_events = vec![ScrollEvent { tick: ChartTick(0), time: TimeUs(0), factor: -1.0 }];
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
        conditional_keeps_bmz_clock: false,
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
    opponent.metadata.key_mode = KeyMode::K7;
    for (id, lane) in [(2, Lane::Key2), (3, Lane::Key3), (4, Lane::Key4), (5, Lane::Key5)] {
        opponent.lane_notes[lane.index()].push(tap_note(id, lane, 1920, 1_000_000));
    }
    opponent.total_notes = 5;
    let mut primary = opponent.clone();
    primary.metadata.key_mode = KeyMode::K14;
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
            play_config_key_mode: Some(KeyMode::K7),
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
    primary.metadata.key_mode = KeyMode::K14;
    // The first ghost note is a hit on key 1, moved to key 2 on the player's chart.
    primary.lane_notes[Lane::Key1.index()][0].id = NoteId(2);
    primary.lane_notes[Lane::Key2.index()][0].id = NoteId(1);
    primary.lane_notes[Lane::Key8.index()].push(tap_note(3, Lane::Key8, 1920, 1_000_000));
    primary.lane_notes[Lane::Key9.index()].push(tap_note(4, Lane::Key9, 1920, 1_000_000));
    let mut session = build_game_session(
        Arc::new(primary),
        &ProfileConfig::new_default("default", "Default", 1),
        PlaySessionOptions {
            play_config_key_mode: Some(KeyMode::K7),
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
