use super::super::projection::PlayfieldView;
use super::*;
use bmz_gameplay::replay::ReplayPress;

pub(in crate::screens::play_snapshot) fn clear_visible_playfield(snapshot: &mut RenderSnapshot) {
    for notes in snapshot.visible_notes.iter_mut() {
        notes.clear();
    }
    for mines in snapshot.visible_mines.iter_mut() {
        mines.clear();
    }
    for potions in snapshot.visible_potions.iter_mut() {
        potions.clear();
    }
    snapshot.visible_free_zones.clear();
    snapshot.visible_long_notes.clear();
    snapshot.bar_lines.clear();
    snapshot.bpm_lines.clear();
    snapshot.stop_lines.clear();
    snapshot.time_lines.clear();
    if let Some(local) = snapshot.opponent.as_mut().and_then(|o| o.local.as_deref_mut()) {
        local.bar_lines.clear();
        local.bpm_lines.clear();
        local.stop_lines.clear();
        local.time_lines.clear();
        local.judge_area_key_y = [0.0; 5];
        local.judge_area_scratch_y = [0.0; 5];
    }
}

pub(in crate::screens::play_snapshot) fn populate_visible_playfield(
    snapshot: &mut RenderSnapshot,
    session: &PlayfieldView<'_>,
    chart_now: TimeUs,
    cache: &PlayRenderSnapshotCache,
    position: ScrollPosition,
) {
    // playstart 中は見た目の基準だけ 0 に固定し、音声時刻は負値のまま維持する。
    let lane_render_now = position.lane_now;
    if lane_render_now.0 < 0 {
        return;
    }
    let scroll_time = lane_render_now;
    let reflection = session.timing_map.bpm_reflection_at(scroll_time);
    let scroll = ScrollContext {
        chart: session.chart,
        timing_map: session.timing_map,
        render_time: scroll_time,
        hispeed: session.hispeed,
        visible_lane_fraction: crate::config::play::visible_lane_fraction(0.0, session.lift),
        lookahead_ticks: TICKS_PER_MEASURE as f64,
        scroll_integral: &cache.scroll_integral,
        reflection_tick: reflection
            .map(|point| bmz_chart::timing::fractional_tick(point.tick, point.sub_tick)),
        speed: position.speed,
    };
    let cursor_tick = position.tick;
    let tick_upper_bound = scroll.simple_tick_upper_bound(cursor_tick);

    if snapshot.judge_area
        && (session.opponent_layout.is_none()
            || snapshot.opponent.as_ref().is_some_and(|o| o.local.is_some()))
    {
        let judge_now = session.timing_map.reflected_judge_time(lane_render_now);
        let edges = |window| judge_area_edges(&scroll, cursor_tick, judge_now, window);
        if session.opponent_layout.is_none() {
            snapshot.judge_area_key_y = edges(session.judge.window_set.note);
            snapshot.judge_area_scratch_y = edges(session.judge.window_set.scratch);
        } else if let Some(local) = snapshot.opponent.as_mut().and_then(|o| o.local.as_deref_mut())
        {
            local.judge_area_key_y = edges(session.judge.window_set.note);
            local.judge_area_scratch_y = edges(session.judge.window_set.scratch);
        }
    }

    populate_visible_notes(
        snapshot,
        session,
        lane_render_now,
        &scroll,
        cursor_tick,
        tick_upper_bound,
        cache,
    );
    if session.opponent_layout.is_none()
        || snapshot.opponent.as_ref().is_some_and(|o| o.local.is_some())
    {
        if !session.replay_presses.is_empty() {
            populate_replay_presses(snapshot, session, &scroll, cursor_tick, tick_upper_bound);
        }
        populate_visible_guide_lines(
            snapshot,
            session,
            scroll_time,
            &scroll,
            cursor_tick,
            tick_upper_bound,
        );
    }
    populate_visible_long_notes(
        snapshot,
        session,
        chart_now,
        cache,
        scroll_time,
        &scroll,
        cursor_tick,
        tick_upper_bound,
    );
}

fn populate_visible_notes(
    snapshot: &mut RenderSnapshot,
    session: &PlayfieldView<'_>,
    lane_render_now: TimeUs,
    scroll: &ScrollContext<'_>,
    cursor_tick: f64,
    tick_upper_bound: Option<f64>,
    cache: &PlayRenderSnapshotCache,
) {
    // 9KEYS は既定 skin も見逃しノーツを落とす。それ以外は skin の DST_NOTE2 がある場合だけ残す。
    let reflected = scroll.reflection_tick.is_some();
    let keep_missed_notes = !reflected
        && (snapshot.layout_key_mode() == bmz_core::key_mode::LayoutKeyMode::K9
            || session.missed_note_fall);
    let note_lower_time = (!reflected && !keep_missed_notes).then_some(lane_render_now);
    let missed = keep_missed_notes.then(|| {
        cache.missed_notes.frame(lane_render_now, session.judge.window_set.note.empty_poor_slow_us)
    });
    for &lane in session.chart.layout_key_mode().active_lanes() {
        if scratch_notes_hidden(snapshot, session, lane) {
            continue;
        }
        let output_lane = session.output_lane(lane);
        let first_note = missed.map_or(0, |frame| frame.first_note(lane));
        // PMS落下はnote_retentionより優先するため、保持設定で期限切れの範囲を広げない。
        let retention_lower_index = (!keep_missed_notes && session.note_retention)
            .then_some(session.judge.lanes[lane.index()].next_note_index);
        for (relative_index, note) in visible_lane_notes(
            &session.chart.notes_for_lane(lane)[first_note..],
            note_lower_time,
            retention_lower_index,
            tick_upper_bound,
        )
        .iter()
        .enumerate()
        {
            if note.kind == NoteKind::Invisible {
                if snapshot.show_hidden_notes
                    && note.time >= lane_render_now
                    && session.practice_source_hidden_notes.is_none_or(|ids| ids.contains(&note.id))
                    && let Some(y) =
                        scroll.visible_y_at_tick(note.scroll_tick(), note.time, cursor_tick)
                    && let Some(alpha) = constant_object_alpha(session, lane_render_now, note.time)
                {
                    snapshot.visible_notes[output_lane.index()].push(VisibleNote {
                        lane: output_lane,
                        time: note.time,
                        y,
                        alpha,
                        kind: NoteVisualKind::Invisible,
                        processed_judge: None,
                        pms_miss_fall: None,
                    });
                }
                continue;
            }
            let Some(alpha) = constant_object_alpha(session, lane_render_now, note.time) else {
                continue;
            };
            let processed_judge = if snapshot.battle_ghost_lanes[output_lane.index()]
                && !reflected
                && note.kind == NoteKind::Tap
                && note.time < lane_render_now
            {
                // No input is sent to the cloned lanes. Only the ghost's own misses
                // can remain below the judgement line, even after its timer expires.
                if !keep_missed_notes {
                    continue;
                }
                let Some(&miss) = snapshot
                    .battle_ghost_misses
                    .as_ref()
                    .and_then(|misses| misses.get(&(output_lane, note.time)))
                else {
                    continue;
                };
                Some(miss)
            } else {
                (!session.chart.is_free_zone_inner(note.id))
                    .then(|| session.judge.judged_notes.get(&note.id).copied())
                    .flatten()
            };
            // beatoraja LaneRenderer の PMS 見逃し POOR 描画と同じく、state 0 と BAD/POOR を対象にする。
            let pms_missed = keep_missed_notes
                && note.kind == NoteKind::Tap
                && matches!(processed_judge, None | Some(Judge::Bad | Judge::Poor))
                && note.time < lane_render_now;
            let retained_at_judge_line = !pms_missed
                && session.note_retention
                && note.kind == NoteKind::Tap
                && processed_judge.is_none()
                && !reflected
                && note.time < lane_render_now;
            if reflected
                && (processed_judge.is_some()
                    || (note.kind == NoteKind::Mine
                        && first_note + relative_index
                            < session.judge.lanes[lane.index()].next_mine_index))
            {
                continue;
            }
            if !reflected && note.time < lane_render_now && !retained_at_judge_line && !pms_missed {
                continue;
            }
            match note.kind {
                NoteKind::Invisible
                | NoteKind::LongStart
                | NoteKind::LongEnd
                | NoteKind::DummyLongStart
                | NoteKind::DummyLongEnd
                | NoteKind::FreeZoneEnd => {}
                NoteKind::Mine | NoteKind::DummyMine | NoteKind::Potion | NoteKind::DummyPotion => {
                    if let Some(y) =
                        scroll.visible_y_at_tick(note.scroll_tick(), note.time, cursor_tick)
                    {
                        let visible =
                            if matches!(note.kind, NoteKind::Potion | NoteKind::DummyPotion) {
                                &mut snapshot.visible_potions[output_lane.index()]
                            } else {
                                &mut snapshot.visible_mines[output_lane.index()]
                            };
                        visible.push(VisibleMine {
                            lane: output_lane,
                            time: note.time,
                            y,
                            alpha,
                            damage: note.damage.unwrap_or(0.0),
                        });
                    }
                }
                NoteKind::Tap | NoteKind::DummyTap => {
                    let pms_miss_fall = if pms_missed {
                        let Some(fall) = missed
                            .and_then(|frame| frame.progress(lane, first_note + relative_index))
                        else {
                            continue;
                        };
                        Some(fall)
                    } else {
                        None
                    };
                    let y = match pms_miss_fall {
                        Some(fall) => Some(-fall),
                        None if retained_at_judge_line => Some(0.0),
                        None => {
                            scroll.visible_y_at_tick(note.scroll_tick(), note.time, cursor_tick)
                        }
                    };
                    if let Some(y) = y {
                        snapshot.visible_notes[output_lane.index()].push(VisibleNote {
                            lane: output_lane,
                            time: note.time,
                            y,
                            alpha,
                            kind: NoteVisualKind::Tap,
                            processed_judge,
                            pms_miss_fall,
                        });
                    }
                }
            }
        }
    }
}

fn populate_replay_presses(
    snapshot: &mut RenderSnapshot,
    session: &PlayfieldView<'_>,
    scroll: &ScrollContext<'_>,
    cursor_tick: f64,
    tick_upper_bound: Option<f64>,
) {
    // The trace is sorted by press time, independent of the replay delivery
    // order. Append it after the notes so even an exact hit has a visible rim.
    visit_replay_presses(
        session.replay_presses,
        scroll,
        cursor_tick,
        tick_upper_bound,
        |press, tick| {
            if !scratch_notes_hidden(snapshot, session, press.lane)
                && let Some(y) = scroll.visible_y_at_tick(tick, press.time, cursor_tick)
                && let Some(alpha) = constant_object_alpha(session, scroll.render_time, press.time)
            {
                snapshot.visible_notes[press.lane.index()].push(VisibleNote {
                    lane: press.lane,
                    time: press.time,
                    y,
                    alpha,
                    kind: NoteVisualKind::ReplayInput(press.judgement),
                    processed_judge: None,
                    pms_miss_fall: None,
                });
            }
        },
    );
}

fn visit_replay_presses(
    presses: &[ReplayPress],
    scroll: &ScrollContext<'_>,
    cursor_tick: f64,
    upper: Option<f64>,
    mut visit: impl FnMut(&ReplayPress, f64),
) {
    // Expire by real time. Each negative BPM starts a new run of decreasing
    // judgement times; a later run can be visible even when the first isn't.
    let reflections = scroll.timing_map.bpm_reflections();
    let mut rest = &presses[presses.partition_point(|p| p.time < scroll.render_time)..];
    while let Some(first) = rest.first() {
        let next = reflections.partition_point(|point| point.time <= first.time);
        let end = reflections
            .get(next)
            .map_or(rest.len(), |point| rest.partition_point(|p| p.time < point.time));
        let (mut run, after) = rest.split_at(end);
        rest = after;
        let anchor = reflections[..next].last();
        let tick_at = |press: &ReplayPress| {
            let time = anchor.map_or(press.time, |point| {
                bmz_chart::timing::reflect_time(press.time, point.time)
            });
            scroll.tick_at_time(time)
        };
        // Only a strictly forward scroll integral yields an upper bound. With
        // reverse SCROLL or SPEED retain the exact visibility test for every press.
        if let Some(upper) = upper
            && anchor.is_some()
        {
            run = &run[run.partition_point(|p| tick_at(p) > upper)..];
        }
        for press in run {
            let tick = tick_at(press);
            if upper.is_some_and(|upper| {
                if anchor.is_some() {
                    scroll.scroll_delta(cursor_tick, tick) < 0.0
                } else {
                    tick > upper
                }
            }) {
                break;
            }
            visit(press, tick);
        }
    }
}

fn scratch_notes_hidden(
    snapshot: &RenderSnapshot,
    session: &PlayfieldView<'_>,
    lane: Lane,
) -> bool {
    session.hide_auto_scratch_notes
        && lane.is_scratch_or_wheel()
        && snapshot.auto_note_lanes[session.output_lane(lane).index()]
}

fn populate_visible_guide_lines(
    snapshot: &mut RenderSnapshot,
    session: &PlayfieldView<'_>,
    scroll_time: TimeUs,
    scroll: &ScrollContext<'_>,
    cursor_tick: f64,
    tick_upper_bound: Option<f64>,
) {
    let visible_from = scroll.visibility_start(scroll_time);
    let tick_range = tick_upper_bound.map(|upper| (cursor_tick, upper));
    let (bars, bpms, stops, times) = if session.opponent_layout.is_some() {
        let Some(second) = snapshot.opponent.as_mut().and_then(|o| o.local.as_mut()) else {
            return;
        };
        (
            &mut second.bar_lines,
            &mut second.bpm_lines,
            &mut second.stop_lines,
            &mut second.time_lines,
        )
    } else {
        (
            &mut snapshot.bar_lines,
            &mut snapshot.bpm_lines,
            &mut snapshot.stop_lines,
            &mut snapshot.time_lines,
        )
    };
    for bar in visible_bar_lines(&session.chart.bar_lines, visible_from, tick_upper_bound) {
        let Some(alpha) = constant_object_alpha(session, scroll_time, bar.time) else {
            continue;
        };
        if let Some(y) = scroll.visible_y_at_tick(bar.scroll_tick(), bar.time, cursor_tick) {
            bars.push(VisibleBarLine { time: bar.time, y, alpha, label: String::new() });
        }
    }
    for event in visible_timing_events(&session.chart.timing_events, visible_from, tick_range) {
        let Some(alpha) = constant_object_alpha(session, scroll_time, event.time) else {
            continue;
        };
        let Some(y) = scroll.visible_y_at_tick(
            bmz_chart::timing::fractional_tick(event.tick, event.sub_tick),
            event.time,
            cursor_tick,
        ) else {
            continue;
        };
        let (label, lines) = match event.kind {
            TimingEventKind::BpmChange { bpm } => {
                let bpm = bmz_core::freq::bpm_at_playback_rate(
                    bpm,
                    snapshot.playback_rate_percent.unwrap_or(100),
                );
                (format!("BPM{}", bpm as i32), &mut *bpms)
            }
            TimingEventKind::Stop { duration_us } => {
                (format!("STOP {}ms", duration_us / 1_000), &mut *stops)
            }
            TimingEventKind::BpmReflection => continue,
        };
        lines.push(VisibleBarLine { time: event.time, y, alpha, label });
    }

    let end_second = (session.chart.end_time.0.max(0) / 1_000_000).min(21_600);
    for second in visible_time_line_seconds(
        session.chart,
        session.timing_map,
        end_second,
        visible_from,
        tick_upper_bound,
    ) {
        let time = TimeUs(second.saturating_mul(1_000_000));
        let Some(alpha) = constant_object_alpha(session, scroll_time, time) else {
            continue;
        };
        if let Some(y) = scroll.visible_y_at_time(time, cursor_tick) {
            times.push(VisibleBarLine {
                time,
                y,
                alpha,
                label: format!("{:.1}s", time.0 as f64 / 1_000_000.0),
            });
        }
    }
}

fn judge_area_edges(
    scroll: &ScrollContext<'_>,
    cursor_tick: f64,
    now: TimeUs,
    window: bmz_gameplay::judge::model::JudgeWindow,
) -> [f32; 5] {
    let [pgreat, great, good] = window.bands(true);
    [pgreat, great, good, window.bad_fast_us, window.empty_poor_fast_us.max(window.bad_fast_us)]
        .map(|offset| {
            scroll
                .visible_y_at_time(TimeUs(now.0.saturating_add(offset)), cursor_tick)
                .unwrap_or_default()
                .clamp(0.0, 1.0)
        })
}

fn populate_visible_long_notes(
    snapshot: &mut RenderSnapshot,
    session: &PlayfieldView<'_>,
    chart_now: TimeUs,
    cache: &PlayRenderSnapshotCache,
    scroll_time: TimeUs,
    scroll: &ScrollContext<'_>,
    cursor_tick: f64,
    tick_upper_bound: Option<f64>,
) {
    let visible_from = scroll.visibility_start(scroll_time);
    let mut limit = ConstantBodyLimit::new(session, scroll_time);
    for zone in &session.chart.metadata.free_zones {
        if zone.end_time < visible_from || scratch_notes_hidden(snapshot, session, zone.lane) {
            continue;
        }
        let head = scroll.endpoint_progress(
            zone.start_tick,
            zone.start_sub_tick,
            zone.start_time,
            cursor_tick,
        );
        let end = (zone.end_tick, zone.end_sub_tick, zone.end_time);
        let Some((tail, _)) = body_tail(limit.as_mut(), scroll, cursor_tick, zone.start_time, end)
        else {
            continue;
        };
        if tail < 0.0 || head > 1.0 {
            continue;
        }
        let Some(alpha) = constant_object_alpha(session, scroll_time, zone.start_time) else {
            continue;
        };
        snapshot.visible_free_zones.push(bmz_render::snapshot::VisibleFreeZone {
            lane: session.output_lane(zone.lane),
            head_y: head.clamp(0.0, 1.0),
            tail_y: tail.clamp(0.0, 1.0),
            alpha,
        });
    }
    for (pair_index, long) in visible_long_notes(
        &session.chart.long_notes,
        &cache.long_note_index,
        visible_from,
        tick_upper_bound,
    ) {
        if long.end_time < visible_from || scratch_notes_hidden(snapshot, session, long.lane) {
            continue;
        }
        let Some(alpha) = constant_object_alpha(session, scroll_time, long.start_time) else {
            continue;
        };
        let head = scroll.endpoint_progress(
            long.start_tick,
            long.start_sub_tick,
            long.start_time,
            cursor_tick,
        );
        let end = (long.end_tick, long.end_sub_tick, long.end_time);
        let Some((tail, tail_clipped)) =
            body_tail(limit.as_mut(), scroll, cursor_tick, long.start_time, end)
        else {
            continue;
        };
        if tail < 0.0 || head > 1.0 {
            continue;
        }
        let mode = long.mode.unwrap_or(session.chart.metadata.long_note_mode);
        let body_state = if cache.dummy_longs[pair_index] {
            LongBodyState::Inactive
        } else {
            long_body_state(session, chart_now, pair_index, long, mode)
        };
        if scroll.reflection_tick.is_some()
            && session.judge.judged_notes.contains_key(&long.start_note_id)
            && session.judge.lanes[long.lane.index()]
                .active_long
                .is_none_or(|active| active.pair_index != pair_index)
            && !(mode == LongNoteMode::Hln && body_state != LongBodyState::Inactive)
        {
            continue;
        }
        snapshot.visible_long_notes.push(VisibleLongNote {
            lane: session.output_lane(long.lane),
            mode,
            head_y: head.clamp(0.0, 1.0),
            tail_y: tail.clamp(0.0, 1.0),
            tail_clipped,
            alpha,
            body_state,
        });
    }
}

/// beatoraja `LaneRenderer` stops a CONSTANT body at the boundary its notes use.
/// LNs and BMZ free zones share it, and its position is resolved once per frame.
struct ConstantBodyLimit {
    time: TimeUs,
    y: Option<f32>,
}

impl ConstantBodyLimit {
    fn new(session: &PlayfieldView<'_>, render_now: TimeUs) -> Option<Self> {
        session
            .constant_enabled
            .then(|| Self { time: constant_boundary(session, render_now), y: None })
    }
}

/// Tail progress and whether CONSTANT cut the body before its actual end.
/// The position alone cannot distinguish a clipped end during a STOP or slow scroll.
/// Even during a positive fade the body has no drawable length yet.
fn body_tail(
    limit: Option<&mut ConstantBodyLimit>,
    scroll: &ScrollContext<'_>,
    cursor_tick: f64,
    start: TimeUs,
    (end_tick, end_sub_tick, end): (ChartTick, u32, TimeUs),
) -> Option<(f32, bool)> {
    let endpoint = || (scroll.endpoint_progress(end_tick, end_sub_tick, end, cursor_tick), false);
    let Some(limit) = limit else {
        return Some(endpoint());
    };
    if limit.time <= start {
        return None;
    }
    if limit.time >= end {
        return Some(endpoint());
    }
    let time = limit.time;
    let y = *limit.y.get_or_insert_with(|| {
        let tick = scroll.tick_at_time(time);
        scroll.progress_from_delta(scroll.scroll_delta(cursor_tick, tick))
    });
    Some((y, true))
}

fn constant_boundary(session: &PlayfieldView<'_>, render_now: TimeUs) -> TimeUs {
    let duration_ms =
        crate::config::play::duration_ms_from_green_number(session.target_green_number.max(1));
    TimeUs(render_now.0.saturating_add(i64::from(duration_ms) * 1_000))
}

pub(super) fn constant_object_alpha(
    session: &PlayfieldView<'_>,
    render_now: TimeUs,
    object_time: TimeUs,
) -> Option<f32> {
    if !session.constant_enabled {
        return Some(1.0);
    }
    let difference = object_time.0.saturating_sub(constant_boundary(session, render_now).0);
    let fade_us = i64::from(session.constant_fade_ms).saturating_mul(1_000);
    if fade_us >= 0 {
        if difference < 0 {
            Some(1.0)
        } else if fade_us > 0 && difference < fade_us {
            Some(1.0 - difference as f32 / fade_us as f32)
        } else {
            None
        }
    } else if difference >= 0 {
        None
    } else if difference > fade_us {
        Some((-difference) as f32 / (-fade_us) as f32)
    } else {
        Some(1.0)
    }
}

fn long_body_state(
    session: &PlayfieldView<'_>,
    chart_now: TimeUs,
    pair_index: usize,
    long: &bmz_chart::model::LongNotePair,
    mode: LongNoteMode,
) -> LongBodyState {
    let lane_index = long.lane.index();
    if mode == LongNoteMode::Hln {
        return match session.judge.hln_bodies.iter().find(|body| {
            body.pair_index == pair_index
                && body.activated <= chart_now
                && chart_now < long.end_time
        }) {
            Some(body) if !body.held => LongBodyState::HcnDamage,
            Some(body) if body.reactive => LongBodyState::HcnActive,
            Some(_) => LongBodyState::Processing,
            None => LongBodyState::Inactive,
        };
    }
    if session.judge.lanes[lane_index]
        .active_long
        .is_some_and(|active| active.pair_index == pair_index)
    {
        return LongBodyState::Processing;
    }
    if mode == LongNoteMode::Hcn
        && chart_now.0 >= long.start_time.0
        && chart_now.0 < long.end_time.0
        && let Some(timer) = session.lane_hcn_timer[lane_index]
    {
        if timer.inclease { LongBodyState::HcnActive } else { LongBodyState::HcnDamage }
    } else {
        LongBodyState::Inactive
    }
}

#[cfg(test)]
#[test]
fn replay_press_candidates_match_a_full_scan_before_and_after_bpm_reflections() {
    use bmz_chart::model::TimingEvent;

    // Twenty minutes at 100 presses/s. After a reflection even an input at the
    // very end can share a visible position with one near the beginning.
    let presses: Vec<_> = (0..=120_000)
        .map(|i| ReplayPress { lane: Lane::Key1, time: TimeUs(i * 10_000), judgement: None })
        .collect();
    let reflections = [600, 900].map(|second| TimingEvent {
        tick: ChartTick(second * 1_920),
        sub_tick: 0,
        time: TimeUs(second as i64 * 1_000_000),
        kind: TimingEventKind::BpmReflection,
    });
    let forward = ScrollIntegralCache::from_segments([]);
    let reverse = ScrollIntegralCache::from_segments([(1_152_000.0, -1.0)]);
    let chart = crate::screens::play_snapshot::tests::chart();
    for (count, render_time, integral) in [
        (0, 0, &forward),
        (1, 0, &forward),
        (2, 450_000_000, &forward),
        (2, 599_990_000, &forward),
        (2, 600_000_000, &forward),
        (2, 700_000_000, &forward),
        (2, 900_000_000, &forward),
        (2, 910_000_000, &reverse),
    ] {
        let map = TimingMap::from_chart_timing_events(120.0, &reflections[..count]);
        let render_time = TimeUs(render_time);
        let scroll = ScrollContext {
            chart: &chart,
            timing_map: &map,
            render_time,
            hispeed: 4.0,
            visible_lane_fraction: 1.0,
            lookahead_ticks: f64::from(TICKS_PER_MEASURE),
            scroll_integral: integral,
            reflection_tick: map
                .bpm_reflection_at(render_time)
                .map(|point| bmz_chart::timing::fractional_tick(point.tick, point.sub_tick)),
            speed: 1.0,
        };
        let cursor = map.time_to_tick_f64(render_time);
        let expected: Vec<_> = presses
            .iter()
            .filter(|p| p.time >= render_time)
            .filter_map(|p| {
                let tick = map.time_to_tick_f64(map.reflected_judge_time(p.time));
                Some((p.time, scroll.visible_y_at_tick(tick, p.time, cursor)?))
            })
            .collect();
        let mut actual = Vec::new();
        let mut candidates = 0;
        let upper = scroll.simple_tick_upper_bound(cursor);
        visit_replay_presses(&presses, &scroll, cursor, upper, |p, tick| {
            candidates += 1;
            if let Some(y) = scroll.visible_y_at_tick(tick, p.time, cursor) {
                actual.push((p.time, y));
            }
        });
        assert_eq!(actual, expected, "{count} reflections, {render_time:?}");
        if render_time == TimeUs(0) {
            assert_eq!(candidates, if count == 0 { 51 } else { 102 });
        }
    }
}

#[cfg(test)]
mod constant_tests {
    use std::sync::Arc;

    use crate::config::profile_config::ProfileConfig;
    use crate::screens::play_session::{PlaySessionOptions, build_game_session};

    use super::*;

    #[test]
    fn constant_window_supports_positive_and_negative_fades() {
        let profile = ProfileConfig::new_default("default", "Default", 1);
        let mut session = build_game_session(
            Arc::new(crate::screens::play_snapshot::tests::chart()),
            &profile,
            PlaySessionOptions::default(),
        );
        session.constant_enabled = true;
        session.target_green_number = 300;

        session.constant_fade_ms = 100;
        let view = PlayfieldView::from(&session);
        assert_eq!(constant_object_alpha(&view, TimeUs(0), TimeUs(499_000)), Some(1.0));
        assert_eq!(constant_object_alpha(&view, TimeUs(0), TimeUs(550_000)), Some(0.5));
        assert_eq!(constant_object_alpha(&view, TimeUs(0), TimeUs(600_000)), None);

        session.constant_fade_ms = -100;
        let view = PlayfieldView::from(&session);
        assert_eq!(constant_object_alpha(&view, TimeUs(0), TimeUs(399_000)), Some(1.0));
        assert_eq!(constant_object_alpha(&view, TimeUs(0), TimeUs(450_000)), Some(0.5));
        assert_eq!(constant_object_alpha(&view, TimeUs(0), TimeUs(500_000)), None);
    }
}
