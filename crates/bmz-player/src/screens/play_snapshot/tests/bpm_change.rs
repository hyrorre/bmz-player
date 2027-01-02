use super::*;
use bmz_chart::model::{ScrollEvent, TimingEvent, TimingEventKind};
use bmz_core::freq::freq_playback_rate_percent;
use bmz_render::skin::{
    SKIN_REF_BMZ_BPM_CHANGE_NEXT_BPM, SKIN_REF_BMZ_BPM_CHANGE_PREVIOUS_BPM, lua_main_state_number,
};

fn timing_event(tick: u64, time_ms: i64, kind: TimingEventKind) -> TimingEvent {
    TimingEvent { tick: ChartTick(tick), sub_tick: 0, time: TimeUs(time_ms * 1_000), kind }
}

fn preview_points(chart: &PlayableChart) -> Vec<BpmChangePoint> {
    preview_points_at(chart, 100)
}

fn preview_points_at(chart: &PlayableChart, playback_rate_percent: u16) -> Vec<BpmChangePoint> {
    build_bpm_change_points(chart).at_rate(playback_rate_percent).to_vec()
}

/// What refs 19062 and 19061 show for each point 1ms before it is reached.
fn displayed_previews(chart: &PlayableChart, playback_rate_percent: u16) -> Vec<(i64, i64)> {
    let points = build_bpm_change_points(chart);
    points
        .at_rate(playback_rate_percent)
        .iter()
        .map(|point| {
            let preview =
                bpm_change_preview(&points, TimeUs(point.time.0 - 1_000), playback_rate_percent);
            let next = preview.next.expect("upcoming change");
            assert_eq!((next.from_bpm, next.to_bpm), (point.from_bpm, point.to_bpm));
            let state = SkinDrawState {
                playback_rate_percent,
                bpm_change_preview: preview,
                ..SkinDrawState::default()
            };
            (
                lua_main_state_number(SKIN_REF_BMZ_BPM_CHANGE_PREVIOUS_BPM, &state),
                lua_main_state_number(SKIN_REF_BMZ_BPM_CHANGE_NEXT_BPM, &state),
            )
        })
        .collect()
}

/// 120 BPM -> 150 at 1000ms, STOP + repeated 150 at 1800ms, 100 at 3100ms,
/// then 200 and back to 100 on the same instant at 4300ms.
fn chart_with_preview_changes() -> PlayableChart {
    let mut chart = chart_with_bpm_changes();
    chart.timing_events = vec![
        timing_event(1_920, 1_000, TimingEventKind::BpmChange { bpm: 150.0 }),
        timing_event(3_840, 1_800, TimingEventKind::Stop { duration_us: 500_000 }),
        timing_event(3_840, 1_800, TimingEventKind::BpmChange { bpm: 150.0 }),
        timing_event(5_760, 3_100, TimingEventKind::BpmChange { bpm: 100.0 }),
        timing_event(7_680, 4_300, TimingEventKind::BpmChange { bpm: 200.0 }),
        timing_event(7_680, 4_300, TimingEventKind::BpmChange { bpm: 100.0 }),
    ];
    chart
}

#[test]
fn bpm_change_points_include_stop_edges_and_skip_repeats_and_same_instant_reverts() {
    let points = preview_points(&chart_with_preview_changes());
    assert_eq!(
        points,
        vec![
            BpmChangePoint { time: TimeUs(1_000_000), from_bpm: 120.0, to_bpm: 150.0 },
            BpmChangePoint { time: TimeUs(1_800_000), from_bpm: 150.0, to_bpm: 0.0 },
            BpmChangePoint { time: TimeUs(2_300_000), from_bpm: 0.0, to_bpm: 150.0 },
            BpmChangePoint { time: TimeUs(3_100_000), from_bpm: 150.0, to_bpm: 100.0 },
        ]
    );
    assert!(preview_points(&chart()).is_empty());
}

#[test]
fn non_stop_bpm_change_points_match_session_now_bpm_switch() {
    let chart = chart_with_preview_changes();
    let timing_map =
        TimingMap::from_chart_timing_events(chart.metadata.initial_bpm, &chart.timing_events);
    for point in preview_points(&chart)
        .into_iter()
        .filter(|point| point.from_bpm != 0.0 && point.to_bpm != 0.0)
    {
        assert_eq!(timing_map.bpm_at_time(TimeUs(point.time.0 - 1)), point.from_bpm);
        assert_eq!(timing_map.bpm_at_time(point.time), point.to_bpm);
    }
}

#[test]
fn bpm_change_preview_reports_next_and_last_change_in_real_time() {
    let points = build_bpm_change_points(&chart_with_preview_changes());

    let before = bpm_change_preview(&points, TimeUs(-200_000), 100);
    let next = before.next.expect("first change");
    assert_eq!(next.remaining_ms, 1_200);
    assert_eq!((next.from_bpm, next.to_bpm), (120.0, 150.0));
    assert_eq!(before.since_last_change_ms, None);

    // The change instant belongs to the new BPM, matching `bpm_at_time`.
    let at_change = bpm_change_preview(&points, TimeUs(1_000_000), 100);
    assert_eq!(at_change.since_last_change_ms, Some(0));
    let next = at_change.next.expect("second change");
    assert_eq!(next.remaining_ms, 800);
    assert_eq!((next.from_bpm, next.to_bpm), (150.0, 0.0));

    let during_stop = bpm_change_preview(&points, TimeUs(2_000_000), 100);
    let next = during_stop.next.expect("STOP release");
    assert_eq!(next.remaining_ms, 300);
    assert_eq!((next.from_bpm, next.to_bpm), (0.0, 150.0));
    assert_eq!(during_stop.since_last_change_ms, Some(200));

    let after_last = bpm_change_preview(&points, TimeUs(5_000_000), 100);
    assert_eq!(after_last.next, None);
    assert_eq!(after_last.since_last_change_ms, Some(1_900));
}

#[test]
fn bpm_change_preview_scales_durations_by_playback_rate() {
    let points = build_bpm_change_points(&chart_with_preview_changes());

    let slow = bpm_change_preview(&points, TimeUs(1_500_000), 50);
    assert_eq!(slow.next.unwrap().remaining_ms, 600);
    assert_eq!(slow.since_last_change_ms, Some(1_000));

    let fast = bpm_change_preview(&points, TimeUs(1_500_000), 200);
    assert_eq!(fast.next.unwrap().remaining_ms, 150);
    assert_eq!(fast.since_last_change_ms, Some(250));
}

#[test]
fn render_snapshot_and_projection_use_lane_clock_for_bpm_change_preview() {
    let profile = ProfileConfig::new_default("default", "Default", 1);
    let mut session = build_game_session(
        Arc::new(chart_with_preview_changes()),
        &profile,
        PlaySessionOptions::default(),
    );
    session.offsets.visual_offset_us = 100_000;

    let snapshot = build_render_snapshot(&session, TimeUs(500_000), &[], None);
    let next = snapshot.bpm_change_preview.next.expect("upcoming change");
    // lane time = 600ms, so the 1000ms change is 400ms away.
    assert_eq!(next.remaining_ms, 400);
    assert_eq!(next.to_bpm, 150.0);

    let cache = PlayRenderSnapshotCache::from_chart(&session.chart);
    let pool = PlayfieldProjection::pool(&session, &cache);
    let mut projected = snapshot.clone();
    let mut clock = ProjectionClock::default();
    pool[0].project(&mut projected, TimeUs(1_200_000), &mut clock);
    assert_eq!(projected.now_bpm, 150.0);
    let preview = projected.bpm_change_preview;
    assert_eq!(preview.since_last_change_ms, Some(300));
    let next = preview.next.unwrap();
    assert_eq!(next.remaining_ms, 500);
    assert_eq!(next.to_bpm, 0.0);
}

#[test]
fn scroll_only_changes_include_zero_and_negative_values() {
    let mut chart = chart();
    chart.scroll_events = [(1, 0.0), (2, -1.0), (3, -2.0), (4, 1.0)]
        .into_iter()
        .map(|(second, factor)| ScrollEvent {
            tick: ChartTick(second * 1920),
            sub_tick: 0,
            time: TimeUs(second as i64 * 1_000_000),
            factor,
        })
        .collect();
    assert_eq!(
        preview_points(&chart),
        vec![
            BpmChangePoint { time: TimeUs(1_000_000), from_bpm: 120.0, to_bpm: 0.0 },
            BpmChangePoint { time: TimeUs(2_000_000), from_bpm: 0.0, to_bpm: -120.0 },
            BpmChangePoint { time: TimeUs(3_000_000), from_bpm: -120.0, to_bpm: -240.0 },
            BpmChangePoint { time: TimeUs(4_000_000), from_bpm: -240.0, to_bpm: 120.0 },
        ]
    );
}

#[test]
fn simultaneous_bpm_and_scroll_changes_compare_the_final_product() {
    let mut chart = chart();
    chart.timing_events = vec![timing_event(1920, 1000, TimingEventKind::BpmChange { bpm: 240.0 })];
    chart.scroll_events = vec![
        ScrollEvent { tick: ChartTick(1920), sub_tick: 0, time: TimeUs(1_000_000), factor: 0.5 },
        ScrollEvent { tick: ChartTick(5760), sub_tick: 0, time: TimeUs(2_000_000), factor: 2.0 },
        ScrollEvent { tick: ChartTick(5760), sub_tick: 0, time: TimeUs(2_000_000), factor: 1.0 },
    ];
    assert_eq!(
        preview_points(&chart),
        vec![BpmChangePoint { time: TimeUs(2_000_000), from_bpm: 120.0, to_bpm: 240.0 }]
    );
}

#[test]
fn preview_threshold_uses_unrounded_changes_and_includes_exactly_one() {
    let mut chart = chart();
    chart.timing_events = [(1000, 120.75), (2000, 121.75), (3000, 121.0), (4000, 120.0)]
        .into_iter()
        .map(|(time_ms, bpm)| timing_event(0, time_ms, TimingEventKind::BpmChange { bpm }))
        .collect();
    assert_eq!(
        preview_points(&chart),
        vec![
            BpmChangePoint { time: TimeUs(2_000_000), from_bpm: 120.75, to_bpm: 121.75 },
            BpmChangePoint { time: TimeUs(4_000_000), from_bpm: 121.0, to_bpm: 120.0 },
        ]
    );
}

#[test]
fn stop_with_simultaneous_bpm_and_scroll_changes_resumes_at_the_new_product() {
    let mut chart = chart();
    chart.timing_events = vec![
        timing_event(1920, 1000, TimingEventKind::BpmChange { bpm: 240.0 }),
        timing_event(1920, 1000, TimingEventKind::Stop { duration_us: 500_000 }),
    ];
    chart.scroll_events = vec![
        ScrollEvent { tick: ChartTick(1920), sub_tick: 0, time: TimeUs(1_000_000), factor: 0.5 },
        ScrollEvent { tick: ChartTick(3840), sub_tick: 0, time: TimeUs(2_000_000), factor: -1.0 },
    ];
    assert_eq!(
        preview_points(&chart),
        vec![
            BpmChangePoint { time: TimeUs(1_000_000), from_bpm: 120.0, to_bpm: 0.0 },
            BpmChangePoint { time: TimeUs(1_500_000), from_bpm: 0.0, to_bpm: 120.0 },
            BpmChangePoint { time: TimeUs(2_000_000), from_bpm: 120.0, to_bpm: -240.0 },
        ]
    );
}

#[test]
fn consecutive_stops_have_no_intermediate_resume_and_zero_duration_stop_is_ignored() {
    let mut chart = chart();
    chart.timing_events = vec![
        timing_event(1920, 1000, TimingEventKind::Stop { duration_us: 500_000 }),
        timing_event(1920, 1000, TimingEventKind::Stop { duration_us: 250_000 }),
        timing_event(3840, 2750, TimingEventKind::Stop { duration_us: 0 }),
    ];
    assert_eq!(
        preview_points(&chart),
        vec![
            BpmChangePoint { time: TimeUs(1_000_000), from_bpm: 120.0, to_bpm: 0.0 },
            BpmChangePoint { time: TimeUs(1_750_000), from_bpm: 0.0, to_bpm: 120.0 },
        ]
    );
}

#[test]
fn speed_interpolation_does_not_create_preview_changes() {
    let mut chart = chart();
    chart.speed_events = vec![speed_event(0, 0, 1.0), speed_event(3840, 2_000_000, 3.0)];
    assert!(preview_points(&chart).is_empty());
}

#[test]
fn fractional_scroll_changes_in_one_tick_keep_distinct_preview_times() {
    let mut chart = chart();
    chart.scroll_events = [(125_000, 1_000_065, 0.0), (500_000, 1_000_260, -1.0)]
        .map(|(sub_tick, us, factor)| ScrollEvent {
            tick: ChartTick(1920),
            sub_tick,
            time: TimeUs(us),
            factor,
        })
        .to_vec();
    let cache = PlayRenderSnapshotCache::from_chart(&chart);
    assert_eq!(cache.scroll_integral.delta(1920.0, 1920.5), 0.125);
    assert_eq!(cache.scroll_integral.delta(1920.5, 1921.0), -0.5);
    assert_eq!(
        preview_points(&chart),
        [
            BpmChangePoint { time: TimeUs(1_000_065), from_bpm: 120.0, to_bpm: 0.0 },
            BpmChangePoint { time: TimeUs(1_000_260), from_bpm: 0.0, to_bpm: -120.0 },
        ]
    );
}

#[test]
fn scroll_preview_matches_renderer_tick_boundaries_even_with_legacy_event_times() {
    let mut chart = chart();
    chart.scroll_events =
        vec![ScrollEvent { tick: ChartTick(1920), sub_tick: 0, time: TimeUs(0), factor: 2.0 }];
    let points = preview_points(&chart);
    assert_eq!(
        points,
        vec![BpmChangePoint { time: TimeUs(1_000_000), from_bpm: 120.0, to_bpm: 240.0 }]
    );
    let profile = ProfileConfig::new_default("default", "Default", 1);
    let mut session = build_game_session(Arc::new(chart), &profile, PlaySessionOptions::default());
    session.offsets.visual_offset_us = 100_000;
    let snapshot = build_render_snapshot(&session, TimeUs(500_000), &[], None);
    let next = snapshot.bpm_change_preview.next.unwrap();
    assert_eq!((next.remaining_ms, next.from_bpm, next.to_bpm), (400, 120.0, 240.0));
    let cache = PlayRenderSnapshotCache::from_chart(&session.chart);
    let pool = PlayfieldProjection::pool(&session, &cache);
    let mut projected = snapshot.clone();
    pool[0].project(&mut projected, TimeUs(1_000_000), &mut ProjectionClock::default());
    assert_eq!(projected.bpm_change_preview.since_last_change_ms, Some(100));
    assert_eq!(projected.bpm_change_preview.next, None);
}

fn bpm_steps(steps: &[(i64, f64)]) -> Vec<TimingEvent> {
    steps
        .iter()
        .map(|&(time_ms, bpm)| timing_event(0, time_ms, TimingEventKind::BpmChange { bpm }))
        .collect()
}

fn point(time_ms: i64, from_bpm: f64, to_bpm: f64) -> BpmChangePoint {
    BpmChangePoint { time: TimeUs(time_ms * 1_000), from_bpm, to_bpm }
}

/// 120 -> 121.5 -> 120 in steps of 0.25. Halves round away from zero.
fn gradual_ramp_chart() -> PlayableChart {
    let mut chart = chart();
    chart.timing_events = bpm_steps(&[
        (1000, 120.25),
        (1100, 120.5),
        (1200, 120.75),
        (1300, 121.0),
        (1400, 121.25),
        (1500, 121.5),
        (2000, 121.25),
        (2100, 121.0),
        (2200, 120.75),
        (2300, 120.5),
        (2400, 120.25),
        (2500, 120.0),
    ]);
    chart
}

#[test]
fn gradual_ramps_preview_each_change_of_the_rounded_value() {
    let chart = gradual_ramp_chart();
    assert_eq!(
        preview_points(&chart),
        vec![
            point(1100, 120.25, 120.5),
            point(1500, 121.25, 121.5),
            point(2000, 121.5, 121.25),
            point(2400, 120.5, 120.25),
        ]
    );
    assert_eq!(displayed_previews(&chart, 100), [(120, 121), (121, 122), (122, 121), (121, 120)]);
}

#[test]
fn gradual_ramps_follow_the_displayed_bpm_at_freq_rates() {
    let chart = gradual_ramp_chart();
    let (fast, slow) = (freq_playback_rate_percent(12), freq_playback_rate_percent(-12));
    assert_eq!((fast, slow), (200, 50));
    // Displayed as 240 -> 243 -> 240.
    assert_eq!(
        preview_points_at(&chart, fast),
        vec![
            point(1000, 120.0, 120.25),
            point(1200, 120.5, 120.75),
            point(1400, 121.0, 121.25),
            point(2100, 121.25, 121.0),
            point(2300, 120.75, 120.5),
            point(2500, 120.25, 120.0),
        ]
    );
    assert_eq!(
        displayed_previews(&chart, fast),
        [(240, 241), (241, 242), (242, 243), (243, 242), (242, 241), (241, 240)]
    );
    // Displayed as 60 -> 61 -> 60.
    assert_eq!(
        preview_points_at(&chart, slow),
        vec![point(1300, 120.75, 121.0), point(2200, 121.0, 120.75)]
    );
    assert_eq!(displayed_previews(&chart, slow), [(60, 61), (61, 60)]);
}

#[test]
fn rate_changes_select_points_again_on_a_shared_cache() {
    let chart = gradual_ramp_chart();
    let cache = PlayRenderSnapshotCache::from_chart(&chart);
    let shared = cache.clone();
    for rate in [100, 200, 50, 100, 200] {
        assert_eq!(cache.bpm_changes.at_rate(rate), preview_points_at(&chart, rate), "{rate}");
        assert_eq!(shared.bpm_changes.at_rate(rate), preview_points_at(&chart, rate), "{rate}");
    }
}

#[test]
fn consecutive_gradual_points_switch_the_preview_at_each_change() {
    let points = build_bpm_change_points(&gradual_ramp_chart());
    let rate = freq_playback_rate_percent(12);
    let shown = points.at_rate(rate);
    for pair in shown.windows(2) {
        let (current, following) = (pair[0], pair[1]);
        let gap_ms = (following.time.0 - current.time.0) / 1_000;
        let at_change = bpm_change_preview(&points, current.time, rate);
        assert_eq!(at_change.since_last_change_ms, Some(0));
        let next = at_change.next.unwrap();
        assert_eq!((next.from_bpm, next.to_bpm), (following.from_bpm, following.to_bpm));
        assert_eq!(next.remaining_ms as i64, gap_ms / 2);

        let before_following = bpm_change_preview(&points, TimeUs(following.time.0 - 10_000), rate);
        assert_eq!(before_following.since_last_change_ms.map(i64::from), Some((gap_ms - 10) / 2));
        let next = before_following.next.unwrap();
        assert_eq!(
            (next.from_bpm, next.to_bpm, next.remaining_ms),
            (following.from_bpm, following.to_bpm, 5)
        );
    }
    let after_last = bpm_change_preview(&points, shown.last().unwrap().time, rate);
    assert_eq!((after_last.next, after_last.since_last_change_ms), (None, Some(0)));
}

#[test]
fn render_snapshot_and_projection_select_gradual_points_at_the_session_rate() {
    let profile = ProfileConfig::new_default("default", "Default", 1);
    let session = build_game_session(
        Arc::new(gradual_ramp_chart()),
        &profile,
        PlaySessionOptions { playback_rate_percent: 200, ..PlaySessionOptions::default() },
    );
    // At 1.0x the first point is at 1100ms. At 2.0x the change at 1000ms shows 240 -> 241.
    let snapshot = build_render_snapshot(&session, TimeUs(900_000), &[], None);
    let next = snapshot.bpm_change_preview.next.unwrap();
    assert_eq!((next.remaining_ms, next.from_bpm, next.to_bpm), (50, 120.0, 120.25));

    let cache = PlayRenderSnapshotCache::from_chart(&session.chart);
    let pool = PlayfieldProjection::pool(&session, &cache);
    let mut projected = snapshot.clone();
    pool[0].project(&mut projected, TimeUs(1_100_000), &mut ProjectionClock::default());
    let preview = projected.bpm_change_preview;
    assert_eq!(preview.since_last_change_ms, Some(50));
    let next = preview.next.unwrap();
    assert_eq!((next.remaining_ms, next.from_bpm, next.to_bpm), (50, 120.5, 120.75));
}

#[test]
fn small_changes_that_do_not_move_by_one_in_one_direction_stay_hidden() {
    let mut chart = chart();
    // Jitter across a rounding boundary, as left by SCROLL compensation, then a rising
    // run that crosses a boundary but moves by less than one in total.
    chart.timing_events = bpm_steps(&[
        (1000, 120.6),
        (1100, 120.4),
        (1200, 120.6),
        (1300, 120.4),
        (2000, 120.8),
        (2100, 121.3),
        (2200, 120.9),
    ]);
    assert!(preview_points(&chart).is_empty());
}

#[test]
fn step_changes_do_not_count_toward_a_gradual_run() {
    let mut chart = chart();
    chart.timing_events = bpm_steps(&[(1000, 120.25), (1100, 120.5), (2000, 121.5)]);
    assert_eq!(preview_points(&chart), vec![point(2000, 120.5, 121.5)]);
}

#[test]
fn stop_edges_split_gradual_runs() {
    let mut chart = chart();
    // Together the two small rises move by one, but the STOP between them splits them.
    chart.timing_events = vec![
        timing_event(1_920, 1_000, TimingEventKind::BpmChange { bpm: 120.5 }),
        timing_event(3_840, 2_000, TimingEventKind::Stop { duration_us: 500_000 }),
        timing_event(5_760, 3_000, TimingEventKind::BpmChange { bpm: 121.0 }),
    ];
    assert_eq!(preview_points(&chart), vec![point(2000, 120.5, 0.0), point(2500, 0.0, 120.5)]);
}

#[test]
fn changes_that_cancel_on_the_same_instant_do_not_split_gradual_runs() {
    let mut chart = chart();
    // At 2000ms the BPM doubles while SCROLL halves, so the product stays at 120.5 and
    // the two rises of 0.5 still form one run of 1.0.
    chart.timing_events = vec![
        timing_event(1_920, 1_000, TimingEventKind::BpmChange { bpm: 120.5 }),
        timing_event(3_840, 2_000, TimingEventKind::BpmChange { bpm: 241.0 }),
        timing_event(5_760, 3_000, TimingEventKind::BpmChange { bpm: 242.0 }),
    ];
    chart.scroll_events = vec![ScrollEvent {
        tick: ChartTick(3_840),
        sub_tick: 0,
        time: TimeUs(2_000_000),
        factor: 0.5,
    }];
    assert_eq!(preview_points(&chart), vec![point(1000, 120.0, 120.5)]);
}

/// SCROLL changes every 62.5ms from 1000ms at a constant 128 BPM. Each factor is
/// `k / 512`, so the effective BPM moves in exact steps of 0.25.
fn scroll_steps_chart(numerators: &[f64]) -> PlayableChart {
    let mut chart = chart();
    chart.metadata.initial_bpm = 128.0;
    chart.scroll_events = numerators
        .iter()
        .enumerate()
        .map(|(index, &numerator)| ScrollEvent {
            tick: ChartTick(2_048 + 128 * index as u64),
            sub_tick: 0,
            time: TimeUs(1_000_000 + 62_500 * index as i64),
            factor: numerator / 512.0,
        })
        .collect();
    chart
}

fn scroll_point(index: i64, from_bpm: f64, to_bpm: f64) -> BpmChangePoint {
    BpmChangePoint { time: TimeUs(1_000_000 + 62_500 * index), from_bpm, to_bpm }
}

#[test]
fn scroll_only_gradual_ramps_use_the_same_rule() {
    // 128 -> 129.5 -> 128 by SCROLL alone.
    let chart = scroll_steps_chart(&[
        513.0, 514.0, 515.0, 516.0, 517.0, 518.0, 517.0, 516.0, 515.0, 514.0, 513.0, 512.0,
    ]);
    assert_eq!(
        preview_points(&chart),
        vec![
            scroll_point(1, 128.25, 128.5),
            scroll_point(5, 129.25, 129.5),
            scroll_point(6, 129.5, 129.25),
            scroll_point(10, 128.5, 128.25),
        ]
    );
    assert_eq!(displayed_previews(&chart, 100), [(128, 129), (129, 130), (130, 129), (129, 128)]);
}

#[test]
fn negative_gradual_ramps_round_away_from_zero() {
    // The jump to -128 is a step; then -128 -> -129.5 by 0.25.
    let chart = scroll_steps_chart(&[-512.0, -513.0, -514.0, -515.0, -516.0, -517.0, -518.0]);
    assert_eq!(
        preview_points(&chart),
        vec![
            scroll_point(0, 128.0, -128.0),
            scroll_point(2, -128.25, -128.5),
            scroll_point(6, -129.25, -129.5),
        ]
    );
    assert_eq!(displayed_previews(&chart, 100), [(128, -128), (-128, -129), (-129, -130)]);
    assert_eq!(
        displayed_previews(&chart, freq_playback_rate_percent(12)),
        [(256, -256), (-256, -257), (-257, -258), (-258, -259)]
    );
}

#[test]
fn gradual_ramps_through_zero_form_one_run_and_treat_negative_zero_as_zero() {
    // The drop to -0.75 is a step; then -0.75 -> 0.75 by 0.25 in one rising run.
    let chart = scroll_steps_chart(&[-3.0, -2.0, -1.0, 0.0, 1.0, 2.0, 3.0]);
    assert_eq!(
        preview_points(&chart),
        vec![
            scroll_point(0, 128.0, -0.75),
            scroll_point(2, -0.5, -0.25),
            scroll_point(5, 0.25, 0.5)
        ]
    );
    assert_eq!(displayed_previews(&chart, 100), [(128, -1), (-1, 0), (0, 1)]);
    assert_eq!(
        displayed_previews(&chart, freq_playback_rate_percent(12)),
        [(256, -2), (-2, -1), (-1, 0), (0, 1), (1, 2)]
    );
}

#[test]
fn non_finite_values_split_gradual_runs() {
    for value in [f64::INFINITY, f64::NAN] {
        // Two rises of 0.5 around a non-finite product are separate runs, and the
        // non-finite edges are not previewed.
        let chart = scroll_steps_chart(&[514.0, value, 514.0, 516.0]);
        for rate in [freq_playback_rate_percent(-12), 100, freq_playback_rate_percent(12)] {
            assert!(preview_points_at(&chart, rate).is_empty(), "{value} at {rate}");
        }
    }
    // Without the non-finite product, the same values form one run of 1.0.
    let chart = scroll_steps_chart(&[514.0, 514.0, 514.0, 516.0]);
    assert_eq!(preview_points(&chart), vec![scroll_point(0, 128.0, 128.5)]);
}
