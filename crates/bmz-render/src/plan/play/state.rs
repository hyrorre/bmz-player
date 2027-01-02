use super::*;
use bmz_skin_document::{IdleDirection, ScratchInputDirection, ScratchRotation};

pub(super) fn play_elapsed_ms(snapshot: &RenderSnapshot) -> i32 {
    (snapshot.play_elapsed_time.0 / 1_000).clamp(i32::MIN as i64, i32::MAX as i64) as i32
}

fn play_skin_offsets(snapshot: &RenderSnapshot, skin: &SkinContext) -> SkinOffsetValues {
    let mut offsets = snapshot.skin_offsets;
    let rates = skin.document().and_then(|doc| doc.scratch_angle).unwrap_or_default();
    let (elapsed, motion) =
        snapshot.scratch_motion.unwrap_or((snapshot.play_elapsed_time, Default::default()));
    for (side, lane) in [Lane::Scratch, Lane::Scratch2].into_iter().enumerate() {
        if !snapshot.layout_key_mode().active_lanes().contains(&lane) {
            continue;
        }
        let mut rotation = rates.for_player(side == 1);
        let physical = rotation.analog.take().unwrap_or(true);
        let scale =
            rotation.analog_scale.take().filter(|v| v.is_finite() && *v >= 0.).unwrap_or(1.);
        let (signed, travel) = snapshot.analog_rotation[side];
        let use_axis = physical && (travel > 0. || motion.analog_held_us[side] > 0);
        if (!use_axis && rotation == ScratchRotation::default())
            || rotation.idle.is_some_and(|v| !v.is_finite())
            || rotation.scratch.is_some_and(|v| !v.is_finite())
        {
            continue;
        }
        let id = 1 + side as i32;
        let mut offset = offsets.get(id).unwrap_or_default();
        let idle_us = elapsed.0.max(0);
        let mut held = motion.held_us[side];
        let mut net = motion.signed_us[side];
        let mut angle = 0.;
        if use_axis {
            held -= motion.analog_held_us[side];
            net -= motion.analog_signed_us[side];
            angle =
                directed_rotation(rotation.scratch_direction, signed, travel) * f64::from(scale);
        }
        angle += if rotation == ScratchRotation::default() {
            (motion.digital_delta_ms[side] - idle_us / 1000) as f64 / 6.
        } else {
            scratch_rotation_degrees(rotation, idle_us, held, net)
        };
        if use_axis && (angle - angle.round()).abs() < 0.00001 {
            angle = angle.round();
        }
        offset.r = angle.rem_euclid(360.0) as i32;
        offsets.set(id, offset);
    }
    offsets
}

fn scratch_rotation_degrees(
    rotation: ScratchRotation,
    idle_us: i64,
    held_us: i64,
    signed_us: i64,
) -> f64 {
    // Accumulate both phases before division to avoid rounding at degree boundaries.
    // One legacy degree takes 6000 us, so use a common denominator of 6_000_000.
    let idle = match rotation.idle {
        Some(rate) => idle_us as f64 * f64::from(rate) * 6.,
        None => idle_us as f64 * 1000.,
    };
    let idle = match rotation.idle_direction {
        Some(IdleDirection::Counterclockwise) => idle.abs(),
        Some(IdleDirection::Clockwise) => -idle.abs(),
        None => -idle,
    };
    let held = held_us as f64;
    let signed = signed_us as f64;
    // Legacy input adds +/- two times the default base rate to the continuous idle phase.
    let (normal, magnitude) = match rotation.scratch {
        Some(rate) => (signed * f64::from(rate) * 6., held * f64::from(rate).abs() * 6.),
        None => (signed * 2000., held * 2000.),
    };
    (idle + directed_rotation(rotation.scratch_direction, normal, magnitude)) / 6_000_000.
}

fn directed_rotation(direction: Option<ScratchInputDirection>, normal: f64, magnitude: f64) -> f64 {
    match direction {
        Some(ScratchInputDirection::Reverse) => -normal,
        Some(ScratchInputDirection::Clockwise) => -magnitude,
        Some(ScratchInputDirection::Counterclockwise) => magnitude,
        _ => normal,
    }
}

pub(in crate::plan) fn build_play_skin_state(
    snapshot: &RenderSnapshot,
    skin: &SkinContext,
    play_elapsed_ms: i32,
) -> crate::skin::SkinDrawState {
    let (bomb_ms, lane_judge) = recent_judgement_state(snapshot, skin);
    let judge_region_count = play_judge_region_count(snapshot, skin);
    let judge_region_state = crate::skin::build_judge_region_state(
        &snapshot.recent_judgements,
        snapshot.time.0,
        snapshot.layout_key_mode(),
        judge_region_count,
    );
    let ready_timer_ms = snapshot
        .ready_elapsed_time
        .map(|time| (time.0 / 1_000).clamp(i32::MIN as i64, i32::MAX as i64) as i32);
    let skin_canvas_h = skin.document().map_or(720, |document| document.h) as f32;
    let skin_lane_h = skin_lane_height_px(skin, snapshot.layout_key_mode(), skin_canvas_h);

    crate::skin::SkinDrawState {
        screen_size: snapshot.screen_size,
        lr2_horizontal: skin
            .document()
            .and_then(|document| document.note.as_ref())
            .is_some_and(|note| note.lr2_horizontal),
        elapsed_ms: play_elapsed_ms,
        start_input_ms: crate::skin::skin_start_input_elapsed_ms(
            play_elapsed_ms,
            skin.document().map_or(0, |document| document.input),
        ),
        current_fps: snapshot.current_fps,
        operating_time_ms: snapshot.operating_time_ms,
        ready_timer_ms,
        play_timer_ms: (snapshot.time.0 >= 0)
            .then_some((snapshot.time.0 / 1_000).clamp(i32::MIN as i64, i32::MAX as i64) as i32),
        rhythm_timer_ms: snapshot.rhythm_timer_elapsed_ms,
        quarter_note_elapsed_ms: snapshot.quarter_note_elapsed_ms,

        skin_attempt: snapshot.skin_attempt,
        chart_has_long_notes: snapshot.has_long_notes,
        rule_mode_index: snapshot.rule_mode_index,
        ln_score_policy_index: snapshot.ln_score_policy_index,
        logical_input_held: snapshot.skin_input.held,
        keyboard_held: snapshot.skin_input.keyboard,
        lua_input: snapshot.skin_input.lua_input,
        key_press_totals: snapshot.key_press_totals.clone(),
        mixer: snapshot.skin_input.mixer,
        mixer_supported: snapshot.skin_input.mixer_supported,
        select_master_volume: snapshot.skin_input.audio_volumes[0],
        select_key_volume: snapshot.skin_input.audio_volumes[1],
        select_bgm_volume: snapshot.skin_input.audio_volumes[2],
        display: snapshot.skin_input.display,
        freq_semitones: snapshot.skin_input.freq_semitones,
        playback_rate_percent: snapshot.playback_rate_percent.unwrap_or(100),
        select_arrange_index: crate::skin::select_arrange_index(&snapshot.arrange),
        select_arrange_2p_index: crate::skin::select_arrange_index(&snapshot.arrange_2p),
        select_target_index: crate::skin::play_target_image_index(&snapshot.target),
        assist_flags: snapshot.assist_flags,
        assist_extra_note_depth: snapshot.assist_extra_note_depth,
        assist_mine_mode: snapshot.assist_mine_mode,
        assist_scroll_mode: snapshot.assist_scroll_mode,
        assist_long_note_mode: snapshot.assist_long_note_mode,
        guide_se_enabled: snapshot.guide_se_enabled,
        constant_enabled: snapshot.constant_enabled,
        select_extended_arrange_index: crate::skin::extended_arrange_index(&snapshot.arrange),
        select_extended_arrange_2p_index: crate::skin::extended_arrange_index(&snapshot.arrange_2p),
        random_lane_refs: crate::skin::fixed_random_lane_refs(
            &snapshot.lane_shuffle_pattern,
            snapshot.skin_attempt.keys.arrangement_layout(),
            &snapshot.arrange,
            &snapshot.arrange_2p,
        ),
        combo: snapshot.combo,
        max_combo: snapshot.max_combo,
        ex_score: snapshot.ex_score,
        total_notes: snapshot.total_notes,
        select_chart_total_gauge: snapshot.chart_total_gauge,
        past_notes: snapshot.past_notes,
        judge_counts: snapshot.judge_counts,
        fast_slow_counts: Some(snapshot.fast_slow_counts),
        gauge: snapshot.gauge,
        gauge_type: snapshot.gauge_type,
        opponent_gauge: snapshot.opponent.as_ref().map(|opponent| opponent.gauge),
        opponent_gauge_type: snapshot.opponent.as_ref().map(|opponent| opponent.gauge_type),
        lr2_opponent: snapshot.opponent.clone(),
        has_gauge_2p: skin.document().is_some_and(|d| d.gauge_2p.is_some()),
        gauge_auto_shift: snapshot.gauge_auto_shift,
        gauge_max: snapshot.gauge_max,
        gauge_border: snapshot.gauge_border,
        play_progress: play_progress(snapshot),
        end_of_note: end_of_note(snapshot),
        end_of_note_ms: snapshot.end_of_note_elapsed_ms,
        bomb_ms,
        // keyon/keyoff は session 側で追跡済みの開始時刻から算出される。
        keyon_ms: snapshot.keyon_ms.0,
        keyoff_ms: snapshot.keyoff_ms.0,
        keyon_started_us: snapshot.keyon_started_at.map(|start| start.map(|start| start.0)),
        keyoff_started_us: snapshot.keyoff_started_at.map(|start| start.map(|start| start.0)),
        hold_ms: snapshot.hold_ms.0,
        hcn_active_ms: snapshot.hcn_active_ms.0,
        hcn_damage_ms: snapshot.hcn_damage_ms.0,
        lane_judge,
        judge_ms: judge_region_state.judge_ms,
        full_combo_ms: snapshot.full_combo_elapsed_ms,
        full_combo_2p_ms: snapshot
            .opponent
            .as_ref()
            .and_then(|opponent| opponent.full_combo_elapsed_ms),
        fadeout_ms: snapshot.fadeout_elapsed_ms,
        failed_ms: snapshot.failed_elapsed_ms,
        music_end_ms: snapshot.music_end_elapsed_ms,
        result_settled_ms: snapshot.result_settled_elapsed_ms,
        gauge_increase_ms: snapshot.gauge_increase_elapsed_ms,
        gauge_increase_2p_ms: snapshot
            .opponent
            .as_ref()
            .and_then(|opponent| opponent.gauge_increase_elapsed_ms),
        gauge_max_ms: snapshot.gauge_max_elapsed_ms,
        gauge_max_2p_ms: snapshot
            .opponent
            .as_ref()
            .and_then(|opponent| opponent.gauge_max_elapsed_ms),
        end_of_note_2p_ms: snapshot
            .opponent
            .as_ref()
            .and_then(|opponent| opponent.end_of_note_elapsed_ms),
        judge_index: judge_region_state.judge_index,
        judge_combo: judge_region_state.judge_combo,
        judge_timing_sign: judge_region_state.judge_timing_sign,
        fast_slow_threshold_enabled: snapshot.fast_slow_threshold_enabled,
        offset_lift_px: skin_lift_offset_px(snapshot.lift, skin_lane_h),
        battle_lane_centres: snapshot.opponent.as_ref().and_then(|o| o.local.as_ref()).and_then(
            |_| {
                let document = skin.document()?;
                // Dedicated BMZ layouts choose the side explicitly. Existing LR2
                // and beatoraja skins can use the same offsets on both fields.
                if document.bmz_local_battle.is_some() {
                    return None;
                }
                let options = document.enabled_options();
                let centre = |lane| {
                    let rect =
                        document.note_lane_area(lane, snapshot.layout_key_mode(), &options)?;
                    Some(if document.note.as_ref().is_some_and(|n| n.lr2_horizontal) {
                        (1.0 - rect.y - rect.height * 0.5) * document.h as f32
                    } else {
                        (rect.x + rect.width * 0.5) * document.w as f32
                    })
                };
                let (left, right) =
                    if snapshot.layout_key_mode() == bmz_core::key_mode::LayoutKeyMode::K10 {
                        (Lane::Key5, Lane::Key12)
                    } else {
                        (Lane::Key7, Lane::Key14)
                    };
                let mid = |first, last| {
                    let a = centre(first)?;
                    Some((a + centre(last).unwrap_or(a)) * 0.5)
                };
                Some([mid(Lane::Key1, left)?, mid(Lane::Key8, right)?])
            },
        ),
        second_offsets_px: snapshot.opponent.as_ref().and_then(|o| o.local.as_ref()).map_or(
            [0; 3],
            |p| {
                let height = skin
                    .document()
                    .and_then(|document| {
                        document
                            .note_lane_area(
                                Lane::Key8,
                                snapshot.layout_key_mode(),
                                &document.enabled_options(),
                            )
                            .map(|area| {
                                if document.note.as_ref().is_some_and(|n| n.lr2_horizontal) {
                                    (1.0 - area.x).max(0.0) * document.w.max(1) as f32
                                } else {
                                    area.height * skin_canvas_h
                                }
                            })
                    })
                    .unwrap_or(skin_lane_h);
                [
                    skin_lift_offset_px(p.lift, height),
                    skin_lanecover_offset_px(p.effective_cover(), p.lift, height),
                    skin_hidden_cover_offset_px(p.lift, p.hidden, height),
                ]
            },
        ),
        offset_lanecover_px: skin_lanecover_offset_px(
            snapshot.lane_cover,
            snapshot.lift,
            skin_lane_h,
        ),
        offset_hidden_cover_px: skin_hidden_cover_offset_px(
            snapshot.lift,
            snapshot.hidden_cover,
            skin_lane_h,
        ),
        skin_offsets: play_skin_offsets(snapshot, skin),
        hispeed: snapshot.hispeed,
        hispeed_display: snapshot.hispeed_display,
        hispeed_mode_index: snapshot.hispeed_mode_index,
        base_hispeed_index: snapshot.base_hispeed_index,
        normal_hispeed_level: snapshot.normal_hispeed_level,
        hispeed_config_index: snapshot.hispeed_config_index,
        target_green_number: snapshot.target_green_number,
        timeleft_ms: (snapshot.duration.0.saturating_sub(snapshot.time.0) / 1_000)
            .saturating_add(1_000)
            .clamp(0, i32::MAX as i64) as i32,
        total_duration_ms: snapshot.note_display_duration_ms,
        chart_length_ms: snapshot.skin_chart_length_ms,
        duration_green_ms: Some(crate::skin::duration_to_green_number_ms(
            snapshot.note_display_duration_ms,
        )),
        lane_cover: snapshot.lane_cover,
        lift: snapshot.lift,
        lane_cover_changing: snapshot.lane_cover_changing,
        lanecover_enabled: snapshot.lanecover_enabled,
        lift_enabled: snapshot.lift_enabled,
        hidden_enabled: snapshot.hidden_enabled,
        hidden_cover: snapshot.hidden_cover,
        play_level: skin_level_number(&snapshot.play_level),
        table_song: !snapshot.table_text_primary.is_empty(),
        difficulty_tables: snapshot.difficulty_tables.clone(),
        difficulty: skin_difficulty_code(&snapshot.difficulty_name),
        judge_rank: snapshot.judge_rank,
        note_judge_window: snapshot.note_judge_window,
        now_bpm: snapshot.now_bpm,
        min_bpm: snapshot.min_bpm,
        max_bpm: snapshot.max_bpm,
        has_bga: snapshot.has_bga,
        has_bpm_stop: snapshot.has_bpm_stop,
        bpm_change_preview: snapshot.bpm_change_preview,
        chart_text_visible: !snapshot.chart_text.is_empty(),
        chart_text_event_ms: snapshot.chart_text_event_elapsed_ms,
        chart_miss_text_ms: snapshot.chart_miss_text_elapsed_ms,
        bpm_change_preview_lead_ms: skin
            .document()
            .and_then(|document| document.bmz_bpm_change_preview)
            .map(|preview| preview.clamped_lead_ms()),
        bga_enabled: snapshot.bga_enabled,
        has_stagefile: snapshot.stagefile_override.is_some() || snapshot.stagefile_background,
        stagefile_image_size: snapshot
            .stagefile_override
            .map(|frame| frame.source_size)
            .or(snapshot.stagefile_image_size),
        stagefile_override: snapshot.stagefile_override,
        has_backbmp: snapshot.backbmp_background,
        bga_base: snapshot.bga_base.map(skin_bga_frame_from_display),
        bga_layer: snapshot.bga_layer.map(skin_bga_frame_from_display),
        bga_layer2: snapshot.bga_layer2.map(skin_bga_frame_from_display),
        bga_poor: snapshot.bga_poor.map(skin_bga_frame_from_display),
        bga_stretch: snapshot.bga_stretch,
        judge_timing_ms: judge_region_state.judge_timing_ms,
        best_ex_score: snapshot.best_ex_score,
        projected_best_ex_score: snapshot.projected_best_ex_score,
        target_ex_score: snapshot.target_ex_score,
        judge_timing_offset_ms: snapshot.judge_timing_offset_ms,
        judge_timing_auto_adjust: snapshot.judge_timing_auto_adjust,
        main_bpm: snapshot.main_bpm,
        hsfix_index: snapshot.hsfix_index,
        fs_threshold_ms: snapshot.fs_threshold_ms,
        adjusted_cover_progress: snapshot.adjusted_cover_progress,
        adjusted_rate: snapshot.adjusted_rate,
        adjusted_rate_adot: snapshot.adjusted_rate_adot,
        autoplay: snapshot.autoplay,
        auto_scratch_setting: snapshot
            .opponent
            .as_ref()
            .and_then(|o| o.local.as_deref())
            .is_some_and(|p| p.primary_auto_scratch),
        auto_note_lanes: snapshot.auto_note_lanes.0,
        play_screen: true,
        replay_playback: snapshot.replay_playback,
        practice_mode: snapshot.practice_mode,
        score_save_enabled: Some(snapshot.score_save_enabled),
        rival_ex_score: snapshot.opponent.as_ref().map(|opponent| i64::from(opponent.ex_score)),
        rival_max_combo: snapshot.opponent.as_ref().map(|opponent| i64::from(opponent.max_combo)),
        rival_bp: snapshot.opponent.as_ref().map(|opponent| {
            let counts = &opponent.judge_counts;
            i64::from(counts.bad) + i64::from(counts.poor) + i64::from(counts.empty_poor)
        }),
        rival_judge_counts: snapshot.opponent.as_ref().map(|opponent| {
            [
                opponent.judge_counts.pgreat,
                opponent.judge_counts.great,
                opponent.judge_counts.good,
                opponent.judge_counts.bad,
                opponent.judge_counts.poor,
            ]
        }),
        course_stage: snapshot.course_stage,
        hit_error_ring: snapshot.hit_error_ring.values,
        hit_error_ring_index: snapshot.hit_error_ring.index,
        average_timing_ms: snapshot.play_note_graphs.timing_stats.map(|s| s.0),
        stddev_timing_ms: snapshot.play_note_graphs.timing_stats.map(|s| s.1),
        hit_times_ms: snapshot.hit_error_ring.times_ms,
        hit_details: snapshot.hit_error_ring.details,
        hit_sequence: snapshot.hit_error_ring.sequence,
        hit_clock_ms: snapshot.time.0 / 1000,
        audio_spectrum: snapshot.audio_spectrum,
        qwilight_timing: if skin.document().is_some_and(|d| {
            d.qwilight_visualizer
                .iter()
                .any(|v| v.kind == crate::skin::QwilightVisualizerKind::Timing)
        }) {
            snapshot
                .recent_judgements
                .iter()
                .filter(|j| !j.is_miss && !snapshot.battle_ghost_lanes[j.lane.index()])
                .map(|j| {
                    let index = match j.judge {
                        bmz_core::judge::Judge::PGreat => 0,
                        bmz_core::judge::Judge::Great => 1,
                        bmz_core::judge::Judge::Good => 2,
                        bmz_core::judge::Judge::Bad => 3,
                        bmz_core::judge::Judge::Poor => 4,
                        bmz_core::judge::Judge::EmptyPoor => 5,
                    };
                    (
                        j.delta_us as f32 / 1000.0,
                        ((snapshot.time.0 - j.time.0) / 1000).clamp(0, i64::from(i32::MAX)) as i32,
                        index,
                    )
                })
                .collect()
        } else {
            Vec::new()
        },
        // op 80/81 はリソースロード状態ではなく PRELOAD state を表す。
        skin_loaded: snapshot.seamless_play_entry || snapshot.ready_elapsed_time.is_some(),
        resource_load_progress: snapshot.resource_load_progress,
        ..crate::skin::SkinDrawState::default()
    }
}

fn recent_judgement_state(
    snapshot: &RenderSnapshot,
    skin: &SkinContext,
) -> ([Option<i32>; LANE_COUNT], [Option<usize>; LANE_COUNT]) {
    let mut bomb_ms = [None; LANE_COUNT];
    let mut lane_judge = [None; LANE_COUNT];
    let judge_timer_limit =
        skin.document().map_or(1, |document| document.judgetimer).max(0) as usize;

    // 見逃し POOR はボムエフェクトを出さない。
    for judgement in &snapshot.recent_judgements {
        if judgement.is_miss {
            continue;
        }
        let lane_index = judgement.lane.index();
        let elapsed = ((snapshot.time.0 - judgement.time.0) / 1_000)
            .clamp(i32::MIN as i64, i32::MAX as i64) as i32;
        let judge_index = judge_image_index(&judgement.text);
        lane_judge[lane_index] = judge_index;
        if judge_starts_bomb(judge_index, judge_timer_limit) {
            bomb_ms[lane_index] = Some(elapsed);
        }
    }

    (bomb_ms, lane_judge)
}

pub(super) fn build_play_skin_text(snapshot: &RenderSnapshot) -> SkinTextState<'_> {
    let local = snapshot.opponent.as_ref().is_some_and(|other| other.local.is_some());
    SkinTextState {
        select_arrange: if local { &snapshot.arrange } else { "" },
        select_arrange_2p: if local { &snapshot.arrange_2p } else { "" },
        select_gauge: snapshot.local_gauge_label(),
        chart_md5: snapshot.chart_md5.as_ref(),
        chart_sha256: snapshot.chart_sha256.as_ref(),
        player_name: &snapshot.player_name,
        title: &snapshot.title,
        subtitle: &snapshot.subtitle,
        artist: &snapshot.artist,
        subartist: &snapshot.subartist,
        genre: &snapshot.genre,
        difficulty_name: &snapshot.difficulty_name,
        play_level: &snapshot.play_level,
        target: &snapshot.target,
        rival_or_target_name: snapshot.effective_target_name.as_deref(),
        table_level: &snapshot.table_text_secondary,
        table_text_primary: &snapshot.table_text_primary,
        table_text_secondary: &snapshot.table_text_secondary,
        table_text_fallback: &snapshot.table_text_fallback,
        difficulty_tables: &snapshot.difficulty_tables,
        course_stage: snapshot.course_stage,
        course_titles: string_array_refs(&snapshot.course_titles),
        chart_text: &snapshot.chart_text,
        chart_miss_text: &snapshot.chart_miss_text,
        ..SkinTextState::default()
    }
}
