use super::*;

pub(super) mod visible;

use visible::populate_visible_playfield;

pub(crate) fn player_note_count(chart: &PlayableChart) -> u32 {
    if chart.metadata.key_modes.has_display_only_opponent() {
        bmz_gameplay::score::scored_note_count_excluding_lanes(
            chart,
            &crate::screens::play_session::second_player_lane_mask(chart.layout_key_mode()),
        )
    } else {
        scored_note_count(chart)
    }
}

/// WAV/BMP の完了を待たず、オプション適用済み譜面から確定できる Play skin 値を
/// placeholder snapshot へ反映する。
///
/// 入力で変化するレーン設定やリソース進捗は保持する。これにより PRELOAD 中でも
/// beatoraja と同様にノーツ分布、BPM graph、譜面メタデータを利用できる。
pub fn apply_prepared_chart_to_render_snapshot(
    snapshot: &mut RenderSnapshot,
    chart: &PlayableChart,
    cache: &PlayRenderSnapshotCache,
    rule_mode: bmz_gameplay::rule::RuleMode,
) {
    let modes = chart.metadata.key_modes;
    let total_notes = cache.player_note_count;
    snapshot.duration = chart.end_time;
    snapshot.skin_chart_length_ms = Some(cache.skin_chart.length_ms);
    snapshot.chart_md5 = Some(chart.identity.file_md5);
    snapshot.chart_sha256 = Some(chart.identity.file_sha256);
    snapshot.title.clone_from(&chart.metadata.title);
    snapshot.subtitle.clone_from(&chart.metadata.subtitle);
    snapshot.artist.clone_from(&chart.metadata.artist);
    snapshot.subartist.clone_from(&chart.metadata.subartist);
    snapshot.genre.clone_from(&chart.metadata.genre);
    snapshot.difficulty_name.clone_from(&chart.metadata.difficulty_name);
    snapshot.judge_rank = cache.skin_chart.judge_rank;
    snapshot.play_level.clone_from(&chart.metadata.play_level);
    snapshot.total_notes = total_notes;
    snapshot.chart_total_gauge =
        bmz_gameplay::gauge::gauge_total_for_play(&chart.metadata, total_notes, rule_mode) as f32;
    snapshot.now_bpm = cache.start_bpm;
    snapshot.main_bpm = chart.metadata.initial_bpm;
    snapshot.min_bpm = cache.min_bpm;
    snapshot.max_bpm = cache.max_bpm;
    snapshot.has_bga = chart.metadata.has_bga;
    snapshot.has_long_notes = Some(!chart.long_notes.is_empty());
    snapshot.has_bpm_stop = cache.has_bpm_stop;
    snapshot.skin_attempt.ln_mode_index =
        Some(crate::skin_extension::long_note_mode_index(chart.metadata.long_note_mode));
    snapshot.skin_attempt.has_bga = Some(chart.metadata.has_bga);
    snapshot.skin_attempt.has_random_sequence = Some(chart.metadata.has_bms_random);
    snapshot.skin_attempt.keys = snapshot.skin_attempt.keys.resolve_chart(modes);
    snapshot.fs_threshold_ms = rm_skin_fs_threshold_ms(snapshot.judge_rank, modes.input());
    snapshot.judge_graph_density = Arc::clone(&cache.judge_graph_density);
    snapshot.play_note_graphs.clone_from(&cache.play_note_graphs);
    snapshot.bpm_graph_segments = Arc::clone(&cache.bpm_graph_segments);

    snapshot.note_display_duration_ms = display_duration_ms_for_bpm_hispeed(
        snapshot.now_bpm as f32,
        snapshot.hispeed,
        snapshot.lane_cover,
        snapshot.lift,
        1.0,
    )
    .round()
    .clamp(0.0, i32::MAX as f32) as i32;
    update_adjusted_cover(snapshot);
}

pub(crate) fn update_adjusted_cover(snapshot: &mut RenderSnapshot) {
    snapshot.adjusted_cover_progress = compute_adjusted_cover_progress(
        snapshot.hidden_enabled,
        snapshot.lane_cover,
        snapshot.lift,
        snapshot.hsfix_index,
        snapshot.now_bpm,
        snapshot.max_bpm,
        snapshot.main_bpm,
    );
    snapshot.adjusted_rate = compute_adjusted_rate(
        snapshot.hidden_enabled,
        snapshot.lanecover_enabled,
        snapshot.hsfix_index,
        snapshot.now_bpm,
        snapshot.max_bpm,
        snapshot.main_bpm,
    );
    snapshot.adjusted_rate_adot = snapshot.adjusted_rate.map(|rate| (rate * 100.0).floor() as i32);
}

pub fn build_render_snapshot(
    session: &GameSession,
    chart_now: TimeUs,
    recent_judgements: &[JudgementEvent],
    best_ex_score: Option<u32>,
) -> RenderSnapshot {
    build_render_snapshot_with_bga_frames(
        session,
        chart_now,
        recent_judgements,
        best_ex_score,
        &BgaFrameCatalog::new(),
    )
}

pub fn build_render_snapshot_with_bga_frames(
    session: &GameSession,
    chart_now: TimeUs,
    recent_judgements: &[JudgementEvent],
    best_ex_score: Option<u32>,
    bga_frames: &BgaFrameCatalog,
) -> RenderSnapshot {
    build_render_snapshot_with_target_and_bga_frames(
        session,
        chart_now,
        recent_judgements,
        best_ex_score,
        None,
        None,
        bga_frames,
    )
}

pub fn build_render_snapshot_with_target_and_bga_frames(
    session: &GameSession,
    chart_now: TimeUs,
    recent_judgements: &[JudgementEvent],
    best_ex_score: Option<u32>,
    best_ghost: Option<&[u8]>,
    target_ex_score: Option<u32>,
    bga_frames: &BgaFrameCatalog,
) -> RenderSnapshot {
    let cache = PlayRenderSnapshotCache::from_chart(&session.chart);
    build_render_snapshot_with_target_and_bga_frames_cached(
        session,
        chart_now,
        recent_judgements,
        best_ex_score,
        best_ghost,
        target_ex_score,
        bga_frames,
        &cache,
    )
}

pub fn build_render_snapshot_with_target_and_bga_frames_cached(
    session: &GameSession,
    chart_now: TimeUs,
    recent_judgements: &[JudgementEvent],
    best_ex_score: Option<u32>,
    best_ghost: Option<&[u8]>,
    target_ex_score: Option<u32>,
    bga_frames: &BgaFrameCatalog,
    cache: &PlayRenderSnapshotCache,
) -> RenderSnapshot {
    let refreshed = cache.refreshed_for_branch(&session.chart);
    let cache = refreshed.as_ref().unwrap_or(cache);
    let mut snapshot = build_render_state_with_target_and_bga_frames_cached(
        session,
        chart_now,
        recent_judgements,
        best_ex_score,
        best_ghost,
        target_ex_score,
        bga_frames,
        cache,
    );
    populate_session_playfield(&mut snapshot, session, chart_now, cache);
    snapshot
}

/// READY may wait for E1 release. Reproject the chart and outlines together
/// so changes to hi-speed during that wait cannot separate them.
pub(crate) fn refresh_prepared_playfield(
    snapshot: &mut RenderSnapshot,
    session: &GameSession,
    cache: &PlayRenderSnapshotCache,
) {
    visible::clear_visible_playfield(snapshot);
    populate_session_playfield(snapshot, session, snapshot.time, cache);
}

fn populate_session_playfield(
    snapshot: &mut RenderSnapshot,
    session: &GameSession,
    chart_now: TimeUs,
    cache: &PlayRenderSnapshotCache,
) {
    populate_visible_playfield(
        snapshot,
        &super::projection::PlayfieldView::from(session),
        chart_now,
        cache,
        ScrollPosition::new(
            &session.chart,
            &session.timing_map,
            lane_render_time(session, chart_now),
            session.constant_enabled,
        ),
    );
    if let Some(other) = session.local_player() {
        let mut view = super::projection::PlayfieldView::from(other);
        view.opponent_layout = Some(session.key_modes().layout());
        let other_cache = PlayRenderSnapshotCache::from_chart(&other.chart);
        if let Some(opponent) = &mut snapshot.opponent {
            opponent.end_of_note_elapsed_ms =
                end_of_note_elapsed_ms(chart_now, other_cache.end_of_note_time);
        }
        populate_visible_playfield(
            snapshot,
            &view,
            chart_now,
            &other_cache,
            ScrollPosition::new(
                &other.chart,
                &other.timing_map,
                lane_render_time(other, chart_now),
                other.constant_enabled,
            ),
        );
    }
}

pub(crate) fn build_render_state_with_target_and_bga_frames_cached(
    session: &GameSession,
    chart_now: TimeUs,
    recent_judgements: &[JudgementEvent],
    best_ex_score: Option<u32>,
    best_ghost: Option<&[u8]>,
    target_ex_score: Option<u32>,
    bga_frames: &BgaFrameCatalog,
    cache: &PlayRenderSnapshotCache,
) -> RenderSnapshot {
    let refreshed = cache.refreshed_for_branch(&session.chart);
    let cache = refreshed.as_ref().unwrap_or(cache);
    // Practice overrides the live window but SongData retains the loaded chart.
    let judge_rank = if session.practice_source_hidden_notes.is_some() {
        cache.skin_chart.judge_rank
    } else {
        Some(bmz_gameplay::session::skin_judge_percent(
            &session.chart,
            session.replay_player.as_ref(),
            session.rule_mode,
        ))
    };
    let projected_best_ex_score =
        best_ghost.map(|ghost| ghost_ex_score_at_progress(ghost, session.score.past_notes));
    let lane_render_now = lane_render_time(session, chart_now);
    let play_elapsed_time = if chart_now.0 < 0 { TimeUs(0) } else { chart_now };
    let gauge_graph_time_ms = (chart_now.0.max(0) / 1_000).clamp(0, i32::MAX as i64) as i32;
    // beatoraja の LaneRenderer と同じく、現在 BPM と緑数字は表示オフセットを
    // 適用したレーン時刻から求める。判定演出や BGA の時計には適用しない。
    let now_bpm = session.timing_map.bpm_at_time(lane_render_now);
    let scroll_multiplier = ScrollPosition::new(
        &session.chart,
        &session.timing_map,
        lane_render_now,
        session.constant_enabled,
    )
    .multiplier(&cache.scroll_integral);
    let note_display_duration_ms = note_display_duration_ms(session, now_bpm, scroll_multiplier);
    let lane_cover = if session.lanecover_enabled && session.lane_cover_visible {
        crate::config::play::clamp_lane_cover_for_lift(session.lane_cover, session.lift)
    } else {
        0.0
    };
    let adjusted_cover_progress = compute_adjusted_cover_progress(
        session.hidden_enabled,
        lane_cover,
        session.lift,
        session.hsfix_index,
        now_bpm,
        cache.max_bpm,
        session.chart.metadata.initial_bpm,
    );
    let adjusted_rate = compute_adjusted_rate(
        session.hidden_enabled,
        session.lanecover_enabled,
        session.hsfix_index,
        now_bpm,
        cache.max_bpm,
        session.chart.metadata.initial_bpm,
    );
    let gauge_graph_points = session
        .gauge
        .gauges
        .iter()
        .map(|gauge| ResultGaugeGraphPoint {
            time_ms: gauge_graph_time_ms,
            value: gauge.value,
            max: gauge.definition.max,
            border: gauge.definition.border,
            gauge_type: gauge.definition.gauge_type as i32,
            course_section_start: false,
        })
        .collect();
    let opponent = session.opponent.display_state(session.scored_total_notes).map(|opponent| {
        OpponentRenderSnapshot {
            local: super::display::local_battle_snapshot(session, chart_now, None),
            full_combo_elapsed_ms: opponent.full_combo_elapsed_ms(chart_now),
            // The full snapshot and the projected view each have a second
            // chart cache. The common state has only the 1P chart here.
            end_of_note_elapsed_ms: if session.local_player().is_some() {
                None
            } else {
                end_of_note_elapsed_ms(chart_now, cache.end_of_note_time)
            },
            gauge_increase_elapsed_ms: optional_skin_timer_elapsed_ms(
                chart_now,
                opponent.gauge_increase_started_at,
            ),
            gauge_max_elapsed_ms: optional_skin_timer_elapsed_ms(
                chart_now,
                opponent.gauge_max_started_at,
            ),
            ..opponent_render_snapshot(&opponent)
        }
    });
    let ghost = session.opponent.independent.as_ref().and_then(|o| o.ghost.as_ref());
    let battle_ghost_lanes =
        if ghost.is_some() { session.display_only_lane_mask } else { [false; LANE_COUNT] };
    let mut snapshot = RenderSnapshot {
        audio_spectrum: [0.0; 32],
        stagefile_override: None,
        screen_size: [0, 0],
        time: chart_now,
        player_name: String::new(),
        current_fps: 0,
        play_elapsed_time,
        operating_time_ms: 0,
        skin_input: Default::default(),
        skin_attempt: bmz_render::snapshot::SkinAttemptState {
            keys: bmz_render::snapshot::SkinKeyState::Resolved(
                bmz_render::snapshot::SkinPlayKeys::new(session.key_modes()),
            ),
            hsfix_index: usize::try_from(session.hsfix_index).ok(),
            gauge_auto_shift_index: Some(crate::skin_extension::gauge_auto_shift_index(
                session.gauge.auto_shift_mode,
            )),
            bottom_shiftable_gauge_index: Some(
                crate::skin_extension::bottom_shiftable_gauge_index(
                    session.gauge.bottom_shiftable_gauge,
                ),
            ),
            judge_algorithm_index: Some(crate::skin_extension::judge_algorithm_index(
                session.judge.core.algorithm,
            )),
            ln_mode_index: Some(crate::skin_extension::long_note_mode_index(
                session.chart.metadata.long_note_mode,
            )),
            has_bga: Some(session.chart.metadata.has_bga),
            has_random_sequence: Some(session.chart.metadata.has_bms_random),
            ..Default::default()
        },
        ready_elapsed_time: None,
        seamless_play_entry: false,
        rhythm_timer_elapsed_ms: rhythm_timer_elapsed_ms(
            &session.timing_map,
            &session.chart.bar_lines,
            chart_now,
        ),
        quarter_note_elapsed_ms: quarter_note_elapsed_ms(
            &session.timing_map,
            &session.chart.bar_lines,
            chart_now,
        ),
        // session が構築できている時点で WAV 等のロードは完了している。
        resources_loaded: true,
        resource_load_progress: 1.0,
        duration: session.chart.end_time,
        skin_chart_length_ms: Some(cache.skin_chart.length_ms),
        chart_md5: Some(session.chart.identity.file_md5),
        chart_sha256: Some(session.chart.identity.file_sha256),
        title: session.chart.metadata.title.clone(),
        subtitle: session.chart.metadata.subtitle.clone(),
        artist: session.chart.metadata.artist.clone(),
        subartist: session.chart.metadata.subartist.clone(),
        genre: session.chart.metadata.genre.clone(),
        difficulty_name: session.chart.metadata.difficulty_name.clone(),
        judge_rank,
        note_judge_window: Some(session.judge.core.window_set.note),
        play_level: session.chart.metadata.play_level.clone(),
        arrange: "NORMAL".to_string(),
        arrange_2p: "NORMAL".to_string(),
        lane_shuffle_pattern: Vec::new(),
        target: String::new(),
        effective_target_name: None,
        combo: session.display_combo(),
        max_combo: session.display_max_combo(),
        ex_score: session.score.ex_score(),
        total_notes: session.scored_total_notes,
        chart_total_gauge: bmz_gameplay::gauge::gauge_total_for_play(
            &session.chart.metadata,
            session.scored_total_notes,
            session.rule_mode,
        ) as f32,
        past_notes: session.score.past_notes,
        judge_counts: display_judge_counts(session),
        fast_slow_counts: display_fast_slow_counts(&session.score),
        gauge: session.gauge.current().value,
        gauge_type: session.gauge.current().definition.gauge_type as i32,
        gauge_graph_points,
        gauge_auto_shift: session.gauge.auto_shift,
        gauge_max: session.gauge.current().definition.max,
        gauge_border: session.gauge.current().definition.border,
        opponent,
        hispeed: session.hispeed,
        hispeed_display: Some(display_hispeed_for_session(session)),
        hispeed_mode_index: hispeed_mode_index(session.hispeed_mode),
        base_hispeed_index: base_hispeed_index(session.base_hispeed_mode),
        normal_hispeed_level: session.normal_hispeed_level,
        hispeed_config_index: hispeed_config_index(
            session.base_hispeed_mode,
            session.floating_policy,
            session.lr2_hispeed,
        ),
        target_green_number: session.target_green_number,
        lift: session.lift,
        lane_cover,
        lane_cover_changing: session.lane_cover_changing,
        lanecover_enabled: session.lanecover_enabled,
        lift_enabled: session.lift_enabled,
        hidden_enabled: session.hidden_enabled,
        hispeed_auto_adjust: session.hispeed_auto_adjust,
        note_display_duration_ms,
        hidden_cover: session.hidden_cover,
        skin_offsets: skin_offsets_from_session(session, chart_now, play_elapsed_time),
        scratch_motion: Some((play_elapsed_time, session.display_scratch_motion())),
        analog_rotation: Default::default(),
        now_bpm,
        min_bpm: cache.min_bpm,
        playback_rate_percent: Some(session.audio_clock.playback_rate_percent()),
        max_bpm: cache.max_bpm,
        has_bga: session.chart.metadata.has_bga,
        has_long_notes: Some(!session.chart.long_notes.is_empty()),
        has_bpm_stop: cache.has_bpm_stop,
        bpm_change_preview: bpm_change_preview(
            &cache.bpm_changes,
            lane_render_now,
            session.audio_clock.playback_rate_percent(),
        ),
        bga_enabled: session.bga_enabled,
        bga_base: session
            .bga_enabled
            .then(|| current_bga_frame(cache, chart_now, BgaEventKind::Base, bga_frames))
            .flatten(),
        bga_layer: session
            .bga_enabled
            .then(|| {
                current_keybound_bga_frame(
                    session,
                    cache,
                    chart_now,
                    bga_frames,
                    &battle_ghost_lanes,
                )
                .or_else(|| current_bga_frame(cache, chart_now, BgaEventKind::Layer, bga_frames))
            })
            .flatten(),
        bga_layer2: session
            .bga_enabled
            .then(|| current_bga_frame(cache, chart_now, BgaEventKind::Layer2, bga_frames))
            .flatten(),
        bga_poor: session
            .bga_enabled
            .then(|| {
                current_poor_bga_frame(
                    session,
                    cache,
                    chart_now,
                    recent_judgements,
                    bga_frames,
                    &battle_ghost_lanes,
                )
            })
            .flatten(),
        bga_stretch: session.bga_stretch,
        best_ex_score,
        projected_best_ex_score,
        target_ex_score,
        judge_timing_offset_ms: judge_timing_offset_ms(session),
        judge_timing_auto_adjust: session.input_offset_auto_adjust_enabled,
        main_bpm: session.chart.metadata.initial_bpm,
        hsfix_index: session.hsfix_index,
        fs_threshold_ms: rm_skin_fs_threshold_ms(judge_rank, session.key_modes().input()),
        adjusted_cover_progress,
        adjusted_rate,
        adjusted_rate_adot: adjusted_rate.map(|rate| (rate * 100.0).floor() as i32),
        judge_graph_density: Arc::clone(&cache.judge_graph_density),
        bpm_graph_segments: Arc::clone(&cache.bpm_graph_segments),
        play_note_graphs: cache.play_note_graphs.clone(),
        autoplay: session.autoplay.as_ref().is_some_and(|autoplay| autoplay.is_full()),
        battle_ghost_lanes: battle_ghost_lanes.into(),
        battle_ghost_misses: ghost.and_then(|ghost| ghost.display_misses.clone()),
        // AUTO SCRATCH lanes stay display-only under full autoplay as well.
        auto_note_lanes: session
            .chart
            .layout_key_mode()
            .map_active_lanes(|index| {
                !session.display_only_lane_mask[index]
                    && (session.auto_scratch_lanes[index]
                        || session.autoplay.as_ref().is_some_and(|autoplay| {
                            !autoplay.is_full() && autoplay.is_lane_enabled(Lane::ALL[index])
                        }))
            })
            .into(),
        replay_playback: session.replay_player.is_some() && session.replay_lane_mask.is_none(),
        rule_mode_index: crate::skin_extension::rule_mode_index(session.rule_mode),
        ln_score_policy_index: None,
        practice_mode: false,
        practice_preview: false,
        assist_flags: crate::assist::mask_flags(session.assist.configured_mask),
        assist_extra_note_depth: session.assist.extra_note_depth,
        assist_mine_mode: session.assist.mine_mode,
        assist_scroll_mode: session.assist.scroll_mode,
        assist_long_note_mode: session.assist.long_note_mode,
        guide_se_enabled: session.guide_se_enabled,
        constant_enabled: session.constant_enabled,
        constant_fade_ms: session.constant_fade_ms,
        judge_area: session.assist.judge_area,
        mark_processed_note: session.assist.mark_note,
        bpm_guide: session.assist.bpm_guide,
        judge_area_key_y: [0.0; 5],
        judge_area_scratch_y: [0.0; 5],
        score_save_enabled: session.local_player().is_none()
            && !(session.autoplay.as_ref().is_some_and(|autoplay| autoplay.is_full())
                || session.replay_player.is_some() && session.replay_lane_mask.is_none())
            && session.result_assist().score_update_enabled(),
        course_stage: None,
        course_titles: Default::default(),
        table_text_primary: String::new(),
        table_text_secondary: String::new(),
        table_text_fallback: String::new(),
        difficulty_tables: Default::default(),
        visible_notes: Default::default(),
        visible_mines: Default::default(),
        visible_potions: Default::default(),
        visible_free_zones: Vec::new(),
        recent_inputs: session
            .recent_inputs
            .iter()
            .map(|input| DisplayInput { lane: input.lane, time: input.time })
            .collect(),
        recent_judgements: if recent_judgements != session.recent_judgements {
            // Snapshot 単体テストなど、session を経由せず判定列を渡す呼び出しの
            // 互換経路。通常プレイでは下の判定時点コンボを使う。
            recent_judgements
                .iter()
                .map(|event| {
                    let combo = if session.display_only_lane_mask[event.lane.index()] {
                        session.opponent.score.as_ref().map_or(0, |score| score.combo)
                    } else {
                        session.display_combo()
                    };
                    display_judgement(
                        event,
                        combo,
                        event.time,
                        battle_ghost_lanes[event.lane.index()],
                    )
                })
                .collect()
        } else {
            session
                .recent_display_judgements
                .iter()
                // 表示履歴は補正前の時刻で期限切れになるため、採点履歴とは件数が異なる。
                .map(|event| {
                    display_judgement(
                        &event.judgement,
                        event.combo,
                        event.display_time,
                        battle_ghost_lanes[event.judgement.lane.index()],
                    )
                })
                .collect()
        },
        fast_slow_threshold_enabled: false,
        skin_events: Vec::new(),
        key_press_totals: None,
        hit_error_ring: bmz_render::snapshot::HitErrorRingSnapshot {
            values: session.hit_error_ring.values,
            times_ms: session.hit_error_ring.times_ms,
            details: session.hit_error_ring.details,
            sequence: session.hit_error_ring.sequence,
            index: session.hit_error_ring.index,
        },
        full_combo_elapsed_ms: session.full_combo_started_at.and_then(|started_at| {
            (chart_now.0 >= started_at.0)
                .then_some(((chart_now.0 - started_at.0) / 1_000).clamp(0, i32::MAX as i64) as i32)
        }),
        end_of_note_elapsed_ms: end_of_note_elapsed_ms(chart_now, cache.end_of_note_time),
        fadeout_elapsed_ms: None,
        failed_elapsed_ms: None,
        music_end_elapsed_ms: None,
        result_settled_elapsed_ms: result_settled_elapsed_ms(
            chart_now,
            session.settled_timer(),
            session.audio_clock.playback_rate_percent(),
        ),
        gauge_increase_elapsed_ms: optional_skin_timer_elapsed_ms(
            chart_now,
            session.gauge_increase_started_at,
        ),
        gauge_max_elapsed_ms: optional_skin_timer_elapsed_ms(
            chart_now,
            session.gauge_max_started_at,
        ),
        bar_lines: Vec::new(),
        bpm_lines: Vec::new(),
        stop_lines: Vec::new(),
        time_lines: Vec::new(),
        visible_long_notes: Vec::new(),
        keyon_ms: lane_keyon_ms(session, chart_now, play_elapsed_time).into(),
        keyoff_ms: lane_keyoff_ms(session, chart_now, play_elapsed_time).into(),
        keyon_started_at: session.lane_keyon_started_at.into(),
        keyoff_started_at: session.lane_keyoff_started_at.into(),
        show_ln_tail_cap: session.show_ln_tail_cap,
        show_hidden_notes: session.show_hidden_notes,
        // beatoraja の TIMER_HCN_ACTIVE / TIMER_HCN_DAMAGE: HCN passing 中のみアクティブ。
        hcn_active_ms: session
            .chart
            .layout_key_mode()
            .map_active_lanes(|lane_index| {
                session.lane_hcn_timer[lane_index].filter(|t| t.inclease).map(|t| {
                    ((chart_now.0 - t.since.0) / 1_000).clamp(i32::MIN as i64, i32::MAX as i64)
                        as i32
                })
            })
            .into(),
        hcn_damage_ms: session
            .chart
            .layout_key_mode()
            .map_active_lanes(|lane_index| {
                session.lane_hcn_timer[lane_index].filter(|t| !t.inclease).map(|t| {
                    ((chart_now.0 - t.since.0) / 1_000).clamp(i32::MIN as i64, i32::MAX as i64)
                        as i32
                })
            })
            .into(),
        // beatoraja の TIMER_HOLD: LN ホールド中 (processing != null) のみアクティブ。
        hold_ms: session
            .chart
            .layout_key_mode()
            .map_active_lanes(|lane_index| {
                session.judge.core.representative_long(bmz_core::lane::Lane::ALL[lane_index]).map(
                    |active| {
                        ((chart_now.0 - active.started_at.0) / 1_000)
                            .clamp(i32::MIN as i64, i32::MAX as i64) as i32
                    },
                )
            })
            .into(),
        overlay: OverlaySnapshot::default(),
        stagefile_background: false,
        stagefile_image_size: None,
        backbmp_background: false,
        chart_text: Arc::from(""),
        chart_text_event_elapsed_ms: None,
        chart_miss_text: Arc::from(""),
        chart_miss_text_elapsed_ms: None,
        chart_text_overlay: false,
    };
    if let Some(other) = session.local_player() {
        use bmz_gameplay::session::second_player_lane;
        snapshot.auto_note_lanes[Lane::Scratch2.index()] =
            other.auto_scratch_lanes[Lane::Scratch.index()];
        snapshot.recent_inputs.extend(
            other.recent_inputs.iter().map(|input| DisplayInput {
                lane: second_player_lane(input.lane),
                time: input.time,
            }),
        );
        snapshot.recent_judgements.extend(other.recent_display_judgements.iter().map(|event| {
            let mut display =
                display_judgement(&event.judgement, event.combo, event.display_time, false);
            display.lane = second_player_lane(display.lane);
            display
        }));
        super::timers::PlaySkinTimers::from_session(session).apply(&mut snapshot);
    }
    apply_chart_text(
        &mut snapshot,
        &session.chart,
        chart_now,
        ChartMissTextClock::from_session(session),
    );
    snapshot
}

pub fn update_render_snapshot_play_options(
    snapshot: &mut RenderSnapshot,
    session: &GameSession,
    chart_now: TimeUs,
) {
    snapshot.hispeed = session.hispeed;
    snapshot.hispeed_display = Some(display_hispeed_for_session(session));
    snapshot.hispeed_mode_index = hispeed_mode_index(session.hispeed_mode);
    snapshot.base_hispeed_index = base_hispeed_index(session.base_hispeed_mode);
    snapshot.normal_hispeed_level = session.normal_hispeed_level;
    snapshot.hispeed_config_index = hispeed_config_index(
        session.base_hispeed_mode,
        session.floating_policy,
        session.lr2_hispeed,
    );
    snapshot.target_green_number = session.target_green_number;
    snapshot.lift = session.lift;
    snapshot.lane_cover = if session.lanecover_enabled && session.lane_cover_visible {
        crate::config::play::clamp_lane_cover_for_lift(session.lane_cover, session.lift)
    } else {
        0.0
    };
    snapshot.lane_cover_changing = session.lane_cover_changing;
    snapshot.lanecover_enabled = session.lanecover_enabled;
    snapshot.lift_enabled = session.lift_enabled;
    snapshot.hidden_enabled = session.hidden_enabled;
    snapshot.hispeed_auto_adjust = session.hispeed_auto_adjust;
    let lane_render_now = lane_render_time(session, chart_now);
    snapshot.now_bpm = session.timing_map.bpm_at_time(lane_render_now);
    snapshot.hsfix_index = session.hsfix_index;
    update_adjusted_cover(snapshot);
    snapshot.note_display_duration_ms = note_display_duration_ms(
        session,
        snapshot.now_bpm,
        current_scroll_multiplier_for_session(session, lane_render_now),
    );
    snapshot.hidden_cover = session.hidden_cover;
    snapshot.show_hidden_notes = session.show_hidden_notes;
    snapshot.judge_timing_offset_ms = judge_timing_offset_ms(session);
    snapshot.judge_timing_auto_adjust = session.input_offset_auto_adjust_enabled;
    if let Some(opponent) = &mut snapshot.opponent
        && session.local_player().is_some()
    {
        opponent.local =
            super::display::local_battle_snapshot(session, chart_now, opponent.local.take());
    }
}

fn judge_timing_offset_ms(session: &GameSession) -> i32 {
    (session.offsets.visual_offset_us / 1_000) as i32
}

pub(super) fn hispeed_mode_index(mode: bmz_gameplay::session::HispeedMode) -> i32 {
    match mode {
        bmz_gameplay::session::HispeedMode::Normal
        | bmz_gameplay::session::HispeedMode::Classic => 0,
        bmz_gameplay::session::HispeedMode::Floating => 1,
    }
}

pub(super) const fn base_hispeed_index(mode: bmz_gameplay::session::HispeedMode) -> i32 {
    match mode {
        bmz_gameplay::session::HispeedMode::Normal => 1,
        bmz_gameplay::session::HispeedMode::Classic
        | bmz_gameplay::session::HispeedMode::Floating => 0,
    }
}

pub(super) const fn hispeed_config_index(
    base: bmz_gameplay::session::HispeedMode,
    floating: bmz_gameplay::session::FloatingPolicy,
    lr2_hispeed: bool,
) -> i32 {
    match (base, floating) {
        (_, bmz_gameplay::session::FloatingPolicy::Locked) => 2,
        _ if lr2_hispeed => 5,
        (
            bmz_gameplay::session::HispeedMode::Normal,
            bmz_gameplay::session::FloatingPolicy::Disabled,
        ) => 0,
        (_, bmz_gameplay::session::FloatingPolicy::Disabled) => 1,
        (
            bmz_gameplay::session::HispeedMode::Normal,
            bmz_gameplay::session::FloatingPolicy::Toggle,
        ) => 3,
        (_, bmz_gameplay::session::FloatingPolicy::Toggle) => 4,
    }
}
