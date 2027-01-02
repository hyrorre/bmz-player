use super::*;
use bmz_core::key_mode::InputKeyMode;
use bmz_core::time::ChartTick;
use bmz_gameplay::gauge::{GaugeRules, LegacyCourseType};

fn gauge_rules(
    key_mode: bmz_core::key_mode::RuleKeyMode,
    rule_mode: RuleMode,
    property: Option<GaugeProperty>,
    replay: Option<&ReplayPlayer>,
    assist_easy_equal_damage: bool,
    legacy_course: Option<LegacyCourseType>,
) -> GaugeRules {
    GaugeRules {
        key_mode,
        rule_mode,
        property: GaugeProperty::for_rule_mode(key_mode, rule_mode, property),
        legacy_beatoraja_gauge: replay.is_some_and(|player| player.legacy_beatoraja_gauge),
        // Replays (including old and imported ones) must not depend on today's profile.
        assist_easy_equal_damage: replay
            .map_or(assist_easy_equal_damage, |player| player.assist_easy_equal_damage),
        legacy_course,
    }
}

/// The starting gauge and, for an LR2 course, its course table. Call once the
/// rule is known.
fn resolve_gauge(
    options: &PlaySessionOptions,
    profile: &ProfileConfig,
    rule_mode: RuleMode,
    replay: Option<&ReplayPlayer>,
) -> (GaugeType, Option<LegacyCourseType>) {
    let selected =
        options.gauge_override.unwrap_or_else(|| gauge_type_from_config(profile.play.gauge));
    // A course stage played as a single song brings its course gauge in the replay.
    let recorded_course = || {
        let (course, gauge) = replay?.recorded_lr2_course?;
        Some(Lr2CourseGauge { course, gauge })
    };
    let Some(lr2) =
        options.lr2_course.or_else(recorded_course).filter(|_| rule_mode == RuleMode::Lr2)
    else {
        return (selected, None);
    };
    match replay {
        // Old recordings keep the class gauge they were scored with.
        Some(player) if player.legacy_lr2_course_gauge => {
            let recorded = options.replay_gauge.filter(|gauge| {
                matches!(gauge, GaugeType::Class | GaugeType::ExClass | GaugeType::ExHardClass)
            });
            (recorded.unwrap_or(selected), None)
        }
        Some(_) => {
            let recorded = options.replay_gauge.filter(|gauge| match gauge {
                GaugeType::Normal | GaugeType::Hard | GaugeType::Hazard => true,
                GaugeType::Easy => lr2.course == LegacyCourseType::Other,
                _ => false,
            });
            (recorded.unwrap_or(lr2.gauge), Some(lr2.course))
        }
        None => (lr2.gauge, Some(lr2.course)),
    }
}

/// Play 入場直後 (preload 完了前) の placeholder snapshot に、
/// セッション開始時と同じ初期ゲージ・レーン設定を反映する。
/// `install_active_play` でフルスナップショットに置き換わるまでの間、
/// グルーブゲージや緑数字が空表示になるのを防ぐ。
/// ゲージ選択ロジックは `build_game_session_with_input_backend` と揃えること。
pub fn apply_placeholder_session_visuals(
    snapshot: &mut bmz_render::snapshot::RenderSnapshot,
    profile: &ProfileConfig,
    modes: PlayKeyModes,
    options: &PlaySessionOptions,
) {
    let input_mode = modes.input();
    let mode_config = profile.play_mode_config(input_mode);
    let hs_fix = options.hs_fix;
    let rule_mode = options.playback_rule(profile.play.rule_mode);
    let (gauge_type, legacy_course) =
        resolve_gauge(options, profile, rule_mode, options.replay_player.as_ref());
    let gauge_auto_shift = if options.gauge_auto_shift != GaugeAutoShiftMode::Off {
        options.gauge_auto_shift
    } else if options.gauge_override.is_none() {
        gauge_auto_shift_from_config(profile.play.gauge, profile.play.gauge_auto_shift)
    } else {
        GaugeAutoShiftMode::Off
    };
    let bottom_shiftable_gauge = if options.gauge_auto_shift != GaugeAutoShiftMode::Off {
        options.bottom_shiftable_gauge
    } else {
        bottom_shiftable_gauge_from_config(profile.play.bottom_shiftable_gauge)
    };
    // TOTAL は譜面パース前で不明だが、init/max/border は TOTAL 非依存なので
    // ノーツ数由来のデフォルト TOTAL で代用して問題ない。
    let gauge_total = gauge_total_for_chart_and_rule_mode(None, snapshot.total_notes, rule_mode);
    let mut gauge = GaugeState::for_play(
        gauge_type,
        gauge_auto_shift,
        gauge_total,
        snapshot.total_notes,
        gauge_rules(
            modes.rule(),
            rule_mode,
            options.gauge_property,
            options.replay_player.as_ref(),
            profile.play.assist_easy_equal_damage,
            legacy_course,
        ),
    );
    gauge.set_bottom_shiftable_gauge(bottom_shiftable_gauge);
    if let Some(values) = &options.initial_gauge_values {
        gauge.set_initial_values(values);
    } else if let Some(initial) = options.initial_gauge_value {
        gauge.set_initial_value(initial);
    }
    let current = gauge.current();
    snapshot.gauge = current.value;
    snapshot.gauge_type = current.definition.gauge_type as i32;
    snapshot.gauge_auto_shift = gauge.auto_shift;
    snapshot.gauge_max = current.definition.max;
    snapshot.gauge_border = current.definition.border;

    let speed_locked = options.speed_constraint == bmz_core::course::CourseSpeedConstraint::NoSpeed;
    let lanecover_enabled = !speed_locked && lanecover_enabled_from_mode_config(&mode_config);
    snapshot.lift = if speed_locked { 0.0 } else { lift_from_mode_config(&mode_config) };
    snapshot.lane_cover = if !lanecover_enabled {
        0.0
    } else {
        crate::config::play::clamp_lane_cover_for_lift(
            lane_unit_to_f32(mode_config.sudden),
            snapshot.lift,
        )
    };
    let hispeed_mode = initial_hispeed_mode(&mode_config, hs_fix, speed_locked);
    snapshot.hsfix_index = hsfix_index_from_option(hs_fix);
    snapshot.hispeed_mode_index = hispeed_mode_index(hispeed_mode);
    snapshot.base_hispeed_index = match mode_config.base_hispeed {
        BaseHispeedConfig::Classic | BaseHispeedConfig::Lr2 => 0,
        BaseHispeedConfig::Normal => 1,
    };
    snapshot.normal_hispeed_level =
        crate::config::play::normalize_normal_hispeed_level(mode_config.normal_hispeed_level);
    snapshot.hispeed_config_index = mode_config.hispeed_config().index();
    let target_green_number = mode_config.target_green_number.max(1);
    let classic_hsfix_scale = crate::screens::play_snapshot::classic_hsfix_scale_for_option(
        mode_config.base_hispeed == BaseHispeedConfig::Lr2,
        hs_fix,
        placeholder_hsfix_base_bpm(snapshot, hs_fix),
        options.playback_rate_percent,
    );
    snapshot.hispeed = if speed_locked {
        1.0
    } else {
        placeholder_hispeed_for_mode(
            &mode_config,
            hispeed_mode,
            target_green_number,
            snapshot.lane_cover,
            snapshot.lift,
            snapshot.now_bpm,
            options.playback_rate_percent,
            classic_hsfix_scale,
        )
    };
    snapshot.hispeed_display = Some(if !speed_locked && hispeed_mode == HispeedMode::Classic {
        crate::config::play::classic_display_hispeed(snapshot.hispeed, classic_hsfix_scale)
    } else {
        snapshot.hispeed
    });
    snapshot.lanecover_enabled = lanecover_enabled;
    snapshot.lift_enabled = mode_config.lift_enabled;
    snapshot.hidden_enabled = hidden_enabled_from_mode_config(&mode_config);
    snapshot.hispeed_auto_adjust = mode_config.hispeed_auto_adjust;
    snapshot.hidden_cover =
        if speed_locked { 0.0 } else { hidden_cover_from_mode_config(&mode_config) };

    // 入力の仮設定から譜面の鍵数は推定しない。呼び出し側で選曲行または実譜面から設定する。
    // session 構築時と同じく基準 BPM = initial_bpm (decide snapshot の now_bpm)。
    snapshot.main_bpm = snapshot.now_bpm;
    snapshot.playback_rate_percent = Some(options.playback_rate_percent);
    snapshot.fs_threshold_ms =
        bmz_render::chart_graph::rm_skin_fs_threshold_ms(snapshot.judge_rank, input_mode);
    snapshot.judge_timing_offset_ms =
        (play_offsets_from_profile_for_mode(profile, input_mode).visual_offset_us / 1_000) as i32;
    snapshot.judge_timing_auto_adjust =
        mode_config.judge_settings(&profile.judge).visual_offset_auto_adjust;
    let replay_playback = options.replay_player.is_some();
    snapshot.practice_mode = options.session_mode.is_practice();
    snapshot.autoplay = !replay_playback
        && options.session_mode != SessionMode::LocalBattle
        && !snapshot.practice_mode
        && (options.session_mode.primary_autoplay() || options.autoplay);
    snapshot.replay_playback = replay_playback;
    snapshot.assist_flags = options.assist.flags();
    snapshot.assist_extra_note_depth = options.assist.extra_note_depth;
    snapshot.assist_mine_mode = options.assist.mine_mode as i64;
    snapshot.assist_scroll_mode = options.assist.scroll_mode as i64;
    snapshot.assist_long_note_mode = options.assist.long_note_mode as i64;
    snapshot.judge_area = options.assist.judge_area;
    snapshot.mark_processed_note = options.assist.mark_note;
    snapshot.bpm_guide = options.assist.bpm_guide;
    snapshot.score_save_enabled = options.session_mode.score_save_enabled()
        && !snapshot.autoplay
        && !snapshot.replay_playback
        && !snapshot.practice_mode
        && !options.score_save_disabled
        && !crate::cli::latency_validation_enabled()
        && !profile.cli_auto_scratch()
        && options.assist_runtime.score_update_enabled();
    snapshot.bga_enabled =
        bga_enabled_from_profile(profile, snapshot.autoplay, snapshot.replay_playback);
    snapshot.bga_stretch = bga_stretch_from_profile(profile);
    ResolvedTarget::apply_to_loading_snapshot(
        options.resolved_target.as_ref(),
        options.target,
        snapshot,
    );

    snapshot.note_display_duration_ms =
        crate::screens::play_snapshot::display_duration_ms_for_bpm_hispeed(
            crate::screens::play_snapshot::effective_bpm_for_playback_rate(
                snapshot.now_bpm,
                options.playback_rate_percent,
            ) as f32,
            snapshot.hispeed,
            snapshot.lane_cover,
            snapshot.lift,
            1.0,
        )
        .round()
        .clamp(0.0, i32::MAX as f32) as i32;

    let initial_bpm = snapshot.now_bpm;
    let max_bpm = snapshot.max_bpm.max(initial_bpm);
    snapshot.adjusted_cover_progress = bmz_render::chart_graph::compute_adjusted_cover_progress(
        snapshot.hidden_enabled,
        snapshot.lane_cover,
        snapshot.lift,
        snapshot.hsfix_index,
        initial_bpm,
        max_bpm,
        initial_bpm,
    );
    snapshot.adjusted_rate = bmz_render::chart_graph::compute_adjusted_rate(
        snapshot.hidden_enabled,
        snapshot.lanecover_enabled,
        snapshot.hsfix_index,
        initial_bpm,
        max_bpm,
        initial_bpm,
    );
    snapshot.adjusted_rate_adot = snapshot.adjusted_rate.map(|rate| (rate * 100.0).floor() as i32);

    // プロファイルのスキンオフセット (位置調整)。スクラッチ回転角は session が
    // 必要なので install 後の refresh に任せる。
    let mut offsets = bmz_render::skin_offset::SkinOffsetValues::default();
    for offset in skin_offsets_from_profile(profile, input_mode, options.session_mode) {
        offsets.set(
            offset.id,
            bmz_render::skin_offset::SkinOffsetValue {
                x: offset.x,
                y: offset.y,
                w: offset.w,
                h: offset.h,
                r: offset.r,
                a: offset.a,
            },
        );
    }
    snapshot.skin_offsets = offsets;
}

fn apply_auto_scratch_with_audio_keys(chart: &mut PlayableChart, lanes: &[Lane]) {
    let keys = (chart.metadata.conditional.is_some() || chart.metadata.conditional_revision != 0)
        .then(|| bmz_chart::conditional::ConditionalAudioKeys::capture(chart));
    crate::assist::move_auto_scratch_notes_to_background(chart, lanes);
    if let Some(keys) = keys {
        keys.apply(chart);
    }
}

pub fn build_game_session(
    chart: Arc<PlayableChart>,
    profile: &ProfileConfig,
    options: PlaySessionOptions,
) -> GameSession {
    build_game_session_with_input_backend(chart, profile, options, Box::new(NullInputBackend))
}

pub fn build_game_session_with_input_backend(
    chart: Arc<PlayableChart>,
    profile: &ProfileConfig,
    options: PlaySessionOptions,
    input_backend: Box<dyn InputBackend>,
) -> GameSession {
    build_game_session_reusing_chart_index(chart, profile, options, input_backend, None)
}

impl PlaySessionOptions {
    pub(crate) fn for_player2(
        &self,
        player: &crate::local_battle::Player2Options,
        mode: InputKeyMode,
    ) -> Self {
        let mut second = self.clone();
        second.opponent_chart = None;
        second.gauge_override = None;
        second.initial_gauge_value = None;
        second.initial_gauge_values = None;
        second.initial_course_combo = None;
        second.gauge_auto_shift = GaugeAutoShiftMode::Off;
        second.assist.auto_scratch = player.auto_scratch;
        second.assist_runtime = self.player2_assist.unwrap_or_default();
        second.hs_fix = player.mode(mode).hs_fix.into();
        second
    }

    pub(crate) fn needs_replay_presses(&self) -> bool {
        // The player may enable the overlay after playback has started.
        self.replay_player
            .as_ref()
            .is_some_and(|player| !player.events.is_empty() && player.display_presses.is_none())
    }
}

/// Score the same arranged chart without sharing the input backend, audio
/// clock, replay cursor or pending effects with playback.
pub(crate) fn replay_press_preview(
    chart: Arc<PlayableChart>,
    profile: &ProfileConfig,
    options: PlaySessionOptions,
    cancelled: impl Fn() -> bool,
) -> Option<Arc<[bmz_gameplay::replay::ReplayPress]>> {
    let mut preview =
        build_rule_session(chart, profile, options, Box::new(NullInputBackend), None, None);
    bmz_gameplay::session::collect_replay_presses(&mut preview, cancelled)
}

pub(crate) fn build_game_session_reusing_chart_index(
    chart: Arc<PlayableChart>,
    profile: &ProfileConfig,
    mut options: PlaySessionOptions,
    input_backend: Box<dyn InputBackend>,
    reusable_index: Option<&Arc<bmz_gameplay::judge::engine::ChartIndex>>,
) -> GameSession {
    let primary = options.playback_rule(profile.play.rule_mode);
    if options.session_mode == SessionMode::LocalBattle {
        let mode = chart.metadata.key_modes.input();
        let player =
            options.local_battle.as_deref().cloned().unwrap_or_else(|| {
                crate::local_battle::Player2Options::from_profile(profile, true)
            });
        let second_profile =
            player.play_profile_for_source(profile, chart.profile_key_mode(), mode);
        let second_chart = options.opponent_chart.clone().unwrap_or_else(|| {
            let mut other = chart.as_ref().clone();
            other.bgm_events.clear();
            Arc::new(other)
        });
        let second = options.for_player2(&player, mode);
        let mut session =
            build_rule_session(chart, profile, options, input_backend, reusable_index, None);
        let mut other = build_rule_session(
            second_chart,
            &second_profile,
            second,
            Box::new(NullInputBackend),
            None,
            None,
        );
        let wait_until = session.result_wait_end_time.max(other.result_wait_end_time);
        session.result_wait_end_time = wait_until;
        other.result_wait_end_time = wait_until;
        session.opponent.local = Some(Box::new(bmz_gameplay::session::LocalBattlePlayer {
            name: player.name,
            guest: player.profile_id.is_none(),
            lane_edited: false,
            session: other,
            hispeed_transition_ms: player.hispeed_transition_ms,
            frame_judgements: Vec::new(),
        }));
        return session;
    }
    if options.needs_replay_presses() {
        // Offline export and direct starts do not go through the preload worker.
        let presses = replay_press_preview(Arc::clone(&chart), profile, options.clone(), || false);
        options.replay_player.as_mut().unwrap().display_presses = presses;
    }
    // Compare the performed chart, including the primary's loader, start margin,
    // arrangement and branch choices. Only the judge and gauge change rules.
    let compare = options.compare_rules
        && options.session_mode == SessionMode::Normal
        && !options.autoplay
        && options.battle_opponent.is_none()
        && !options.viewer_replay_seek;
    let additional = profile.additional_rules_for(chart.profile_key_mode());
    let mut comparisons = additional.iter().filter(|&rule| rule != primary).peekable();
    if !compare || comparisons.peek().is_none() {
        return build_rule_session(chart, profile, options, input_backend, reusable_index, None);
    }
    // Only the primary reads the recording. RuleComparison receives its timed
    // inputs and branch choices from that session, just as it does in live play.
    let replay_player = options.replay_player.take();
    let mut session = build_rule_session(
        chart,
        profile,
        PlaySessionOptions { replay_player, ..options.clone() },
        input_backend,
        reusable_index,
        None,
    );
    for rule in comparisons {
        let replay_player = session.replay_player.as_ref().map(|player| ReplayPlayer {
            // Retain the recording's clock and compatibility settings, but build
            // this rule's own windows instead of copying the primary's evidence.
            judge_algorithm: player.judge_algorithm,
            recorded_judge_assist: player.recorded_judge_assist,
            judge_window_rates: if rule == RuleMode::Dx {
                None
            } else {
                player.configured_judge_window_rates.or(player.judge_window_rates)
            },
            dx_pop_judge_revision: player.dx_pop_judge_revision,
            legacy_beatoraja_gauge: player.legacy_beatoraja_gauge,
            legacy_lr2_course_gauge: player.legacy_lr2_course_gauge,
            assist_easy_equal_damage: player.assist_easy_equal_damage,
            recorded_lr2_course: player.recorded_lr2_course,
            legacy_bmson_rank: player.legacy_bmson_rank,
            legacy_rank_headers: player.legacy_rank_headers,
            ..Default::default()
        });
        // When LR2's lane order or inactive objects required a copy, all other
        // judges can reuse that copy and its index at the start of play.
        let source = session
            .comparisons
            .first()
            .filter(|_| primary == RuleMode::Lr2)
            .map_or(&session, |comparison| &comparison.session);
        let secondary = build_rule_session(
            source.chart.clone(),
            profile,
            PlaySessionOptions { replay_player, ..options.clone() },
            Box::new(NullInputBackend),
            source.judge.chart_index(),
            Some(rule),
        );
        session.comparisons.push(bmz_gameplay::session::RuleComparison::new(secondary));
    }
    session
}

fn build_rule_session(
    chart: Arc<PlayableChart>,
    profile: &ProfileConfig,
    options: PlaySessionOptions,
    input_backend: Box<dyn InputBackend>,
    reusable_index: Option<&Arc<bmz_gameplay::judge::engine::ChartIndex>>,
    comparison_rule: Option<RuleMode>,
) -> GameSession {
    let rule_mode =
        comparison_rule.unwrap_or_else(|| options.playback_rule(profile.play.rule_mode));
    let session_mode = options.session_mode;
    let battle_opponent_options = options.battle_opponent.clone();
    let battle_opponent_chart = options.opponent_chart.clone();
    let modes = chart.metadata.key_modes;
    let layout = modes.layout();
    let input_mode = modes.input();
    let rule_key_mode = modes.rule();
    let battle_presentation = modes.has_display_only_opponent();
    let mode_config = profile.play_mode_config(input_mode);
    let hs_fix = options.hs_fix;
    let seven_to_nine_7k_rule = matches!(
        modes.transformation(),
        KeyTransformation::SevenToNine { keep_seven_key_rules: true }
    );
    let display_only_lane_mask =
        if battle_presentation { second_player_lane_mask(layout) } else { [false; LANE_COUNT] };
    let replay_lane_mask = None;
    let replay_lane_projection = seven_to_nine_7k_rule.then(|| {
        seven_to_nine_replay_lane_projection(
            options.seven_to_nine_pattern,
            options.seven_to_nine_type,
        )
    });
    let (gauge_type, legacy_course) =
        resolve_gauge(&options, profile, rule_mode, options.replay_player.as_ref());
    let gauge_auto_shift = if options.gauge_auto_shift != GaugeAutoShiftMode::Off {
        options.gauge_auto_shift
    } else if options.gauge_override.is_none() {
        gauge_auto_shift_from_config(profile.play.gauge, profile.play.gauge_auto_shift)
    } else {
        GaugeAutoShiftMode::Off
    };
    let bottom_shiftable_gauge = if options.gauge_auto_shift != GaugeAutoShiftMode::Off {
        options.bottom_shiftable_gauge
    } else {
        bottom_shiftable_gauge_from_config(profile.play.bottom_shiftable_gauge)
    };
    let initial_gauge_value = options.initial_gauge_value;
    let initial_gauge_values = options.initial_gauge_values.clone();
    let initial_course_combo = options.initial_course_combo.unwrap_or(0);
    let mut assist = options.assist_runtime;
    let mut replay_player = options.replay_player;
    if let Some(player) = &mut replay_player {
        if player.recorded_judge_assist {
            crate::assist::mark_expanded_judge(&mut assist);
        }
        player.apply_chart_start_margin(chart.metadata.start_note_margin);
    }
    // Mixed courses share a scoring rule, but the judge algorithm follows each stage.
    let profile_judge_algorithm = judge_algorithm_from_config(
        profile.source_options_for(chart.profile_key_mode()).judge_algorithm,
    );
    let judge_algorithm = replay_player
        .as_ref()
        .and_then(|player| player.judge_algorithm)
        .unwrap_or(profile_judge_algorithm);
    let is_replay = replay_player.is_some();
    let is_full_replay = is_replay && replay_lane_mask.is_none();
    let autoplay_enabled = !is_replay
        && session_mode != SessionMode::LocalBattle
        && !session_mode.is_practice()
        && (session_mode.primary_autoplay() || options.autoplay);
    // AUTO SCRATCH はリプレイ再生ではキーログと食い違うため掛けない。
    let auto_scratch = !matches!(
        options.beatoraja_replay_layout,
        Some(BeatorajaReplayLayout::DoubleMirror { .. })
    ) && (matches!(
        modes.transformation(),
        KeyTransformation::DoubleBattle { auto_scratch: true }
    ) || (profile.cli_auto_scratch() && !is_replay)
        || (options.assist.auto_scratch && !is_replay));
    let autoplay = if autoplay_enabled {
        Some(AutoplayController::default())
    } else if session_mode == SessionMode::GBattle
        && battle_presentation
        && battle_opponent_options.is_none()
    {
        let mut lanes = Lane::ALL
            .into_iter()
            .filter(|lane| display_only_lane_mask[lane.index()])
            .collect::<Vec<_>>();
        if auto_scratch {
            lanes.extend_from_slice(modes.auto_scratch_lanes());
        }
        Some(AutoplayController::for_lanes(&lanes))
    } else if auto_scratch {
        Some(AutoplayController::for_lanes(modes.auto_scratch_lanes()))
    } else {
        None
    };
    // AUTO SCRATCH / BATTLE ASのスクラッチは、通常preloadで採点対象から外している。
    // CLIの`--auto-scratch`など、preloadのオプションに含まれない経路もここで揃える。
    let mut chart = chart;
    let mut auto_scratch_lanes = [false; LANE_COUNT];
    if auto_scratch {
        let lanes = modes.auto_scratch_lanes();
        for lane in lanes {
            auto_scratch_lanes[lane.index()] = true;
        }
        if crate::assist::has_auto_scratch_notes(&chart, lanes) {
            apply_auto_scratch_with_audio_keys(Arc::make_mut(&mut chart), lanes);
        }
        // Preload installs its own transform. A directly built session still
        // needs the same conversion for branches materialized during play.
        if chart.metadata.conditional.as_ref().is_some_and(|p| p.transform.is_none()) {
            let program = Arc::make_mut(&mut chart).metadata.conditional.as_mut().unwrap();
            Arc::make_mut(program).transform =
                Some(Arc::new(move |chart| apply_auto_scratch_with_audio_keys(chart, lanes)));
        }
    }
    let input_offset_auto_adjust_enabled =
        mode_config.judge_settings(&profile.judge).visual_offset_auto_adjust;
    let input_offset_auto_adjust =
        if input_offset_auto_adjust_enabled && !autoplay_enabled && !is_full_replay {
            Some(InputOffsetAutoAdjustState::default())
        } else {
            None
        };
    // `chart` is built from the source file and already has the selected LN
    // policy, course override, and double option applied.  Derive the gameplay
    // denominator here instead of using the policy-independent library count.
    let scored_total_notes = bmz_gameplay::score::scored_note_count_for_play(
        &chart,
        rule_mode,
        &display_only_lane_mask,
        battle_opponent_options.is_some(),
    );
    let input_system = InputSystem {
        backend: input_backend,
        translator: Box::new(
            DefaultInputTranslator {
                binding: lane_binding_for_chart_with_slots(
                    &profile.input,
                    if session_mode == SessionMode::LocalBattle {
                        input_mode.local_battle_bindings()
                    } else {
                        input_mode
                    },
                    options.gamepad_slots,
                ),
            }
            .with_key_lane_merging(),
        ),
        bounce_filter: InputBounceFilter::new(input_bounce_config_from_profile(&profile.input)),
    };

    let chart_index =
        reusable_index.filter(|index| index.matches(&chart)).cloned().unwrap_or_else(|| {
            Arc::new(bmz_gameplay::judge::engine::ChartIndex::new(Arc::clone(&chart)))
        });
    let timing_map = Arc::clone(chart_index.timing_map());
    let InitialLaneSpeed {
        speed_locked,
        hispeed_mode,
        target_green_number,
        lift,
        lane_cover,
        constant_enabled,
        hsfix_base_bpm,
        hispeed,
        ..
    } = initial_lane_speed(
        &chart,
        &timing_map,
        &mode_config,
        &InitialLaneSpeedOptions {
            hs_fix,
            speed_constraint: options.speed_constraint,
            session_mode,
            playback_rate_percent: options.playback_rate_percent,
        },
    );

    let base_judge_windows = replay_judge_windows_for_keymode_and_rule_mode(
        rule_key_mode,
        rule_mode,
        replay_player.as_ref().map(|player| player.dx_pop_judge_revision).unwrap_or_default(),
    );
    let window_rates =
        replay_player.as_ref().and_then(|player| player.judge_window_rates).unwrap_or_else(|| {
            crate::assist::judge_window_rates(options.assist, rule_mode, options.judge_constraint)
        });
    // DX keeps fixed windows. A later comparison can use the original EXPAND JUDGE settings
    // even if no other rule was selected when this recording was made.
    let configured_judge_window_rates = (!is_replay && rule_mode == RuleMode::Dx)
        .then(|| {
            crate::assist::configured_judge_window_rates(options.assist, options.judge_constraint)
        })
        .filter(|&rates| rates != window_rates);
    let base_judge_windows = replay_player
        .as_ref()
        .and_then(|player| player.kaleid.as_ref())
        .and_then(|evidence| evidence.options.get("judge_windows"))
        .and_then(|value| serde_json::from_value(value.clone()).ok())
        .unwrap_or(base_judge_windows);
    let base_judge_window = base_judge_windows.note;

    let gauge_total = if comparison_rule.is_some() {
        bmz_gameplay::gauge::gauge_total_for_comparison(&chart, scored_total_notes, rule_mode)
    } else {
        bmz_gameplay::gauge::gauge_total_for_play(&chart.metadata, scored_total_notes, rule_mode)
    };
    // 単曲時はチャートのキーモードから GaugeProperty を導出、コース時は
    // `apply_course_constraints` が CourseGaugeConstraint から決めた値を使う。
    let primary_gauge_rules = gauge_rules(
        rule_key_mode,
        rule_mode,
        options.gauge_property,
        replay_player.as_ref(),
        profile.play.assist_easy_equal_damage,
        legacy_course,
    );
    let mut gauge = GaugeState::for_play(
        gauge_type,
        gauge_auto_shift,
        gauge_total,
        scored_total_notes,
        primary_gauge_rules,
    );
    if gauge_auto_shift != GaugeAutoShiftMode::Off {
        gauge.set_bottom_shiftable_gauge(bottom_shiftable_gauge);
    }
    // Course play carries the previous chart's gauge value over; this overrides
    // the initial value computed by GaugeState::new* above.
    if let Some(values) = &initial_gauge_values {
        gauge.set_initial_values(values);
    } else if let Some(initial) = initial_gauge_value {
        gauge.set_initial_value(initial);
    }
    let opponent_gauge = battle_presentation.then(|| {
        if let Some(opponent_gauge_type) = options.opponent_gauge_override {
            GaugeState::for_play(
                opponent_gauge_type,
                GaugeAutoShiftMode::Off,
                gauge_total,
                scored_total_notes,
                primary_gauge_rules,
            )
        } else {
            gauge.clone()
        }
    });
    let opponent_score =
        battle_presentation.then(|| ScoreState::for_rule_mode(rule_key_mode, rule_mode));
    let battle_opponent =
        battle_opponent_options.zip(battle_opponent_chart).map(|(mut opponent, chart)| {
            if let Some(player) = &mut opponent.replay_player {
                player.apply_chart_start_margin(chart.metadata.start_note_margin);
            }
            let judge_algorithm = opponent
                .replay_player
                .as_ref()
                .and_then(|player| player.judge_algorithm)
                .unwrap_or(profile_judge_algorithm);
            let key_mode = chart.metadata.key_modes.rule();
            let scored_chart = opponent
                .replay_player
                .as_ref()
                .and_then(|player| player.practice_section.as_ref())
                .map_or(&chart, |section| &section.chart);
            let scored_total_notes = scored_note_count(scored_chart);
            let base_judge_windows = replay_judge_windows_for_keymode_and_rule_mode(
                key_mode,
                rule_mode,
                opponent
                    .replay_player
                    .as_ref()
                    .map(|player| player.dx_pop_judge_revision)
                    .unwrap_or_default(),
            );
            let base_judge_windows = opponent
                .replay_player
                .as_ref()
                .and_then(|player| player.kaleid.as_ref())
                .and_then(|evidence| evidence.options.get("judge_windows"))
                .and_then(|value| serde_json::from_value(value.clone()).ok())
                .unwrap_or(base_judge_windows);
            let judge_rate = if opponent.replay_player.is_some() {
                opponent.replay_judge_rate_percent
            } else {
                options.playback_rate_percent
            };
            let opponent_rates = opponent
                .replay_player
                .as_ref()
                .and_then(|player| player.judge_window_rates)
                .unwrap_or_else(|| {
                    crate::assist::judge_window_rates(
                        options.assist,
                        rule_mode,
                        options.judge_constraint,
                    )
                });
            // As above: an LR2 course stage keeps its course gauge as an opponent.
            let course = opponent
                .replay_player
                .as_ref()
                .and_then(|player| player.recorded_lr2_course)
                .filter(|_| rule_mode == RuleMode::Lr2);
            let gauge_type =
                course.map(|(_, gauge)| gauge).or(opponent.gauge).unwrap_or(gauge_type);
            let gauge_total = bmz_gameplay::gauge::gauge_total_for_play(
                &scored_chart.metadata,
                scored_total_notes,
                rule_mode,
            );
            let ghost =
                opponent.ghost.filter(|_| opponent.replay_player.is_none()).and_then(|judges| {
                    let ghost = bmz_gameplay::session::BattleGhost::new(&chart, judges);
                    if ghost.is_none() {
                        tracing::warn!(
                            "battle ghost does not match the resolved chart, using autoplay"
                        );
                    }
                    ghost
                });
            let publish_display_judgements = session_mode.uses_battle_skin() && battle_presentation;
            bmz_gameplay::session::BattleOpponentSession {
                conditional: bmz_gameplay::session::conditional::ConditionalRuntime::from_player(
                    opponent.replay_player.as_ref(),
                ),
                judge: {
                    let mut judge = JudgeEngine::new_with_window_set_algorithm_and_keymode(
                        scale_judge_windows_for_playback_rate(
                            opponent_rates.for_rank(
                                base_judge_windows,
                                judge_percent_for_play(
                                    &chart,
                                    opponent.replay_player.as_ref(),
                                    TimeUs(0),
                                    rule_mode,
                                ),
                                rule_mode,
                                key_mode,
                            ),
                            judge_rate,
                        ),
                        rule_mode,
                        judge_algorithm,
                        key_mode,
                    )
                    .with_chart_index(chart.clone());
                    judge.core.window_rates = opponent_rates;
                    judge
                },
                gauge: {
                    let rules = gauge_rules(
                        chart.metadata.key_modes.rule(),
                        rule_mode,
                        options.gauge_property,
                        opponent.replay_player.as_ref(),
                        profile.play.assist_easy_equal_damage,
                        // Courses have no opponent, but a stage replay can be one.
                        course.map(|(course, _)| course),
                    );
                    // An LR2 opponent stops after the poll that closes its
                    // gauge, so it takes the GAS setting a replay is played
                    // with: a play that GAS continued is scored to its end.
                    // A course stage replay brings that setting with it.
                    let recorded = course.and_then(|_| {
                        opponent.replay_player.as_ref()?.recorded_lr2_course_auto_shift
                    });
                    let (mode, bottom) = match recorded {
                        Some(recorded) => recorded,
                        None if rule_mode == RuleMode::Lr2 => {
                            (gauge_auto_shift, bottom_shiftable_gauge)
                        }
                        None => (GaugeAutoShiftMode::Off, bottom_shiftable_gauge),
                    };
                    let mut gauge = GaugeState::for_play(
                        gauge_type,
                        mode,
                        gauge_total,
                        scored_total_notes,
                        rules,
                    );
                    if mode != GaugeAutoShiftMode::Off {
                        gauge.set_bottom_shiftable_gauge(bottom);
                    }
                    gauge
                },
                chart,
                scored_total_notes,
                base_judge_windows,
                rule_mode,
                score: ScoreState::for_rule_mode(key_mode, rule_mode),
                autoplay: (opponent.replay_player.is_none() && ghost.is_none())
                    .then(AutoplayController::default),
                ghost,
                replay_player: opponent.replay_player,
                replay_judge_rate_percent: opponent.replay_judge_rate_percent,
                display_uses_primary_arrangement: session_mode == SessionMode::GBattle,
                publish_display_judgements,
                gauge_increase_started_at: None,
                gauge_max_started_at: None,
                full_combo_started_at: None,
                lane_keyon_started_at: std::array::from_fn(|_| Default::default()),
                lane_key_hold: std::array::from_fn(|_| Default::default()),
                lane_hcn_timer: std::array::from_fn(|_| Default::default()),
                last_hcn_gauge_at: None,
                lane_hcn_gauge_at: std::array::from_fn(|_| None),
            }
        });

    let mut audio_clock = AudioClock::stopped(options.sample_rate);
    let _ = audio_clock.set_playback_rate_percent(options.playback_rate_percent);

    let mut judge = JudgeEngine::new_with_window_set_algorithm_and_keymode(
        scale_judge_windows_for_playback_rate(
            window_rates.for_rank(
                base_judge_windows,
                judge_percent_for_play(&chart, replay_player.as_ref(), TimeUs(0), rule_mode),
                rule_mode,
                rule_key_mode,
            ),
            options.playback_rate_percent,
        ),
        rule_mode,
        judge_algorithm,
        rule_key_mode,
    )
    .with_shared_chart_index(chart_index);
    judge.core.window_rates = window_rates;
    if let Some(projection) = &replay_lane_projection {
        judge.set_scratch_lane_mask(projection.playback_scratch_lane_mask);
    }

    let result_wait_end_time = (profile.play.wait_all_notes_result && !session_mode.is_practice())
        .then(|| result_wait_end_time(&chart));
    let mut session = GameSession {
        comparisons: Vec::new(),
        comparison_only: false,
        play_end: Arc::default(),
        conditional: bmz_gameplay::session::conditional::ConditionalRuntime::from_player(
            replay_player.as_ref(),
        ),
        gauge,
        judge,
        base_judge_window,
        base_judge_windows,
        rule_mode,
        audio_clock,
        chart,
        scored_total_notes,
        assist,
        timing_map,
        input_system,
        score: ScoreState::for_rule_mode(rule_key_mode, rule_mode),
        opponent: bmz_gameplay::session::OpponentRuntime {
            score: opponent_score,
            gauge: opponent_gauge,
            independent: battle_opponent,
            ..Default::default()
        },
        course_combo_carry: initial_course_combo,
        course_combo_carry_active: initial_course_combo > 0,
        course_max_combo: initial_course_combo,
        replay_recorder: ReplayRecorder { configured_judge_window_rates, ..Default::default() },
        replay_player,
        replay_judge_rate_percent: options.playback_rate_percent,
        replay_lane_projection,
        replay_lane_mask,
        display_only_lane_mask,
        autoplay,
        recent_inputs: Vec::new(),
        lane_keyon_started_at: std::array::from_fn(|_| Default::default()),
        lane_keyoff_started_at: std::array::from_fn(|_| Default::default()),
        lane_key_hold: std::array::from_fn(|_| Default::default()),
        lane_scratch_angle_delta_ms: std::array::from_fn(|_| Default::default()),
        scratch_motion: Default::default(),
        scratch_angle_last_render_at: None,
        lane_auto_release_at: std::array::from_fn(|_| Default::default()),
        recent_judgements: Vec::new(),
        recent_display_judgements: Vec::new(),
        last_miss_judgement_time: None,
        miss_hidden_by_good_time: None,
        pending_skin_events: Vec::new(),
        next_skin_event_sequence: 0,
        result_judgements: Default::default(),
        hit_error_ring: HitErrorRing::default(),
        input_offset_auto_adjust_enabled,
        input_offset_auto_adjust,
        gauge_increase_started_at: None,
        gauge_max_started_at: None,
        full_combo_started_at: None,
        bgm_scheduler: BgmScheduler::default(),
        auto_keysound_scheduler: AutoKeysoundScheduler::default(),
        offsets: play_offsets_from_profile_for_mode(profile, input_mode),
        audio_mix: audio_mix_from_profile(profile),
        hispeed,
        // 表示上のHS値は他のフィールドが揃ってから求める。
        hispeed_change_base: hispeed,
        hispeed_mode,
        base_hispeed_mode: base_hispeed_mode(mode_config.base_hispeed),
        floating_policy: floating_policy(mode_config.floating_policy),
        normal_hispeed_level: crate::config::play::normalize_normal_hispeed_level(
            mode_config.normal_hispeed_level,
        ),
        target_green_number,
        constant_enabled,
        constant_used: constant_enabled,
        constant_fade_ms: mode_config.constant_fade_ms,
        guide_se_enabled: profile.play.guide_se,
        note_retention: profile.play.note_retention,
        // プレイスキンの確定後に app 側で設定する。
        missed_note_fall: false,
        hsfix_base_bpm,
        lr2_hispeed: !speed_locked && mode_config.base_hispeed == BaseHispeedConfig::Lr2,
        lift,
        lane_cover,
        lane_cover_visible: lanecover_enabled_from_mode_config(&mode_config),
        lane_cover_changing: false,
        lanecover_enabled: lanecover_enabled_from_mode_config(&mode_config),
        lift_enabled: mode_config.lift_enabled,
        hidden_enabled: hidden_enabled_from_mode_config(&mode_config),
        hispeed_auto_adjust: mode_config.hispeed_auto_adjust,
        hidden_cover: if speed_locked { 0.0 } else { hidden_cover_from_mode_config(&mode_config) },
        skin_offsets: skin_offsets_from_profile(profile, input_mode, session_mode),
        bga_enabled: bga_enabled_from_profile(profile, autoplay_enabled, is_replay),
        poor_bga_duration_us: poor_bga_duration_us_from_profile(profile),
        hide_misslayer_on_good: profile.play.hide_misslayer_on_good,
        play_keysound_on_miss: profile.play.play_keysound_on_miss,
        result_wait_end_time,
        bga_stretch: bga_stretch_from_profile(profile),
        show_ln_tail_cap: profile.play.show_ln_tail_cap,
        show_hidden_notes: profile.play.show_hidden_notes,
        show_replay_inputs: profile.play.show_replay_inputs,
        practice_source_hidden_notes: None,
        hide_auto_scratch_notes: profile.play.hide_auto_scratch_notes,
        auto_scratch_lanes,
        lane_hcn_timer: [None; bmz_core::lane::LANE_COUNT],
        lane_hcn_keysound_muted: [None; bmz_core::lane::LANE_COUNT],
        pending_keysounds: Vec::new(),
        pending_keysound_volumes: Vec::new(),
        hsfix_index: hsfix_index_from_option(hs_fix),
        input_timestamp_anchor: None,
        pending_mine_hits: Vec::new(),
        session_mode_index: crate::skin_extension::session_mode_index(session_mode) as u8,
        state: PlayState::Ready,
        manually_stopped: false,
        finished_early: false,
        scoring_closed_at: None,
        natural_result_settled_at: None,
        last_hcn_gauge_at: None,
        lane_hcn_gauge_at: std::array::from_fn(|_| None),
    };
    session.prepare_battle_ghost_misses();
    session.hispeed_change_base =
        crate::screens::play_snapshot::display_hispeed_for_session(&session);
    session
}

/// プレイ開始時のレーン速度。`build_game_session`と、ロード中の表示を実譜面に合わせる
/// 処理で同じ規則を使う。
struct InitialLaneSpeed {
    speed_locked: bool,
    hispeed_mode: HispeedMode,
    target_green_number: u32,
    lift: f32,
    lane_cover: f32,
    constant_enabled: bool,
    hsfix_base_bpm: f64,
    scroll_multiplier: f32,
    hispeed: f32,
}

struct InitialLaneSpeedOptions {
    hs_fix: HsFixOption,
    speed_constraint: bmz_core::course::CourseSpeedConstraint,
    session_mode: crate::select_options::SessionMode,
    playback_rate_percent: u16,
}

impl InitialLaneSpeedOptions {
    fn from_session_options(options: &PlaySessionOptions) -> Self {
        Self {
            hs_fix: options.hs_fix,
            speed_constraint: options.speed_constraint,
            session_mode: options.session_mode,
            playback_rate_percent: options.playback_rate_percent,
        }
    }
}

fn initial_lane_speed(
    chart: &PlayableChart,
    timing_map: &bmz_chart::timing::TimingMap,
    mode_config: &PlayModeConfig,
    options: &InitialLaneSpeedOptions,
) -> InitialLaneSpeed {
    let hs_fix = options.hs_fix;
    let speed_locked = options.speed_constraint == bmz_core::course::CourseSpeedConstraint::NoSpeed;
    let hispeed_mode = initial_hispeed_mode(mode_config, hs_fix, speed_locked);
    let target_green_number = mode_config.target_green_number.max(1);
    let lift = if speed_locked { 0.0 } else { lift_from_mode_config(mode_config) };
    let lane_cover = if speed_locked {
        0.0
    } else {
        crate::config::play::clamp_lane_cover_for_lift(lane_unit_to_f32(mode_config.sudden), lift)
    };
    // Practice では CONSTANT を無効にする。初期 HS も実際に使う状態で求める。
    let constant_enabled = mode_config.constant_enabled
        && options.session_mode != crate::select_options::SessionMode::Practice;
    let hsfix_base_bpm = hsfix_base_bpm_for_chart(chart, timing_map, hs_fix, constant_enabled);
    let scroll_multiplier = crate::screens::play_snapshot::current_scroll_multiplier(
        chart,
        timing_map,
        TimeUs(0),
        constant_enabled,
    );
    let hispeed = if speed_locked {
        1.0
    } else {
        initial_hispeed_for_mode(
            mode_config,
            hispeed_mode,
            target_green_number,
            // SUDDEN+無効時の保存値はFloatingの可視範囲に含めない。
            if lanecover_enabled_from_mode_config(mode_config) { lane_cover } else { 0.0 },
            lift,
            hsfix_base_bpm,
            scroll_multiplier,
            hs_fix,
            options.playback_rate_percent,
        )
    };
    InitialLaneSpeed {
        speed_locked,
        hispeed_mode,
        target_green_number,
        lift,
        lane_cover,
        constant_enabled,
        hsfix_base_bpm,
        scroll_multiplier,
        hispeed,
    }
}

/// 実譜面から求めたプレイ開始時のHSとレーンカバー。`hispeed`は実効倍率、
/// `display_hispeed`はskin表示・保存と比率方式のHS変更の基準に使う表示上の値。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InitialSessionHispeed {
    pub hispeed: f32,
    pub hispeed_mode: HispeedMode,
    pub display_hispeed: f32,
    pub lift: f32,
    pub lane_cover: f32,
    /// HS-FIXの基準BPM。LR2の表示変換係数とFloatingの再計算に使う。
    pub hsfix_base_bpm: f64,
    /// 曲頭のSCROLL × 実効SPEED。開始前の操作は表示オフセットに依存しない。
    pub scroll_multiplier: f32,
    /// READYの表示時刻でのBPMとSCROLL × 実効SPEED。
    pub display_bpm: f64,
    pub display_scroll_multiplier: f32,
    /// LR2 + HS-FIXで表示HSと実効倍率を変換する係数。それ以外は1.0。
    pub classic_hsfix_scale: f32,
}

/// `build_game_session`が作るsessionの初期HSを、sessionを作らずに求める。
pub fn initial_session_hispeed(
    chart: &PlayableChart,
    profile: &ProfileConfig,
    options: &PlaySessionOptions,
    lane_now: TimeUs,
) -> InitialSessionHispeed {
    let mode_config = profile.play_mode_config(chart.metadata.key_modes.input());
    let timing_map = bmz_chart::timing::TimingMap::from_chart_timing_events(
        chart.metadata.initial_bpm,
        &chart.timing_events,
    );
    let speed = initial_lane_speed(
        chart,
        &timing_map,
        &mode_config,
        &InitialLaneSpeedOptions::from_session_options(options),
    );
    let lr2_hispeed = !speed.speed_locked && mode_config.base_hispeed == BaseHispeedConfig::Lr2;
    let classic_hsfix_scale = crate::screens::play_snapshot::classic_hsfix_scale_for_option(
        lr2_hispeed,
        options.hs_fix,
        speed.hsfix_base_bpm,
        options.playback_rate_percent,
    );
    let display_hispeed = if speed.hispeed_mode == HispeedMode::Classic {
        crate::config::play::classic_display_hispeed(speed.hispeed, classic_hsfix_scale)
    } else {
        speed.hispeed
    };
    InitialSessionHispeed {
        hispeed: speed.hispeed,
        hispeed_mode: speed.hispeed_mode,
        display_hispeed,
        lift: speed.lift,
        lane_cover: speed.lane_cover,
        hsfix_base_bpm: speed.hsfix_base_bpm,
        scroll_multiplier: speed.scroll_multiplier,
        display_bpm: timing_map.bpm_at_time(lane_now),
        display_scroll_multiplier: if lane_now.0 <= 0 {
            speed.scroll_multiplier
        } else {
            crate::screens::play_snapshot::current_scroll_multiplier(
                chart,
                &timing_map,
                lane_now,
                speed.constant_enabled,
            )
        },
        classic_hsfix_scale,
    }
}

pub(super) fn clamp_hispeed(hispeed: f32) -> f32 {
    crate::config::play::clamp_hispeed(hispeed)
}

pub(crate) fn beatoraja_chart_last_time(chart: &PlayableChart) -> TimeUs {
    chart_last_placement_time(chart, false)
}

fn result_wait_end_time(chart: &PlayableChart) -> TimeUs {
    // Preserve BMZ's existing wait for the additional BGA layer (channel 0A).
    chart_last_placement_time(chart, true)
}

fn chart_last_placement_time(chart: &PlayableChart, include_layer2: bool) -> TimeUs {
    chart.last_placement_time(include_layer2)
}

pub(super) fn hsfix_index_from_option(option: HsFixOption) -> i32 {
    match option {
        HsFixOption::Off => 0,
        HsFixOption::StartBpm => 1,
        HsFixOption::MaxBpm => 2,
        HsFixOption::MainBpm => 3,
        HsFixOption::MinBpm => 4,
    }
}

pub(super) const fn base_hispeed_mode(base: BaseHispeedConfig) -> HispeedMode {
    match base {
        BaseHispeedConfig::Normal => HispeedMode::Normal,
        BaseHispeedConfig::Classic | BaseHispeedConfig::Lr2 => HispeedMode::Classic,
    }
}

pub(super) const fn floating_policy(policy: FloatingPolicyConfig) -> FloatingPolicy {
    match policy {
        FloatingPolicyConfig::Disabled => FloatingPolicy::Disabled,
        FloatingPolicyConfig::Toggle => FloatingPolicy::Toggle,
        FloatingPolicyConfig::Locked => FloatingPolicy::Locked,
    }
}

pub(super) fn initial_hispeed_mode(
    config: &PlayModeConfig,
    hs_fix: HsFixOption,
    speed_locked: bool,
) -> HispeedMode {
    if speed_locked {
        return HispeedMode::Classic;
    }
    match config.floating_policy {
        FloatingPolicyConfig::Disabled => base_hispeed_mode(config.base_hispeed),
        FloatingPolicyConfig::Locked => HispeedMode::Floating,
        FloatingPolicyConfig::Toggle => {
            if hs_fix == HsFixOption::Off {
                base_hispeed_mode(config.base_hispeed)
            } else {
                HispeedMode::Floating
            }
        }
    }
}

pub(super) fn hispeed_mode_index(mode: HispeedMode) -> i32 {
    match mode {
        HispeedMode::Normal | HispeedMode::Classic => 0,
        HispeedMode::Floating => 1,
    }
}

fn initial_hispeed_for_mode(
    mode_config: &PlayModeConfig,
    hispeed_mode: HispeedMode,
    target_green_number: u32,
    lane_cover: f32,
    lift: f32,
    hsfix_base_bpm: f64,
    scroll_multiplier: f32,
    hs_fix: HsFixOption,
    playback_rate_percent: u16,
) -> f32 {
    let now_bpm = crate::screens::play_snapshot::effective_bpm_for_playback_rate(
        hsfix_base_bpm,
        playback_rate_percent,
    );
    // MAIN はノーツ位置の SCROLL / SPEED を含むため、倍率を重ねて掛けない。
    let scroll_multiplier = if hs_fix == HsFixOption::MainBpm { 1.0 } else { scroll_multiplier };
    match hispeed_mode {
        HispeedMode::Classic => crate::config::play::classic_effective_hispeed(
            mode_config.hispeed,
            crate::screens::play_snapshot::classic_hsfix_scale_for_option(
                mode_config.base_hispeed == BaseHispeedConfig::Lr2,
                hs_fix,
                now_bpm,
                100,
            ),
        ),
        HispeedMode::Normal => {
            let green =
                crate::config::play::normal_hispeed_green_number(mode_config.normal_hispeed_level);
            clamp_hispeed(crate::screens::play_snapshot::hispeed_for_green_number_values(
                green as f32,
                1.0,
                now_bpm,
                scroll_multiplier,
            ))
        }
        HispeedMode::Floating => {
            let visible_max = crate::config::play::visible_lane_fraction(lane_cover, lift);
            clamp_hispeed(crate::screens::play_snapshot::hispeed_for_green_number_values(
                target_green_number as f32,
                visible_max,
                now_bpm,
                scroll_multiplier,
            ))
        }
    }
}

pub(super) fn hsfix_base_bpm_for_chart(
    chart: &PlayableChart,
    timing_map: &bmz_chart::timing::TimingMap,
    hs_fix: HsFixOption,
    constant_enabled: bool,
) -> f64 {
    match hs_fix {
        HsFixOption::Off | HsFixOption::StartBpm => chart.metadata.initial_bpm,
        HsFixOption::MinBpm => chart
            .timing_events
            .iter()
            .filter_map(|event| match event.kind {
                TimingEventKind::BpmChange { bpm } => Some(bpm),
                TimingEventKind::Stop { .. } | TimingEventKind::BpmReflection => None,
            })
            .fold(chart.metadata.initial_bpm, f64::min),
        HsFixOption::MaxBpm => chart
            .timing_events
            .iter()
            .filter_map(|event| match event.kind {
                TimingEventKind::BpmChange { bpm } => Some(bpm),
                TimingEventKind::Stop { .. } | TimingEventKind::BpmReflection => None,
            })
            .fold(chart.metadata.initial_bpm, f64::max),
        HsFixOption::MainBpm => main_bpm_for_chart(chart, timing_map, constant_enabled),
    }
}

pub(crate) fn main_bpm_for_chart(
    chart: &PlayableChart,
    timing_map: &bmz_chart::timing::TimingMap,
    constant_enabled: bool,
) -> f64 {
    let mut counted = std::collections::HashSet::new();
    let mut counts = std::collections::HashMap::<u64, u32>::new();
    let mut values = Vec::new();
    let mut count_candidate = |note_id: NoteId, tick: ChartTick, sub_tick: u32, time: TimeUs| {
        if !counted.insert(note_id) {
            return;
        }
        let bpm = timing_map.bpm_at_time(time);
        let scroll = crate::screens::play_snapshot::scroll_factor_at(
            chart,
            bmz_chart::timing::fractional_tick(tick, sub_tick),
        );
        let speed = crate::screens::play_snapshot::speed_at_note(
            &chart.speed_events,
            time,
            tick,
            sub_tick,
            constant_enabled,
        );
        if !bpm.is_finite()
            || bpm <= 0.0
            || !scroll.is_finite()
            || scroll <= 0.0
            || !speed.is_finite()
            || speed <= 0.0
        {
            return;
        }
        let value = bpm * scroll * speed;
        if !value.is_finite() || value <= 0.0 {
            return;
        }
        let key = value.to_bits();
        match counts.entry(key) {
            std::collections::hash_map::Entry::Occupied(mut count) => {
                let count = count.get_mut();
                *count = (*count).saturating_add(1);
            }
            std::collections::hash_map::Entry::Vacant(count) => {
                count.insert(1);
                values.push(value);
            }
        }
    };
    for note in chart.lane_notes.iter().flatten() {
        if matches!(note.kind, NoteKind::Tap | NoteKind::LongStart) {
            count_candidate(note.id, note.tick, note.sub_tick, note.time);
        }
    }
    for long in &chart.long_notes {
        count_candidate(long.start_note_id, long.start_tick, long.start_sub_tick, long.start_time);
    }
    values
        .into_iter()
        .max_by_key(|value| counts[&value.to_bits()])
        .unwrap_or(chart.metadata.initial_bpm)
}

/// placeholder snapshotでのHS-FIX基準BPM。`PendingPlayLaneState` と同じ値を使う。
fn placeholder_hsfix_base_bpm(
    snapshot: &bmz_render::snapshot::RenderSnapshot,
    hs_fix: HsFixOption,
) -> f64 {
    match hs_fix {
        HsFixOption::Off | HsFixOption::StartBpm | HsFixOption::MainBpm => snapshot.now_bpm,
        HsFixOption::MaxBpm => snapshot.max_bpm,
        HsFixOption::MinBpm => snapshot.min_bpm,
    }
}

pub(super) fn placeholder_hispeed_for_mode(
    mode_config: &PlayModeConfig,
    hispeed_mode: HispeedMode,
    target_green_number: u32,
    lane_cover: f32,
    lift: f32,
    now_bpm: f64,
    playback_rate_percent: u16,
    classic_hsfix_scale: f32,
) -> f32 {
    let now_bpm = crate::screens::play_snapshot::effective_bpm_for_playback_rate(
        now_bpm,
        playback_rate_percent,
    );
    match hispeed_mode {
        HispeedMode::Classic => {
            crate::config::play::classic_effective_hispeed(mode_config.hispeed, classic_hsfix_scale)
        }
        HispeedMode::Normal => {
            let green =
                crate::config::play::normal_hispeed_green_number(mode_config.normal_hispeed_level);
            clamp_hispeed(crate::screens::play_snapshot::hispeed_for_green_number_values(
                green as f32,
                1.0,
                now_bpm,
                1.0,
            ))
        }
        HispeedMode::Floating => {
            let visible_max = crate::config::play::visible_lane_fraction(lane_cover, lift);
            clamp_hispeed(crate::screens::play_snapshot::hispeed_for_green_number_values(
                target_green_number as f32,
                visible_max,
                now_bpm,
                1.0,
            ))
        }
    }
}

pub(crate) fn judge_algorithm_from_config(value: JudgeAlgorithmConfig) -> JudgeAlgorithm {
    match value {
        JudgeAlgorithmConfig::Combo => JudgeAlgorithm::Combo,
        JudgeAlgorithmConfig::Duration => JudgeAlgorithm::Duration,
        JudgeAlgorithmConfig::Lowest => JudgeAlgorithm::Lowest,
    }
}

pub(super) fn hidden_cover_from_mode_config(config: &PlayModeConfig) -> f32 {
    if config.lane_effect.hidden_enabled() { lane_unit_to_f32(config.hidden) } else { 0.0 }
}

pub(super) fn lanecover_enabled_from_mode_config(config: &PlayModeConfig) -> bool {
    config.lane_effect.sudden_enabled()
}

pub(super) fn lift_from_mode_config(config: &PlayModeConfig) -> f32 {
    if config.lift_enabled { lane_unit_to_f32(config.lift) } else { 0.0 }
}

pub(super) fn hidden_enabled_from_mode_config(config: &PlayModeConfig) -> bool {
    config.lane_effect.hidden_enabled()
}

pub(super) fn poor_bga_duration_us_from_profile(profile: &ProfileConfig) -> i64 {
    i64::from(profile.play.misslayer_duration_ms.min(5_000)) * 1_000
}

pub(super) fn bga_stretch_from_profile(profile: &ProfileConfig) -> i32 {
    match profile.play.bga_expand {
        BgaExpandConfig::Full => 0,
        BgaExpandConfig::KeepAspect => 1,
        BgaExpandConfig::Off => 8,
    }
}

pub(super) fn bga_enabled_from_profile(
    profile: &ProfileConfig,
    autoplay: bool,
    replay: bool,
) -> bool {
    match profile.play.bga {
        BgaModeConfig::On => true,
        BgaModeConfig::Auto => autoplay || replay,
        BgaModeConfig::Off => false,
    }
}

pub(super) fn skin_offsets_from_profile(
    profile: &ProfileConfig,
    key_mode: InputKeyMode,
    session_mode: SessionMode,
) -> Vec<PlaySkinOffset> {
    // 各 key mode のアクティブな編集値だけを使う。`skin.history` はスキン切替時に
    // このスロットへ復元するためのキャッシュであり、実行時に直接参照しない。
    play_skin_selection_for_session(&profile.skin, key_mode, session_mode)
        .offsets
        .iter()
        .map(|offset| PlaySkinOffset {
            id: offset.id,
            x: offset.x,
            y: offset.y,
            w: offset.w,
            h: offset.h,
            r: offset.r,
            a: offset.a,
        })
        .collect()
}
