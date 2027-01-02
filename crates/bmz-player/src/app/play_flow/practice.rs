use super::*;
use crate::app::play_preload::wait_for_previous_play_pcm;
use crate::screens::practice::PracticeProperty;
use bmz_core::key_mode::SourceKeyMode;

pub(in crate::app) struct PendingPracticeAudio {
    generation: u64,
    chart_id: i64,
    property: PracticeProperty,
    mode: bmz_core::freq::FreqAudioMode,
    cancelled: Arc<std::sync::atomic::AtomicBool>,
    rx: mpsc::Receiver<Result<PreloadedInputPlaySession>>,
}

impl PendingPracticeAudio {
    fn matches(
        &self,
        generation: u64,
        practice: &PracticeSession,
        mode: bmz_core::freq::FreqAudioMode,
    ) -> bool {
        self.generation == generation
            && self.chart_id == practice.chart_id
            && self.mode == mode
            && practice.phase == PracticePhase::Config
            && practice.property == self.property
    }
}

impl Drop for PendingPracticeAudio {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

// Direct boot and RANDOM SELECT can enter Practice before the profile switches
// to the chart. Keep transient Select gauge choices only for the same source.
fn practice_start_options(
    profile: &ProfileConfig,
    source: SourceKeyMode,
    selected: CurrentPlayOptions,
    battle_target: Option<crate::screens::play_start::BattleTarget>,
) -> (RuleMode, PlayStartOptions) {
    let settings = profile.source_options_for(source);
    let (gauge_auto_shift, bottom_shiftable_gauge) = if source == profile.active_source_mode {
        (selected.gauge_auto_shift, selected.bottom_shiftable_gauge)
    } else {
        (settings.gauge_auto_shift, settings.bottom_shiftable_gauge)
    };
    let options = PlayStartOptions {
        session_mode: SessionMode::Practice,
        autoplay: false,
        gauge: Some(selected.gauge),
        gauge_auto_shift,
        bottom_shiftable_gauge,
        arrange: ArrangeOption::Normal,
        s_random_scheme: crate::screens::play_session::SRandomScheme::from_correction(
            profile.play.s_random_correction,
        ),
        h_random_threshold_ms: Some(crate::screens::play_session::DEFAULT_H_RANDOM_THRESHOLD_MS),
        battle_target,
        ..Default::default()
    };
    (settings.rule_mode, options)
}

/// The practice defaults of a chart. Under LR2 the play reads the chart again with OpenLR2's
/// clock, rank and total, so the defaults (judge rank, graph, end time) come from that chart.
fn load_practice_defaults(
    library_db: &crate::storage::library_db::LibraryDatabase,
    profile_paths: &crate::paths::ProfilePaths,
    rule_mode: bmz_gameplay::rule::RuleMode,
    profile_gauge: GaugeTypeConfig,
    chart_id: i64,
    cli: &PracticeCliOverrides,
    verified_bytes: Option<&[u8]>,
) -> Result<PracticeChartDefaults> {
    let lr2 = rule_mode == bmz_gameplay::rule::RuleMode::Lr2;
    let random = if lr2 {
        bmz_chart::import::BmsRandomSource::Lr2Seed(0)
    } else {
        bmz_chart::import::BmsRandomSource::Seed(None)
    };
    let (source, mut import) = library_db.load_chart_source_bytes_with_verified_bytes(
        chart_id,
        random.clone(),
        verified_bytes,
    )?;
    if lr2 {
        let bytes = match verified_bytes {
            Some(bytes) => bytes.to_vec(),
            None => source.locator()?.read_bytes()?,
        };
        let (_, encoding) = library_db.chart_encoding(&source.chart.sha256)?;
        bmz_chart::import::openlr2::apply_from_bytes(
            &mut import.chart,
            &source.path,
            &bytes,
            &random,
            encoding,
        )?;
    }
    let rules = crate::screens::practice::PracticeRuleContext {
        rule_mode,
        key_mode: import.chart.metadata.key_modes.rule(),
    };
    let property = load_practice_property(
        profile_paths,
        &import.chart.identity.file_sha256,
        &import.chart,
        profile_gauge,
        rules,
        cli,
    )?;
    let title = if import.chart.metadata.title.is_empty() {
        format!("chart {chart_id}")
    } else {
        import.chart.metadata.title.clone()
    };
    let graph = crate::screens::result_model::ResultGraphCollector::default()
        .snapshot_for_result_parts(&import.chart, &Default::default(), None);
    let max_end_time_ms = crate::screens::practice::default_end_time_ms(&import.chart);
    let is_double = import.chart.layout_key_mode().is_double();
    Ok(PracticeChartDefaults {
        property,
        rules,
        title,
        sha256: import.chart.identity.file_sha256,
        graph: std::sync::Arc::new(graph),
        max_end_time_ms,
        is_double,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PracticeGamepadAction {
    Start,
    Move(bool),
    Adjust(bool),
    Ignore,
}

/// ED-rian の Practice 入力。各側の低い方のオクターブを使う。
/// side_key は 1 始まり。ホイールだけは譜面の UP (25) が下移動になる。
pub(super) fn keyboard_practice_action(side_key: usize, horizontal: bool) -> PracticeGamepadAction {
    match side_key {
        1 => PracticeGamepadAction::Start,
        7 | 11 => PracticeGamepadAction::Move(false),
        8 | 10 => PracticeGamepadAction::Move(true),
        6 => PracticeGamepadAction::Adjust(false),
        12 => PracticeGamepadAction::Adjust(true),
        25 | 26 if horizontal => PracticeGamepadAction::Adjust(side_key == 26),
        25 | 26 => PracticeGamepadAction::Move(side_key == 25),
        _ => PracticeGamepadAction::Ignore,
    }
}

pub(super) fn practice_gamepad_action(
    device: DeviceId,
    control: &PhysicalControl,
    synthesized_analog_axis: bool,
    input: Option<&PlayOptionInput>,
) -> PracticeGamepadAction {
    let Some(input) = input else { return PracticeGamepadAction::Ignore };
    let Some(resolution) = input.resolve_entry(device, control) else {
        return PracticeGamepadAction::Ignore;
    };
    if matches!(resolution.lane, Lane::Scratch | Lane::Scratch2) {
        if synthesized_analog_axis {
            return PracticeGamepadAction::Ignore;
        }
        return match resolution.scratch_direction {
            Some(ScratchDirection::Up) => PracticeGamepadAction::Move(false),
            Some(ScratchDirection::Down) => PracticeGamepadAction::Move(true),
            None => PracticeGamepadAction::Ignore,
        };
    }

    PracticeGamepadAction::Adjust(input.key_mode.side_key(resolution.lane) % 2 == 1)
}

pub(super) fn practice_analog_cursor_delta(
    device: DeviceId,
    axis: &str,
    ticks: i32,
    input: Option<&PlayOptionInput>,
) -> Option<i32> {
    if ticks == 0 {
        return None;
    }
    let input = input?;
    let control =
        PhysicalControl::GamepadButton(format!("{}{}", axis, if ticks > 0 { "+" } else { "-" }));
    let resolution = input.resolve_entry(device, &control)?;
    if !matches!(resolution.lane, Lane::Scratch | Lane::Scratch2) {
        return None;
    }
    match resolution.scratch_direction {
        Some(ScratchDirection::Up) => Some(-ticks.abs()),
        Some(ScratchDirection::Down) => Some(ticks.abs()),
        None => None,
    }
}

pub(super) fn apply_session_mode_start_policy(options: &mut PlayStartOptions) {
    if options.session_mode == SessionMode::AutoplayBattle {
        options.autoplay = true;
    }
    if let Some(target) = options.battle_target.as_ref() {
        options.resolved_target =
            Some(ResolvedTarget::from_ranking(&target.player_name, target.ex_score));
    }
}

/// Checks that `replay` can be the G-BATTLE opponent of `chart` and keeps the input of the side
/// that is played back.
pub(super) fn prepare_battle_replay(
    library_db: &crate::storage::library_db::LibraryDatabase,
    chart_id: i64,
    chart: &bmz_chart::model::PlayableChart,
    profile: &ProfileConfig,
    replay: &mut crate::storage::replay::ReplayFile,
    verified_bytes: Option<&[u8]>,
) -> Result<()> {
    // The score uses the source slot even when OpenLR2 placed a different layout.
    let settings = profile.source_options_for(chart.source_key_mode());
    let ln_policy = crate::ln_policy::score_ln_policy_for_chart(settings.ln_mode_policy, chart);
    if replay.chart_sha256_bytes()? != chart.identity.file_sha256 {
        anyhow::bail!("battle replay chart hash does not match selected chart");
    }
    if !replay.ln_policy.is_empty()
        && crate::ln_policy::LnScorePolicy::from_str_opt(&replay.ln_policy) != Some(ln_policy)
    {
        anyhow::bail!("battle replay long note policy does not match selected chart");
    }
    let rule = replay.playback_rule().unwrap_or(settings.rule_mode);
    let key_mode =
        battle_replay_key_mode(library_db, chart_id, chart, replay, rule, verified_bytes)?;
    crate::screens::play_start::normalize_battle_replay_for_key_mode(replay, key_mode)?;
    // Local battle targets load the file directly. As in replay slot playback,
    // keep the source rule on old files so RIVALCHART uses the same layout.
    replay.rule_mode.get_or_insert(rule);
    Ok(())
}

/// Validate the input in the mode the recorded chart used. An unselected
/// branch can hide 2P notes, while an empty 2P channel can make LR2 play a
/// chart listed as SP in DP. This also changes the input lanes for NORMAL,
/// MIRROR and RANDOM, even if the recording did not use FLIP.
fn battle_replay_key_mode(
    library_db: &crate::storage::library_db::LibraryDatabase,
    chart_id: i64,
    chart: &bmz_chart::model::PlayableChart,
    replay: &crate::storage::replay::ReplayFile,
    rule: RuleMode,
    verified_bytes: Option<&[u8]>,
) -> Result<SourceKeyMode> {
    use bmz_chart::import::BmsRandomSource;
    let placed = crate::screens::play_start::openlr2_placed_sides(replay).contains(&true);
    let lr2_bms = rule == RuleMode::Lr2
        && chart.metadata.source_format == bmz_chart::model::ChartSourceFormat::Bms;
    let random = if let Some(seed) = replay.lr2_seed.filter(|_| placed || lr2_bms) {
        BmsRandomSource::Lr2Seed(seed)
    } else if lr2_bms
        && (replay.bms_random_choices.is_some() || replay.bms_switch_choices.is_some())
    {
        BmsRandomSource::Choices {
            random: replay.bms_random_choices.clone().unwrap_or_default(),
            switches: replay.bms_switch_choices.clone().unwrap_or_default(),
        }
    } else if lr2_bms && replay.uses_legacy_seed_scheme() {
        BmsRandomSource::Seed(replay.arrange_seed.map(|seed| seed as u64))
    } else {
        return Ok(crate::play_key_modes::playback_source_mode(
            chart,
            rule,
            replay.lr2_read_version(),
        ));
    };
    let (source, mut import) = library_db.load_chart_source_bytes_with_verified_bytes(
        chart_id,
        random.clone(),
        verified_bytes,
    )?;
    let bytes = match verified_bytes {
        Some(bytes) if source.chart.chart_id == chart_id => bytes.to_vec(),
        _ => source.locator()?.read_bytes()?,
    };
    let (_, encoding) = library_db.chart_encoding(&source.chart.sha256)?;
    let version = replay.lr2_read_version();
    if placed {
        // A committed OpenLR2 placement always uses the scanned keys.
        return Ok(SourceKeyMode::new(version.play_key_mode(
            &import.chart,
            &source.path,
            &bytes,
            &random,
            encoding,
        )?));
    }
    // Earlier DSC recordings and dynamic branches can retain BMZ's imported
    // lanes even when the LR2 scan would have selected a different key count.
    version.read_placed(&mut import.chart, &source.path, &bytes, &random, encoding, None)?;
    Ok(import.chart.source_key_mode())
}

impl WinitApp {
    pub(super) fn route_practice_lane_control(&mut self, input: &ResolvedInput) -> bool {
        let pressed = input.pressed();
        let is_config = self
            .play
            .practice_session
            .as_ref()
            .is_some_and(|practice| practice.phase == PracticePhase::Config);
        if !is_config {
            return false;
        }
        if self.play.play_ending.is_some() {
            return true;
        }
        if pressed && self.play.play_e2_held && self.play.play_e3_held {
            self.stop_play_like_escape("E2+E3 pressed in practice configuration");
            return true;
        }
        if self.play.play_e1_held || self.play.play_e2_held {
            return false;
        }
        if !pressed || input.repeat() {
            return true;
        }

        let (Some(device), Some(control)) = (input.device(), input.physical()) else {
            return true;
        };
        let mut turbo = false;
        let action = if let Some(play) =
            self.play.play_option_input.as_ref().filter(|p| p.key_mode.is_keyboard())
        {
            let Some(lane) = input.play().and_then(ResolvedControl::lane) else {
                return true;
            };
            let mut horizontal = false;
            for (source, key) in self.input.pressed_sources() {
                if let Some(held) = play.resolve_entry(source, key) {
                    match play.key_mode.side_key(held.lane) {
                        2 => horizontal = true,
                        4 | 9 => turbo = true,
                        _ => {}
                    }
                }
            }
            keyboard_practice_action(play.key_mode.side_key(lane.lane), horizontal || turbo)
        } else {
            practice_gamepad_action(
                device,
                control,
                input.synthesized_analog_axis(),
                self.play.play_option_input.as_ref(),
            )
        };

        match action {
            PracticeGamepadAction::Start => self.start_practice_round(),
            PracticeGamepadAction::Move(forward) => {
                if let Some(practice) = &mut self.play.practice_session {
                    crate::screens::practice::move_practice_cursor(
                        &mut practice.cursor,
                        practice.is_double,
                        forward,
                    );
                }
            }
            PracticeGamepadAction::Adjust(increment) => {
                let cursor_action = self
                    .play
                    .practice_session
                    .as_mut()
                    .map(|practice| {
                        crate::screens::practice::apply_practice_cursor_horizontal(
                            &mut practice.property,
                            practice.cursor,
                            practice.is_double,
                            increment,
                            turbo,
                            practice.max_end_time_ms,
                            practice.rules,
                        )
                    })
                    .unwrap_or(crate::screens::practice::PracticeCursorAction::None);
                match cursor_action {
                    crate::screens::practice::PracticeCursorAction::None => {
                        self.refresh_practice_preview_snapshot();
                    }
                    crate::screens::practice::PracticeCursorAction::Start => {
                        self.start_practice_round();
                    }
                    crate::screens::practice::PracticeCursorAction::Leave => {
                        self.stop_play_like_escape("practice gamepad leave requested");
                    }
                }
            }
            PracticeGamepadAction::Ignore => {}
        }
        true
    }

    pub(super) fn start_chart_with_policy(
        &mut self,
        chart_id: i64,
        policy: crate::app::play_flow_launch_preload::ChartPlaySourcePolicy,
    ) {
        if self.arena_refuses_ordinary_play() {
            return;
        }
        let Some(resolved) = self.resolve_play_chart_with_policy(chart_id, policy) else {
            return;
        };
        self.select.autoplay_folder = None;
        let mut options = self.play_start_options();
        if options.session_mode.is_practice() {
            self.enter_practice_resolved(
                resolved.chart_id,
                PracticeCliOverrides::default(),
                None,
                resolved.verified_bytes,
            );
            return;
        }
        if !self.prepare_session_mode_or_show_error_with_bytes(
            resolved.chart_id,
            &mut options,
            resolved.verified_bytes.as_deref().map(Vec::as_slice),
        ) {
            return;
        }
        self.begin_decide_for_resolved_chart_with_bytes(
            resolved.chart_id,
            options,
            resolved.verified_bytes,
        );
    }

    pub(super) fn prepare_session_mode_or_show_error(
        &mut self,
        chart_id: i64,
        options: &mut PlayStartOptions,
    ) -> bool {
        self.prepare_session_mode_or_show_error_with_bytes(chart_id, options, None)
    }

    fn prepare_session_mode_or_show_error_with_bytes(
        &mut self,
        chart_id: i64,
        options: &mut PlayStartOptions,
        verified_bytes: Option<&[u8]>,
    ) -> bool {
        if options.session_mode == SessionMode::LocalBattle {
            let mode = self.skin_attempt_chart(chart_id).and_then(|chart| {
                let (_, rule) = self.play_scoring_settings(options, chart.source_key_mode()?);
                options.chart_mode(&chart, rule)
            });
            if !mode.is_some_and(SourceKeyMode::supports_local_battle)
                || self.play.active_course.is_some()
                || options.battle_target.is_some()
                || options.replay_player.is_some()
                || options.autoplay
            {
                self.show_local_battle_unavailable();
                return false;
            }
        }
        let has_battle_target = options.battle_target.is_some();
        if let Err(error) =
            self.prepare_session_mode_for_chart_with_bytes(chart_id, options, verified_bytes)
        {
            let error_text = format_error_chain(&error);
            tracing::warn!(
                chart_id,
                session_mode = options.session_mode.as_str(),
                error = %error_text,
                "session mode is unavailable for selected chart"
            );
            if has_battle_target {
                self.show_ir_battle_error(&error_text);
            } else {
                let text = Localizer::new(self.boot.profile_config.ui.locale());
                self.show_left_overlay_toast(text.text("toast-session-mode-unavailable"));
            }
            false
        } else {
            true
        }
    }

    fn prepare_session_mode_for_chart_with_bytes(
        &self,
        chart_id: i64,
        options: &mut PlayStartOptions,
        verified_bytes: Option<&[u8]>,
    ) -> Result<()> {
        apply_session_mode_start_policy(options);
        let Some(target) = options.battle_target.as_mut() else {
            return Ok(());
        };
        let chart = crate::screens::play_session::load_source_chart_for_chart_with_verified_bytes(
            &self.boot.library_db,
            chart_id,
            None,
            verified_bytes,
        )?;
        if let crate::screens::play_start::BattleTargetPlayback::Replay(replay) =
            &mut target.playback
        {
            prepare_battle_replay(
                &self.boot.library_db,
                chart_id,
                &chart,
                &self.boot.profile_config,
                replay,
                verified_bytes,
            )?;
        }
        Ok(())
    }

    pub(super) fn enter_practice(&mut self, chart_id: i64, cli: PracticeCliOverrides) {
        self.enter_practice_with_battle_target(chart_id, cli, None);
    }

    pub(super) fn enter_practice_with_battle_target(
        &mut self,
        chart_id: i64,
        cli: PracticeCliOverrides,
        battle_target: Option<crate::screens::play_start::BattleTarget>,
    ) {
        let Some(resolved) = self.resolve_play_chart(chart_id) else {
            return;
        };
        self.enter_practice_resolved(
            resolved.chart_id,
            cli,
            battle_target,
            resolved.verified_bytes,
        );
    }

    fn enter_practice_resolved(
        &mut self,
        chart_id: i64,
        cli: PracticeCliOverrides,
        battle_target: Option<crate::screens::play_start::BattleTarget>,
        verified_chart_bytes: Option<Arc<Vec<u8>>>,
    ) {
        if self.arena_refuses_ordinary_play() {
            return;
        }
        let (rule_mode, preload_options) = practice_start_options(
            &self.boot.profile_config,
            self.key_mode_for_chart(chart_id),
            self.current_select_play_options(),
            battle_target.clone(),
        );
        let defaults = match load_practice_defaults(
            &self.boot.library_db,
            &self.boot.profile_paths,
            rule_mode,
            self.select.gauge_option,
            chart_id,
            &cli,
            verified_chart_bytes.as_deref().map(Vec::as_slice),
        ) {
            Ok(defaults) => defaults,
            Err(error) => {
                tracing::error!(%error, chart_id, "failed to load practice configuration");
                return;
            }
        };
        let practice_session = PracticeSession {
            chart_id,
            chart_title: defaults.title,
            chart_sha256: defaults.sha256,
            property: defaults.property,
            rules: defaults.rules,
            phase: PracticePhase::Config,
            max_end_time_ms: defaults.max_end_time_ms,
            last_graph: defaults.graph,
            graph_start_time_ms: 0,
            is_double: defaults.is_double,
            cursor: 0,
            preview_time_ms: None,
            battle_target,
        };
        self.play.practice_session = None;
        self.result.finished_play = None;
        self.play.play_ending = None;
        self.result.result_exit = None;
        self.clear_active_course_state();

        let snapshot = self.decide_snapshot_for_chart(chart_id);
        self.begin_decide_for_chart_with_snapshot_and_bytes(
            chart_id,
            preload_options,
            snapshot,
            None,
            None,
            DecideLaunch::practice(practice_session),
            verified_chart_bytes,
        );
        tracing::info!(chart_id, "practice decide screen ready");
    }

    pub(super) fn practice_media_ready(&self) -> bool {
        self.play.practice_session.is_some()
            && self.play.preloaded_play_session.is_some()
            && self.play.pending_play_preload.is_none()
            && self.play.pending_practice_audio.is_none()
            && self.play.play_ending.is_none()
    }

    pub(super) fn begin_practice_leave_transition(&mut self, reason: &'static str) {
        if self.play.play_ending.is_some() {
            return;
        }
        self.play.pending_practice_audio = None;
        if let Some(practice) = &self.play.practice_session
            && let Err(error) = save_practice_property(
                &self.boot.profile_paths,
                &practice.chart_sha256,
                &practice.property,
            )
        {
            tracing::warn!(error = %format_args!("{error:#}"), "failed to save practice property before exit");
        }
        if let Some(active_play) = &mut self.play.active_play
            && let Err(error) = active_play.running.pause_audio()
        {
            tracing::warn!(%error, "failed to pause practice audio during exit");
        }
        self.clear_play_control_holds();
        self.stop_system_sound(crate::system_sound::SoundType::PlayReady);
        self.notify_obs_play_ended();
        let now = Instant::now();
        self.play.play_ending = Some(practice_leave_ending(now));
        self.update_play_ending_snapshot();
        tracing::info!(reason, "started practice fadeout to select");
    }

    pub(super) fn leave_practice(&mut self) {
        if let Some(practice) = &self.play.practice_session
            && let Err(error) = save_practice_property(
                &self.boot.profile_paths,
                &practice.chart_sha256,
                &practice.property,
            )
        {
            tracing::warn!(error = %format_args!("{error:#}"), "failed to save practice property on exit");
        }
        if !self.commit_active_play_lane_state_to_profile() {
            self.commit_pending_play_lane_state_to_profile();
        }
        self.play.practice_session = None;
        self.select.autoplay_folder = None;
        self.play.practice_chart_zero_time = None;
        self.play.active_play = None;
        self.play.pending_play_start = None;
        self.play.preloaded_play_session = None;
        self.invalidate_play_preload();
        self.play.play_option_input = None;
        self.clear_play_control_holds();
        self.play.play_media_cache = None;
        self.play.play_ending = None;
        self.result.finished_play = None;
        self.play.play_ready_sound_started_at = None;
        self.play.play_ready_last_control_hold_at = None;
        self.audio.draining_audio = None;
        self.clear_play_meta_image_state();
        self.play.last_play_snapshot = None;
        self.discard_cli_play_on_select();
        self.reload_select_items();
        self.reload_skin_for_scene_entry(SkinKind::Select);
        self.restart_select_scene_timers();
        tracing::info!("left practice mode");
    }

    pub(super) fn start_practice_round(&mut self) {
        if self.arena_refuses_ordinary_play() {
            return;
        }
        if !self.practice_media_ready() {
            tracing::debug!("practice start ignored: media not ready");
            return;
        }
        self.play.presentation.enter();
        let (chart_id, property, chart_sha256) = {
            let Some(practice) = &mut self.play.practice_session else {
                return;
            };
            if let Some(preloaded) = &self.play.preloaded_play_session {
                practice.rules = crate::screens::practice::PracticeRuleContext::for_chart(
                    preloaded.preloaded.score_key.rule_mode,
                    &preloaded.preloaded.chart,
                );
                clamp_practice_property(
                    &mut practice.property,
                    &preloaded.preloaded.chart,
                    practice.rules,
                );
                practice.max_end_time_ms =
                    crate::screens::practice::default_end_time_ms(&preloaded.preloaded.chart);
            }
            (practice.chart_id, practice.property.clone(), practice.chart_sha256)
        };
        if let Err(error) =
            save_practice_property(&self.boot.profile_paths, &chart_sha256, &property)
        {
            tracing::warn!(error = %format_args!("{error:#}"), "failed to save practice property");
        }
        let Some(preloaded) = self.play.preloaded_play_session.as_ref() else {
            return;
        };
        let mut preloaded = preloaded.clone_loaded_resources();
        let mode = self.boot.profile_config.play.freq_audio_mode;
        let rate = property.playback_rate_percent;
        preloaded.session_options.freq_audio_mode = mode;
        self.audio.draining_audio = None;
        self.play.pending_practice_audio = None;
        if mode != bmz_core::freq::FreqAudioMode::Speed || rate == 100 {
            let result = preloaded
                .preloaded
                .audio
                .prepare_chart_audio(&preloaded.preloaded.chart, mode, rate, || false)
                .map(|()| preloaded);
            self.install_practice_audio(chart_id, &property, result);
            return;
        }
        let audio_preparation = self.play.play_audio_preparation.clone();
        let previous_pcm = self.play.previous_play_pcm.clone();
        let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let worker_cancelled = cancelled.clone();
        let (tx, rx) = mpsc::channel();
        let spawn =
            thread::Builder::new().name(format!("practice-audio-{chart_id}")).spawn(move || {
                let cancelled = || worker_cancelled.load(Ordering::Relaxed);
                if let Err(error) = wait_for_previous_play_pcm(previous_pcm.as_ref(), cancelled) {
                    let _ = tx.send(Err(error));
                    return;
                }
                let _guard = audio_preparation.lock().unwrap_or_else(|error| error.into_inner());
                let result = preloaded.preloaded.audio.prepare_chart_audio(
                    &preloaded.preloaded.chart,
                    mode,
                    rate,
                    cancelled,
                );
                let _ = tx.send(result.map(|()| preloaded));
            });
        if let Err(error) = spawn {
            self.install_practice_audio(chart_id, &property, Err(error.into()));
            return;
        }
        self.play.pending_practice_audio = Some(Box::new(PendingPracticeAudio {
            generation: self.play.play_preload_generation,
            chart_id,
            property,
            mode,
            cancelled,
            rx,
        }));
    }

    pub(in crate::app) fn poll_practice_audio(&mut self) {
        let Some(pending) = self.play.pending_practice_audio.take() else { return };
        if self.play.play_ending.is_some()
            || self.play.practice_session.as_ref().is_none_or(|practice| {
                !pending.matches(
                    self.play.play_preload_generation,
                    practice,
                    self.boot.profile_config.play.freq_audio_mode,
                )
            })
        {
            return;
        }
        let result = match pending.rx.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => {
                self.play.pending_practice_audio = Some(pending);
                return;
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                Err(anyhow::anyhow!("practice audio worker disconnected"))
            }
        };
        self.install_practice_audio(pending.chart_id, &pending.property, result);
    }

    fn install_practice_audio(
        &mut self,
        chart_id: i64,
        property: &PracticeProperty,
        result: Result<PreloadedInputPlaySession>,
    ) {
        let preloaded = match result {
            Ok(preloaded) => preloaded,
            Err(error) => {
                tracing::error!(chart_id, %error, "failed to prepare practice audio");
                self.show_play_toast(format!("Practice audio: {error:#}"));
                return;
            }
        };
        self.play.practice_chart_zero_time =
            Some(practice_chart_zero_time(property, self.play_skin_playstart_offset()));
        if let Some(practice) = &mut self.play.practice_session {
            practice.phase = PracticePhase::Playing;
        }
        let prepared_winit = prepare_practice_winit_play_session_from_preloaded(
            &self.boot.profile_config,
            property,
            preloaded,
        );
        // Exclusive output を含め、前ラウンドの出力streamを新しいstreamより先に解放する。
        self.audio.draining_audio = None;
        match self.open_prepared_winit_play_session(prepared_winit) {
            Ok(active_play) => {
                self.install_active_play(chart_id, active_play);
                self.play.pending_play_start = None;
                tracing::info!(chart_id, "practice round started");
            }
            Err(error) => {
                tracing::error!(%error, chart_id, "failed to open practice play session");
                self.show_play_toast(format!("Practice audio: {error:#}"));
                self.play.practice_chart_zero_time = None;
                if let Some(practice) = &mut self.play.practice_session {
                    practice.phase = PracticePhase::Config;
                }
            }
        }
    }

    pub(super) fn finish_practice_round(&mut self) {
        let (chart_id, chart_sha256, property) = {
            let Some(practice) = &self.play.practice_session else {
                return;
            };
            (practice.chart_id, practice.chart_sha256, practice.property.clone())
        };
        if let Err(error) =
            save_practice_property(&self.boot.profile_paths, &chart_sha256, &property)
        {
            tracing::warn!(error = %format_args!("{error:#}"), "failed to save practice property after round");
        }
        self.commit_active_play_lane_state_to_profile();
        if let Some(mut started) = self.play.active_play.take() {
            let graph = started.running.result_graph.snapshot_for_source(&started.running.gameplay);
            if let Some(practice) = &mut self.play.practice_session {
                practice.last_graph = std::sync::Arc::new(graph);
                practice.graph_start_time_ms = property.start_time_ms;
                practice.preview_time_ms = None;
            }
            self.capture_play_media_cache_from_running(chart_id, &mut started.running);
            let mut audio = started.running.audio;
            audio.mark_draining();
            self.audio.draining_audio = Some(audio);
        }
        self.clear_play_control_holds();
        self.play.play_ending = None;
        self.result.finished_play = None;
        self.play.play_ready_sound_started_at = None;
        self.play.play_ready_last_control_hold_at = None;
        self.play.practice_chart_zero_time = None;
        if let Some(practice) = &mut self.play.practice_session {
            practice.phase = PracticePhase::Config;
        }

        let battle_target =
            self.play.practice_session.as_ref().and_then(|practice| practice.battle_target.clone());
        let (_, mut preload_options) = practice_start_options(
            &self.boot.profile_config,
            self.key_mode_for_chart(chart_id),
            self.current_select_play_options(),
            battle_target,
        );
        let key_modes = self
            .play
            .preloaded_play_session
            .as_ref()
            .filter(|preloaded| preloaded.chart_id == chart_id)
            .map_or_else(
                || self.planned_key_modes_for_chart(chart_id, &preload_options),
                |preloaded| preloaded.preloaded.chart.metadata.key_modes,
            );
        let key_mode = key_modes.input();
        self.activate_play_profile(key_mode, &mut preload_options);
        let session_options = play_session_options_from_start(
            &self.play_session_app_config(),
            preload_options.clone(),
        );
        let mut snapshot = self
            .play
            .last_play_snapshot
            .clone()
            .unwrap_or_else(|| self.decide_snapshot_for_chart(chart_id));
        crate::screens::play_session::apply_placeholder_session_visuals(
            &mut snapshot,
            &self.boot.profile_config,
            key_modes,
            &session_options,
        );
        let mut pending_play_start = PendingPlayStart::from_snapshot(
            chart_id,
            preload_options,
            &snapshot,
            &self.boot.profile_config,
            key_modes,
            session_options.gamepad_slots,
        );
        pending_play_start.lane.lane_cover_changing = self.play_lane_value_changing();
        pending_play_start.lane.apply_to_snapshot(&mut snapshot);
        self.play.play_option_input = Some(PlayOptionInput::new(
            key_mode,
            pending_play_start.visual_input.binding.clone(),
            &self.boot.profile_config.input,
            session_options.gamepad_slots,
        ));
        self.play.last_play_snapshot = Some(snapshot);
        self.play.pending_play_start = Some(pending_play_start);
        self.refresh_practice_preview_snapshot();
        tracing::info!(chart_id, "practice round finished; reused resources for configuration");
    }

    /// 設定中の開始位置へ Play skin の譜面表示を移動する。
    ///
    /// preload が保持する変換済み譜面を参照するだけで、音源・画像・動画の
    /// reload は行わない。beatoraja の Practice `LaneRenderer` と同じく
    /// 設定中だけ hispeed 1.0 と秒線/BPMガイドを使う。
    pub(super) fn refresh_practice_preview_snapshot(&mut self) {
        if self.play.play_ending.is_some() {
            return;
        }
        if let Some(practice) = self.play.practice_session.as_mut()
            && practice.phase == PracticePhase::Config
            && let Some(preloaded) = self.play.preloaded_play_session.as_ref()
            && preloaded.chart_id == practice.chart_id
        {
            practice.rules = crate::screens::practice::PracticeRuleContext::for_chart(
                preloaded.preloaded.score_key.rule_mode,
                &preloaded.preloaded.chart,
            );
        }
        let (chart_id, start_time_ms) = {
            let Some(practice) = self.play.practice_session.as_ref() else {
                return;
            };
            if practice.phase != PracticePhase::Config
                || practice.preview_time_ms == Some(practice.property.start_time_ms)
            {
                return;
            }
            (practice.chart_id, practice.property.start_time_ms)
        };
        let Some(preloaded) = self
            .play
            .preloaded_play_session
            .as_ref()
            .filter(|preloaded| preloaded.chart_id == chart_id)
        else {
            return;
        };

        let mut preview_session = crate::screens::play_session::build_game_session(
            Arc::clone(&preloaded.preloaded.chart),
            &self.boot.profile_config,
            preloaded.session_options.clone(),
        );
        preview_session.hispeed = 1.0;
        let chart_now = TimeUs(i64::from(start_time_ms) * 1_000);
        let mut snapshot = build_render_snapshot_with_target_and_bga_frames_cached(
            &preview_session,
            chart_now,
            &[],
            None,
            None,
            None,
            &self.play.bga_preload.frames,
            &preloaded.preloaded.render_snapshot_cache,
        );
        snapshot.practice_mode = true;
        snapshot.practice_preview = true;
        snapshot.rule_mode_index =
            crate::skin_extension::rule_mode_index(preloaded.preloaded.score_key.rule_mode);
        snapshot.ln_score_policy_index = Some(crate::skin_extension::ln_score_policy_index(
            preloaded.preloaded.score_key.ln_policy,
        ));
        snapshot.score_save_enabled = false;
        snapshot.skin_attempt.merge_known(preloaded.preloaded.skin_attempt);
        // The preview rebuilds the chart view, but keeps this Practice entry's
        // saved records even when scrubbing the start time or repeating a round.
        if let Some(previous) = &self.play.last_play_snapshot {
            snapshot.skin_attempt.chart_records = previous.skin_attempt.chart_records;
        }
        apply_play_arrange_to_snapshot(&mut snapshot, &preloaded.preloaded.applied_arrange);
        snapshot.stagefile_background = self.play.play_stagefile_loaded;
        snapshot.stagefile_image_size = self.play.play_stagefile_size;
        snapshot.backbmp_background = self.play.play_backbmp_loaded;
        self.apply_profile_fast_slow_filter(&mut snapshot);
        self.apply_play_table_text(&mut snapshot);
        self.play.last_play_snapshot = Some(snapshot);
        if let Some(practice) = self.play.practice_session.as_mut()
            && practice.chart_id == chart_id
            && practice.phase == PracticePhase::Config
        {
            practice.preview_time_ms = Some(start_time_ms);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bmz_core::freq::FreqAudioMode;
    use bmz_core::key_mode::InputKeyMode;

    #[test]
    fn practice_options_follow_the_requested_chart_before_decide() {
        let mut profile = ProfileConfig::new_default("test", "Test", 1);
        profile.activate_play_mode(InputKeyMode::K5);
        profile.play.rule_mode = RuleMode::Dx;
        profile.play.gauge_auto_shift = GaugeAutoShiftConfig::BestClear;
        profile.play.bottom_shiftable_gauge = BottomShiftableGaugeConfig::Normal;
        profile.activate_play_mode(InputKeyMode::K7);
        profile.play.rule_mode = RuleMode::Beatoraja;
        let mut selected = select_play_options_from_profile(&profile.play);
        selected.gauge_auto_shift = GaugeAutoShiftConfig::Continue;
        selected.bottom_shiftable_gauge = BottomShiftableGaugeConfig::Easy;

        let (rule, options) = practice_start_options(&profile, SourceKeyMode::K5, selected, None);
        assert_eq!(rule, RuleMode::Dx);
        assert_eq!(options.gauge_auto_shift, GaugeAutoShiftConfig::BestClear);
        assert_eq!(options.bottom_shiftable_gauge, BottomShiftableGaugeConfig::Normal);
        let (rule, options) = practice_start_options(&profile, SourceKeyMode::K7, selected, None);
        assert_eq!(rule, RuleMode::Beatoraja);
        assert_eq!(options.gauge_auto_shift, selected.gauge_auto_shift);
        assert_eq!(options.bottom_shiftable_gauge, selected.bottom_shiftable_gauge);
    }

    #[test]
    fn battle_replay_checks_the_source_chart_ln_policy_instead_of_the_cursor() {
        let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
        let mut boot = data.boot();
        let path = data.paths.data_dir.join("battle.bms");
        std::fs::write(&path, "#BPM 120\n#WAV01 a.wav\n#00151:0101\n").unwrap();
        let imported =
            crate::storage::import::import_chart_file(&mut boot.library_db, &path, None, None, 0)
                .unwrap();
        let chart = imported.chart;
        assert_eq!(chart.source_key_mode(), SourceKeyMode::K5);
        let mut profile = ProfileConfig::new_default("test", "Test", 1);
        profile.activate_play_mode(InputKeyMode::K5);
        profile.play.ln_mode_policy = LnPolicySetting::ForceCn;
        profile.activate_play_mode(InputKeyMode::K7);
        profile.play.ln_mode_policy = LnPolicySetting::ForceLn;
        let mut replay = crate::storage::replay::ReplayFile::new(
            chart.identity.file_sha256,
            1,
            None,
            ArrangeOption::Normal,
            None,
            None,
            vec![],
        );
        replay.ready_holds.push(bmz_core::replay::ReplayReadyHold {
            lane: Lane::Key1,
            started_at: TimeUs(-100_000),
            alternate_scratch: false,
            scratch_direction: None,
        });
        replay.ln_policy = "ForceCn".into();
        let check = |replay: &mut crate::storage::replay::ReplayFile| {
            prepare_battle_replay(
                &boot.library_db,
                imported.chart_id,
                &chart,
                &profile,
                replay,
                None,
            )
        };
        check(&mut replay).unwrap();
        replay.ln_policy = "ForceLn".into();
        let error = check(&mut replay).unwrap_err();
        assert!(error.to_string().contains("long note policy"));
    }

    /// The practice defaults of `text` under `rule_mode`, from a library DB holding the chart. `saved`
    /// is a practice property already saved for the chart.
    fn defaults_of(
        text: &str,
        rule_mode: bmz_gameplay::rule::RuleMode,
        saved: Option<&PracticeProperty>,
    ) -> PracticeChartDefaults {
        use crate::bootstrap::profile_tests::ProfileTestDir;
        let data = ProfileTestDir::new();
        let mut boot = data.boot();
        let path = boot.app_paths.data_dir.join("practice.bms");
        std::fs::write(&path, text).unwrap();
        let imported = bmz_chart::import::import_bms_chart_with_random_source(
            &path,
            bmz_chart::import::BmsRandomSource::Seed(None),
            true,
        )
        .unwrap();
        let id = boot
            .library_db
            .upsert_chart_import(&crate::storage::library_db::ChartImportRecord {
                root_id: None,
                file_path: &path,
                file_size: text.len() as u64,
                modified_at: 1,
                scanned_at: 1,
                chart: &imported.chart,
            })
            .unwrap();
        if let Some(saved) = saved {
            crate::screens::practice::save_practice_property(
                &boot.profile_paths,
                &imported.chart.identity.file_sha256,
                saved,
            )
            .unwrap();
        }
        load_practice_defaults(
            &boot.library_db,
            &boot.profile_paths,
            rule_mode,
            GaugeTypeConfig::Normal,
            id,
            &PracticeCliOverrides::default(),
            None,
        )
        .unwrap()
    }

    /// The judge rank percent of `#RANK`/`value` of an LR2 play of a 7 key chart.
    fn lr2_percent(value: i32) -> i32 {
        bmz_gameplay::judge::window::judge_rank_spec_to_percent_optional_for_keymode_and_rule_mode(
            Some(bmz_chart::model::JudgeRankSpec {
                value,
                kind: bmz_chart::model::JudgeRankKind::BmsRank,
            }),
            bmz_core::key_mode::RuleKeyMode::K7,
            bmz_gameplay::rule::RuleMode::Lr2,
        )
    }

    /// O6-B1a: LR2 reads `#RANK` and not `#DEFEXRANK`: the practice default is EASY (`#RANK 3`),
    /// as the play without practice.
    #[test]
    fn o6_b1a_the_default_rank_of_lr2_is_the_rank_line() {
        use bmz_gameplay::rule::RuleMode;
        let text = "#BPM 120\n#WAV01 a.wav\n#RANK 3\n#DEFEXRANK 100\n#00111:01\n";
        let defaults = defaults_of(text, RuleMode::Lr2, None);
        assert_eq!(defaults.property.judgerank, lr2_percent(3));
        assert_ne!(defaults.property.judgerank, lr2_percent(2));
    }

    /// O6-B1b: only `#DEFEXRANK 67`: LR2 does not read it, so the default is the one of a chart
    /// without a rank line (what the play of the chart has).
    #[test]
    fn o6_b1b_a_defexrank_alone_is_not_read_by_lr2() {
        use bmz_gameplay::rule::RuleMode;
        let with =
            defaults_of("#BPM 120\n#WAV01 a.wav\n#DEFEXRANK 67\n#00111:01\n", RuleMode::Lr2, None);
        let without = defaults_of("#BPM 120\n#WAV01 a.wav\n#00111:01\n", RuleMode::Lr2, None);
        assert_eq!(with.property.judgerank, without.property.judgerank);
    }

    /// O6-B1c: Beatoraja reads `#DEFEXRANK` first, as before.
    #[test]
    fn o6_b1c_beatoraja_keeps_the_defexrank() {
        use bmz_gameplay::rule::RuleMode;
        let text = "#BPM 120\n#WAV01 a.wav\n#RANK 3\n#DEFEXRANK 100\n#00111:01\n";
        let beatoraja = defaults_of(text, RuleMode::Beatoraja, None);
        let lr2 = defaults_of(text, RuleMode::Lr2, None);
        assert_ne!(beatoraja.property.judgerank, lr2.property.judgerank);
    }

    /// O6-B1d: a saved practice property is kept.
    #[test]
    fn o6_b1d_a_saved_property_keeps_its_rank() {
        use bmz_gameplay::rule::RuleMode;
        let text = "#BPM 120\n#WAV01 a.wav\n#RANK 3\n#DEFEXRANK 100\n#00111:01\n";
        let saved = PracticeProperty { judgerank: 77, ..Default::default() };
        let defaults = defaults_of(text, RuleMode::Lr2, Some(&saved));
        assert_eq!(defaults.property.judgerank, 77);
    }

    /// O6-B1e: a chart whose origin shifts: the end time default and the graph follow the re-read
    /// chart's times (one measure later, 2000 ms at 120 BPM), not BMZ's.
    #[test]
    fn o6_b1e_the_end_time_follows_the_reread_chart() {
        use bmz_gameplay::rule::RuleMode;
        let text = "#BPM 120\n#WAV01 a.wav\n#00031:01\n#00211:01\n";
        let lr2 = defaults_of(text, RuleMode::Lr2, None);
        let beatoraja = defaults_of(text, RuleMode::Beatoraja, None);
        assert_eq!(lr2.max_end_time_ms, beatoraja.max_end_time_ms + 2_000);
    }

    #[test]
    fn practice_audio_result_requires_the_current_configuration_and_generation() {
        let mut practice = PracticeSession {
            chart_id: 1,
            chart_sha256: [0; 32],
            chart_title: String::new(),
            property: PracticeProperty { playback_rate_percent: 300, ..Default::default() },
            rules: crate::screens::practice::PracticeRuleContext {
                key_mode: bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7).rule(),
                rule_mode: bmz_gameplay::rule::RuleMode::Beatoraja,
            },
            phase: PracticePhase::Config,
            max_end_time_ms: 10_000,
            last_graph: Arc::default(),
            graph_start_time_ms: 0,
            is_double: false,
            cursor: 0,
            preview_time_ms: None,
            battle_target: None,
        };
        let (_, rx) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let pending = PendingPracticeAudio {
            generation: 4,
            chart_id: 1,
            property: practice.property.clone(),
            mode: FreqAudioMode::Speed,
            cancelled: cancelled.clone(),
            rx,
        };
        assert!(pending.matches(4, &practice, FreqAudioMode::Speed));
        assert!(!pending.matches(5, &practice, FreqAudioMode::Speed));
        assert!(!pending.matches(4, &practice, FreqAudioMode::Unprocessed));
        practice.property.playback_rate_percent = 200;
        assert!(!pending.matches(4, &practice, FreqAudioMode::Speed));
        drop(pending);
        assert!(cancelled.load(Ordering::Relaxed));
    }

    #[test]
    fn next_practice_round_waits_for_the_retired_callback_pcm() {
        use bmz_audio::{command::AudioEngineHandle, engine::AudioEngine, sample::DecodedSample};
        use bmz_core::ids::SoundId;

        let mut chart = crate::app::tests::app_test_chart();
        chart.sounds.push(bmz_chart::model::SoundAssetRef {
            id: SoundId(0),
            path: "key.wav".into(),
            slice: None,
        });
        let mut raw = AudioEngine::new(8_000);
        raw.insert_sample(
            SoundId(0),
            DecodedSample { channels: 1, sample_rate: 8_000, frames: vec![0.25; 80] },
        );
        let mut first = raw.clone_loaded_samples();
        first.prepare_chart_audio(&chart, FreqAudioMode::Speed, 50, || false).unwrap();
        let previous = first.samples.stretch_pcm_release().unwrap();
        let owner = AudioEngineHandle::new(first);
        let retired_callback = owner.processor();
        drop(owner);
        assert!(!previous.is_released());
        assert!(wait_for_previous_play_pcm(Some(&previous), || true).is_err());

        thread::scope(|scope| {
            let (waiting_tx, waiting_rx) = mpsc::channel();
            let (next, chart, previous) = (&mut raw, &chart, &previous);
            let worker = scope.spawn(move || {
                wait_for_previous_play_pcm(Some(previous), || {
                    let _ = waiting_tx.send(());
                    false
                })
                .unwrap();
                next.prepare_chart_audio(chart, FreqAudioMode::Speed, 50, || false).unwrap();
            });
            waiting_rx.recv_timeout(Duration::from_secs(2)).unwrap();
            assert!(!previous.is_released());
            drop(retired_callback);
            worker.join().unwrap();
        });
        assert!(previous.is_released());
        assert_eq!(raw.chart_audio_settings(), (FreqAudioMode::Speed, 50));
    }
}
