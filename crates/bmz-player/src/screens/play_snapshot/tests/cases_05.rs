use super::*;

#[test]
fn timing_judge_window_tracks_runtime_rules_and_playback_speed() {
    use bmz_chart::model::{JudgeRankEvent, JudgeRankKind, JudgeRankSpec};
    use bmz_gameplay::replay::ReplayPlayer;
    use bmz_gameplay::rule::RuleMode;
    use bmz_gameplay::session::sync_judge_windows;

    for (rule, mode, rank, kind, pgreat_us) in [
        (RuleMode::Dx, KeyMode::K7, 0, JudgeRankKind::BmsRank, 16_666),
        (RuleMode::Dx, KeyMode::K9, 0, JudgeRankKind::BmsRank, 25_000),
        (RuleMode::Lr2Oraja, KeyMode::K7, 4, JudgeRankKind::BmsRank, 18_000),
        (RuleMode::Beatoraja, KeyMode::K7, 125, JudgeRankKind::DefExRank, 18_600),
    ] {
        for replay in [false, true] {
            let mut profile = ProfileConfig::new_default("default", "Default", 1);
            profile.play.rule_mode = rule;
            let mut chart = chart();
            chart.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(mode);
            chart.metadata.judge_rank = Some(rank);
            chart.metadata.judge_rank_spec = Some(JudgeRankSpec { value: rank, kind });
            chart.judge_rank_events.push(JudgeRankEvent {
                tick: ChartTick(0),
                time: TimeUs(1_000_000),
                rank_percent: 25,
            });
            let mut session = build_game_session(
                Arc::new(chart),
                &profile,
                PlaySessionOptions {
                    replay_player: replay.then(ReplayPlayer::default),
                    ..Default::default()
                },
            );
            for rate in [50, 100, 200] {
                session.audio_clock.set_playback_rate_percent(rate).unwrap();
                // Imported EXRANK events remain ignored by all current compatible rules.
                for now in [TimeUs(0), TimeUs(1_500_000)] {
                    sync_judge_windows(&mut session, now);
                    let snapshot = build_render_snapshot(&session, now, &[], None);
                    let actual = session.judge.core.window_set.note;
                    assert_eq!(snapshot.note_judge_window, Some(actual));
                    let scale = if replay { 100 } else { i64::from(rate) };
                    assert_eq!(actual.pgreat_us, pgreat_us * scale / 100, "{rule:?} {mode:?}");
                }
            }
        }
    }
}

#[test]
fn judge_area_uses_fast_good_edge_for_approaching_notes() {
    let profile = ProfileConfig::new_default("default", "Default", 1);
    let mut session = build_game_session(Arc::new(chart()), &profile, Default::default());
    session.assist.judge_area = true;
    let mut windows = session.judge.core.window_set;
    windows.note.fast_bands = Some([15_000, 45_000, 165_000]);
    windows.note.good_us = 210_000;
    windows.note.bad_fast_us = 165_000;
    session.judge.set_window_set(windows);
    let snapshot = build_render_snapshot(&session, TimeUs(0), &[], None);
    assert!(snapshot.judge_area_key_y[1] < snapshot.judge_area_key_y[2]);
    assert_eq!(snapshot.judge_area_key_y[2], snapshot.judge_area_key_y[3]);
}

#[test]
fn snapshot_auto_note_lanes_exclude_full_autoplay_and_display_only_opponent() {
    use bmz_gameplay::autoplay::AutoplayController;
    let profile = ProfileConfig::new_default("default", "Default", 1);
    let mut session =
        build_game_session(Arc::new(chart()), &profile, PlaySessionOptions::default());
    for full in [false, true] {
        session.autoplay = Some(if full {
            AutoplayController::default()
        } else {
            AutoplayController::for_lanes(&[Lane::Scratch, Lane::Key8])
        });
        session.display_only_lane_mask[Lane::Key8.index()] = true;
        let snapshot = build_render_snapshot(&session, TimeUs(0), &[], None);
        assert_eq!(snapshot.auto_note_lanes[Lane::Scratch.index()], !full);
        assert!(!snapshot.auto_note_lanes[Lane::Key8.index()]);
        assert!(!snapshot.auto_note_lanes[Lane::Key1.index()]);
    }
    // AUTO SCRATCH lanes are display-only even under full autoplay, but a
    // display-only opponent lane never counts as the player's auto lane.
    session.autoplay = Some(AutoplayController::default());
    session.auto_scratch_lanes[Lane::Scratch.index()] = true;
    session.auto_scratch_lanes[Lane::Key8.index()] = true;
    let snapshot = build_render_snapshot(&session, TimeUs(0), &[], None);
    assert!(snapshot.auto_note_lanes[Lane::Scratch.index()]);
    assert!(!snapshot.auto_note_lanes[Lane::Key8.index()]);
}

#[test]
fn prepared_chart_populates_play_skin_data_without_marking_media_ready() {
    use bmz_chart::model::{TimingEvent, TimingEventKind};

    let mut chart = chart();
    chart.metadata.title = "Prepared title".to_string();
    chart.metadata.subtitle = "Prepared subtitle".to_string();
    chart.metadata.artist = "Prepared artist".to_string();
    chart.metadata.has_bga = true;
    chart.metadata.judge_rank = Some(75);
    chart.metadata.bmson_total_percent = Some(100.0);
    chart.end_time = TimeUs(3_000_000);
    chart.timing_events.push(TimingEvent {
        tick: ChartTick(960),
        sub_tick: 0,
        time: TimeUs(250_000),
        kind: TimingEventKind::Stop { duration_us: 125_000 },
    });
    let cache = PlayRenderSnapshotCache::from_chart(&chart);
    let mut snapshot = bmz_render::snapshot::RenderSnapshot {
        resources_loaded: false,
        resource_load_progress: 0.25,
        hispeed: 2.0,
        ..Default::default()
    };

    apply_prepared_chart_to_render_snapshot(
        &mut snapshot,
        &chart,
        &cache,
        bmz_gameplay::rule::RuleMode::Lr2Oraja,
    );

    assert_eq!(snapshot.title, "Prepared title");
    assert_eq!(snapshot.subtitle, "Prepared subtitle");
    assert_eq!(snapshot.artist, "Prepared artist");
    assert_eq!(snapshot.duration, TimeUs(3_000_000));
    assert_eq!(snapshot.total_notes, 1);
    assert_eq!(snapshot.chart_total_gauge, 160.16);
    assert_eq!(snapshot.now_bpm, 120.0);
    assert_eq!(snapshot.min_bpm, 120.0);
    assert_eq!(snapshot.max_bpm, 120.0);
    assert!(snapshot.has_bga);
    assert_eq!(snapshot.has_long_notes, Some(false));
    assert!(snapshot.has_bpm_stop);
    assert!(!snapshot.judge_graph_density.is_empty());
    assert!(!snapshot.bpm_graph_segments.is_empty());
    assert!(!snapshot.resources_loaded);
    assert_eq!(snapshot.resource_load_progress, 0.25);
}

#[test]
fn prepared_chart_keeps_arrangement_details_only_for_the_same_modes() {
    use bmz_core::key_mode::{KeyTransformation, PlayKeyModes, SourceKeyMode};
    use bmz_render::snapshot::{RenderSnapshot, SkinKeyState, SkinPlayKeys};

    let nine = PlayKeyModes::try_new(
        SourceKeyMode::new(KeyMode::K7),
        KeyTransformation::SevenToNine { keep_seven_key_rules: true },
    )
    .unwrap();
    for keys in [
        SkinPlayKeys { flip: true, ..SkinPlayKeys::new(PlayKeyModes::from_import(KeyMode::K14)) },
        SkinPlayKeys { seven_to_nine_pattern: 3, seven_to_nine_type: 2, ..SkinPlayKeys::new(nine) },
    ] {
        let mut chart = chart();
        let mut snapshot = RenderSnapshot::default();
        let apply = |snapshot: &mut RenderSnapshot, chart: &PlayableChart| {
            apply_prepared_chart_to_render_snapshot(
                snapshot,
                chart,
                &PlayRenderSnapshotCache::from_chart(chart),
                bmz_gameplay::rule::RuleMode::Beatoraja,
            );
        };
        chart.metadata.key_modes = keys.modes;
        for initial in [SkinKeyState::Planned(keys), SkinKeyState::Resolved(keys)] {
            snapshot.skin_attempt.keys = initial;
            apply(&mut snapshot, &chart);
            assert_eq!(snapshot.skin_attempt.keys, SkinKeyState::Resolved(keys));
        }
        chart.metadata.key_modes = PlayKeyModes::from_import(KeyMode::K7);
        apply(&mut snapshot, &chart);
        assert_eq!(
            snapshot.skin_attempt.keys,
            SkinKeyState::Resolved(SkinPlayKeys::new(chart.metadata.key_modes))
        );
    }
}

#[test]
fn prepared_battle_chart_keeps_7k_as_the_skin_key_mode() {
    let mut chart = chart();
    crate::screens::play_session::expand_opponent_for_test(&mut chart);
    let cache = PlayRenderSnapshotCache::from_chart(&chart);
    let mut snapshot = bmz_render::snapshot::RenderSnapshot::default();

    apply_prepared_chart_to_render_snapshot(
        &mut snapshot,
        &chart,
        &cache,
        bmz_gameplay::rule::RuleMode::Beatoraja,
    );

    assert_eq!(snapshot.layout_key_mode().raw(), KeyMode::K14);
    assert_eq!(snapshot.skin_attempt.keys.effective_key_mode(), Some(KeyMode::K7));
    assert_eq!(snapshot.total_notes, 1);
}

#[test]
fn prepared_keyboard_battle_keeps_24k_as_the_skin_key_mode() {
    let mut chart = chart();
    chart.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K24);
    crate::screens::play_session::expand_opponent_for_test(&mut chart);
    let cache = PlayRenderSnapshotCache::from_chart(&chart);
    let mut snapshot = bmz_render::snapshot::RenderSnapshot::default();
    apply_prepared_chart_to_render_snapshot(
        &mut snapshot,
        &chart,
        &cache,
        bmz_gameplay::rule::RuleMode::Beatoraja,
    );
    assert_eq!(snapshot.layout_key_mode().raw(), KeyMode::K48);
    assert_eq!(snapshot.skin_attempt.keys.effective_key_mode(), Some(KeyMode::K24));
}

#[test]
fn refresh_play_skin_visuals_with_input_elapsed_tracks_short_pre_ready_keybeam() {
    let profile = ProfileConfig::new_default("default", "Default", 1);
    let mut session =
        build_game_session(Arc::new(chart()), &profile, PlaySessionOptions::default());
    session.lane_keyon_started_at[Lane::Key1.index()] = Some(TimeUs(100_000));
    let mut snapshot = build_render_snapshot(&session, TimeUs(-100_000), &[], None);

    refresh_play_skin_visuals_with_input_elapsed(&mut snapshot, &session, TimeUs(150_000));

    assert_eq!(snapshot.keyon_ms[Lane::Key1.index()], Some(50));
}

#[test]
fn refresh_play_skin_visuals_hides_stale_pre_ready_keybeam_after_chart_start() {
    let profile = ProfileConfig::new_default("default", "Default", 1);
    let mut session =
        build_game_session(Arc::new(chart()), &profile, PlaySessionOptions::default());
    session.lane_keyon_started_at[Lane::Key1.index()] = Some(TimeUs(3_500_000));
    session.lane_keyoff_started_at[Lane::Key2.index()] = Some(TimeUs(3_550_000));
    let mut snapshot = build_render_snapshot(&session, TimeUs(0), &[], None);
    snapshot.play_elapsed_time = TimeUs(4_000_000);

    refresh_play_skin_visuals(&mut snapshot, &session);

    assert_eq!(snapshot.keyon_ms[Lane::Key1.index()], None);
    assert_eq!(snapshot.keyoff_ms[Lane::Key2.index()], None);
}

#[test]
fn refresh_play_skin_visuals_keeps_playstart_keybeam_after_chart_start() {
    let profile = ProfileConfig::new_default("default", "Default", 1);
    let mut session =
        build_game_session(Arc::new(chart()), &profile, PlaySessionOptions::default());
    session.lane_keyon_started_at[Lane::Key1.index()] = Some(TimeUs(-500_000));
    let mut snapshot = build_render_snapshot(&session, TimeUs(250_000), &[], None);
    snapshot.play_elapsed_time = TimeUs(4_000_000);

    refresh_play_skin_visuals(&mut snapshot, &session);

    assert_eq!(snapshot.keyon_ms[Lane::Key1.index()], Some(750));
}

#[test]
fn build_render_snapshot_selects_current_bga_frames() {
    use bmz_chart::model::{BgaArgbEvent, BgaAssetKind, BgaAssetRef, BgaEvent, BgaOpacityEvent};

    let profile = ProfileConfig::new_default("default", "Default", 1);
    let mut chart = chart();
    chart.metadata.has_bga = true;
    chart.bga_assets = vec![
        BgaAssetRef { id: BgaAssetId(0), path: "base-a.png".into(), kind: BgaAssetKind::Static },
        BgaAssetRef { id: BgaAssetId(1), path: "base-b.png".into(), kind: BgaAssetKind::Static },
        BgaAssetRef { id: BgaAssetId(2), path: "layer.png".into(), kind: BgaAssetKind::Static },
        BgaAssetRef { id: BgaAssetId(3), path: "poor.png".into(), kind: BgaAssetKind::Static },
    ];
    chart.bga_events = vec![
        BgaEvent {
            tick: ChartTick(0),
            time: TimeUs(0),
            asset: Some(BgaAssetId(0)),
            kind: BgaEventKind::Base,
        },
        BgaEvent {
            tick: ChartTick(0),
            time: TimeUs(500_000),
            asset: Some(BgaAssetId(1)),
            kind: BgaEventKind::Base,
        },
        BgaEvent {
            tick: ChartTick(0),
            time: TimeUs(250_000),
            asset: Some(BgaAssetId(2)),
            kind: BgaEventKind::Layer,
        },
        BgaEvent {
            tick: ChartTick(0),
            time: TimeUs(700_000),
            asset: None,
            kind: BgaEventKind::Layer,
        },
        BgaEvent {
            tick: ChartTick(0),
            time: TimeUs(300_000),
            asset: Some(BgaAssetId(3)),
            kind: BgaEventKind::Poor,
        },
    ];
    chart.bga_opacity_events = vec![BgaOpacityEvent {
        tick: ChartTick(0),
        time: TimeUs(200_000),
        layer: BgaEventKind::Layer,
        opacity: 128,
    }];
    chart.bga_argb_events = vec![BgaArgbEvent {
        tick: ChartTick(0),
        time: TimeUs(200_000),
        layer: BgaEventKind::Layer,
        alpha: 255,
        red: 255,
        green: 32,
        blue: 16,
    }];
    let mut session = build_game_session(Arc::new(chart), &profile, PlaySessionOptions::default());
    session.poor_bga_duration_us = 250_000;
    // レーン表示オフセットが BGA イベント選択へ漏れないことも同時に検証する。
    session.offsets.visual_offset_us = 500_000;
    let bga_frames = BgaFrameCatalog::from([
        (BgaAssetId(0), display_bga_frame(BgaAssetId(0), 256, 256)),
        (BgaAssetId(1), display_bga_frame(BgaAssetId(1), 640, 480)),
        (BgaAssetId(2), display_bga_frame(BgaAssetId(2), 1280, 720)),
        (BgaAssetId(3), display_bga_frame(BgaAssetId(3), 320, 240)),
    ]);
    let poor_judgements = [JudgementEvent {
        note_id: Some(NoteId(1)),
        lane: Lane::Key1,
        judge: Judge::Poor,
        side: TimingSide::Slow,
        delta: TimeUs(0),
        time: TimeUs(400_000),
        affects_score: true,
        advances_score: true,
    }];

    let early =
        build_render_snapshot_with_bga_frames(&session, TimeUs(100_000), &[], None, &bga_frames);
    let late =
        build_render_snapshot_with_bga_frames(&session, TimeUs(600_000), &[], None, &bga_frames);
    let poor_active = build_render_snapshot_with_bga_frames(
        &session,
        TimeUs(600_000),
        &poor_judgements,
        None,
        &bga_frames,
    );
    let poor_expired = build_render_snapshot_with_bga_frames(
        &session,
        TimeUs(651_000),
        &poor_judgements,
        None,
        &bga_frames,
    );
    let layer_cleared =
        build_render_snapshot_with_bga_frames(&session, TimeUs(800_000), &[], None, &bga_frames);

    assert_eq!(early.bga_base.unwrap().texture_id, bga_texture_id(BgaAssetId(0)));
    assert!(early.bga_layer.is_none());
    assert_eq!(late.bga_base.unwrap(), display_bga_frame(BgaAssetId(1), 640, 480));
    let late_layer = late.bga_layer.unwrap();
    assert_eq!(late_layer.texture_id, bga_texture_id(BgaAssetId(2)));
    assert!((late_layer.tint_r - 1.0).abs() < 0.01);
    assert!((late_layer.tint_g - 32.0 / 255.0).abs() < 0.01);
    assert!((late_layer.tint_b - 16.0 / 255.0).abs() < 0.01);
    assert!((late_layer.tint_a - 128.0 / 255.0).abs() < 0.01);
    assert_eq!(poor_active.bga_poor.unwrap(), display_bga_frame(BgaAssetId(3), 320, 240));
    assert!(poor_expired.bga_poor.is_none());
    assert_eq!(layer_cleared.bga_base.unwrap(), display_bga_frame(BgaAssetId(1), 640, 480));
    assert!(layer_cleared.bga_layer.is_none());
}

#[test]
fn build_render_snapshot_uses_zero_asset_for_initial_poor_before_later_event() {
    use bmz_chart::model::BgaEvent;

    let profile = ProfileConfig::new_default("default", "Default", 1);
    let mut chart = chart();
    chart.metadata.has_bga = true;
    chart.bga_events = vec![
        BgaEvent {
            tick: ChartTick(0),
            time: TimeUs(0),
            asset: Some(BgaAssetId(0)),
            kind: BgaEventKind::Poor,
        },
        BgaEvent {
            tick: ChartTick(960),
            time: TimeUs(1_000_000),
            asset: Some(BgaAssetId(1)),
            kind: BgaEventKind::Poor,
        },
    ];
    let mut session = build_game_session(Arc::new(chart), &profile, PlaySessionOptions::default());
    session.poor_bga_duration_us = 250_000;
    let bga_frames = BgaFrameCatalog::from([
        (BgaAssetId(0), display_bga_frame(BgaAssetId(0), 320, 240)),
        (BgaAssetId(1), display_bga_frame(BgaAssetId(1), 640, 480)),
    ]);
    let idle =
        build_render_snapshot_with_bga_frames(&session, TimeUs(500_000), &[], None, &bga_frames);
    assert!(idle.has_bga);
    assert!(idle.bga_base.is_none());
    assert!(idle.bga_poor.is_none());

    for (time, asset) in [(900_000, BgaAssetId(0)), (1_050_000, BgaAssetId(1))] {
        let judgements = [JudgementEvent {
            note_id: Some(NoteId(1)),
            lane: Lane::Key1,
            judge: Judge::Poor,
            side: TimingSide::Slow,
            delta: TimeUs(0),
            time: TimeUs(time),
            affects_score: true,
            advances_score: true,
        }];
        // The miss image is selected at judgement time, even across a later change.
        let active = build_render_snapshot_with_bga_frames(
            &session,
            TimeUs(1_100_000),
            &judgements,
            None,
            &bga_frames,
        );
        assert_eq!(active.bga_poor, bga_frames.get(&asset).copied());
        let expired = build_render_snapshot_with_bga_frames(
            &session,
            TimeUs(time + 250_000),
            &judgements,
            None,
            &bga_frames,
        );
        assert!(expired.bga_poor.is_none());
    }
}

#[test]
fn current_bpm_returns_initial_bpm_before_first_change() {
    let chart = chart_with_bpm_changes();
    // At time 0, before any BPM change
    assert_eq!(current_bpm(&chart, TimeUs(0)), 120.0);
}

#[test]
fn misslayer_good_clear_respects_event_order_offsets_and_raw_snapshot_fallback() {
    use bmz_gameplay::session::DisplayJudgementEvent;
    let mut source = chart();
    source.bga_events = vec![BgaEvent {
        tick: ChartTick(0),
        time: TimeUs(0),
        asset: Some(BgaAssetId(0)),
        kind: BgaEventKind::Poor,
    }];
    let profile = ProfileConfig::new_default("default", "Default", 0);
    let mut session = build_game_session(Arc::new(source), &profile, Default::default());
    let frames =
        BgaFrameCatalog::from([(BgaAssetId(0), display_bga_frame(BgaAssetId(0), 320, 240))]);
    let miss = JudgementEvent {
        note_id: Some(NoteId(1)),
        lane: Lane::Key1,
        judge: Judge::Poor,
        side: TimingSide::Slow,
        delta: TimeUs(0),
        time: TimeUs(100_000),
        affects_score: true,
        advances_score: true,
    };
    for judge in
        [Judge::PGreat, Judge::Great, Judge::Good, Judge::Bad, Judge::Poor, Judge::EmptyPoor]
    {
        for offset in [-200_000, 0, 200_000] {
            let hit = JudgementEvent { judge, time: TimeUs(200_000 + offset), ..miss.clone() };
            session.recent_judgements = vec![miss.clone(), hit.clone()];
            session.recent_display_judgements = vec![
                DisplayJudgementEvent {
                    judgement: miss.clone(),
                    display_time: miss.time,
                    combo: 0,
                },
                DisplayJudgementEvent { judgement: hit, display_time: TimeUs(200_000), combo: 1 },
            ];
            for enabled in [false, true] {
                session.hide_misslayer_on_good = enabled;
                let snapshot = build_render_snapshot_with_bga_frames(
                    &session,
                    TimeUs(200_000),
                    &session.recent_judgements,
                    None,
                    &frames,
                );
                let cleared =
                    enabled && matches!(judge, Judge::PGreat | Judge::Great | Judge::Good);
                assert_eq!(snapshot.bga_poor.is_none(), cleared, "{enabled}/{judge:?}/{offset}");
            }
        }
    }
    session.hide_misslayer_on_good = true;
    for judgements in [
        vec![miss.clone(), JudgementEvent { judge: Judge::Good, time: miss.time, ..miss.clone() }],
        vec![JudgementEvent { judge: Judge::Good, time: miss.time, ..miss.clone() }, miss.clone()],
    ] {
        let expected_clear = judgements.last().unwrap().judge == Judge::Good;
        let snapshot = build_render_snapshot_with_bga_frames(
            &session,
            TimeUs(200_000),
            &judgements,
            None,
            &frames,
        );
        assert_eq!(snapshot.bga_poor.is_none(), expected_clear);
    }
    session.poor_bga_duration_us = 0;
    assert!(
        build_render_snapshot_with_bga_frames(&session, TimeUs(200_000), &[miss], None, &frames)
            .bga_poor
            .is_none()
    );
}

#[test]
fn current_bpm_returns_changed_bpm_after_event() {
    let chart = chart_with_bpm_changes();
    // BPM changes to 180 at t=500_000 µs
    assert_eq!(current_bpm(&chart, TimeUs(500_000)), 180.0);
    // BPM changes to 90 at t=1_000_000 µs
    assert_eq!(current_bpm(&chart, TimeUs(1_000_000)), 90.0);
    // After last change
    assert_eq!(current_bpm(&chart, TimeUs(2_000_000)), 90.0);
}

#[test]
fn chart_min_bpm_returns_minimum_across_all_events() {
    let chart = chart_with_bpm_changes();
    // initial=120, events: 180, 90 → min=90
    assert_eq!(chart_min_bpm(&chart), 90.0);
}

#[test]
fn chart_max_bpm_returns_maximum_across_all_events() {
    let chart = chart_with_bpm_changes();
    // initial=120, events: 180, 90 → max=180
    assert_eq!(chart_max_bpm(&chart), 180.0);
}

#[test]
fn bpm_helpers_use_initial_bpm_when_no_timing_events() {
    let chart = chart(); // no timing_events
    assert_eq!(current_bpm(&chart, TimeUs(0)), 120.0);
    assert_eq!(chart_min_bpm(&chart), 120.0);
    assert_eq!(chart_max_bpm(&chart), 120.0);
}

#[test]
fn build_render_snapshot_emits_visible_long_note() {
    let profile = ProfileConfig::new_default("default", "Default", 1);
    let mut session = build_game_session(
        Arc::new(chart_with_long_note()),
        &profile,
        PlaySessionOptions::default(),
    );
    session.hispeed = 1.0;

    // render_now=0: start 500ms→0.25, end 1500ms→0.75 (lookahead 2s)
    let upcoming = build_render_snapshot(&session, TimeUs(0), &[], None);
    assert_eq!(upcoming.has_long_notes, Some(true));
    assert_eq!(upcoming.visible_long_notes.len(), 1);
    assert_eq!(upcoming.visible_long_notes[0].lane, Lane::Key1);
    assert_eq!(upcoming.visible_long_notes[0].head_y, 0.25);
    assert_eq!(upcoming.visible_long_notes[0].tail_y, 0.75);
}

#[test]
fn constant_long_note_body_grows_from_the_boundary_to_the_real_tail() {
    let profile = ProfileConfig::new_default("default", "Default", 1);
    let mut session = build_game_session(
        Arc::new(chart_with_long_note()),
        &profile,
        PlaySessionOptions::default(),
    );
    session.hispeed = 1.0;
    session.constant_enabled = true;
    session.target_green_number = 240; // 400 ms; the LN spans 500..1500 ms.
    session.constant_fade_ms = 200;
    assert!(build_render_snapshot(&session, TimeUs(0), &[], None).visible_long_notes.is_empty());
    for (now, head, tail, clipped) in [
        (300_000, 0.1, 0.2, true),
        (800_000, 0.0, 0.2, true),
        (1_100_000, 0.0, 0.2, false), // The limit now coincides with the real end.
        (1_250_000, 0.0, 0.125, false),
    ] {
        let frame = build_render_snapshot(&session, TimeUs(now), &[], None);
        let [long] = frame.visible_long_notes.as_slice() else { panic!("expected one LN") };
        assert_eq!((long.head_y, long.tail_y, long.alpha), (head, tail, 1.0));
        assert_eq!(long.tail_clipped, clipped, "now={now}");
    }
}

#[test]
fn constant_free_zone_body_uses_the_long_note_boundary() {
    let mut chart = chart_with_long_note();
    // Same span as the Key1 LN: 500..1500 ms.
    chart.metadata.free_zones.push(bmz_chart::model::FreeZone {
        note_id: NoteId(3),
        lane: Lane::Key2,
        start_tick: ChartTick(960),
        start_sub_tick: 0,
        end_tick: ChartTick(2880),
        end_sub_tick: 0,
        start_time: TimeUs(500_000),
        end_time: TimeUs(1_500_000),
        inner_notes: Vec::new(),
    });
    let profile = ProfileConfig::new_default("default", "Default", 1);
    let mut session = build_game_session(Arc::new(chart), &profile, PlaySessionOptions::default());
    session.hispeed = 1.0;
    session.constant_enabled = true;
    session.target_green_number = 240; // 400 ms with a 200 ms positive fade.
    session.constant_fade_ms = 200;
    for now in [0, 300_000, 800_000, 1_250_000] {
        let frame = build_render_snapshot(&session, TimeUs(now), &[], None);
        let longs: Vec<_> = frame
            .visible_long_notes
            .iter()
            .map(|body| (body.head_y, body.tail_y, body.alpha))
            .collect();
        let zones: Vec<_> = frame
            .visible_free_zones
            .iter()
            .map(|zone| (zone.head_y, zone.tail_y, zone.alpha))
            .collect();
        assert_eq!(zones.len(), usize::from(now > 0), "now={now}");
        assert_eq!(zones, longs, "now={now}");
    }
}

#[test]
fn build_render_snapshot_clamps_held_long_note_head_to_judge_line() {
    let profile = ProfileConfig::new_default("default", "Default", 1);
    let mut session = build_game_session(
        Arc::new(chart_with_long_note()),
        &profile,
        PlaySessionOptions::default(),
    );
    session.hispeed = 1.0;

    // render_now=1_000_000: 始端は判定ライン通過済み(負値→0.0)、終端は 0.25
    let held = build_render_snapshot(&session, TimeUs(1_000_000), &[], None);
    assert_eq!(held.visible_long_notes.len(), 1);
    assert_eq!(held.visible_long_notes[0].head_y, 0.0);
    assert_eq!(held.visible_long_notes[0].tail_y, 0.25);
    assert!(!held.visible_long_notes[0].tail_clipped);

    // 終端も通過したら非表示
    let passed = build_render_snapshot(&session, TimeUs(2_000_000), &[], None);
    assert!(passed.visible_long_notes.is_empty());
}

#[test]
fn cached_snapshot_remains_correct_after_time_rewind() {
    let profile = ProfileConfig::new_default("default", "Default", 1);
    let mut session = build_game_session(
        Arc::new(chart_with_long_note()),
        &profile,
        PlaySessionOptions::default(),
    );
    session.hispeed = 1.0;
    let cache = PlayRenderSnapshotCache::from_chart(&session.chart);
    let frames = BgaFrameCatalog::new();

    let later = build_render_snapshot_with_target_and_bga_frames_cached(
        &session,
        TimeUs(1_000_000),
        &[],
        None,
        None,
        None,
        &frames,
        &cache,
    );
    let earlier = build_render_snapshot_with_target_and_bga_frames_cached(
        &session,
        TimeUs(0),
        &[],
        None,
        None,
        None,
        &frames,
        &cache,
    );

    assert_eq!(later.visible_long_notes.len(), 1);
    assert_eq!(later.visible_long_notes[0].head_y, 0.0);
    assert_eq!(later.visible_long_notes[0].tail_y, 0.25);
    assert_eq!(earlier.visible_long_notes.len(), 1);
    assert_eq!(earlier.visible_long_notes[0].head_y, 0.25);
    assert_eq!(earlier.visible_long_notes[0].tail_y, 0.75);
}
