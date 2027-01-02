use super::*;
use crate::config::profile_config::ProfileConfig;
use crate::screens::play_session::{PlaySessionOptions, build_game_session};
use bmz_audio::clock::AudioClock;
use bmz_chart::model::{LongNotePair, LongNoteStyle, ScrollEvent, SpeedEvent, TimingEvent};
use bmz_core::lane::KeyMode;
use bmz_gameplay::judge::model::{ActiveLongNote, LongNoteEndRef};
use std::sync::atomic::AtomicU64;

fn session(chart: PlayableChart) -> GameSession {
    let profile = ProfileConfig::new_default("test", "Test", 1);
    let mut session = build_game_session(Arc::new(chart), &profile, PlaySessionOptions::default());
    session.hispeed = 1.0;
    session.lift = 0.0;
    session.offsets.visual_offset_us = 0;
    session.audio_clock =
        AudioClock::with_position(1_000_000, 0, 0, Arc::new(AtomicU64::new(0)), true);
    session
}

fn chart() -> PlayableChart {
    let mut chart = super::super::tests::chart();
    chart.lane_notes[Lane::Key1.index()][0].tick = ChartTick(1920);
    chart
}

fn base(session: &GameSession, time: TimeUs, cache: &PlayRenderSnapshotCache) -> RenderSnapshot {
    build::build_render_state_with_target_and_bga_frames_cached(
        session,
        time,
        &[],
        None,
        None,
        None,
        &BgaFrameCatalog::new(),
        cache,
    )
}

fn assert_playfield_eq(actual: &RenderSnapshot, expected: &RenderSnapshot) {
    assert_eq!(actual.visible_notes, expected.visible_notes);
    assert_eq!(actual.visible_mines, expected.visible_mines);
    assert_eq!(actual.visible_long_notes, expected.visible_long_notes);
    assert_eq!(actual.bar_lines, expected.bar_lines);
    assert_eq!(actual.bpm_lines, expected.bpm_lines);
    assert_eq!(actual.stop_lines, expected.stop_lines);
    assert_eq!(actual.time_lines, expected.time_lines);
    assert_eq!(actual.judge_area_key_y, expected.judge_area_key_y);
    assert_eq!(actual.judge_area_scratch_y, expected.judge_area_scratch_y);
    assert_eq!(actual.now_bpm, expected.now_bpm);
    assert_eq!(actual.note_display_duration_ms, expected.note_display_duration_ms);
    assert_eq!(actual.adjusted_cover_progress, expected.adjusted_cover_progress);
    assert_eq!(actual.adjusted_rate, expected.adjusted_rate);
}

#[test]
fn local_battle_projects_each_end_timer_and_judge_area_from_its_own_chart() {
    use crate::select_options::SessionMode;
    let profile = ProfileConfig::new_default("test", "Test", 1);
    let mut a = chart();
    let mut b = a.clone();
    a.lane_notes[Lane::Key1.index()][0].time = TimeUs(1_000_000);
    b.lane_notes[Lane::Key1.index()][0].time = TimeUs(20_000_000);
    let mut game = build_game_session(
        Arc::new(a),
        &profile,
        PlaySessionOptions {
            session_mode: SessionMode::LocalBattle,
            opponent_chart: Some(Arc::new(b)),
            ..Default::default()
        },
    );
    game.assist.judge_area = true;
    game.hispeed = 1.5;
    game.local_player_mut().unwrap().hispeed = 3.0;
    let cache = PlayRenderSnapshotCache::from_chart(&game.chart);
    let mut pool = PlayfieldProjection::pool(&game, &cache);
    let projection = Arc::get_mut(&mut pool[0]).unwrap();
    projection.update(&game, TimeUs(0));
    let mut clock = ProjectionClock::default();
    for (now, elapsed) in [(2_000_000, None), (20_120_000, Some(120))] {
        let direct = build_render_snapshot(&game, TimeUs(now), &[], None);
        let mut projected = base(&game, TimeUs(0), &cache);
        projection.project(&mut projected, TimeUs(now), &mut clock);
        for snapshot in [&direct, &projected] {
            assert_eq!(snapshot.end_of_note_elapsed_ms, Some((now / 1000 - 1000) as i32));
            let other = snapshot.opponent.as_ref().unwrap();
            assert_eq!(other.end_of_note_elapsed_ms, elapsed);
            let local = other.local.as_ref().unwrap();
            assert!(local.judge_area_key_y[0] > snapshot.judge_area_key_y[0]);
            assert!(local.judge_area_scratch_y[0] > snapshot.judge_area_scratch_y[0]);
        }
    }
}

#[test]
fn hidden_notes_follow_the_projection_clock() {
    let mut chart = chart();
    let mut hidden = chart.lane_notes[Lane::Key1.index()][0].clone();
    hidden.id = NoteId(2);
    hidden.lane = Lane::Key2;
    hidden.kind = NoteKind::Invisible;
    chart.lane_notes[Lane::Key2.index()].push(hidden);
    let mut session = session(chart);
    session.show_hidden_notes = true;
    let cache = PlayRenderSnapshotCache::from_chart(&session.chart);
    let pool = PlayfieldProjection::pool(&session, &cache);
    let mut snapshot = base(&session, TimeUs(0), &cache);
    let mut clock = ProjectionClock::default();
    for time in [TimeUs(0), TimeUs(950_000), TimeUs(1_000_001)] {
        pool[0].project(&mut snapshot, time, &mut clock);
        let expected = build_render_snapshot(&session, time, &[], None);
        assert_eq!(snapshot.visible_notes, expected.visible_notes);
        assert_eq!(
            snapshot.visible_notes[Lane::Key2.index()].len(),
            usize::from(time.0 <= 1_000_000)
        );
    }
}

#[test]
fn replay_presses_use_chart_time_and_follow_stop_offset_fade_and_the_projection_clock() {
    use bmz_core::input::InputKind;
    use bmz_core::replay::ReplayEvent;
    use bmz_gameplay::replay::ReplayPlayer;

    let mut chart = chart();
    chart.timing_events.push(TimingEvent {
        tick: ChartTick(960),
        sub_tick: 0,
        time: TimeUs(500_000),
        kind: TimingEventKind::Stop { duration_us: 200_000 },
    });
    chart.lane_notes[Lane::Key1.index()][0].time = TimeUs(1_200_000);
    let mut profile = ProfileConfig::new_default("test", "Test", 1);
    profile.play.show_replay_inputs = true;
    let hit = ReplayEvent {
        time: TimeUs(1_200_000),
        lane: Lane::Key1,
        kind: InputKind::Press,
        device_kind: Default::default(),
        applied_after: None,
        scratch_direction: None,
    };
    let options = PlaySessionOptions {
        replay_player: Some(ReplayPlayer::new(vec![hit, ReplayEvent { lane: Lane::Key3, ..hit }])),
        ..Default::default()
    };
    let mut session = build_game_session(Arc::new(chart), &profile, options);
    session.hispeed = 1.0;
    session.lift = 0.0;
    session.offsets.visual_offset_us = 20_000;
    session.constant_enabled = true;
    session.constant_fade_ms = 500;
    session.target_green_number = 300;
    let cache = PlayRenderSnapshotCache::from_chart(&session.chart);
    let [projection, ..] = PlayfieldProjection::pool(&session, &cache);
    let mut snapshot = base(&session, TimeUs(0), &cache);
    let mut clock = ProjectionClock::default();
    let mut stopped_y = None;
    for time in [0, 520_000, 620_000, 900_000, 1_180_000, 1_180_001] {
        projection.project(&mut snapshot, TimeUs(time), &mut clock);
        let expected = build_render_snapshot(&session, TimeUs(time), &[], None);
        assert_eq!(snapshot.visible_notes, expected.visible_notes);
        let notes = &snapshot.visible_notes[Lane::Key1.index()];
        let empty = &snapshot.visible_notes[Lane::Key3.index()];
        if time == 0 || time > 1_180_000 {
            assert!(notes.is_empty() && empty.is_empty());
            continue;
        }
        assert_eq!(notes.len(), 2);
        assert_eq!(notes[0].kind, NoteVisualKind::Tap);
        assert!(matches!(notes[1].kind, NoteVisualKind::ReplayInput(Some((Judge::PGreat, _)))));
        assert_eq!(empty.len(), 1);
        assert_eq!(empty[0].kind, NoteVisualKind::ReplayInput(None));
        for marker in [&notes[1], &empty[0]] {
            assert_eq!(marker.time, hit.time);
            assert_eq!((marker.y, marker.alpha), (notes[0].y, notes[0].alpha));
        }
        if time < 700_000 {
            assert!(notes[1].alpha > 0.0 && notes[1].alpha < 1.0);
            assert_eq!(*stopped_y.get_or_insert(notes[1].y), notes[1].y);
        }
        if time == 1_180_000 {
            assert_eq!(notes[1].y, 0.0);
        }
    }
}

#[test]
fn replay_presses_follow_reflected_judgement_positions_but_expire_by_input_time() {
    let mut chart = chart();
    chart.lane_notes[Lane::Key1.index()][0].tick = ChartTick(1728);
    chart.lane_notes[Lane::Key1.index()][0].time = TimeUs(900_000);
    chart.timing_events.push(TimingEvent {
        tick: ChartTick(1920),
        sub_tick: 0,
        time: TimeUs(1_000_000),
        kind: TimingEventKind::BpmReflection,
    });
    let mut session = session(chart);
    session.replay_player = Some(bmz_gameplay::replay::ReplayPlayer {
        display_presses: Some(Arc::from([ReplayPress {
            lane: Lane::Key1,
            time: TimeUs(1_100_000),
            judgement: Some((Judge::PGreat, TimingSide::Slow)),
        }])),
        ..Default::default()
    });
    let hidden = build_render_snapshot(&session, TimeUs(800_000), &[], None);
    assert_eq!(hidden.visible_notes[Lane::Key1.index()].len(), 1);
    let cache = PlayRenderSnapshotCache::from_chart(&session.chart);
    let mut prepared = hidden.clone();
    session.hispeed = 1.5;
    update_render_snapshot_play_options(&mut prepared, &session, TimeUs(800_000));
    for enabled in [true, false, true] {
        session.show_replay_inputs = enabled;
        super::super::refresh_prepared_playfield(&mut prepared, &session, &cache);
        let expected = build_render_snapshot(&session, TimeUs(800_000), &[], None);
        assert_playfield_eq(&prepared, &expected);
    }
    session.hispeed = 1.0;
    let before = build_render_snapshot(&session, TimeUs(800_000), &[], None);
    let notes = &before.visible_notes[Lane::Key1.index()];
    assert_eq!(notes.len(), 2);
    assert_eq!(notes[1].y, notes[0].y);
    let at = build_render_snapshot(&session, TimeUs(1_100_000), &[], None);
    assert_eq!(at.visible_notes[Lane::Key1.index()][1].y, 0.0);
    let after = build_render_snapshot(&session, TimeUs(1_101_000), &[], None);
    assert_eq!(after.visible_notes[Lane::Key1.index()].len(), 1);
}

#[test]
fn cached_projection_recomputes_all_skin_timers_across_ready_beats_and_event_boundaries() {
    let mut session = session(mixed_chart());
    session.audio_clock.pause_at(TimeUs(-1_000_000));
    session.lane_keyon_started_at[Lane::Key1.index()] = Some(TimeUs(-1_000_999));
    session.lane_keyoff_started_at[Lane::Key2.index()] = Some(TimeUs(-500_999));
    session.full_combo_started_at = Some(TimeUs(150_999));
    session.natural_result_settled_at = Some(TimeUs(-1_000_000));
    session.gauge_increase_started_at = Some(TimeUs(-200_999));
    session.gauge_max_started_at = Some(TimeUs(50_999));
    session.opponent.score = Some(session.score.clone());
    session.opponent.gauge = Some(session.gauge.clone());
    session.opponent.full_combo_started_at = Some(TimeUs(200_999));
    session.opponent.gauge_increase_started_at = Some(TimeUs(30_999));
    session.opponent.gauge_max_started_at = Some(TimeUs(250_999));
    let long = &session.chart.long_notes[0];
    session.judge.core.lanes[long.lane.index()].active_long = Some(ActiveLongNote {
        pair_index: 0,
        mode: LongNoteMode::Ln,
        start_note_id: long.start_note_id,
        start_judge: Judge::PGreat,
        start_delta: TimeUs(0),
        end: LongNoteEndRef {
            end_note_id: long.end_note_id,
            end_tick: long.end_tick,
            end_time: long.end_time,
        },
        started_at: long.start_time,
        scratch_direction: None,
        pending_release: None,
    });
    for (lane, inclease) in [(Lane::Key4, false), (Lane::Key5, true)] {
        session.lane_hcn_timer[lane.index()] = Some(HcnLaneTimer {
            source: bmz_gameplay::session::HoldTimerSource::Hcn(bmz_core::ids::NoteId(1)),
            inclease,
            since: TimeUs(500_999),
            passing_count_us: 0,
        });
    }
    let cache = PlayRenderSnapshotCache::from_chart(&session.chart);
    let mut pool = PlayfieldProjection::pool(&session, &cache);
    let source = base(&session, TimeUs(-1_000_000), &cache);
    let mut clock = ProjectionClock::default();
    for now in [-500_000, -1, 0, 4_000, 150_998, 150_999, 200_999, 500_999, 1_000_000, 2_500_000] {
        let mut actual = source.clone();
        pool[0].project(&mut actual, TimeUs(now), &mut clock);
        let expected = base(&session, TimeUs(now), &cache);
        assert_skin_timers_eq(&actual, &expected);
    }
    // A later publication must replace and deactivate origins, not leave old
    // elapsed values running after the source state has switched off.
    session.lane_keyon_started_at.fill(None);
    session.lane_keyoff_started_at.fill(None);
    session.lane_hcn_timer.fill(None);
    session.judge.core.lanes[Lane::Key3.index()].active_long = None;
    session.full_combo_started_at = None;
    session.natural_result_settled_at = None;
    session.gauge_increase_started_at = None;
    session.gauge_max_started_at = None;
    session.opponent.full_combo_started_at = None;
    session.opponent.gauge_increase_started_at = None;
    session.opponent.gauge_max_started_at = None;
    Arc::get_mut(&mut pool[1]).unwrap().update(&session, TimeUs(2_500_000));
    let mut actual = base(&session, TimeUs(2_500_000), &cache);
    pool[1].project(&mut actual, TimeUs(3_000_000), &mut clock);
    assert_skin_timers_eq(&actual, &base(&session, TimeUs(3_000_000), &cache));
}

fn assert_skin_timers_eq(actual: &RenderSnapshot, expected: &RenderSnapshot) {
    assert_eq!(actual.keyon_ms, expected.keyon_ms);
    assert_eq!(actual.keyoff_ms, expected.keyoff_ms);
    assert_eq!(actual.keyon_started_at, expected.keyon_started_at);
    assert_eq!(actual.keyoff_started_at, expected.keyoff_started_at);
    assert_eq!(actual.hold_ms, expected.hold_ms);
    assert_eq!(actual.hcn_active_ms, expected.hcn_active_ms);
    assert_eq!(actual.hcn_damage_ms, expected.hcn_damage_ms);
    assert_eq!(actual.full_combo_elapsed_ms, expected.full_combo_elapsed_ms);
    assert_eq!(actual.result_settled_elapsed_ms, expected.result_settled_elapsed_ms);
    assert_eq!(actual.gauge_increase_elapsed_ms, expected.gauge_increase_elapsed_ms);
    assert_eq!(actual.gauge_max_elapsed_ms, expected.gauge_max_elapsed_ms);
    assert_eq!(actual.rhythm_timer_elapsed_ms, expected.rhythm_timer_elapsed_ms);
    assert_eq!(actual.quarter_note_elapsed_ms, expected.quarter_note_elapsed_ms);
    assert_eq!(actual.end_of_note_elapsed_ms, expected.end_of_note_elapsed_ms);
    assert_eq!(actual.opponent, expected.opponent);
}

#[test]
fn settled_timer_projection_uses_real_time_and_ignores_visual_offset() {
    for rate in [50, 100, 200] {
        let mut session = session(chart());
        session.audio_clock.set_playback_rate_percent(rate);
        session.audio_clock.pause_at(TimeUs(1_000_000));
        session.offsets.visual_offset_us = -300_000;
        session.natural_result_settled_at = Some(TimeUs(1_000_000));
        let cache = PlayRenderSnapshotCache::from_chart(&session.chart);
        let pool = PlayfieldProjection::pool(&session, &cache);
        let mut snapshot = base(&session, TimeUs(1_000_000), &cache);
        assert_eq!(snapshot.result_settled_elapsed_ms, Some(0));
        let later = TimeUs(1_000_000 + 10_000 * i64::from(rate));
        pool[0].project(&mut snapshot, later, &mut ProjectionClock::default());
        assert_eq!(snapshot.result_settled_elapsed_ms, Some(1000));
        assert_eq!(base(&session, later, &cache).result_settled_elapsed_ms, Some(1000));
        assert_eq!(snapshot.music_end_elapsed_ms, None);
    }
}

#[test]
fn motion_tracks_render_time_for_all_publication_phases_and_stalls() {
    let session = session(chart());
    let cache = PlayRenderSnapshotCache::from_chart(&session.chart);
    for fps in [120, 240] {
        for phase in [0, 417, 1_000, 1_999, 7_999] {
            for stall_us in [0, 16_000, 33_000, 100_000, 250_000] {
                let mut pool = PlayfieldProjection::pool(&session, &cache);
                let projection = Arc::get_mut(&mut pool[0]).unwrap();
                let mut clock = ProjectionClock::default();
                let mut previous: Option<(i64, f32)> = None;
                let mut source = base(&session, TimeUs(0), &cache);
                let mut last_publication = 0;
                for frame in 0..=fps / 2 {
                    let now = i64::from(frame) * 1_000_000 / i64::from(fps);
                    // Producer deadlines and consumer deadlines have independent phases.
                    let published = ((now - phase).max(0) / 8_000 * 8_000 + phase).min(now);
                    if published > last_publication {
                        projection.update(&session, TimeUs(published));
                        source = base(&session, TimeUs(published), &cache);
                        last_publication = published;
                    }
                    if now >= 100_000 && now < 100_000 + stall_us {
                        continue;
                    }
                    let mut rendered = source.clone();
                    projection.project(&mut rendered, TimeUs(now), &mut clock);
                    let y = rendered.visible_notes[Lane::Key1.index()][0].y;
                    // Independent analytic oracle: 120 BPM, four-beat lane, hispeed 1.
                    let expected = (1_000_000 - now) as f32 / 2_000_000.0;
                    assert!(
                        (y - expected).abs() < 1e-6,
                        "fps={fps}, phase={phase}, stall={stall_us}, now={now}"
                    );
                    assert_eq!(rendered.time, TimeUs(now));
                    if let Some((previous_time, previous_y)) = previous {
                        assert!(y < previous_y, "repeated or reversed note position");
                        assert!(
                            (previous_y - y - (now - previous_time) as f32 / 2_000_000.0).abs()
                                < 1e-6
                        );
                    }
                    previous = Some((now, y));
                }
            }
        }
    }
}

fn mixed_chart() -> PlayableChart {
    let mut chart = chart();
    let template = chart.lane_notes[Lane::Key1.index()][0].clone();
    chart.lane_notes[Lane::Key2.index()].push(NoteEvent {
        id: NoteId(2),
        lane: Lane::Key2,
        kind: NoteKind::Mine,
        damage: Some(4.0),
        ..template.clone()
    });
    for (index, (lane, mode)) in [
        (Lane::Key3, LongNoteMode::Ln),
        (Lane::Key4, LongNoteMode::Cn),
        (Lane::Key5, LongNoteMode::Hcn),
    ]
    .into_iter()
    .enumerate()
    {
        let id = 3 + index as u32 * 2;
        chart.lane_notes[lane.index()].extend([
            NoteEvent {
                id: NoteId(id),
                lane,
                kind: NoteKind::LongStart,
                tick: ChartTick(960),
                sub_tick: 0,
                time: TimeUs(500_000),
                ..template.clone()
            },
            NoteEvent {
                id: NoteId(id + 1),
                lane,
                kind: NoteKind::LongEnd,
                tick: ChartTick(3456),
                sub_tick: 0,
                time: TimeUs(1_800_000),
                ..template.clone()
            },
        ]);
        chart.long_notes.push(LongNotePair {
            lane,
            style: LongNoteStyle::ChannelPair,
            mode: Some(mode),
            start_note_id: NoteId(id),
            end_note_id: NoteId(id + 1),
            start_tick: ChartTick(960),
            start_sub_tick: 0,
            end_tick: ChartTick(3456),
            end_sub_tick: 0,
            start_time: TimeUs(500_000),
            end_time: TimeUs(1_800_000),
            sound: None,
        });
    }
    chart.bar_lines.push(BarLine {
        measure: 1,
        tick: ChartTick(1920),
        sub_tick: 0,
        time: TimeUs(1_000_000),
    });
    chart.end_time = TimeUs(3_000_000);
    chart
}

#[test]
fn dummy_flags_match_lane_search_for_all_kinds_and_missing_starts() {
    let mut chart = mixed_chart();
    let id = chart.long_notes[0].start_note_id;
    chart.long_notes[1].start_note_id = id;
    chart.long_notes.push(chart.long_notes[0].clone());
    for kind in [
        NoteKind::LongStart,
        NoteKind::DummyTap,
        NoteKind::DummyMine,
        NoteKind::DummyPotion,
        NoteKind::DummyLongStart,
        NoteKind::DummyLongEnd,
    ] {
        chart.lane_notes[Lane::Key3.index()][0].kind = kind;
        let expected: Vec<_> =
            chart.long_notes.iter().map(|pair| chart.is_dummy_long(pair)).collect();
        assert_eq!(chart.dummy_long_flags(), expected, "{kind:?}");
    }
}

#[test]
fn reverse_scroll_rebuilds_a_shorter_pair_index_even_at_the_same_revision() {
    let mut chart = mixed_chart();
    chart.scroll_events.push(ScrollEvent {
        tick: ChartTick(3_840),
        sub_tick: 0,
        time: TimeUs(2_000_000),
        factor: -1.0,
    });
    let last = chart.long_notes.pop().unwrap();
    let stale = PlayRenderSnapshotCache::from_chart(&chart);
    chart.long_notes.push(last);
    let session = session(chart);
    let now = TimeUs(900_000);
    let [projection, ..] = PlayfieldProjection::pool(&session, &stale);
    let mut snapshot = base(&session, now, &stale);
    projection.project(&mut snapshot, now, &mut Default::default());
    assert_eq!(snapshot.visible_long_notes.len(), 3);
}

#[test]
fn dummy_long_bodies_follow_pair_indices_and_refresh_when_a_branch_changes() {
    let now = TimeUs(900_000);
    let body = |snapshot: &RenderSnapshot, lane| {
        snapshot.visible_long_notes.iter().find(|note| note.lane == lane).unwrap().body_state
    };
    for reverse_scroll in [false, true] {
        let mut chart = mixed_chart();
        // Key3 starts after Key5 but comes first in chart order. They share an ID.
        let id = chart.long_notes[2].start_note_id;
        let pair = &mut chart.long_notes[0];
        pair.start_note_id = id;
        pair.mode = Some(LongNoteMode::Hcn);
        pair.start_tick = ChartTick(1_344);
        pair.start_time = TimeUs(700_000);
        let head = &mut chart.lane_notes[Lane::Key3.index()][0];
        head.id = id;
        head.tick = pair.start_tick;
        head.time = pair.start_time;
        if reverse_scroll {
            chart.scroll_events.push(ScrollEvent {
                tick: ChartTick(3_840),
                sub_tick: 0,
                time: TimeUs(2_000_000),
                factor: -1.0,
            });
        }
        let mut session = session(chart);
        for lane in [Lane::Key3, Lane::Key5] {
            session.lane_hcn_timer[lane.index()] = Some(HcnLaneTimer {
                source: bmz_gameplay::session::HoldTimerSource::Hcn(id),
                inclease: true,
                since: TimeUs(700_000),
                passing_count_us: 0,
            });
        }
        let cache = PlayRenderSnapshotCache::from_chart(&session.chart);
        let [mut projection, ..] = PlayfieldProjection::pool(&session, &cache);
        let mut snapshot = base(&session, now, &cache);
        projection.project(&mut snapshot, now, &mut Default::default());
        assert_eq!(body(&snapshot, Lane::Key5), LongBodyState::HcnActive);
        // A later dummy sharing the same ID on Key5 must only suppress that lane.
        let chart = Arc::make_mut(&mut session.chart);
        let lane = &mut chart.lane_notes[Lane::Key5.index()];
        lane.insert(1, NoteEvent { kind: NoteKind::DummyLongStart, ..lane[0].clone() });
        chart.metadata.conditional_revision += 1;
        let direct = build_render_snapshot_with_target_and_bga_frames_cached(
            &session,
            now,
            &[],
            None,
            None,
            None,
            &BgaFrameCatalog::new(),
            &cache,
        );
        assert_eq!(body(&direct, Lane::Key3), LongBodyState::HcnActive);
        assert_eq!(body(&direct, Lane::Key5), LongBodyState::Inactive);
        Arc::get_mut(&mut projection).unwrap().update(&session, now);
        projection.project(&mut snapshot, now, &mut Default::default());
        assert_eq!(snapshot.visible_long_notes, direct.visible_long_notes);
        let [fresh, ..] = PlayfieldProjection::pool(&session, &cache);
        fresh.project(&mut snapshot, now, &mut Default::default());
        assert_eq!(snapshot.visible_long_notes, direct.visible_long_notes);
    }
}

#[test]
fn auto_scratch_visibility_matches_live_projection_and_direct_snapshots() {
    use crate::config::profile_config::AssistOptionConfig;
    use crate::select_options::DoubleOption;

    let mut chart = mixed_chart();
    chart.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K14);
    for (lane, id_offset) in [(Lane::Scratch, 10), (Lane::Scratch2, 20)] {
        for source in [Lane::Key3, Lane::Key1, Lane::Key2] {
            let mut notes = chart.notes_for_lane(source).to_vec();
            for note in &mut notes {
                note.id.0 += id_offset;
                note.lane = lane;
            }
            chart.lane_notes[lane.index()].extend(notes);
        }
        let mut hidden = chart.lane_notes[lane.index()][0].clone();
        hidden.id.0 += 100;
        hidden.kind = NoteKind::Invisible;
        chart.lane_notes[lane.index()].push(hidden);
        chart.lane_notes[lane.index()].sort_by_key(|note| note.time);
        let mut long = chart.long_notes[0].clone();
        long.lane = lane;
        long.start_note_id.0 += id_offset;
        long.end_note_id.0 += id_offset;
        chart.long_notes.push(long);
    }
    chart.long_notes.sort_by_key(|long| long.start_time);
    let mut battle = chart.clone();
    battle.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7);
    battle.lane_notes[Lane::Scratch2.index()].clear();
    battle.long_notes.retain(|long| long.lane != Lane::Scratch2);
    crate::screens::play_session::apply_double_option(&mut battle, DoubleOption::BattleAutoScratch);
    let battle = Arc::new(battle);
    let chart = Arc::new(chart);
    let mut profile = ProfileConfig::new_default("test", "Test", 1);
    profile.play.show_hidden_notes = true;
    let with_auto_scratch = PlaySessionOptions {
        assist: AssistOptionConfig { auto_scratch: true, ..Default::default() },
        ..Default::default()
    };

    for (hide_notes, options, hidden) in [
        (false, with_auto_scratch.clone(), false),
        (true, PlaySessionOptions::default(), false),
        (true, with_auto_scratch.clone(), true),
        (
            true,
            PlaySessionOptions {
                double_option: DoubleOption::BattleAutoScratch,
                ..Default::default()
            },
            true,
        ),
        // Full AUTOPLAY never presses the scratch AUTO SCRATCH took out of scoring.
        (true, PlaySessionOptions { autoplay: true, ..with_auto_scratch.clone() }, true),
        (
            true,
            PlaySessionOptions {
                replay_player: Some(bmz_gameplay::replay::ReplayPlayer::default()),
                ..with_auto_scratch
            },
            false,
        ),
    ] {
        profile.play.hide_auto_scratch_notes = hide_notes;
        let source =
            if options.double_option == DoubleOption::BattleAutoScratch { &battle } else { &chart };
        let mut session = build_game_session(Arc::clone(source), &profile, options);
        let now = TimeUs(0);
        session.hispeed = 1.0;
        session.audio_clock.pause_at(now);
        let cache = PlayRenderSnapshotCache::from_chart(&session.chart);
        let direct = build::build_render_snapshot_with_target_and_bga_frames_cached(
            &session,
            now,
            &[],
            None,
            None,
            None,
            &BgaFrameCatalog::new(),
            &cache,
        );
        let mut projected = base(&session, now, &cache);
        PlayfieldProjection::pool(&session, &cache)[0].project(
            &mut projected,
            now,
            &mut ProjectionClock::default(),
        );
        assert_playfield_eq(&projected, &direct);
        for lane in [Lane::Scratch, Lane::Scratch2] {
            assert_eq!(direct.visible_notes[lane.index()].is_empty(), hidden);
            assert_eq!(
                direct.visible_notes[lane.index()]
                    .iter()
                    .any(|note| note.kind == NoteVisualKind::Invisible),
                !hidden
            );
            assert_eq!(direct.visible_mines[lane.index()].is_empty(), hidden);
            assert_eq!(direct.visible_long_notes.iter().all(|long| long.lane != lane), hidden);
        }
        assert!(!direct.visible_notes[Lane::Key1.index()].is_empty());
        assert!(direct.visible_long_notes.iter().any(|long| long.lane == Lane::Key3));
    }
}

#[test]
fn hispeed_motion_projects_every_object_with_cubic_easing_across_publications_and_stalls() {
    use std::time::Duration;

    let mut session = session(mixed_chart());
    session.assist.judge_area = true;
    let cache = PlayRenderSnapshotCache::from_chart(&session.chart);
    let start = Instant::now();
    for duration_ms in [0, 200, 500, 1000] {
        let mut transition = HispeedTransition::new(1.0);
        transition.retarget(2.0, start, Duration::from_millis(duration_ms));
        let mut pool = PlayfieldProjection::pool(&session, &cache);
        for (index, (elapsed_ms, eased)) in [
            (0, 0.0),
            (duration_ms / 4, 0.578125),
            (duration_ms / 2, 0.875),
            (duration_ms * 3 / 4, 0.984375),
            (duration_ms, 1.0),
            (duration_ms * 2, 1.0),
        ]
        .into_iter()
        .enumerate()
        {
            // A new producer buffer must carry the original segment. Simulate
            // both normal publications and a gap longer than the full motion.
            session.hispeed = 2.0;
            let projection = Arc::get_mut(&mut pool[index % 3]).unwrap();
            projection.update(&session, TimeUs(0));
            projection.set_hispeed_transition(transition);
            let mut actual = base(&session, TimeUs(0), &cache);
            let mut clock = ProjectionClock::default();
            projection.project_at(
                &mut actual,
                TimeUs(0),
                &mut clock,
                start + Duration::from_millis(elapsed_ms),
            );
            session.hispeed = if duration_ms == 0 { 2.0 } else { 1.0 + eased };
            let mut expected = build_render_snapshot_with_target_and_bga_frames_cached(
                &session,
                TimeUs(0),
                &[],
                None,
                None,
                None,
                &BgaFrameCatalog::new(),
                &cache,
            );
            // Settings/green numbers show the new value immediately.
            assert_eq!(actual.hispeed, 2.0);
            assert_eq!(actual.note_display_duration_ms, 1000);
            expected.note_display_duration_ms = actual.note_display_duration_ms;
            assert_playfield_eq(&actual, &expected);
        }
    }
}

#[test]
fn speed_projection_follows_stretched_measures_bpm_and_stop() {
    use bmz_chart::import::{AssetLookup, BmsRandomSource, import_chart_bytes_with_assets};

    let chart = import_chart_bytes_with_assets(
        std::path::Path::new("speed-position.bms"),
        b"#TITLE SPEED\n#BPM 120\n#BPM01 240\n#STOP01 48\n#WAV01 a.wav\n\
          #SPEED01 1\n#SPEED02 3\n#00002:0.5\n#00102:1.5\n#000SP:01\n#002SP:02\n\
          #00108:01\n#00109:01\n#00111:000100\n",
        BmsRandomSource::Seed(Some(1)),
        AssetLookup::Declared,
    )
    .unwrap()
    .chart;
    let session = session(chart);
    let cache = PlayRenderSnapshotCache::from_chart(&session.chart);
    let pool = PlayfieldProjection::pool(&session, &cache);
    let mut clock = ProjectionClock::default();
    let mut projected = base(&session, TimeUs(0), &cache);
    // Eight beats between SPEED points. The note is on beat four.
    // At beat two BPM doubles and STOP holds the cursor for 250 ms.
    for (us, y, duration) in [
        (1_000_000, 0.75, 667),
        (1_125_000, 0.75, 667),
        (1_250_000, 0.75, 667),
        (1_500_000, 0.4375, 571),
    ] {
        let now = TimeUs(us);
        pool[0].project(&mut projected, now, &mut clock);
        assert_playfield_eq(&projected, &build_render_snapshot(&session, now, &[], None));
        assert_eq!(projected.visible_notes[Lane::Key1.index()][0].y, y, "{us}");
        assert_eq!(projected.note_display_duration_ms, duration, "{us}");
    }
}

#[test]
fn projection_matches_existing_playfield_rules_and_published_judgements() {
    for key_mode in [KeyMode::K7, KeyMode::K9] {
        for fade in [-100, 0, 100] {
            for constant in [false, true] {
                let mut chart = mixed_chart();
                chart.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(key_mode);
                chart.timing_events = vec![
                    TimingEvent {
                        tick: ChartTick(1152),
                        sub_tick: 0,
                        time: TimeUs(600_000),
                        kind: TimingEventKind::BpmChange { bpm: 180.0 },
                    },
                    TimingEvent {
                        tick: ChartTick(2016),
                        sub_tick: 0,
                        time: TimeUs(900_000),
                        kind: TimingEventKind::Stop { duration_us: 200_000 },
                    },
                ];
                chart.scroll_events.push(ScrollEvent {
                    tick: ChartTick(1000),
                    sub_tick: 0,
                    time: TimeUs(520_833),
                    factor: 0.75,
                });
                chart.speed_events.push(SpeedEvent {
                    tick: ChartTick(1000),
                    sub_tick: 0,
                    time: TimeUs(520_833),
                    factor: 1.5,
                });
                let mut session = session(chart);
                session.constant_enabled = constant;
                session.constant_fade_ms = fade;
                session.target_green_number = 300;
                session.note_retention = true;
                session.assist.judge_area = true;
                session.lift = 0.15;
                session.lane_cover = 0.25;
                session.hidden_enabled = true;
                session.offsets.visual_offset_us = 15_000;
                session.judge.core.judged_notes.insert(NoteId(1), Judge::Poor);
                let long = &session.chart.long_notes[0];
                session.judge.core.lanes[long.lane.index()].active_long = Some(ActiveLongNote {
                    pair_index: 0,
                    mode: LongNoteMode::Ln,
                    start_note_id: long.start_note_id,
                    start_judge: Judge::PGreat,
                    start_delta: TimeUs(0),
                    end: LongNoteEndRef {
                        end_note_id: long.end_note_id,
                        end_tick: long.end_tick,
                        end_time: long.end_time,
                    },
                    started_at: long.start_time,
                    scratch_direction: None,
                    pending_release: None,
                });
                session.lane_hcn_timer[Lane::Key5.index()] = Some(HcnLaneTimer {
                    source: bmz_gameplay::session::HoldTimerSource::Hcn(bmz_core::ids::NoteId(1)),
                    inclease: false,
                    since: TimeUs(500_000),
                    passing_count_us: 0,
                });
                let cache = PlayRenderSnapshotCache::from_chart(&session.chart);
                let pool = PlayfieldProjection::pool(&session, &cache);
                let mut clock = ProjectionClock::default();
                for now in [0, 450_000, 650_000, 910_000, 990_000, 1_050_000, 1_250_000, 1_850_000]
                {
                    let mut actual = base(&session, TimeUs(0), &cache);
                    pool[0].project(&mut actual, TimeUs(now), &mut clock);
                    let expected = build_render_snapshot(&session, TimeUs(now), &[], None);
                    assert_playfield_eq(&actual, &expected);
                    // プレイオプション更新も同じ CONSTANT/SPEED 規則で表示時間を求める。
                    let mut updated = expected.clone();
                    updated.note_display_duration_ms = -1;
                    update_render_snapshot_play_options(&mut updated, &session, TimeUs(now));
                    assert_eq!(updated.note_display_duration_ms, expected.note_display_duration_ms);
                }
            }
        }
    }
}

#[test]
fn stale_publication_discovers_new_notes_mines_and_long_notes_after_stall() {
    let mut chart = mixed_chart();
    for notes in &mut chart.lane_notes {
        for note in notes {
            note.time.0 += 1_600_000;
            note.tick.0 += 3072;
        }
    }
    for long in &mut chart.long_notes {
        long.start_time.0 += 1_600_000;
        long.end_time.0 += 1_600_000;
        long.start_tick.0 += 3072;
        long.end_tick.0 += 3072;
    }
    let session = session(chart);
    let cache = PlayRenderSnapshotCache::from_chart(&session.chart);
    let pool = PlayfieldProjection::pool(&session, &cache);
    let mut clock = ProjectionClock::default();
    let mut snapshot = base(&session, TimeUs(0), &cache);
    pool[0].project(&mut snapshot, TimeUs(0), &mut clock);
    assert!(snapshot.visible_long_notes.is_empty());
    pool[0].project(&mut snapshot, TimeUs(250_000), &mut clock);
    assert_eq!(snapshot.visible_long_notes.len(), 3);
    pool[0].project(&mut snapshot, TimeUs(750_000), &mut clock);
    assert_eq!(snapshot.visible_notes[Lane::Key1.index()].len(), 1);
    assert_eq!(snapshot.visible_mines[Lane::Key2.index()].len(), 1);
    assert_playfield_eq(&snapshot, &build_render_snapshot(&session, TimeUs(750_000), &[], None));
}

#[test]
fn projection_clock_clamps_offset_changes_but_new_generation_can_reset() {
    let mut clock = ProjectionClock::default();
    assert_eq!(clock.advance(TimeUs(-100_000), 0), (TimeUs(-100_000), TimeUs(-100_000)));
    assert_eq!(clock.advance(TimeUs(100_000), 20_000), (TimeUs(100_000), TimeUs(120_000)));
    assert_eq!(clock.advance(TimeUs(101_000), 0), (TimeUs(101_000), TimeUs(120_000)));
    assert_eq!(clock.advance(TimeUs(99_000), 0), (TimeUs(101_000), TimeUs(120_000)));
    assert_eq!(clock.advance(TimeUs(121_000), 0), (TimeUs(121_000), TimeUs(121_000)));
    let mut retry = ProjectionClock::default();
    assert_eq!(retry.advance(TimeUs(-100_000), 0), (TimeUs(-100_000), TimeUs(-100_000)));
}

#[test]
fn published_buffers_are_immutable_and_reuse_map_capacity() {
    let mut session = session(chart());
    let cache = PlayRenderSnapshotCache::from_chart(&session.chart);
    let mut pool = PlayfieldProjection::pool(&session, &cache);
    let observed = pool[0].clone();
    assert!(Arc::get_mut(&mut pool[0]).is_none());
    let free = Arc::get_mut(&mut pool[1]).unwrap();
    let capacity = free.judged_notes.capacity();
    for judge in [Judge::PGreat, Judge::Poor, Judge::Good] {
        session.judge.core.judged_notes.insert(NoteId(1), judge);
        free.update(&session, TimeUs(500_000));
        assert_eq!(free.judged_notes[&NoteId(1)], judge);
        assert_eq!(free.judged_notes.capacity(), capacity);
        assert!(observed.judged_notes.is_empty());
    }
}

#[test]
fn stop_freezes_positions_and_ready_time_remains_hidden() {
    let mut chart = chart();
    chart.timing_events.push(TimingEvent {
        tick: ChartTick(960),
        sub_tick: 0,
        time: TimeUs(500_000),
        kind: TimingEventKind::Stop { duration_us: 200_000 },
    });
    let mut session = session(chart);
    session.audio_clock.pause_at(TimeUs(-500_000));
    let cache = PlayRenderSnapshotCache::from_chart(&session.chart);
    let pool = PlayfieldProjection::pool(&session, &cache);
    let mut clock = ProjectionClock::default();
    let mut snapshot = base(&session, TimeUs(-500_000), &cache);
    pool[0].project(&mut snapshot, TimeUs(-100_000), &mut clock);
    assert_eq!(snapshot.time, TimeUs(-100_000));
    assert!(snapshot.visible_notes.iter().all(Vec::is_empty));
    pool[0].project(&mut snapshot, TimeUs(550_000), &mut clock);
    let stopped_y = snapshot.visible_notes[Lane::Key1.index()][0].y;
    pool[0].project(&mut snapshot, TimeUs(650_000), &mut clock);
    assert_eq!(snapshot.visible_notes[Lane::Key1.index()][0].y, stopped_y);
    pool[0].project(&mut snapshot, TimeUs(750_000), &mut clock);
    assert!(snapshot.visible_notes[Lane::Key1.index()][0].y < stopped_y);
}

fn chart_with_texts(texts: &[(i64, &str)]) -> PlayableChart {
    let mut chart = chart();
    chart.text_events = texts
        .iter()
        .enumerate()
        .map(|(index, &(time, text))| bmz_chart::model::ChartTextEvent {
            tick: ChartTick(index as u64),
            time: TimeUs(time),
            text: text.into(),
        })
        .collect();
    chart
}

#[test]
fn chart_text_follows_chart_time_in_build_and_projection() {
    let session = session(chart_with_texts(&[
        (1_000_000, "Hello World"),
        (2_000_000, "Second message"),
        (3_000_000, ""),
    ]));
    let cache = PlayRenderSnapshotCache::from_chart(&session.chart);
    // READY and before the first event: empty.
    assert_eq!(&*base(&session, TimeUs(-500_000), &cache).chart_text, "");
    assert_eq!(&*base(&session, TimeUs(999_999), &cache).chart_text, "");
    assert_eq!(&*base(&session, TimeUs(1_000_000), &cache).chart_text, "Hello World");
    assert_eq!(&*base(&session, TimeUs(2_500_000), &cache).chart_text, "Second message");
    assert_eq!(&*base(&session, TimeUs(9_000_000), &cache).chart_text, "");

    let pool = PlayfieldProjection::pool(&session, &cache);
    let mut clock = ProjectionClock::default();
    let mut snapshot = base(&session, TimeUs(0), &cache);
    for (now, expected) in
        [(500_000, ""), (1_500_000, "Hello World"), (2_000_000, "Second message"), (3_000_000, "")]
    {
        pool[0].project(&mut snapshot, TimeUs(now), &mut clock);
        assert_eq!(&*snapshot.chart_text, expected, "{now}");
    }
    // The text is shared with the chart event, not copied per frame.
    pool[0].project(&mut snapshot, TimeUs(1_200_000), &mut ProjectionClock::default());
    assert!(Arc::ptr_eq(&snapshot.chart_text, &session.chart.text_events[0].text));
}

#[test]
fn chart_text_restores_the_state_at_seek_and_pause_positions() {
    let session = session(chart_with_texts(&[(1_000_000, "A"), (2_000_000, "B")]));
    let cache = PlayRenderSnapshotCache::from_chart(&session.chart);
    let pool = PlayfieldProjection::pool(&session, &cache);
    let mut snapshot = base(&session, TimeUs(0), &cache);
    // A seek starts a new projection clock. Seeking back never keeps "B".
    for (now, expected) in [(2_500_000, "B"), (1_500_000, "A"), (500_000, ""), (2_000_000, "B")] {
        pool[0].project(&mut snapshot, TimeUs(now), &mut ProjectionClock::default());
        assert_eq!(&*snapshot.chart_text, expected, "{now}");
    }
    // While paused the clock repeats the same time and the text does not move.
    let mut clock = ProjectionClock::default();
    for _ in 0..3 {
        pool[0].project(&mut snapshot, TimeUs(1_999_999), &mut clock);
        assert_eq!(&*snapshot.chart_text, "A");
    }
}

#[test]
fn chart_text_event_timer_restarts_on_every_event_and_follows_seek() {
    let session = session(chart_with_texts(&[
        (1_000_000, "Same"),
        (2_000_000, "Same"),
        (3_000_000, ""),
        (3_000_000, "Last"),
    ]));
    let cache = PlayRenderSnapshotCache::from_chart(&session.chart);
    let at = |now: i64| {
        let snapshot = base(&session, TimeUs(now), &cache);
        (snapshot.chart_text.to_string(), snapshot.chart_text_event_elapsed_ms)
    };
    // READY and before the first event the timer is OFF.
    assert_eq!(at(-1_000_000), (String::new(), None));
    assert_eq!(at(999_999), (String::new(), None));
    assert_eq!(at(1_000_000), ("Same".to_string(), Some(0)));
    assert_eq!(at(1_999_000), ("Same".to_string(), Some(999)));
    // Re-specifying the same text is an event: the timer restarts.
    assert_eq!(at(2_000_000), ("Same".to_string(), Some(0)));
    assert_eq!(at(2_400_000), ("Same".to_string(), Some(400)));
    // Simultaneous events reset once and show the later one.
    assert_eq!(at(3_250_000), ("Last".to_string(), Some(250)));
    // The text never expires by itself.
    assert_eq!(at(600_000_000), ("Last".to_string(), Some(597_000)));

    let pool = PlayfieldProjection::pool(&session, &cache);
    let mut snapshot = base(&session, TimeUs(0), &cache);
    let mut clock = ProjectionClock::default();
    pool[0].project(&mut snapshot, TimeUs(2_500_000), &mut clock);
    assert_eq!(snapshot.chart_text_event_elapsed_ms, Some(500));
    // PAUSE repeats the same audio time; the timer does not advance.
    pool[0].project(&mut snapshot, TimeUs(2_500_000), &mut clock);
    assert_eq!(snapshot.chart_text_event_elapsed_ms, Some(500));
    // Seeking backwards restores the earlier event instead of carrying the later one.
    pool[0].project(&mut snapshot, TimeUs(1_500_000), &mut ProjectionClock::default());
    assert_eq!(snapshot.chart_text_event_elapsed_ms, Some(500));
    assert_eq!(&*snapshot.chart_text, "Same");
    pool[0].project(&mut snapshot, TimeUs(500_000), &mut ProjectionClock::default());
    assert_eq!(
        (snapshot.chart_text.is_empty(), snapshot.chart_text_event_elapsed_ms),
        (true, None)
    );
}

#[test]
fn chart_text_state_resets_when_the_chart_changes() {
    let first = session(chart_with_texts(&[(1_000_000, "Stage 1")]));
    let second = session(chart_with_texts(&[(4_000_000, "Stage 2")]));
    let first_cache = PlayRenderSnapshotCache::from_chart(&first.chart);
    let second_cache = PlayRenderSnapshotCache::from_chart(&second.chart);
    let first_snapshot = base(&first, TimeUs(3_000_000), &first_cache);
    assert_eq!(&*first_snapshot.chart_text, "Stage 1");
    // The next course stage starts from its own chart, with no state from the previous one.
    let next = base(&second, TimeUs(3_000_000), &second_cache);
    assert_eq!((next.chart_text.is_empty(), next.chart_text_event_elapsed_ms), (true, None));
    let pool = PlayfieldProjection::pool(&second, &second_cache);
    let mut snapshot = first_snapshot;
    pool[0].project(&mut snapshot, TimeUs(3_000_000), &mut ProjectionClock::default());
    assert_eq!(
        (snapshot.chart_text.is_empty(), snapshot.chart_text_event_elapsed_ms),
        (true, None)
    );
}

fn miss_session(miss_text: Option<&str>, duration_us: i64) -> GameSession {
    let mut chart = chart_with_texts(&[(1_000_000, "Normal"), (2_000_000, "Next")]);
    chart.metadata.miss_text = miss_text.map(Into::into);
    let mut session = session(chart);
    session.poor_bga_duration_us = duration_us;
    session
}

fn miss_state(snapshot: &RenderSnapshot) -> (String, Option<i32>, String, Option<i32>) {
    (
        snapshot.chart_text.to_string(),
        snapshot.chart_miss_text_elapsed_ms,
        snapshot.chart_miss_text.to_string(),
        snapshot.chart_text_event_elapsed_ms,
    )
}

#[test]
fn text00_replaces_the_displayed_text_only_during_the_miss_window() {
    let mut session = miss_session(Some("MISS!!"), 500_000);
    let cache = PlayRenderSnapshotCache::from_chart(&session.chart);
    let at = |session: &GameSession, now: i64| miss_state(&base(session, TimeUs(now), &cache));
    let text = |text: &str| text.to_string();
    // No miss yet: the definition is visible through 20103 only.
    assert_eq!(at(&session, 1_500_000), (text("Normal"), None, text("MISS!!"), Some(500)));

    session.last_miss_judgement_time = Some(TimeUs(1_800_000));
    assert_eq!(at(&session, 1_800_000), (text("MISS!!"), Some(0), text("MISS!!"), Some(800)));
    // Channel #99 keeps advancing under the miss message and timer 20102 is not reset.
    assert_eq!(at(&session, 2_100_000), (text("MISS!!"), Some(300), text("MISS!!"), Some(100)));
    // After the window the current channel #99 text returns.
    assert_eq!(at(&session, 2_300_000), (text("Next"), None, text("MISS!!"), Some(300)));

    // A consecutive miss restarts the window.
    session.last_miss_judgement_time = Some(TimeUs(2_200_000));
    assert_eq!(at(&session, 2_300_000), (text("MISS!!"), Some(100), text("MISS!!"), Some(300)));
    assert_eq!(at(&session, 2_699_999), (text("MISS!!"), Some(499), text("MISS!!"), Some(699)));
    assert_eq!(at(&session, 2_700_000), (text("Next"), None, text("MISS!!"), Some(700)));

    // Projection uses the same window; PAUSE repeats the time and keeps the state.
    let cache = PlayRenderSnapshotCache::from_chart(&session.chart);
    let pool = PlayfieldProjection::pool(&session, &cache);
    let mut snapshot = base(&session, TimeUs(0), &cache);
    let mut clock = ProjectionClock::default();
    for _ in 0..2 {
        pool[0].project(&mut snapshot, TimeUs(2_450_000), &mut clock);
        assert_eq!(miss_state(&snapshot), (text("MISS!!"), Some(250), text("MISS!!"), Some(450)));
    }
    pool[0].project(&mut snapshot, TimeUs(3_000_000), &mut clock);
    assert_eq!(miss_state(&snapshot), (text("Next"), None, text("MISS!!"), Some(1_000)));
}

#[test]
fn text00_hides_on_a_later_good_only_when_the_misslayer_does() {
    for hide_on_good in [false, true] {
        let mut session = miss_session(Some("MISS!!"), 500_000);
        session.hide_misslayer_on_good = hide_on_good;
        session.last_miss_judgement_time = Some(TimeUs(1_200_000));
        let cache = PlayRenderSnapshotCache::from_chart(&session.chart);
        let shown = |session: &GameSession, now: i64| {
            base(session, TimeUs(now), &cache).chart_miss_text_elapsed_ms.is_some()
        };
        assert!(shown(&session, 1_300_000), "hide_on_good={hide_on_good}");

        // A GOOD after the miss hides it from that time, like the misslayer BGA.
        session.miss_hidden_by_good_time = Some(TimeUs(1_400_000));
        assert!(shown(&session, 1_399_999), "hide_on_good={hide_on_good}");
        assert_eq!(shown(&session, 1_400_000), !hide_on_good);
        let text = base(&session, TimeUs(1_450_000), &cache).chart_text.to_string();
        assert_eq!(text, if hide_on_good { "Normal" } else { "MISS!!" });

        // The next miss shows it again.
        session.last_miss_judgement_time = Some(TimeUs(1_500_000));
        session.miss_hidden_by_good_time = None;
        assert!(shown(&session, 1_500_000), "hide_on_good={hide_on_good}");
    }
}

#[test]
fn text00_hiding_follows_the_order_of_same_time_judgements() {
    let event = |judge| JudgementEvent {
        note_id: Some(NoteId(1)),
        lane: Lane::Key1,
        judge,
        side: TimingSide::Slow,
        delta: TimeUs(0),
        time: TimeUs(1_500_000),
        affects_score: true,
        advances_score: true,
    };
    // LR2oraja / DX multi-BAD: one input emits BAD then GOOD at the same time,
    // which hides the miss message; GOOD then BAD keeps it.
    for (order, hidden) in [([Judge::Bad, Judge::Good], true), ([Judge::Good, Judge::Bad], false)] {
        let mut session = miss_session(Some("MISS!!"), 500_000);
        session.hide_misslayer_on_good = true;
        bmz_gameplay::session::update_recent_judgements(
            &mut session,
            &order.map(event),
            TimeUs(1_500_000),
        );
        let cache = PlayRenderSnapshotCache::from_chart(&session.chart);
        let elapsed = base(&session, TimeUs(1_600_000), &cache).chart_miss_text_elapsed_ms;
        assert_eq!(elapsed, (!hidden).then_some(100), "{order:?}");
    }
}

#[test]
fn undefined_text00_or_zero_duration_never_changes_the_text() {
    for (miss_text, duration) in [(None, 500_000), (Some("MISS"), 0)] {
        let mut session = miss_session(miss_text, duration);
        session.last_miss_judgement_time = Some(TimeUs(1_500_000));
        let cache = PlayRenderSnapshotCache::from_chart(&session.chart);
        let state = miss_state(&base(&session, TimeUs(1_600_000), &cache));
        assert_eq!(
            state,
            ("Normal".to_string(), None, miss_text.unwrap_or_default().to_string(), Some(600)),
            "{miss_text:?} {duration}"
        );
    }
}

#[test]
fn miss_before_the_first_event_returns_to_empty_text() {
    let mut session = miss_session(Some("MISS"), 200_000);
    session.last_miss_judgement_time = Some(TimeUs(100_000));
    let cache = PlayRenderSnapshotCache::from_chart(&session.chart);
    let during = base(&session, TimeUs(150_000), &cache);
    assert_eq!((&*during.chart_text, during.chart_miss_text_elapsed_ms), ("MISS", Some(50)));
    assert_eq!(during.chart_text_event_elapsed_ms, None);
    let after = base(&session, TimeUs(300_000), &cache);
    assert_eq!((&*after.chart_text, after.chart_miss_text_elapsed_ms), ("", None));
}
