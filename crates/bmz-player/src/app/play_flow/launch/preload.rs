use super::*;
use crate::app::difficulty_table_memberships::{ChartTableHashes, decide_memberships};
use crate::storage::replay::BeatorajaReplayLayout;
use bmz_core::key_mode::InputKeyMode;
use bmz_core::key_mode::SourceKeyMode;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum ChartPlaySourcePolicy {
    /// Normal path-based single-chart selection: refresh the library entry in place
    /// when the file at the selected path changed on disk.
    AutoRefreshOnHashChange,
    /// Hash-pinned selection (difficulty table, course, replay, IR battle, etc.):
    /// require an exact SHA-256 match and never substitute a modified chart.
    RequireExactHash,
}

#[derive(Debug, Clone)]
pub(in crate::app) struct ResolvedPlayChart {
    pub chart_id: i64,
    pub sha256: [u8; 32],
    pub verified_bytes: Option<Arc<Vec<u8>>>,
}

fn refresh_select_chart_rows_from_db(
    select_items: &mut [SelectItem],
    updated_chart: &ChartListItem,
    library_db: &LibraryDatabase,
    score_db: &ScoreDatabase,
    ln_policy: LnPolicySetting,
    rule_mode: RuleMode,
) {
    let score_key = ScoreKey::with_options(
        updated_chart.sha256,
        crate::ln_policy::score_ln_policy(ln_policy, updated_chart.ln_profile),
        crate::select_options::DoubleOptionScoreBucket::Off,
        rule_mode,
    );
    let best_score = score_db
        .best_score_map_for_charts(&[score_key])
        .map_err(|error| {
            tracing::warn!(
                chart_id = updated_chart.chart_id,
                %error,
                "failed to reload best score after chart refresh"
            );
            error
        })
        .ok()
        .and_then(|mut map| map.remove(&score_key));
    let last_played_at = score_db
        .last_played_times_for_charts(&[score_key])
        .map_err(|error| {
            tracing::warn!(
                chart_id = updated_chart.chart_id,
                %error,
                "failed to reload last played time after chart refresh"
            );
            error
        })
        .ok()
        .and_then(|mut map| map.remove(&score_key));
    let replay_slots = score_db
        .replay_slots_for_charts(&[score_key])
        .map_err(|error| {
            tracing::warn!(
                chart_id = updated_chart.chart_id,
                %error,
                "failed to reload replay slots after chart refresh"
            );
            error
        })
        .ok()
        .and_then(|mut rows| rows.pop())
        .map(|summary| summary.replay_slots)
        .unwrap_or([false; 4]);
    let chart_analysis = library_db
        .chart_analysis_summaries_by_chart_ids(&[updated_chart.chart_id])
        .map_err(|error| {
            tracing::warn!(
                chart_id = updated_chart.chart_id,
                %error,
                "failed to reload chart analysis after chart refresh"
            );
            error
        })
        .ok()
        .and_then(|mut map| map.remove(&updated_chart.chart_id));

    for item in select_items {
        if let SelectItem::Chart(row) = item
            && row.chart.as_ref().is_some_and(|chart| chart.chart_id == updated_chart.chart_id)
        {
            row.chart = Some(updated_chart.clone());
            row.has_document = updated_chart.has_document;
            row.chart_analysis = chart_analysis.clone();
            row.best_score = best_score.clone();
            row.last_played_at = last_played_at;
            row.replay_slots = replay_slots;
        }
    }
}

impl WinitApp {
    pub(super) fn resolve_play_chart(&mut self, chart_id: i64) -> Option<ResolvedPlayChart> {
        self.resolve_play_chart_with_policy(chart_id, ChartPlaySourcePolicy::RequireExactHash)
    }

    pub(super) fn resolve_play_chart_with_policy(
        &mut self,
        chart_id: i64,
        policy: ChartPlaySourcePolicy,
    ) -> Option<ResolvedPlayChart> {
        let resolved = match policy {
            ChartPlaySourcePolicy::AutoRefreshOnHashChange => {
                self.boot.library_db.verify_or_refresh_chart_source(chart_id, now_unix_seconds())
            }
            ChartPlaySourcePolicy::RequireExactHash => {
                self.boot.library_db.verified_chart_source_with_bytes(chart_id)
            }
        };
        match resolved {
            Ok(verified) => {
                if verified.refreshed {
                    tracing::info!(
                        chart_id = verified.source.chart.chart_id,
                        path = %verified.source.path.display(),
                        title = %verified.source.chart.title,
                        "chart file changed on disk; refreshed library entry before playback"
                    );
                    self.on_chart_source_refreshed(&verified.source.chart);
                }
                Some(ResolvedPlayChart {
                    chart_id: verified.source.chart.chart_id,
                    sha256: verified.source.chart.sha256,
                    verified_bytes: verified.verified_bytes,
                })
            }
            Err(error) => {
                tracing::warn!(chart_id, error = %format_error_chain(&error), "chart is unavailable");
                let mut args = FluentArgs::new();
                args.set("error", format!("{error:#}"));
                self.show_left_overlay_toast(
                    Localizer::new(self.boot.profile_config.ui.locale())
                        .format("toast-chart-unavailable", &args),
                );
                None
            }
        }
    }

    fn on_chart_source_refreshed(&mut self, updated_chart: &ChartListItem) {
        self.invalidate_play_preload();
        self.play.play_media_cache = None;
        self.select.select_assets.invalidate_library();
        self.invalidate_select_folder_summaries();
        self.invalidate_difficulty_table_memberships();
        self.select.details.get_mut().invalidate();
        self.select.replay_slot_cache.replace(None);
        *self.select.lr2_select_cache.get_mut() = Default::default();
        let source = self
            .boot
            .profile_config
            .source_options_for(updated_chart.source_key_mode().unwrap_or(SourceKeyMode::K7));
        refresh_select_chart_rows_from_db(
            &mut self.select.select_items,
            updated_chart,
            &self.boot.library_db,
            &self.boot.score_db,
            source.ln_mode_policy,
            source.rule_mode,
        );
        self.reload_select_items();
    }

    pub(super) fn begin_decide_for_chart(&mut self, chart_id: i64, options: PlayStartOptions) {
        let Some(resolved) = self.resolve_play_chart(chart_id) else {
            return;
        };
        self.begin_decide_for_resolved_chart_with_bytes(
            resolved.chart_id,
            options,
            resolved.verified_bytes,
        );
    }

    pub(super) fn begin_decide_for_resolved_chart(
        &mut self,
        chart_id: i64,
        options: PlayStartOptions,
    ) {
        self.begin_decide_for_resolved_chart_with_bytes(chart_id, options, None);
    }

    pub(super) fn begin_decide_for_resolved_chart_with_bytes(
        &mut self,
        chart_id: i64,
        mut options: PlayStartOptions,
        verified_chart_bytes: Option<Arc<Vec<u8>>>,
    ) {
        self.prepare_chart_play_options(chart_id, &mut options);
        let snapshot = self.decide_snapshot_for_chart(chart_id);
        self.begin_decide_for_chart_with_snapshot_and_bytes(
            chart_id,
            options,
            snapshot,
            None,
            None,
            DecideLaunch::Play,
            verified_chart_bytes,
        );
    }

    pub(super) fn prepare_chart_play_options(&self, chart_id: i64, options: &mut PlayStartOptions) {
        let source = self.key_mode_for_chart(chart_id);
        if source != self.boot.profile_config.active_source_mode
            && self.play.active_course.is_none()
            && options.replay_player.is_none()
        {
            let settings = self.boot.profile_config.source_options_for(source);
            options.target = target_option_from_profile(settings.target);
            options.gauge_auto_shift = settings.gauge_auto_shift;
            options.bottom_shiftable_gauge = settings.bottom_shiftable_gauge;
        }
        self.normalize_key_mode_conversion_options(chart_id, options);
        if options.session_mode == SessionMode::LocalBattle {
            // Changing the source slot can restore a solo IR target. The
            // local opponent is already the target, regardless of the slot.
            options.target = TargetOption::None;
            options.resolved_target = None;
            return;
        }
        self.resolve_play_target_from_cache(chart_id, options);
        self.apply_rival_play_overrides(chart_id, options);
    }

    fn apply_rival_play_overrides(&self, chart_id: i64, options: &mut PlayStartOptions) {
        if self.boot.profile_config.cli_play.as_ref().is_some_and(|state| {
            state.0.seed.is_some()
                || ["arrange", "arrange-2p", "double-option"]
                    .iter()
                    .any(|key| state.0.values.contains_key(*key))
        }) {
            // An explicit CLI chart layout takes priority over profile rival replication.
            return;
        }
        if options.session_mode.is_practice()
            || options.replay_player.is_some()
            || self.play.active_course.is_some()
        {
            return;
        }
        let Some(chart) = self
            .boot
            .library_db
            .list_charts_by_ids(&[chart_id])
            .ok()
            .and_then(|mut charts| charts.pop())
        else {
            return;
        };
        let source = self
            .boot
            .profile_config
            .source_options_for(chart.source_key_mode().unwrap_or(SourceKeyMode::K7));
        let key_mode = chart.mode_for_rule(source.rule_mode).unwrap_or(SourceKeyMode::K7);
        let replication = self.boot.profile_config.rival.chart_replication_mode;

        // KEY4 G-BATTLE target is an explicit per-play choice and must win over
        // the persistent rival selected with KEY7.
        if let Some(arrangement) =
            options.battle_target.as_ref().map(|target| target.playback.arrangement())
        {
            apply_battle_target_replication(options, &arrangement, replication, key_mode);
            return;
        }

        if options.session_mode != SessionMode::Normal
            || options.autoplay
            || options.key_mode_conversion.applies_to(key_mode)
        {
            return;
        }
        let policy = crate::ln_policy::score_ln_policy(source.ln_mode_policy, chart.ln_profile);
        let ln_mode = crate::screens::select_ir::rian_ln_mode_for_chart(chart.ln_profile, policy);
        let double_option = options.double_option.normalize_for_key_mode(key_mode).score_bucket();
        let key = ScoreKey::with_options(chart.sha256, policy, double_option, source.rule_mode);
        if let Some(target) = self.select.select_ir.local_rival_target_for(key) {
            options.resolved_target = Some(target);
            return;
        }
        let Some(score) = self.select.select_ir.active_rival_score(key, ln_mode).cloned() else {
            // beatoraja: 選択ライバルが未プレイなら通常ターゲットへ戻す。
            return;
        };
        if let Some(name) = self.select.select_ir.active_rival_display_name() {
            options.resolved_target = Some(ResolvedTarget::new(name, score.ex_score));
        }

        apply_rival_score_replication(options, &score, replication, key_mode);
    }

    pub(super) fn begin_course_decide_for_chart(
        &mut self,
        chart_id: i64,
        mut options: PlayStartOptions,
        course_title: &str,
        chart_metadata: ChartListItem,
    ) {
        self.normalize_key_mode_conversion_options(chart_id, &mut options);
        self.resolve_play_target_from_cache(chart_id, &mut options);
        let mut snapshot = self.decide_snapshot_for_chart_with_metadata(chart_id, &chart_metadata);
        self.apply_course_skin_context(&mut snapshot);
        let title_override =
            DecideTitleOverride { title: course_title.to_string(), subtitle: String::new() };
        self.begin_decide_for_chart_with_snapshot(
            chart_id,
            options,
            snapshot,
            Some(title_override),
            Some(chart_metadata),
            DecideLaunch::Play,
        );
    }

    pub(super) fn begin_decide_for_chart_with_snapshot(
        &mut self,
        chart_id: i64,
        options: PlayStartOptions,
        snapshot: RenderSnapshot,
        title_override: Option<DecideTitleOverride>,
        chart_metadata: Option<ChartListItem>,
        launch: DecideLaunch,
    ) {
        self.begin_decide_for_chart_with_snapshot_and_bytes(
            chart_id,
            options,
            snapshot,
            title_override,
            chart_metadata,
            launch,
            None,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn begin_decide_for_chart_with_snapshot_and_bytes(
        &mut self,
        chart_id: i64,
        options: PlayStartOptions,
        mut snapshot: RenderSnapshot,
        title_override: Option<DecideTitleOverride>,
        chart_metadata: Option<ChartListItem>,
        launch: DecideLaunch,
        verified_chart_bytes: Option<Arc<Vec<u8>>>,
    ) {
        // Pre-import placeholder only: resolve the same AUTO fallback / FORCE
        // priority as preload and account for Battle here. The running session
        // replaces this with a count derived from the imported source chart.
        let chart_metadata = chart_metadata.or_else(|| self.play_skin_chart(chart_id));
        self.apply_pending_chart_scoring(&mut snapshot, chart_metadata.as_ref(), &options);
        // Begin chart/audio work before waiting for the Decide skin or loading
        // presentation images. The options and source copy are fixed above.
        let preparation_started_at = Instant::now();
        self.start_play_preload_with_bytes(chart_id, options.clone(), verified_chart_bytes);
        // Play can decode behind Decide. Only Play entry waits for its own skin.
        (snapshot.skin_attempt, snapshot.best_ex_score) =
            self.queue_play_skin_for_chart(chart_id, &options, chart_metadata.as_ref(), None);
        let play_skin_key_mode = snapshot.skin_attempt.keys.modes().map_or_else(
            || self.play_skin_key_mode_for_chart(chart_id, &options),
            |modes| modes.input(),
        );
        snapshot.note_display_duration_ms = Self::configured_note_display_duration_ms(
            &self.boot.profile_config.play_mode_config(play_skin_key_mode),
        );
        snapshot.effective_target_name =
            ResolvedTarget::prepared_chart_name(options.resolved_target.as_ref(), options.target);
        let hashes = match &chart_metadata {
            Some(chart) => ChartTableHashes { sha256: Some(chart.sha256), md5: Some(chart.md5) },
            None => ChartTableHashes::from_snapshot(&snapshot),
        };
        snapshot.difficulty_tables =
            decide_memberships(&self.boot, hashes, self.play.active_course.is_some());
        if let Some(player) = &options.local_battle {
            let profile = &self.boot.profile_config;
            let mode = profile.play_mode_config(play_skin_key_mode);
            snapshot.arrange = options.arrange.as_str().to_owned();
            snapshot.arrange_2p = options.arrange_2p.as_str().to_owned();
            snapshot.gauge_type = crate::config::play::gauge_type_from_config(
                options.gauge.unwrap_or(profile.play.gauge),
            ) as i32;
            snapshot.lanecover_enabled = mode.lane_effect.sudden_enabled();
            snapshot.hidden_enabled = mode.lane_effect.hidden_enabled();
            snapshot.judge_timing_auto_adjust = profile.judge.visual_offset_auto_adjust;
            let player = player.snapshot_for_source(
                self.key_mode_for_chart(chart_id),
                play_skin_key_mode,
                options.assist.auto_scratch,
            );
            snapshot.opponent =
                Some(bmz_render::snapshot::OpponentRenderSnapshot::for_local_player(player));
        }
        // Only a branch, replay or mode change can replace the scanned rank.
        // Let the Decide decoder share Play's chart notification in those cases.
        let needs_chart_rank = chart_metadata.as_ref().is_none_or(|chart| chart.has_bms_random)
            || options.replay_player.is_some()
            || options.key_mode_conversion != KeyModeConversionConfig::Off;
        self.reload_decide_skin_for_chart(&snapshot, needs_chart_rank);
        // All workers now run while STAGEFILE/BACKBMP are prepared. Keep the
        // initial Play snapshot stable while the Decide skin finishes asynchronously.
        if let Some(chart) = &chart_metadata {
            self.prepare_play_meta_image_textures_from_chart(chart);
        } else {
            self.prepare_play_meta_image_textures(chart_id);
        }
        self.request_scene_skin(SkinKind::Decide);
        tracing::info!(
            chart_id,
            presentation_prepare_ms = preparation_started_at.elapsed().as_millis(),
            "decide presentation prepared while play preload runs"
        );
        let now = Instant::now();
        self.play.pending_decide = Some(Box::new(DecideTransition {
            chart_id,
            options,
            launch,
            started_at: now,
            fadeout_started_at: None,
            cancel: false,
            exit: DecideExit::Fadeout,
            snapshot,
            title_override,
        }));
    }

    pub(super) fn start_play_preload(&mut self, chart_id: i64, options: PlayStartOptions) -> u64 {
        self.start_play_preload_with_bytes(chart_id, options, None)
    }

    pub(super) fn start_play_preload_with_bytes(
        &mut self,
        chart_id: i64,
        mut options: PlayStartOptions,
        verified_chart_bytes: Option<Arc<Vec<u8>>>,
    ) -> u64 {
        // Every play entry starts here, a frame before the view leaves Select.
        self.jobs.song_scan.pause.set_paused(true);
        self.normalize_key_mode_conversion_options(chart_id, &mut options);
        self.resolve_play_target_from_cache(chart_id, &mut options);
        let viewer_library = self.select_viewer.as_ref().map(|viewer| Arc::clone(&viewer.cleanup));
        let library_db_path = viewer_library
            .as_ref()
            .map_or(&self.boot.app_paths.library_db, |cleanup| &cleanup.path)
            .clone();
        let source =
            PlayPreloadSource::Import { library_db_path, viewer_library, verified_chart_bytes };
        let generation = self.spawn_play_preload(chart_id, options, source);
        // Wait for the same prepared manifest used by audio before loading BGA.
        self.play.bga_preload.begin_unresolved(chart_id);
        generation
    }

    pub(super) fn invalidate_play_preload(&mut self) {
        self.play.pending_practice_audio = None;
        if let Some(pending) = &self.play.pending_play_preload {
            pending.skin_chart_state.finish(Err("play preload cancelled".into()));
        }
        if self.play.pending_play_preload.is_some()
            || self.play.preloaded_play_session.is_some()
            || self.play.active_play.is_none()
        {
            self.skin.skin_pipeline.bump_generation(SkinKind::Play);
            self.skin.skin_pipeline.set_pending(SkinKind::Play, false);
            self.skin.last_play_skin_signature = None;
        }
        self.play.play_preload_generation = self.play.play_preload_generation.wrapping_add(1);
        self.play.pending_play_preload = None;
        self.play.pending_course_stage_launch = None;
        // 裏で完成して退避していた結果も無効化する (decide キャンセル / 譜面差し替え)。
        self.play.preloaded_play_session = None;
        self.invalidate_chart_bga_texture_preload();
    }

    /// select_items に持っている `ChartListItem.mode` から KeyMode を引く。
    /// コース行から開始した譜面など select_items に Chart 行が無い場合は DB を参照し、
    /// 未知 / 見つからない場合だけデフォルトの 7K を返す。
    pub(super) fn key_mode_for_chart(&self, chart_id: i64) -> SourceKeyMode {
        self.chart_modes_for_start(chart_id, None).0
    }

    /// The original mode selects profile settings. A DSC chart can use nine keys without
    /// looking up the rule a second time in a different profile slot.
    pub(super) fn chart_modes_for_start(
        &self,
        chart_id: i64,
        options: Option<&PlayStartOptions>,
    ) -> (SourceKeyMode, SourceKeyMode) {
        let resolve = |chart: &ChartListItem| {
            let source = chart.source_key_mode().unwrap_or(SourceKeyMode::K7);
            if !chart.lr2_dsc {
                return (source, source);
            }
            let actual = if let Some(options) = options {
                let (_, rule) = self.play_scoring_settings(options, source);
                options.chart_mode(chart, rule)
            } else {
                chart.mode_for_rule(self.boot.profile_config.source_options_for(source).rule_mode)
            };
            (source, actual.unwrap_or(source))
        };
        if self.select_viewer.is_none()
            && let Some(chart) = self.select.select_items.iter().find_map(|item| match item {
                SelectItem::Chart(row) => row
                    .chart
                    .as_ref()
                    .filter(|c| c.chart_id == chart_id && c.source_key_mode().is_some()),
                _ => None,
            })
        {
            return resolve(chart);
        }
        match self.play_library().list_charts_by_ids(&[chart_id]) {
            Ok(charts) => {
                charts.last().map(resolve).unwrap_or((SourceKeyMode::K7, SourceKeyMode::K7))
            }
            Err(error) => {
                tracing::warn!(chart_id, %error, "failed to load chart key_mode for play skin");
                (SourceKeyMode::K7, SourceKeyMode::K7)
            }
        }
    }

    /// One request feeds the slot, Lua properties and score lookup. Replacing a
    /// planned request keeps its preload generation, but changes the signature
    /// whenever the resolved chart needs a different skin or different refs.
    pub(super) fn queue_play_skin_for_chart(
        &mut self,
        chart_id: i64,
        options: &PlayStartOptions,
        metadata: Option<&ChartListItem>,
        prepared: Option<&PreparedPlayChart>,
    ) -> (bmz_render::snapshot::SkinAttemptState, Option<u32>) {
        let fallback = metadata.is_none().then(|| self.skin_attempt_chart(chart_id)).flatten();
        let chart = metadata.or(fallback.as_ref());
        let mut attempt =
            chart.map(|row| self.skin_attempt_from_options(row, options)).unwrap_or_default();
        let score_key = if let Some(prepared) = prepared {
            attempt.merge_known(prepared.skin_attempt);
            Some(prepared.score_key)
        } else {
            chart.map(|row| self.play_skin_score_key_for_chart(row, options))
        };
        let input = attempt.keys.modes().map_or_else(
            || self.play_skin_key_mode_for_chart(chart_id, options),
            |modes| modes.input(),
        );
        let profile = &self.boot.profile_config;
        let hs_fix = hs_fix_option_from_profile(profile.play_mode_config(input).hs_fix);
        attempt.hsfix_index = Some(crate::skin_extension::hsfix_index(hs_fix));
        let best = self.play_entry_best(score_key);
        attempt.best_score_options = best.as_ref().and_then(|best| best.play_options);
        let best_ex_score = best.as_ref().map(|best| best.ex_score);
        let mut runtime = lua_runtime_state_for_play(
            options,
            profile.play.auto_play,
            best_ex_score,
            &profile.display_name,
            prepared
                .map(|p| p.chart.profile_key_mode())
                .or_else(|| chart.and_then(ChartListItem::source_key_mode))
                .unwrap_or(profile.active_source_mode),
            attempt,
        );
        let selection = play_skin_selection_for_session(&profile.skin, input, options.session_mode);
        if crate::skin_loader::is_lr2_skin_path(Path::new(selection.path)) {
            let clear = best.as_ref().and_then(|best| ClearType::from_label(&best.clear_type));
            apply_lr2_best_clear_load_options(&mut runtime, clear);
        }
        self.apply_play_chart_lua_load_state(chart_id, options, &mut runtime);
        if let Some(prepared) = prepared {
            apply_chart_hashes_lua_load_state(
                &mut runtime,
                Some(prepared.chart.identity.file_md5),
                Some(prepared.chart.identity.file_sha256),
            );
        }
        self.spawn_play_skin_decode_for(input, options.session_mode, runtime);
        (attempt, best_ex_score)
    }

    pub(super) fn play_entry_best(
        &self,
        score_key: Option<ScoreKey>,
    ) -> Option<crate::storage::score_db::BestScoreSummary> {
        let key = score_key?;
        match self.boot.score_db.best_scores_for_charts(&[key]) {
            Ok(mut rows) => rows.pop(),
            Err(error) => {
                tracing::warn!(%error, "failed to load best score for play skin");
                None
            }
        }
    }

    pub(super) fn skin_attempt_chart(&self, chart_id: i64) -> Option<ChartListItem> {
        if self.select_viewer.is_some() {
            return self.play_skin_chart(chart_id);
        }
        self.select
            .select_items
            .iter()
            .find_map(|item| match item {
                SelectItem::Chart(row) => {
                    row.chart.as_ref().filter(|chart| chart.chart_id == chart_id).cloned()
                }
                _ => None,
            })
            .or_else(|| self.play_skin_chart(chart_id))
    }

    pub(super) fn skin_attempt_from_options(
        &self,
        chart: &ChartListItem,
        options: &PlayStartOptions,
    ) -> bmz_render::snapshot::SkinAttemptState {
        let scoring = self
            .play_scoring_settings(options, chart.source_key_mode().unwrap_or(SourceKeyMode::K7));
        Self::planned_skin_attempt(chart, options, &self.boot.profile_config, scoring)
    }

    fn planned_skin_attempt(
        chart: &ChartListItem,
        options: &PlayStartOptions,
        profile: &ProfileConfig,
        (ln_policy_setting, rule): (LnPolicySetting, RuleMode),
    ) -> bmz_render::snapshot::SkinAttemptState {
        let source_key_mode = match options.chart_mode(chart, rule) {
            Some(mode) => mode,
            None => return bmz_render::snapshot::SkinAttemptState::default(),
        };
        let ln_policy = crate::ln_policy::course_score_ln_policy(
            ln_policy_setting,
            options.ln_mode_override,
            chart.ln_profile,
        );
        let applied = options.key_options().resolve(source_key_mode);
        let gauge = options.gauge.unwrap_or(profile.play.gauge);
        bmz_render::snapshot::SkinAttemptState {
            ghost_display: profile.play.ghost_display.min(3),
            display_rule_index: None,
            best_score_options: None,
            keys: bmz_render::snapshot::SkinKeyState::Planned(bmz_render::snapshot::SkinPlayKeys {
                modes: applied.modes(),
                flip: applied.double_option() == DoubleOption::Flip,
                seven_to_nine_pattern: options.seven_to_nine_pattern.value(),
                seven_to_nine_type: options.seven_to_nine_type.value(),
            }),
            source_ln_profile_bits: Some(crate::skin_extension::source_ln_profile_bits(
                chart.ln_profile,
            )),
            session_mode_index: Some(crate::skin_extension::session_mode_index(
                options.session_mode,
            )),
            hsfix_index: Some(crate::skin_extension::hsfix_index(options.hs_fix)),
            gauge_auto_shift_index: Some(crate::skin_extension::gauge_auto_shift_index(
                crate::config::play::gauge_auto_shift_from_config(gauge, options.gauge_auto_shift),
            )),
            bottom_shiftable_gauge_index: Some(
                crate::skin_extension::bottom_shiftable_gauge_index(
                    crate::config::play::bottom_shiftable_gauge_from_config(
                        options.bottom_shiftable_gauge,
                    ),
                ),
            ),
            judge_algorithm_index: Some(crate::skin_extension::judge_algorithm_index(
                crate::screens::play_session::judge_algorithm_from_config(
                    profile
                        .source_options_for(chart.source_key_mode().unwrap_or(source_key_mode))
                        .judge_algorithm,
                ),
            )),
            ln_mode_index: Some(crate::skin_extension::effective_ln_mode_index(
                chart.ln_profile,
                ln_policy,
            )),
            has_bga: Some(chart.has_bga),
            has_random_sequence: Some(chart.has_bms_random),
        }
    }

    pub(super) fn planned_key_modes_for_chart(
        &self,
        chart_id: i64,
        options: &PlayStartOptions,
    ) -> bmz_core::key_mode::PlayKeyModes {
        options.key_options().resolve(self.chart_modes_for_start(chart_id, Some(options)).1).modes()
    }

    pub(super) fn play_skin_key_mode_for_chart(
        &self,
        chart_id: i64,
        options: &PlayStartOptions,
    ) -> InputKeyMode {
        self.planned_key_modes_for_chart(chart_id, options).input()
    }

    /// Decide and direct Play entry use the same recorded settings until the
    /// worker publishes the transformed chart, including its actual branch.
    pub(super) fn apply_pending_chart_scoring(
        &self,
        snapshot: &mut RenderSnapshot,
        chart: Option<&ChartListItem>,
        options: &PlayStartOptions,
    ) -> Option<ScoreKey> {
        let key = chart.map(|chart| self.play_skin_score_key_for_chart(chart, options));
        let rule = key.map_or_else(
            || self.play_scoring_settings(options, self.boot.profile_config.active_source_mode).1,
            |key| key.rule_mode,
        );
        snapshot.rule_mode_index = crate::skin_extension::rule_mode_index(rule);
        snapshot.ln_score_policy_index =
            key.map(|key| crate::skin_extension::ln_score_policy_index(key.ln_policy));
        if let (Some(chart), Some(key)) = (chart, key) {
            apply_planned_chart_metrics(snapshot, chart, options, key);
        }
        snapshot.judge_rank = snapshot
            .judge_rank
            .map(|rank| bmz_gameplay::judge::window::loaded_judge_percent(rank, rule));
        key
    }

    pub(super) fn apply_play_chart_lua_load_state(
        &self,
        chart_id: i64,
        options: &PlayStartOptions,
        state: &mut bmz_skin::LuaLoadRuntimeState,
    ) {
        let chart = self.play_skin_chart(chart_id);
        // The worker supplies the selected, transformed chart's facts before Lua runs.
        // Keep the signature independent of whether on_chart has arrived yet.
        apply_chart_length_lua_load_state(state, None);
        let (_, rule) = self.play_scoring_settings(
            options,
            chart
                .as_ref()
                .and_then(|c| c.source_key_mode())
                .unwrap_or(self.boot.profile_config.active_source_mode),
        );
        apply_scoring_rule_lua_load_state(state, rule, None, None);
        let (primary, secondary, fallback) =
            self.table_text_context_for_chart_with_metadata(chart_id, chart.as_ref()).as_tuple();
        state.text_values.extend([(1001, primary), (1002, secondary), (1003, fallback)]);
        apply_chart_hashes_lua_load_state(
            state,
            chart.as_ref().map(|chart| chart.md5),
            chart.as_ref().map(|chart| chart.sha256),
        );
    }

    pub(super) fn play_skin_chart(&self, chart_id: i64) -> Option<ChartListItem> {
        self.play_library().list_charts_by_ids(&[chart_id]).ok().and_then(|mut charts| charts.pop())
    }

    fn play_skin_previous_best_ex_score_for_chart(
        &self,
        chart: &ChartListItem,
        score_key: ScoreKey,
    ) -> Option<u32> {
        match self.boot.score_db.best_ex_score(score_key) {
            Ok(score) => score,
            Err(error) => {
                tracing::warn!(chart_id = chart.chart_id, %error, "failed to load best score for play skin");
                None
            }
        }
    }

    fn play_skin_score_key_for_chart(
        &self,
        chart: &ChartListItem,
        options: &PlayStartOptions,
    ) -> ScoreKey {
        let (ln_policy_setting, rule_mode) = self
            .play_scoring_settings(options, chart.source_key_mode().unwrap_or(SourceKeyMode::K7));
        let source_key_mode = options.chart_mode(chart, rule_mode).unwrap_or(SourceKeyMode::K7);
        play_skin_score_key(
            chart.sha256,
            chart.ln_profile,
            source_key_mode,
            options,
            ln_policy_setting,
            rule_mode,
        )
    }

    pub(super) fn resolve_play_target_from_cache(
        &self,
        chart_id: i64,
        options: &mut PlayStartOptions,
    ) {
        if options.resolved_target.as_ref().is_some_and(ResolvedTarget::has_adopted_score)
            || !options.target.uses_ir_ranking()
        {
            return;
        }
        let rival_count = match options.target {
            TargetOption::RivalTop | TargetOption::RivalNext | TargetOption::RivalIndex(_) => {
                crate::screens::select_ir::selectable_rival_ids(&self.boot.profile_config).len()
            }
            _ => 0,
        };
        options.resolved_target = ResolvedTarget::ranking_fallback(options.target, rival_count);
        if self.viewer_mode {
            return;
        }
        let Some(chart) = self
            .boot
            .library_db
            .list_charts_by_ids(&[chart_id])
            .ok()
            .and_then(|mut rows| rows.pop())
        else {
            return;
        };
        let Some(provider) =
            crate::ir::provider_key::primary_provider_config(&self.boot.profile_config.ir)
        else {
            return;
        };
        if crate::ir::kaleid::select_ranking_block_reason(provider, &chart.kaleid).is_some() {
            return;
        }
        let key = self.play_skin_score_key_for_chart(&chart, options);
        let filter = if crate::ir::bms_ir::is_bms_ir_config(provider) {
            // Keep known targets available to the skin at load time. When a
            // branch or assist can change the count, wait for the prepared chart.
            if ranking_needs_prepared_chart(options, self.boot.profile_config.cli_auto_scratch()) {
                return;
            }
            let source = chart.source_key_mode().unwrap_or(SourceKeyMode::K7);
            let Some(total_notes) = crate::ir::ranking::library_total_notes(
                &chart,
                key.ln_policy,
                key.double_option,
                options.key_options().resolve(source).conversion(),
            ) else {
                return;
            };
            Some(crate::ir::ranking::BmsIrChartFilter {
                md5: Some(chart.md5),
                total_notes: Some(total_notes),
                ln_policy: key.ln_policy,
                double_option: key.double_option,
                rule_mode: key.rule_mode,
            })
        } else {
            None
        };
        if let Some(target) = self.select.select_ir.resolved_target_for_filter(
            &self.boot.profile_config.ir,
            chart.sha256,
            filter,
            options.target,
            self.play_skin_previous_best_ex_score_for_chart(&chart, key),
        ) {
            options.resolved_target = Some(target);
        }
    }

    pub(super) fn normalize_key_mode_conversion_options(
        &self,
        chart_id: i64,
        options: &mut PlayStartOptions,
    ) {
        normalize_key_mode_conversion(
            self.chart_modes_for_start(chart_id, Some(options)).1,
            options,
        );
    }

    pub(super) fn open_prepared_winit_play_session(
        &self,
        prepared: PreparedInputPlaySession,
    ) -> Result<StartedInputPlaySession> {
        let runtime = self.audio.audio_runtime.as_ref().context("audio output is not available")?;
        open_prepared_winit_play_session(&self.boot.score_db, runtime, prepared)
    }

    pub(super) fn play_output_sample_rate(&self) -> u32 {
        self.audio
            .audio_runtime
            .as_ref()
            .map(AudioRuntime::sample_rate)
            .unwrap_or(self.boot.app_config.audio.sample_rate)
    }

    pub(super) fn play_session_app_config(&self) -> AppConfig {
        let mut app_config = self.boot.app_config.clone();
        app_config.audio.sample_rate = self.play_output_sample_rate();
        // 進行中のプレー (Practice の次のラウンド、クイックリトライを含む) は、開始時の
        // 割り当てを引き継ぐ。選曲へ戻ったあとの次のプレーから現在の割り当てを使う。
        let slots =
            self.play_session_gamepad_slots().map(|slots| slots.slot_device_ids).unwrap_or_else(
                || resolve_gamepad_runtime_slots(&app_config.input, self.gamepad.as_ref()),
            );
        app_config.input.gamepad_slot_runtime_device_ids = slots.map(|id| id.map(|id| id.0));
        app_config
    }

    /// ウィンドウと renderer surface の準備後、初回シーン描画に合わせて共有
    /// cpal ストリームを開く。
    /// 起動ロード中に音声デバイスを start して、デバイス側の初期化音が先に鳴るのを避ける。
    /// scene transition sound の発火前に system audio を用意し、PulseAudio backend で
    /// corked stream の内部
    /// worker だけが動き続ける状態を避ける。
    pub(super) fn decide_snapshot_for_chart(&self, chart_id: i64) -> RenderSnapshot {
        if self.select_viewer.is_some() {
            return self.decide_snapshot_for_chart_metadata(
                chart_id,
                self.play_skin_chart(chart_id).map(|chart| (chart, None)),
            );
        }
        let metadata = chart_snapshot_metadata_for_chart(
            &self.select.select_items,
            chart_id,
            |chart_id| {
                self.boot
                    .library_db
                    .list_charts_by_ids(&[chart_id])
                    .map_err(|error| {
                        tracing::warn!(%error, chart_id, "failed to load chart metadata for play snapshot");
                        error
                    })
                    .ok()
                    .and_then(|mut charts| charts.pop())
            },
        );
        self.decide_snapshot_for_chart_metadata(chart_id, metadata)
    }

    pub(super) fn decide_snapshot_for_chart_with_metadata(
        &self,
        chart_id: i64,
        chart: &ChartListItem,
    ) -> RenderSnapshot {
        self.decide_snapshot_for_chart_metadata(chart_id, Some((chart.clone(), None)))
    }

    fn decide_snapshot_for_chart_metadata(
        &self,
        chart_id: i64,
        metadata: Option<(ChartListItem, Option<u32>)>,
    ) -> RenderSnapshot {
        let source = self.boot.profile_config.source_options_for(
            metadata
                .as_ref()
                .and_then(|(chart, _)| chart.source_key_mode())
                .unwrap_or(self.boot.profile_config.active_source_mode),
        );
        let mut snapshot = RenderSnapshot {
            rule_mode_index: crate::skin_extension::rule_mode_index(source.rule_mode),
            ..RenderSnapshot::default()
        };
        let chart_hint = metadata.as_ref().map(|(chart, _)| chart);
        if let Some((chart, best_ex_score)) = &metadata {
            snapshot.ln_score_policy_index = Some(crate::skin_extension::ln_score_policy_index(
                crate::ln_policy::score_ln_policy(source.ln_mode_policy, chart.ln_profile),
            ));
            let total_notes = chart.scored_total_notes_for_setting(source.ln_mode_policy);
            let rule = self
                .play
                .active_course
                .as_ref()
                .map_or(source.rule_mode, |course| course.rule_mode);
            apply_chart_metadata_to_snapshot(
                &mut snapshot,
                chart,
                total_notes,
                *best_ex_score,
                rule,
            );
        }
        let (primary, secondary, fallback) =
            self.table_text_context_for_chart_with_metadata(chart_id, chart_hint).as_tuple();
        snapshot.table_text_primary = primary;
        snapshot.table_text_secondary = secondary;
        snapshot.table_text_fallback = fallback;
        snapshot
    }
}

fn ranking_needs_prepared_chart(options: &PlayStartOptions, cli_auto_scratch: bool) -> bool {
    let mut assist = options.assist;
    // Display-only overlays never change the ranking.
    assist.judge_area = false;
    assist.mark_note = false;
    let mut arrangement = bmz_gameplay::session::AssistRuntime::default();
    crate::assist::merge_arrange_assist_level(
        &mut arrangement,
        options.arrange,
        options.arrange_2p,
    );
    cli_auto_scratch
        || assist.auto_scratch
        || assist.any_enabled()
        || !arrangement.score_update_enabled()
        || options.beatoraja_replay_layout.is_some()
        || options.replay_player.as_ref().is_some_and(|p| p.recorded_judge_assist)
}

#[test]
fn ranking_target_can_be_loaded_early_with_display_only_assists() {
    let mut options = PlayStartOptions::default();
    options.assist.judge_area = true;
    options.assist.mark_note = true;
    assert!(!ranking_needs_prepared_chart(&options, false));
    assert!(ranking_needs_prepared_chart(&options, true));
    options.assist.auto_scratch = true;
    assert!(ranking_needs_prepared_chart(&options, false));
    options.assist.auto_scratch = false;
    options.arrange = ArrangeOption::HRandom;
    assert!(ranking_needs_prepared_chart(&options, false));
}

fn play_skin_score_key(
    chart_sha256: [u8; 32],
    ln_profile: crate::ln_policy::ChartLnProfile,
    source_key_mode: SourceKeyMode,
    options: &PlayStartOptions,
    ln_policy_setting: LnPolicySetting,
    rule_mode: RuleMode,
) -> ScoreKey {
    let double_option = options.key_options().resolve(source_key_mode).double_option();
    let ln_policy = crate::ln_policy::course_score_ln_policy(
        ln_policy_setting,
        options.ln_mode_override,
        ln_profile,
    );
    ScoreKey::with_options(chart_sha256, ln_policy, double_option.score_bucket(), rule_mode)
}

fn apply_planned_chart_metrics(
    snapshot: &mut RenderSnapshot,
    chart: &ChartListItem,
    options: &PlayStartOptions,
    score_key: ScoreKey,
) {
    let source = options.chart_mode(chart, score_key.rule_mode).unwrap_or(SourceKeyMode::K7);
    let applied = options.key_options().resolve(source);
    snapshot.total_notes =
        chart.scored_total_notes(score_key.ln_policy).saturating_mul(applied.note_multiplier());
    snapshot.judge_rank =
        Some(chart.judge_percent_for_key_mode(applied.modes().rule(), score_key.rule_mode));
}

pub(in crate::app) fn rival_arrange_options(
    score: &crate::storage::network_db::IrRivalScoreRecord,
) -> (ArrangeOption, ArrangeOption, DoubleOption) {
    if !score.arrange_1p.trim().is_empty() {
        return (
            arrange_option_from_rian(&score.arrange_1p),
            arrange_option_from_rian(&score.arrange_2p),
            double_option_from_rian(&score.double_option),
        );
    }
    let packed = score.play_option.max(0);
    (
        arrange_option_from_beatoraja_id(packed % 10),
        arrange_option_from_beatoraja_id((packed / 10) % 10),
        if (packed / 100) % 10 == 1 { DoubleOption::Flip } else { DoubleOption::Off },
    )
}

/// KEY7: the selected rival's options, and with RIVALCHART its seeds, for this play.
fn apply_rival_score_replication(
    options: &mut PlayStartOptions,
    score: &crate::storage::network_db::IrRivalScoreRecord,
    replication: crate::config::profile_config::ChartReplicationModeConfig,
    key_mode: SourceKeyMode,
) {
    use crate::config::profile_config::ChartReplicationModeConfig;

    if options.reuse_applied_arrangement || replication == ChartReplicationModeConfig::None {
        return;
    }
    if score.bmz_identity.is_some() && score.arrange_1p.trim().is_empty() {
        return;
    }
    let (arrange, arrange_2p, double_option) = rival_arrange_options(score);
    options.arrange = arrange;
    options.arrange_2p = arrange_2p;
    // The player's D-BATTLE selected the score bucket compared above and stays. The
    // rival decides only FLIP; its BATTLE never doubles the player's chart.
    let battle_play = options.double_option.normalize_for_key_mode(key_mode).is_battle();
    if !battle_play {
        options.double_option = match double_option.normalize_for_key_mode(key_mode) {
            DoubleOption::Battle | DoubleOption::BattleAutoScratch => DoubleOption::Off,
            other => other,
        };
    }
    options.arrange_pattern = None;
    options.random_trainer_seed = None;

    let mut copied_chart = false;
    if replication.copies_chart()
        && let Some(packed) = score.play_seed.and_then(|seed| u64::try_from(seed).ok())
    {
        let is_double = key_mode.is_double();
        // A D-BATTLE score packs both sides like DP on its 5K/7K chart.
        if let Some(seeds) = crate::random_option_seed::RandomOptionSeeds::unpack(
            packed,
            is_double || double_option.is_battle(),
        ) {
            options.arrange_seed = Some(i64::from(seeds.p1.value()));
            options.arrange_seed_2p =
                seeds.p2.filter(|_| is_double || battle_play).map(|seed| i64::from(seed.value()));
            options.legacy_arrange_seed = false;
            copied_chart = true;
        } else {
            tracing::warn!(packed, ?key_mode, "ignoring invalid rival play seed");
        }
    }
    if replication == ChartReplicationModeConfig::RivalChartMirror {
        mirror_replicated_chart(options, key_mode, copied_chart);
    }
}

fn apply_battle_target_replication(
    options: &mut PlayStartOptions,
    arrangement: &crate::screens::play_start::BattleTargetArrangement,
    replication: crate::config::profile_config::ChartReplicationModeConfig,
    key_mode: SourceKeyMode,
) {
    use crate::config::profile_config::ChartReplicationModeConfig;

    if options.reuse_applied_arrangement || replication == ChartReplicationModeConfig::None {
        return;
    }

    options.arrange = arrangement.arrange;
    options.arrange_2p = arrangement.arrange_2p;
    // An empty 2P channel can make a song listed as SP play as DP in LR2.
    // Preserve the recorded FLIP and second seed until the LR2 read resolves
    // the actual mode. Bare IR seeds still use the selected chart's layout.
    let lr2_chart = arrangement.chart.as_deref().filter(|c| c.lr2.is_some());
    options.double_option = match arrangement.double_option {
        DoubleOption::Flip if lr2_chart.is_some() => DoubleOption::Flip,
        other => other.normalize_for_key_mode(key_mode),
    };
    options.arrange_pattern = None;
    options.random_trainer_seed = None;
    options.lr2_seed = None;
    options.mirror_lr2_arrangement = false;

    if !replication.copies_chart() {
        return;
    }

    let mut copied_chart = false;
    // A fixed 1P side may need no seed. A recorded 2P side still has its
    // independent seed, even when the fixed side needs no pattern either.
    if arrangement.arrange_seed.is_some()
        || ((key_mode.is_double() || lr2_chart.is_some())
            && (arrangement.arrange_pattern.is_some() || !arrangement.arrange.uses_seed())
            && arrangement.arrange_seed_2p.is_some())
    {
        options.arrange_seed = arrangement.arrange_seed;
        options.arrange_seed_2p = arrangement.arrange_seed_2p;
        copied_chart = true;
    } else if let Some(packed_seed) = arrangement.packed_seed {
        let unpacked = u64::try_from(packed_seed).ok().and_then(|packed| {
            crate::random_option_seed::RandomOptionSeeds::unpack(packed, key_mode.is_double())
        });
        if let Some(seeds) = unpacked {
            options.arrange_seed = Some(i64::from(seeds.p1.value()));
            options.arrange_seed_2p = seeds.p2.map(|seed| i64::from(seed.value()));
            copied_chart = true;
        } else {
            tracing::warn!(packed_seed, ?key_mode, "ignoring invalid battle target play seed");
        }
    }
    // The LR2 resolver is needed even if the replay already carries a lane pattern.
    options.lr2_seed = arrangement.lr2_seed;

    if arrangement.arrange_pattern.is_some()
        || lr2_chart.is_some_and(|chart| chart.random.is_some() || chart.switches.is_some())
    {
        copied_chart = true;
    }
    if copied_chart || options.lr2_seed.is_some() {
        if let Some(chart) = lr2_chart {
            // When there is no LR2 seed a recorded BMZ layout may still rely
            // on explicit static branches. Assists belong to the opponent.
            options.bms_random_choices = chart.random.clone();
            options.bms_switch_choices = chart.switches.clone();
        }
        options.arrange_pattern = arrangement.arrange_pattern.clone();
        options.legacy_arrange_seed = arrangement.legacy_arrange_seed;
        options.s_random_scheme = arrangement.s_random_scheme;
        options.s_random_scheme_2p = arrangement.s_random_scheme_2p;
        options.h_random_threshold_ms = arrangement.h_random_threshold_ms;
        // A recorded OpenLR2 placement of the target is played as the target did where this
        // play can take it, and arranged by BMZ otherwise (a mirrored copy, another rule).
        options.lr2_placement = crate::screens::play_session::Lr2PlacementMode::Copied;
    } else if arrange_uses_seed(arrangement.arrange) || arrange_uses_seed(arrangement.arrange_2p) {
        tracing::warn!(
            arrange = arrangement.arrange.as_str(),
            arrange_2p = arrangement.arrange_2p.as_str(),
            "battle target has no usable arrangement seed; keeping the local seed"
        );
    }
    if replication == ChartReplicationModeConfig::RivalChartMirror {
        // A recorded branch can change the number of keys even without an LR2 seed.
        if options.lr2_seed.is_some() || (lr2_chart.is_some() && copied_chart) {
            options.mirror_lr2_arrangement = true;
        } else {
            // Without any saved lanes, swap NORMAL and MIRROR on both sides
            // of a recorded FLIP. A locally drawn RANDOM stays untouched.
            let key_mode = if lr2_chart.is_some() && options.double_option == DoubleOption::Flip {
                key_mode.raw().battle_mode().map(SourceKeyMode::new).unwrap_or(key_mode)
            } else {
                key_mode
            };
            mirror_replicated_chart(options, key_mode, copied_chart);
        }
    }
}

/// RIVALCHART MIRROR: mirror the copied chart left to right on each side and keep it as
/// an ordinary option and seed. Without the rival's seed or lanes only NORMAL and MIRROR,
/// which need none, are swapped.
fn mirror_replicated_chart(
    options: &mut PlayStartOptions,
    key_mode: SourceKeyMode,
    copied_chart: bool,
) {
    let copied = crate::screens::play_session::CopiedArrangement {
        arrange: options.arrange,
        arrange_2p: options.arrange_2p,
        double_option: options.double_option,
        seed: options.arrange_seed.filter(|_| copied_chart),
        seed_2p: options.arrange_seed_2p.filter(|_| copied_chart),
        legacy_seed: copied_chart && options.legacy_arrange_seed,
        pattern: options.arrange_pattern.as_deref().filter(|_| copied_chart),
    };
    let Some(mirrored) =
        crate::screens::play_session::mirror_copied_arrangement(key_mode.raw(), &copied)
    else {
        return;
    };
    options.arrange = mirrored.arrange;
    options.arrange_2p = mirrored.arrange_2p;
    if copied_chart {
        // Keyboard layouts may only be representable by the recorded permutation.
        options.arrange_seed = mirrored.seed;
        options.arrange_seed_2p = mirrored.seed_2p;
        options.legacy_arrange_seed = false;
        options.arrange_pattern = mirrored.pattern;
    }
}

const fn arrange_uses_seed(arrange: ArrangeOption) -> bool {
    !matches!(arrange, ArrangeOption::Normal | ArrangeOption::Mirror)
}

pub(in crate::app) fn arrange_option_from_rian(value: &str) -> ArrangeOption {
    match value.trim().to_ascii_lowercase().as_str() {
        "mirror" => ArrangeOption::Mirror,
        "random" => ArrangeOption::Random,
        "r-random" => ArrangeOption::RRandom,
        "s-random" => ArrangeOption::SRandom,
        "spiral" => ArrangeOption::Spiral,
        "h-random" => ArrangeOption::HRandom,
        "all-scratch" => ArrangeOption::AllScratch,
        "random-ex" => ArrangeOption::RandomEx,
        "s-random-ex" => ArrangeOption::SRandomEx,
        "f-random" => ArrangeOption::FRandom,
        "mf-random" => ArrangeOption::MFRandom,
        _ => ArrangeOption::Normal,
    }
}

fn arrange_option_from_beatoraja_id(value: i32) -> ArrangeOption {
    match value {
        1 => ArrangeOption::Mirror,
        2 => ArrangeOption::Random,
        3 => ArrangeOption::RRandom,
        4 => ArrangeOption::SRandom,
        5 => ArrangeOption::Spiral,
        6 => ArrangeOption::HRandom,
        7 => ArrangeOption::AllScratch,
        8 => ArrangeOption::RandomEx,
        9 => ArrangeOption::SRandomEx,
        _ => ArrangeOption::Normal,
    }
}

/// Keeps BATTLE / BATTLE AS: such a row's packed seed holds both sides like DP
/// although its chart is 5K/7K. The play sites decide whether to double the chart.
pub(in crate::app) fn double_option_from_rian(value: &str) -> DoubleOption {
    match value.trim().to_ascii_lowercase().as_str() {
        "flip" => DoubleOption::Flip,
        "battle" => DoubleOption::Battle,
        "battle_auto_scratch" | "battle_assist" => DoubleOption::BattleAutoScratch,
        _ => DoubleOption::Off,
    }
}

/// Prepares the options of a start for the conversion that applies to `source_key_mode`, the keys
/// the library lists.
fn normalize_key_mode_conversion(source_key_mode: SourceKeyMode, options: &mut PlayStartOptions) {
    options.key_mode_conversion = key_mode_conversion_for_replay_playback(options);
    options.key_mode_conversion = options.key_options().available_conversion();
    if !options.key_mode_conversion.applies_to(source_key_mode) {
        return;
    }
    options.score_save_disabled |=
        options.key_mode_conversion.score_persistence_disabled(options.seven_to_nine_rule_mode);
    // A replay and a same-arrange retry carry the options their lanes came from. The listed keys
    // are not always the ones LR2 reads, where the conversion does nothing and these still count.
    if options.replay_player.is_none() && !options.reuse_applied_arrangement {
        if matches!(
            options.key_mode_conversion,
            KeyModeConversionConfig::SevenToSix | KeyModeConversionConfig::SevenToEight
        ) {
            options.arrange =
                crate::screens::play_session::normalize_arrange_for_scratchless_conversion(
                    options.arrange,
                );
        }
        if matches!(
            options.key_mode_conversion,
            KeyModeConversionConfig::SevenToNine
                | KeyModeConversionConfig::SevenToSix
                | KeyModeConversionConfig::SevenToEight
        ) {
            options.arrange_2p = ArrangeOption::Normal;
        }
        options.double_option = DoubleOption::Off;
    }
    options.target = TargetOption::None;
    options.resolved_target = None;
}

fn key_mode_conversion_for_replay_playback(options: &PlayStartOptions) -> KeyModeConversionConfig {
    // Unlike native 7K recordings, beatoraja 7→9 key logs are already in
    // PMS lanes. Their recorded conversion is required for playback.
    if matches!(options.beatoraja_replay_layout, Some(BeatorajaReplayLayout::SevenToNine { .. })) {
        KeyModeConversionConfig::SevenToNine
    } else if options.replay_player.is_some()
        && options.key_mode_conversion.score_persistence_disabled(options.seven_to_nine_rule_mode)
    {
        KeyModeConversionConfig::Off
    } else {
        options.key_mode_conversion
    }
}

#[cfg(test)]
#[path = "preload/lr2_ir_parity_export.rs"]
mod lr2_ir_parity_export;

#[cfg(test)]
mod replay_key_mode_conversion_tests {
    use super::*;
    use crate::config::profile_config::SevenToNineRuleMode;

    #[test]
    fn replay_disables_conversions_that_cannot_persist_replays() {
        for (conversion, rule_mode) in [
            (KeyModeConversionConfig::SpToDp, SevenToNineRuleMode::Keys7),
            (KeyModeConversionConfig::SevenToSix, SevenToNineRuleMode::Keys7),
            (KeyModeConversionConfig::SevenToEight, SevenToNineRuleMode::Keys7),
            (KeyModeConversionConfig::SevenToNine, SevenToNineRuleMode::Keys9),
        ] {
            assert!(conversion.score_persistence_disabled(rule_mode));
            assert_eq!(
                key_mode_conversion_for_replay_playback(&PlayStartOptions {
                    key_mode_conversion: conversion,
                    seven_to_nine_rule_mode: rule_mode,
                    replay_player: Some(Default::default()),
                    ..Default::default()
                }),
                KeyModeConversionConfig::Off
            );
        }
    }

    #[test]
    fn replay_keeps_score_eligible_seven_to_nine_conversion() {
        let conversion = KeyModeConversionConfig::SevenToNine;
        let rule_mode = SevenToNineRuleMode::Keys7;

        assert!(!conversion.score_persistence_disabled(rule_mode));
        assert_eq!(
            key_mode_conversion_for_replay_playback(&PlayStartOptions {
                key_mode_conversion: conversion,
                seven_to_nine_rule_mode: rule_mode,
                replay_player: Some(Default::default()),
                ..Default::default()
            }),
            KeyModeConversionConfig::SevenToNine
        );
    }

    #[test]
    fn replay_keeps_recorded_beatoraja_pms_layout_despite_no_save_rule() {
        let options = PlayStartOptions {
            key_mode_conversion: KeyModeConversionConfig::SevenToNine,
            seven_to_nine_rule_mode: SevenToNineRuleMode::Keys9,
            beatoraja_replay_layout: Some(BeatorajaReplayLayout::SevenToNine {
                threshold_ms: 125,
                modifiers: None,
            }),
            replay_player: Some(Default::default()),
            ..Default::default()
        };
        assert_eq!(
            key_mode_conversion_for_replay_playback(&options),
            KeyModeConversionConfig::SevenToNine
        );
    }

    #[test]
    fn normal_play_keeps_score_disabling_conversion() {
        assert_eq!(
            key_mode_conversion_for_replay_playback(&PlayStartOptions {
                key_mode_conversion: KeyModeConversionConfig::SevenToSix,
                seven_to_nine_rule_mode: SevenToNineRuleMode::Keys7,
                ..Default::default()
            }),
            KeyModeConversionConfig::SevenToSix
        );
    }
}

#[cfg(test)]
mod rival_replication_tests {
    use super::*;
    use crate::config::profile_config::ChartReplicationModeConfig;
    use crate::screens::play_session::SRandomScheme;
    use crate::screens::play_start::BattleTargetArrangement;
    use crate::storage::network_db::IrRivalScoreRecord;

    fn rival_score(play_option: i32, arrange_1p: &str) -> IrRivalScoreRecord {
        IrRivalScoreRecord {
            chart_sha256: [7; 32],
            ln_mode: 1,
            bmz_identity: None,
            ex_score: 1234,
            clear_type: 5,
            max_combo: 600,
            min_bp: 10,
            play_option,
            arrange_1p: arrange_1p.to_string(),
            arrange_2p: String::new(),
            double_option: "off".to_string(),
            play_seed: Some(42),
        }
    }

    #[test]
    fn structured_f_random_wins_over_legacy_play_option() {
        let score = rival_score(0, "f-random");

        assert_eq!(
            rival_arrange_options(&score),
            (ArrangeOption::FRandom, ArrangeOption::Normal, DoubleOption::Off)
        );
    }

    #[test]
    fn legacy_play_option_is_used_when_structured_option_is_missing() {
        let mut score = rival_score(121, "");
        score.arrange_2p.clear();
        score.double_option.clear();

        assert_eq!(
            rival_arrange_options(&score),
            (ArrangeOption::Mirror, ArrangeOption::Random, DoubleOption::Flip)
        );
    }

    fn battle_arrangement() -> BattleTargetArrangement {
        BattleTargetArrangement {
            chart: None,
            arrange: ArrangeOption::Random,
            arrange_2p: ArrangeOption::Mirror,
            double_option: DoubleOption::Flip,
            arrange_seed: None,
            arrange_seed_2p: None,
            packed_seed: None,
            lr2_seed: None,
            arrange_pattern: None,
            legacy_arrange_seed: false,
            s_random_scheme: SRandomScheme::Lm120HzV1,
            s_random_scheme_2p: None,
            h_random_threshold_ms: None,
        }
    }

    #[test]
    fn battle_target_keeps_decide_total_notes_on_the_primary_side() {
        let options = PlayStartOptions {
            session_mode: SessionMode::Normal,
            double_option: DoubleOption::Battle,
            battle_target: Some(crate::screens::play_start::BattleTarget {
                provider: "test".to_string(),
                score_id: "score".to_string(),
                player_id: "player".to_string(),
                player_name: "RIVAL".to_string(),
                rank: 1,
                ex_score: 100,
                gauge: None,
                playback: crate::screens::play_start::BattleTargetPlayback::Seed {
                    arrange: ArrangeOption::Normal,
                    arrange_2p: ArrangeOption::Normal,
                    double_option: DoubleOption::Off,
                    packed_seed: None,
                    seed_scheme: crate::screens::play_start::SeedScheme::Beatoraja24,
                },
            }),
            ..Default::default()
        };

        let multiplier = |start: &PlayStartOptions| {
            start.key_options().resolve(SourceKeyMode::K7).note_multiplier()
        };
        assert_eq!(multiplier(&options), 1);
        assert_eq!(
            multiplier(&PlayStartOptions {
                double_option: DoubleOption::Battle,
                ..Default::default()
            }),
            2
        );
    }

    #[test]
    fn battle_rival_option_copies_options_but_keeps_local_seeds() {
        let mut options = PlayStartOptions {
            arrange: ArrangeOption::SRandom,
            arrange_2p: ArrangeOption::RRandom,
            double_option: DoubleOption::Off,
            arrange_seed: Some(101),
            arrange_seed_2p: Some(202),
            random_trainer_seed: Some(303),
            s_random_scheme: SRandomScheme::Legacy40MsV1,
            arrange_pattern: Some(vec![1, 0, 2]),
            ..PlayStartOptions::default()
        };
        let mut arrangement = battle_arrangement();
        arrangement.packed_seed = Some(0x654321_123456);

        apply_battle_target_replication(
            &mut options,
            &arrangement,
            ChartReplicationModeConfig::RivalOption,
            SourceKeyMode::K14,
        );

        assert_eq!(options.arrange, ArrangeOption::Random);
        assert_eq!(options.arrange_2p, ArrangeOption::Mirror);
        assert_eq!(options.double_option, DoubleOption::Flip);
        assert_eq!(options.arrange_seed, Some(101));
        assert_eq!(options.arrange_seed_2p, Some(202));
        assert_eq!(options.s_random_scheme, SRandomScheme::Legacy40MsV1);
        assert_eq!(options.arrange_pattern, None);
        assert_eq!(options.random_trainer_seed, None);
    }

    #[test]
    fn battle_rival_chart_unpacks_single_play_seed() {
        let mut options = PlayStartOptions {
            arrange_seed: Some(9),
            arrange_seed_2p: Some(8),
            ..PlayStartOptions::default()
        };
        let mut arrangement = battle_arrangement();
        arrangement.arrange_2p = ArrangeOption::Normal;
        arrangement.double_option = DoubleOption::Off;
        arrangement.packed_seed = Some(0x123456);

        apply_battle_target_replication(
            &mut options,
            &arrangement,
            ChartReplicationModeConfig::RivalChart,
            SourceKeyMode::K7,
        );

        assert_eq!(options.arrange, ArrangeOption::Random);
        assert_eq!(options.arrange_seed, Some(0x123456));
        assert_eq!(options.arrange_seed_2p, None);
        assert!(!options.legacy_arrange_seed);
    }

    #[test]
    fn battle_rival_chart_copies_a_second_side_seed_even_with_a_seedless_normal_side() {
        let mut arrangement = battle_arrangement();
        arrangement.arrange = ArrangeOption::Normal;
        arrangement.arrange_2p = ArrangeOption::SRandom;
        arrangement.arrange_seed_2p = Some(1234);
        let mut options = PlayStartOptions { arrange_seed_2p: Some(1), ..Default::default() };
        apply_battle_target_replication(
            &mut options,
            &arrangement,
            ChartReplicationModeConfig::RivalChart,
            SourceKeyMode::K14,
        );
        assert_eq!(options.arrange_seed_2p, Some(1234));
        assert_eq!(options.lr2_placement, crate::screens::play_session::Lr2PlacementMode::Copied);
    }

    #[test]
    fn battle_rival_chart_unpacks_double_play_seed() {
        let mut options = PlayStartOptions::default();
        let mut arrangement = battle_arrangement();
        arrangement.packed_seed = Some(0x654321_123456);

        apply_battle_target_replication(
            &mut options,
            &arrangement,
            ChartReplicationModeConfig::RivalChart,
            SourceKeyMode::K14,
        );

        assert_eq!(options.arrange_seed, Some(0x123456));
        assert_eq!(options.arrange_seed_2p, Some(0x654321));
        assert_eq!(options.double_option, DoubleOption::Flip);
    }

    #[test]
    fn battle_rival_chart_copies_replay_arrangement_metadata() {
        let mut options = PlayStartOptions {
            arrange_seed: Some(9),
            s_random_scheme: SRandomScheme::Lm120HzV1,
            ..PlayStartOptions::default()
        };
        let mut arrangement = battle_arrangement();
        arrangement.arrange = ArrangeOption::SRandom;
        arrangement.arrange_2p = ArrangeOption::Normal;
        arrangement.double_option = DoubleOption::Off;
        arrangement.arrange_seed = Some(42);
        arrangement.arrange_seed_2p = None;
        arrangement.arrange_pattern = Some(vec![2, 0, 1]);
        arrangement.legacy_arrange_seed = true;
        arrangement.s_random_scheme = SRandomScheme::Legacy40MsV1;
        arrangement.h_random_threshold_ms = Some(125);

        apply_battle_target_replication(
            &mut options,
            &arrangement,
            ChartReplicationModeConfig::RivalChart,
            SourceKeyMode::K7,
        );

        assert_eq!(options.arrange, ArrangeOption::SRandom);
        assert_eq!(options.arrange_seed, Some(42));
        assert_eq!(options.arrange_pattern, Some(vec![2, 0, 1]));
        assert!(options.legacy_arrange_seed);
        assert_eq!(options.s_random_scheme, SRandomScheme::Legacy40MsV1);
        assert_eq!(options.h_random_threshold_ms, Some(125));
    }

    fn with_48k_battle_chart(test: impl FnOnce(&LibraryDatabase, i64)) {
        use crate::storage::migration::{LIBRARY_MIGRATIONS, run_migrations};

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("keyboard.bmson");
        let notes: Vec<_> = (1..=KeyMode::K48.lane_count())
            .map(|x| serde_json::json!({"x": x, "y": x * 83, "l": 0, "c": false}))
            .collect();
        let bmson = serde_json::json!({
            "version": "1.0.0",
            "info": {
                "mode_hint": "keyboard-24k-double", "title": "G-BATTLE", "artist": "Test",
                "genre": "Test", "level": 1, "resolution": 240, "init_bpm": 120
            },
            "sound_channels": [{"name": "tone.wav", "notes": notes}]
        });
        std::fs::write(&path, serde_json::to_vec(&bmson).unwrap()).unwrap();
        let mut library = LibraryDatabase::open(Path::new(":memory:")).unwrap();
        run_migrations(library.conn_mut(), LIBRARY_MIGRATIONS).unwrap();
        let chart_id =
            crate::storage::import::import_chart_file(&mut library, &path, None, None, 0)
                .unwrap()
                .chart_id;
        test(&library, chart_id);
    }

    fn g_battle_target(
        playback: crate::screens::play_start::BattleTargetPlayback,
    ) -> PlayStartOptions {
        use crate::screens::play_start::BattleTarget;

        PlayStartOptions {
            session_mode: SessionMode::GBattle,
            arrange_seed: Some(77),
            arrange_seed_2p: Some(88),
            battle_target: Some(BattleTarget {
                provider: "test".into(),
                score_id: "score".into(),
                player_id: "player".into(),
                player_name: "RIVAL".into(),
                rank: 1,
                ex_score: 100,
                gauge: None,
                playback,
            }),
            ..Default::default()
        }
    }

    fn battle_notes_on_side(
        chart: &bmz_chart::model::PlayableChart,
        second: bool,
    ) -> Vec<(bmz_core::ids::NoteId, bmz_core::time::TimeUs, Lane)> {
        KeyMode::K48
            .active_lanes()
            .iter()
            .filter(|&&lane| KeyMode::K48.is_second_player(lane) == second)
            .flat_map(|&lane| {
                chart.notes_for_lane(lane).iter().map(move |note| (note.id, note.time, lane))
            })
            .collect()
    }

    #[test]
    fn g_battle_48k_copies_replay_pattern_and_independent_2p_seed() {
        use crate::screens::play_session::prepare_play_chart;
        use crate::screens::play_start::BattleTargetPlayback;
        use crate::storage::replay::ReplayFile;

        with_48k_battle_chart(|library, chart_id| {
            let mut pattern: Vec<_> = (0..KeyMode::K48.pattern_len() as u8).collect();
            pattern.swap(Lane::Key1.index(), Lane::Key2.index());
            let replay = ReplayFile::new_with_policy(
                [0; 32],
                crate::ln_policy::LnScorePolicy::ForceLn,
                crate::select_options::DoubleOptionScoreBucket::Off,
                1,
                None,
                ArrangeOption::Random,
                ArrangeOption::SRandom,
                None,
                Some(pattern),
                Vec::new(),
            )
            .with_randomization(Some(67890), Vec::new(), Vec::new());
            let start = g_battle_target(BattleTargetPlayback::Replay(Box::new(replay)));
            let arrangement = start.battle_target.as_ref().unwrap().playback.arrangement();
            for mode in [
                ChartReplicationModeConfig::RivalChart,
                ChartReplicationModeConfig::RivalChartMirror,
            ] {
                let mut start = start.clone();
                apply_battle_target_replication(&mut start, &arrangement, mode, SourceKeyMode::K48);
                let options = play_session_options_from_start(&Default::default(), start);
                let prepared = prepare_play_chart(library, chart_id, &options, false).unwrap();
                assert_eq!(prepared.applied_arrange.seed_2p, Some(67890), "{mode:?}");
                let opponent = prepared.opponent_chart.unwrap();
                let original = battle_notes_on_side(&opponent, false);
                let primary = battle_notes_on_side(&prepared.chart, false);
                assert_eq!(original.len(), 26);
                if mode == ChartReplicationModeConfig::RivalChart {
                    assert_eq!(primary, original);
                } else {
                    assert_ne!(primary, original);
                }
                let original = battle_notes_on_side(&opponent, true);
                assert_eq!(original.len(), 26);
                assert_eq!(battle_notes_on_side(&prepared.chart, true), original, "{mode:?}");
            }
        });
    }

    #[test]
    fn g_battle_48k_unpacks_both_opponent_seeds() {
        use crate::screens::play_session::{PlaySessionOptions, prepare_play_chart};
        use crate::screens::play_start::{BattleTargetPlayback, SeedScheme};

        with_48k_battle_chart(|library, chart_id| {
            let p1 = 0x123456;
            for p2 in [0x654321, 0] {
                let start = g_battle_target(BattleTargetPlayback::Seed {
                    arrange: ArrangeOption::Random,
                    arrange_2p: ArrangeOption::SRandom,
                    double_option: DoubleOption::Off,
                    packed_seed: Some(p1 | (p2 << 24)),
                    seed_scheme: SeedScheme::Beatoraja24,
                });
                let options = play_session_options_from_start(&Default::default(), start);
                let prepared = prepare_play_chart(library, chart_id, &options, false).unwrap();
                let opponent = prepared.opponent_chart.unwrap();
                let expected = prepare_play_chart(
                    library,
                    chart_id,
                    &PlaySessionOptions {
                        arrange: ArrangeOption::Random,
                        arrange_2p: ArrangeOption::SRandom,
                        arrange_seed: Some(p1),
                        arrange_seed_2p: Some(p2),
                        ..Default::default()
                    },
                    false,
                )
                .unwrap();
                for (side, second) in [("1P", false), ("2P", true)] {
                    let notes = battle_notes_on_side(&expected.chart, second);
                    assert_eq!(notes.len(), 26);
                    assert_eq!(
                        battle_notes_on_side(&opponent, second),
                        notes,
                        "{side}, seed {p2:#x}"
                    );
                }
            }
        });
    }

    #[test]
    fn battle_rival_chart_keeps_local_seed_when_target_seed_is_missing() {
        let mut options = PlayStartOptions {
            arrange_seed: Some(77),
            arrange_seed_2p: Some(88),
            ..PlayStartOptions::default()
        };
        let arrangement = battle_arrangement();

        apply_battle_target_replication(
            &mut options,
            &arrangement,
            ChartReplicationModeConfig::RivalChart,
            SourceKeyMode::K14,
        );

        assert_eq!(options.arrange, ArrangeOption::Random);
        assert_eq!(options.arrange_seed, Some(77));
        assert_eq!(options.arrange_seed_2p, Some(88));
    }

    #[test]
    fn battle_rival_chart_keeps_local_seed_when_target_seed_is_invalid() {
        let mut options =
            PlayStartOptions { arrange_seed: Some(77), ..PlayStartOptions::default() };
        let mut arrangement = battle_arrangement();
        arrangement.arrange_2p = ArrangeOption::Normal;
        arrangement.double_option = DoubleOption::Off;
        arrangement.packed_seed = Some(-1);

        apply_battle_target_replication(
            &mut options,
            &arrangement,
            ChartReplicationModeConfig::RivalChart,
            SourceKeyMode::K7,
        );

        assert_eq!(options.arrange, ArrangeOption::Random);
        assert_eq!(options.arrange_seed, Some(77));
    }

    #[test]
    fn battle_rival_chart_copies_an_lr2_seed_only_with_the_chart() {
        let mut arrangement = battle_arrangement();
        arrangement.arrange_2p = ArrangeOption::Normal;
        arrangement.double_option = DoubleOption::Off;
        arrangement.lr2_seed = Some(2179);

        let mut options = PlayStartOptions { arrange_seed: Some(77), ..Default::default() };
        apply_battle_target_replication(
            &mut options,
            &arrangement,
            ChartReplicationModeConfig::RivalChart,
            SourceKeyMode::K7,
        );
        assert_eq!(options.arrange, ArrangeOption::Random);
        assert_eq!(options.lr2_seed, Some(2179));
        assert_eq!(options.arrange_pattern, None);

        let mut options = PlayStartOptions { arrange_seed: Some(77), ..Default::default() };
        apply_battle_target_replication(
            &mut options,
            &arrangement,
            ChartReplicationModeConfig::RivalOption,
            SourceKeyMode::K7,
        );
        assert_eq!(options.lr2_seed, None);
        assert_eq!(options.arrange_seed, Some(77));

        // Both the LR2 branch and the mirror request reach the chart loader.
        let mut options = PlayStartOptions { arrange_seed: Some(77), ..Default::default() };
        apply_battle_target_replication(
            &mut options,
            &arrangement,
            ChartReplicationModeConfig::RivalChartMirror,
            SourceKeyMode::K7,
        );
        assert_eq!(options.lr2_seed, Some(2179));
        assert!(options.mirror_lr2_arrangement);
        assert_eq!(options.arrange, ArrangeOption::Random);
    }

    #[test]
    fn archive_same_arrange_retry_keeps_mixed_dp_layout() {
        use crate::screens::play_session::preload_play_session_for_chart;
        use crate::screens::play_start::{BattleTarget, BattleTargetPlayback, SeedScheme};
        use crate::storage::migration::{LIBRARY_MIGRATIONS, run_migrations};
        use std::io::Write as _;

        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("songs.zip");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
        zip.start_file("chart.bms", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(
            b"#PLAYER 3\n#BPM 120\n#WAV01 missing.wav\n#RANDOM 3\n#00021:01\n#IF 1\n\
              #00111:01\n#00212:01\n#00313:01\n#00414:01\n#00515:01\n#00618:01\n#00719:01\n\
              #00121:01010101\n#00221:01010101\n#00329:01\n#ENDIF\n",
        )
        .unwrap();
        zip.finish().unwrap();
        let locator = PathBuf::from(format!("{}!/chart.bms", archive.display()));
        let mut library = LibraryDatabase::open(Path::new(":memory:")).unwrap();
        run_migrations(library.conn_mut(), LIBRARY_MIGRATIONS).unwrap();
        let chart_id =
            crate::storage::import::import_chart_file(&mut library, &locator, None, None, 0)
                .unwrap()
                .chart_id;

        let preload = |options| {
            let options = play_session_options_from_start(&Default::default(), options);
            preload_play_session_for_chart(&library, chart_id, options).unwrap()
        };
        for (seed_scheme, packed_seed, mode, expected_seed, lr2_seed) in [
            (SeedScheme::Lr2, 2179, ChartReplicationModeConfig::RivalChartMirror, 2975, Some(2179)),
            (
                SeedScheme::Beatoraja24,
                77 | (89 << 24),
                ChartReplicationModeConfig::RivalChart,
                77,
                None,
            ),
        ] {
            let target = BattleTarget {
                provider: "bms-ir".into(),
                score_id: "score".into(),
                player_id: "player".into(),
                player_name: "RIVAL".into(),
                rank: 1,
                ex_score: 100,
                gauge: None,
                playback: BattleTargetPlayback::Seed {
                    arrange: ArrangeOption::Random,
                    arrange_2p: ArrangeOption::SRandom,
                    double_option: DoubleOption::Off,
                    packed_seed: Some(packed_seed),
                    seed_scheme,
                },
            };
            let arrangement = target.playback.arrangement();
            let mut start = PlayStartOptions {
                battle_target: Some(target.clone()),
                arrange_seed: Some(77),
                arrange_seed_2p: Some(89),
                read_archive_assets: true,
                ..Default::default()
            };
            apply_battle_target_replication(&mut start, &arrangement, mode, SourceKeyMode::K14);
            let first = preload(start);
            assert!(first.archive_resources.is_some());
            assert_eq!(first.applied_arrange.seed, Some(expected_seed));
            assert_eq!(first.applied_arrange.seed_2p, Some(89));
            assert_eq!(first.applied_arrange.bms_random_choices, [1]);
            assert!(first.applied_arrange.pattern.is_some());
            assert!(first.applied_arrange.pattern_is_partial);
            assert!(first.chart.notes_for_lane(Lane::Key8).len() < 8);

            let mut retry = PlayStartOptions {
                battle_target: Some(target),
                read_archive_assets: true,
                ..Default::default()
            };
            apply_arrange_override(&mut retry, &first.applied_arrange);
            apply_battle_target_replication(&mut retry, &arrangement, mode, SourceKeyMode::K14);
            assert!(!retry.mirror_lr2_arrangement);
            assert_eq!(retry.lr2_seed, lr2_seed);
            assert!(retry.arrange_pattern.is_none());

            let reloaded = preload(retry);
            assert!(reloaded.archive_resources.is_some());
            for (lane, (first_lane, retried_lane)) in
                first.chart.lane_notes.iter().zip(&reloaded.chart.lane_notes).enumerate()
            {
                let notes = |lane: &[bmz_chart::model::NoteEvent]| {
                    lane.iter().map(|note| (note.id, note.time)).collect::<Vec<_>>()
                };
                assert_eq!(notes(first_lane), notes(retried_lane), "{seed_scheme:?}, lane {lane}");
            }
            assert_eq!(reloaded.applied_arrange, first.applied_arrange);
        }
    }

    #[test]
    fn battle_row_seed_copies_only_the_dp_packed_p1_seed_onto_an_sp_chart() {
        use crate::screens::play_start::{BattleTargetPlayback, SeedScheme};

        let seed_row = |double_option: &str, packed_seed| {
            BattleTargetPlayback::Seed {
                arrange: ArrangeOption::Random,
                arrange_2p: ArrangeOption::SRandom,
                double_option: double_option_from_rian(double_option),
                packed_seed: Some(packed_seed),
                seed_scheme: SeedScheme::Beatoraja24,
            }
            .arrangement()
        };
        let replicate = |arrangement: &BattleTargetArrangement| {
            let mut options = PlayStartOptions {
                arrange_seed: Some(77),
                arrange_seed_2p: Some(88),
                ..PlayStartOptions::default()
            };
            apply_battle_target_replication(
                &mut options,
                arrangement,
                ChartReplicationModeConfig::RivalChart,
                SourceKeyMode::K7,
            );
            options
        };

        // The 7K D-BATTLE row packs P1 + P2 * 2^24. G-BATTLE copies P1 to the SP chart.
        for double_option in ["battle", "battle_auto_scratch"] {
            let options = replicate(&seed_row(double_option, 0x654321_123456));
            assert_eq!(options.double_option, DoubleOption::Off, "{double_option}");
            assert_eq!(options.arrange, ArrangeOption::Random);
            assert_eq!(options.arrange_seed, Some(0x123456));
            assert_eq!(options.arrange_seed_2p, None);
            assert_eq!(
                lanes_7k(options.arrange, options.arrange_seed),
                lanes_7k(ArrangeOption::Random, Some(0x123456))
            );
        }

        // Other rows keep the SP format: a value above 24 bits is invalid.
        let options = replicate(&seed_row("off", 0x654321_123456));
        assert_eq!(options.arrange_seed, Some(77));
        let options = replicate(&seed_row("off", 0x123456));
        assert_eq!(options.arrange_seed, Some(0x123456));
        assert_eq!(options.arrange_seed_2p, None);
    }

    #[test]
    fn rival_replication_keeps_the_players_d_battle() {
        use crate::select_options::DoubleOptionScoreBucket;
        use crate::storage::network_db::BmzRivalScoreIdentity;

        let battle_score = IrRivalScoreRecord {
            bmz_identity: Some(BmzRivalScoreIdentity {
                ln_policy: crate::ln_policy::LnScorePolicy::AutoLn,
                double_option: DoubleOptionScoreBucket::Battle,
            }),
            arrange_2p: "mirror".to_string(),
            double_option: "battle".to_string(),
            play_seed: Some(0x654321_123456),
            ..rival_score(0, "random")
        };
        let replicate = |double_option, score: &IrRivalScoreRecord| {
            let mut options = PlayStartOptions {
                double_option,
                arrange_seed: Some(77),
                arrange_seed_2p: Some(88),
                ..PlayStartOptions::default()
            };
            apply_rival_score_replication(
                &mut options,
                score,
                ChartReplicationModeConfig::RivalChart,
                SourceKeyMode::K7,
            );
            options
        };

        // D-BATTLE against the rival's D-BATTLE best copies both sides.
        for double_option in [DoubleOption::Battle, DoubleOption::BattleAutoScratch] {
            let options = replicate(double_option, &battle_score);
            assert_eq!(options.double_option, double_option);
            assert_eq!(options.arrange, ArrangeOption::Random);
            assert_eq!(options.arrange_2p, ArrangeOption::Mirror);
            assert_eq!(options.arrange_seed, Some(0x123456));
            assert_eq!(options.arrange_seed_2p, Some(0x654321));
        }

        // A rival without the BATTLE bucket does not turn the player's D-BATTLE off.
        let sp_score = IrRivalScoreRecord { play_seed: Some(0x123456), ..rival_score(0, "random") };
        let options = replicate(DoubleOption::Battle, &sp_score);
        assert_eq!(options.double_option, DoubleOption::Battle);
        assert_eq!(options.arrange_seed, Some(0x123456));
        assert_eq!(options.arrange_seed_2p, None);

        // The rival's BATTLE never doubles an SP play; only its P1 seed is copied.
        let options = replicate(DoubleOption::Off, &battle_score);
        assert_eq!(options.double_option, DoubleOption::Off);
        assert_eq!(options.arrange_seed, Some(0x123456));
        assert_eq!(options.arrange_seed_2p, None);

        // Other rows keep the SP format, and FLIP still comes from the rival on DP.
        let options = replicate(
            DoubleOption::Off,
            &IrRivalScoreRecord { play_seed: Some(0x654321_123456), ..rival_score(0, "random") },
        );
        assert_eq!((options.double_option, options.arrange_seed), (DoubleOption::Off, Some(77)));
        let mut options = PlayStartOptions::default();
        apply_rival_score_replication(
            &mut options,
            &IrRivalScoreRecord { double_option: "flip".to_string(), ..rival_score(0, "random") },
            ChartReplicationModeConfig::RivalChart,
            SourceKeyMode::K14,
        );
        assert_eq!(options.double_option, DoubleOption::Flip);
    }

    #[test]
    fn battle_replication_none_keeps_local_options() {
        let mut options = PlayStartOptions {
            arrange: ArrangeOption::Mirror,
            arrange_seed: Some(77),
            arrange_pattern: Some(vec![0, 1]),
            ..PlayStartOptions::default()
        };

        apply_battle_target_replication(
            &mut options,
            &battle_arrangement(),
            ChartReplicationModeConfig::None,
            SourceKeyMode::K7,
        );

        assert_eq!(options.arrange, ArrangeOption::Mirror);
        assert_eq!(options.arrange_seed, Some(77));
        assert_eq!(options.arrange_pattern, Some(vec![0, 1]));
    }

    /// The lanes a 7K arrangement and seed produce, through the battle preview.
    fn lanes_7k(arrange: ArrangeOption, seed: Option<i64>) -> Vec<u8> {
        let mut arrangement = battle_arrangement();
        arrangement.arrange = arrange;
        arrangement.arrange_2p = ArrangeOption::Normal;
        arrangement.double_option = DoubleOption::Off;
        arrangement.arrange_seed = seed;
        crate::screens::play_session::preview_arrange_pattern(SourceKeyMode::K7, &arrangement)
            .unwrap()
    }

    /// 7K keys 1..7 sit on lanes 1..7 and swap ends; the scratch stays.
    fn mirrored_7k(lanes: &[u8]) -> Vec<u8> {
        (0..lanes.len())
            .map(|lane| lanes[if (1..=7).contains(&lane) { 8 - lane } else { lane }])
            .collect()
    }

    #[test]
    fn rival_chart_mirror_saves_the_mirrored_rival_chart_as_an_ordinary_seed() {
        // KEY7 rival.
        let mut options = PlayStartOptions { arrange_seed: Some(9), ..PlayStartOptions::default() };
        let score = IrRivalScoreRecord { play_seed: Some(0x123456), ..rival_score(0, "random") };
        apply_rival_score_replication(
            &mut options,
            &score,
            ChartReplicationModeConfig::RivalChartMirror,
            SourceKeyMode::K7,
        );
        assert_eq!(options.arrange, ArrangeOption::Random);
        assert!(!options.legacy_arrange_seed);
        assert_eq!(
            lanes_7k(options.arrange, options.arrange_seed),
            mirrored_7k(&lanes_7k(ArrangeOption::Random, Some(0x123456)))
        );

        // KEY4 G-BATTLE: F-RANDOM mirrors into MF-RANDOM, with its own seed too.
        let mut options = PlayStartOptions::default();
        let mut arrangement = battle_arrangement();
        arrangement.arrange = ArrangeOption::FRandom;
        arrangement.arrange_2p = ArrangeOption::Normal;
        arrangement.double_option = DoubleOption::Off;
        arrangement.packed_seed = Some(0x2468);
        apply_battle_target_replication(
            &mut options,
            &arrangement,
            ChartReplicationModeConfig::RivalChartMirror,
            SourceKeyMode::K7,
        );
        assert_eq!(options.arrange, ArrangeOption::MFRandom);
        assert_eq!(options.arrange_pattern, None);
        assert_eq!(
            lanes_7k(options.arrange, options.arrange_seed),
            mirrored_7k(&lanes_7k(ArrangeOption::FRandom, Some(0x2468)))
        );
    }

    #[test]
    fn rival_chart_mirror_keeps_note_randomization_and_charts_without_a_seed() {
        // S-RANDOM is played as RIVALCHART copies it.
        let score = rival_score(0, "s-random");
        let mut mirrored = PlayStartOptions::default();
        let mut copied = PlayStartOptions::default();
        for (options, replication) in [
            (&mut mirrored, ChartReplicationModeConfig::RivalChartMirror),
            (&mut copied, ChartReplicationModeConfig::RivalChart),
        ] {
            apply_rival_score_replication(options, &score, replication, SourceKeyMode::K7);
        }
        assert_eq!(mirrored.arrange, ArrangeOption::SRandom);
        assert_eq!(mirrored.arrange_seed, Some(42));
        assert_eq!(mirrored.arrange_seed, copied.arrange_seed);

        // Without the rival's seed RANDOM stays a fresh RANDOM; NORMAL still mirrors.
        let mut options = PlayStartOptions { arrange_seed: Some(9), ..PlayStartOptions::default() };
        let score = IrRivalScoreRecord { play_seed: None, ..rival_score(0, "random") };
        apply_rival_score_replication(
            &mut options,
            &score,
            ChartReplicationModeConfig::RivalChartMirror,
            SourceKeyMode::K7,
        );
        assert_eq!((options.arrange, options.arrange_seed), (ArrangeOption::Random, Some(9)));
        let mut options = PlayStartOptions::default();
        let score = IrRivalScoreRecord { play_seed: None, ..rival_score(0, "") };
        apply_rival_score_replication(
            &mut options,
            &score,
            ChartReplicationModeConfig::RivalChartMirror,
            SourceKeyMode::K7,
        );
        assert_eq!(options.arrange, ArrangeOption::Mirror);
    }
}

#[cfg(test)]
mod first_play_score_key_tests {
    use super::*;
    use crate::ln_policy::{ChartLnProfile, LnScorePolicy};
    use crate::select_options::DoubleOptionScoreBucket;

    #[test]
    fn decide_attempt_matches_loaded_rules_for_opponents_and_converted_charts() {
        use crate::bootstrap::profile_tests::ProfileTestDir;
        use crate::config::profile_config::SevenToNineRuleMode;
        use crate::screens::play_session::load_prepared_play_session_for_chart;
        use crate::screens::play_start::play_session_options_from_start;
        use KeyMode::*;

        let data = ProfileTestDir::new();
        let mut boot = data.boot();
        for (hint, source, layout, rule) in [
            ("beat-5k", K5, K10, K5),
            ("beat-7k", K7, K14, K7),
            ("keyboard-24k", K24, K48, K24),
            ("beat-7k", K7, K9, K7),
            ("beat-7k", K7, K9, K9),
        ] {
            let path = data.paths.data_dir.join(format!("{hint}-{layout:?}-{rule:?}.bmson"));
            let bmson = serde_json::json!({
                "version": "1.0.0",
                "info": {"mode_hint": hint, "title": "Decide", "artist": "Test",
                         "genre": "Test", "level": 1, "resolution": 240, "init_bpm": 120},
                "sound_channels": [{"name": "tone.wav", "notes": [{"x": 1, "y": 240, "l": 0, "c": false}]}]
            });
            std::fs::write(&path, serde_json::to_vec(&bmson).unwrap()).unwrap();
            let id = crate::storage::import::import_chart_file(
                &mut boot.library_db,
                &path,
                None,
                None,
                100,
            )
            .unwrap()
            .chart_id;
            let chart = boot.library_db.list_charts_by_ids(&[id]).unwrap().pop().unwrap();
            let options = if layout == K9 {
                PlayStartOptions {
                    key_mode_conversion: KeyModeConversionConfig::SevenToNine,
                    seven_to_nine_rule_mode: if rule == K7 {
                        SevenToNineRuleMode::Keys7
                    } else {
                        SevenToNineRuleMode::Keys9
                    },
                    ..Default::default()
                }
            } else {
                PlayStartOptions { session_mode: SessionMode::GBattle, ..Default::default() }
            };
            let planned = WinitApp::planned_skin_attempt(
                &chart,
                &options,
                &boot.profile_config,
                (boot.profile_config.play.ln_mode_policy, boot.profile_config.play.rule_mode),
            );
            let loaded = load_prepared_play_session_for_chart(
                &boot.library_db,
                id,
                &boot.profile_config,
                play_session_options_from_start(&boot.app_config, options.clone()),
            )
            .unwrap();
            let mut pending = RenderSnapshot::default();
            apply_planned_chart_metrics(&mut pending, &chart, &options, loaded.score_key);
            assert_eq!(pending.judge_rank, loaded.render_snapshot_cache.skin_chart.judge_rank);
            assert_eq!(
                pending.total_notes,
                crate::screens::play_snapshot::player_note_count(&loaded.session.chart)
            );
            assert_eq!(planned.keys.source_key_mode(), Some(SourceKeyMode::new(source)));
            assert_eq!(loaded.session.chart.layout_key_mode().raw(), layout);
            assert_eq!(loaded.session.key_modes().rule().raw(), rule);
            assert_eq!(
                planned.keys.effective_key_mode(),
                Some(loaded.session.key_modes().rule().raw())
            );
            assert_eq!(
                planned.keys.effective_key_mode(),
                loaded.skin_attempt.keys.effective_key_mode()
            );
        }
    }

    #[test]
    fn pms_dsc_decide_input_and_score_follow_the_rule_of_the_registered_mode() {
        use crate::bootstrap::profile_tests::ProfileTestDir;
        use crate::screens::play_session::prepare_play_chart;
        use crate::screens::play_start::play_session_options_from_start;
        use bmz_chart::import::Lr2ReadVersion::{BeforeNineKeys, Current};
        use bmz_core::key_mode::InputKeyMode;

        let data = ProfileTestDir::new();
        let mut boot = data.boot();
        let path = data.paths.data_dir.join("dsc.bms");
        std::fs::write(&path, "#BPM 120\n#WAV01 a.wav\n#FP/DSC\n#00111:01\n#00216:01\n#00326:01\n")
            .unwrap();
        let id =
            crate::storage::import::import_chart_file(&mut boot.library_db, &path, None, None, 100)
                .unwrap()
                .chart_id;
        let row = boot.library_db.list_charts_by_ids(&[id]).unwrap().pop().unwrap();
        let source = row.source_key_mode().unwrap();
        assert_eq!(source, SourceKeyMode::K10);
        let profile = &mut boot.profile_config;
        profile.activate_play_mode(InputKeyMode::K9);
        profile.play.rule_mode = RuleMode::Beatoraja;
        profile.activate_chart_modes(source, InputKeyMode::K9);
        for (rule, version, expected) in [
            (RuleMode::Lr2, Current, KeyMode::K9),
            (RuleMode::Lr2, BeforeNineKeys, KeyMode::K10),
            (RuleMode::Beatoraja, Current, KeyMode::K10),
        ] {
            profile.play.rule_mode = rule;
            let settings = profile.source_options_for(source);
            let options = PlayStartOptions {
                lr2_read_version: version,
                double_option: DoubleOption::Flip,
                replay_player: (version == BeforeNineKeys).then(Default::default),
                ..Default::default()
            };
            let planned = WinitApp::planned_skin_attempt(
                &row,
                &options,
                profile,
                (settings.ln_mode_policy, settings.rule_mode),
            );
            let mode = options.chart_mode(&row, settings.rule_mode).unwrap();
            let score = play_skin_score_key(
                row.sha256,
                row.ln_profile,
                mode,
                &options,
                settings.ln_mode_policy,
                settings.rule_mode,
            );
            let mut session = play_session_options_from_start(&boot.app_config, options);
            session.rule_mode = settings.rule_mode;
            session.ln_policy_setting = settings.ln_mode_policy;
            let loaded = prepare_play_chart(&boot.library_db, id, &session, false).unwrap();
            assert_eq!(planned.keys.effective_key_mode(), Some(expected));
            assert_eq!(loaded.skin_attempt.keys.effective_key_mode(), Some(expected));
            assert_eq!(loaded.chart.metadata.key_modes.input().raw(), expected);
            assert_eq!(loaded.score_key, score);
            assert_eq!(score.rule_mode, rule);
        }
    }

    #[test]
    fn double_mirror_skin_layout_matches_the_import_and_score_key_including_replays() {
        use crate::bootstrap::profile_tests::ProfileTestDir;
        use crate::screens::play_session::prepare_play_chart;
        use crate::screens::play_start::play_session_options_from_start;

        let data = ProfileTestDir::new();
        let mut boot = data.boot();
        let path = data.paths.data_dir.join("double-mirror.bms");
        std::fs::write(&path, "#BPM 120\n#00019:01\n#00016:01\n").unwrap();
        let id =
            crate::storage::import::import_chart_file(&mut boot.library_db, &path, None, None, 100)
                .unwrap()
                .chart_id;
        for replay in [false, true] {
            for auto_scratch in [false, true] {
                for mirror_auto in [false, true] {
                    let options = PlayStartOptions {
                        double_option: DoubleOption::Battle.with_auto_scratch(mirror_auto),
                        assist: crate::config::profile_config::AssistOptionConfig {
                            auto_scratch,
                            ..Default::default()
                        },
                        replay_player: replay.then(Default::default),
                        ..Default::default()
                    };
                    let expected_auto = mirror_auto || (auto_scratch && !replay);
                    let expected = DoubleOption::Battle.with_auto_scratch(expected_auto);
                    let applied = options.key_options().resolve(SourceKeyMode::K7);
                    assert_eq!(applied.conversion(), KeyModeConversionConfig::Off);
                    assert_eq!(applied.double_option(), expected);
                    let key = play_skin_score_key(
                        [0; 32],
                        ChartLnProfile::default(),
                        SourceKeyMode::K7,
                        &options,
                        LnPolicySetting::AutoLn,
                        RuleMode::Beatoraja,
                    );
                    let session = play_session_options_from_start(&boot.app_config, options);
                    let prepared =
                        prepare_play_chart(&boot.library_db, id, &session, false).unwrap();
                    assert_eq!(prepared.chart.layout_key_mode().raw(), KeyMode::K14);
                    assert_eq!(prepared.applied_arrange.double_option, expected);
                    assert_eq!(prepared.skin_attempt.keys.buttons().index, 2);
                    assert_eq!(prepared.skin_attempt.keys.buttons().auto_scratch, expected_auto);
                    assert_eq!(prepared.score_key.double_option, expected.score_bucket());
                    assert_eq!(key.double_option, prepared.score_key.double_option);
                }
            }
        }
    }

    #[test]
    fn play_skin_score_key_matches_ln_double_and_rule_dimensions() {
        let options =
            PlayStartOptions { double_option: DoubleOption::Battle, ..PlayStartOptions::default() };
        let battle_key = play_skin_score_key(
            [7; 32],
            ChartLnProfile { has_undefined_ln: true, ..ChartLnProfile::default() },
            SourceKeyMode::K7,
            &options,
            LnPolicySetting::ForceCn,
            RuleMode::Dx,
        );
        assert_eq!(battle_key.chart_sha256, [7; 32]);
        assert_eq!(battle_key.ln_policy, LnScorePolicy::ForceCn);
        assert_eq!(battle_key.double_option, DoubleOptionScoreBucket::Battle);
        assert_eq!(battle_key.rule_mode, RuleMode::Dx);

        let assisted_key = play_skin_score_key(
            [7; 32],
            ChartLnProfile::default(),
            SourceKeyMode::K7,
            &PlayStartOptions {
                assist: crate::config::profile_config::AssistOptionConfig {
                    auto_scratch: true,
                    ..Default::default()
                },
                ..options.clone()
            },
            LnPolicySetting::AutoLn,
            RuleMode::Beatoraja,
        );
        assert_eq!(assisted_key.double_option, DoubleOptionScoreBucket::BattleAutoScratch);

        let presentation_key = play_skin_score_key(
            [7; 32],
            ChartLnProfile::default(),
            SourceKeyMode::K7,
            &PlayStartOptions {
                session_mode: SessionMode::AutoplayBattle,
                double_option: DoubleOption::Battle,
                ..PlayStartOptions::default()
            },
            LnPolicySetting::ForceLn,
            RuleMode::Beatoraja,
        );
        assert_eq!(presentation_key.double_option, DoubleOptionScoreBucket::Off);
    }

    #[test]
    fn refreshed_chart_row_immediately_loads_existing_scores_for_new_sha256() {
        use crate::bootstrap::profile_tests::ProfileTestDir;
        use crate::screens::select_model::SelectChartRow;
        use crate::storage::score_db::{ReplaySlotRecord, ScoreRecord, ScoreSourceKind};
        use bmz_core::clear::ClearType;
        use bmz_core::input::InputDeviceKind;
        use bmz_gameplay::score::ScoreState;

        let data = ProfileTestDir::new();
        let mut boot = data.boot();
        let chart_path = data.paths.data_dir.join("refresh-score.bms");
        std::fs::write(&chart_path, "#TITLE Before\n#BPM 120\n#00011:01\n").unwrap();
        let chart_id = crate::storage::import::import_chart_file(
            &mut boot.library_db,
            &chart_path,
            None,
            None,
            100,
        )
        .unwrap()
        .chart_id;
        let old_chart = boot.library_db.list_charts_by_ids(&[chart_id]).unwrap().pop().unwrap();

        let new_bytes = b"#TITLE After\n#BPM 150\n#00011:0101\n";
        let new_sha256 = bmz_chart::hash::compute_chart_identity(new_bytes).file_sha256;
        let mut score_state =
            ScoreState::for_rule_mode(bmz_core::key_mode::RuleKeyMode::K7, RuleMode::Beatoraja);
        score_state.judges.fast_pgreat = 2;
        score_state.past_notes = 2;
        score_state.max_combo = 2;
        let ln_policy = crate::ln_policy::score_ln_policy(
            LnPolicySetting::AutoLn,
            crate::ln_policy::ChartLnProfile::default(),
        );
        boot.score_db
            .insert_score(&ScoreRecord {
                freq_semitones: None,
                chart_sha256: new_sha256,
                ln_policy,
                double_option: DoubleOptionScoreBucket::Off,
                applied_double_option: DoubleOption::Off,
                played_at: 2_500,
                clear_type: ClearType::Hard,
                gauge_type: None,
                gauge_value: None,
                total_notes: 2,
                playtime_seconds: 10,
                score: score_state,
                count_unprocessed_notes: false,
                random_seed: None,
                seed_scheme: String::new(),
                arrange: "Normal".into(),
                arrange_2p: "Normal".into(),
                gauge_option: "Hard".into(),
                rule_mode: RuleMode::Beatoraja.as_str().into(),
                assist_mask: 0,
                autoplay: false,
                device_type: InputDeviceKind::Keyboard,
                replay_path: String::new(),
                source_kind: ScoreSourceKind::Local,
                source_min_bp: None,
            })
            .unwrap();
        boot.score_db
            .upsert_replay_slot(&ReplaySlotRecord {
                chart_sha256: new_sha256,
                ln_policy,
                double_option: DoubleOptionScoreBucket::Off,
                rule_mode: RuleMode::Beatoraja,
                slot: 1,
                rule: crate::config::profile_config::ReplaySlotRule::Always,
                replay_path: "replays/test.toml".into(),
                played_at: 2_500,
                ex_score: Some(4),
                bp: Some(0),
                cb: Some(0),
                max_combo: Some(2),
                clear_rank: None,
                source_kind: ScoreSourceKind::Local,
                source_path: String::new(),
                source_fingerprint: String::new(),
            })
            .unwrap();

        std::fs::write(&chart_path, new_bytes).unwrap();
        let verified = boot.library_db.verify_or_refresh_chart_source(chart_id, 3_000).unwrap();
        assert!(verified.refreshed);
        assert_eq!(verified.source.chart.sha256, new_sha256);

        let mut select_items = vec![SelectItem::Chart(SelectChartRow {
            chart: Some(old_chart),
            table_mode: None,
            chart_analysis: None,
            has_document: false,
            fallback_title: String::new(),
            fallback_artist: String::new(),
            entry_sha256: None,
            download_metadata: Default::default(),
            best_score: None,
            last_played_at: None,
            lr2_added_at: None,
            replay_slots: [false; 4],
            favorite_chart: false,
            favorite_song: false,
            table_level: String::new(),
            table_text: Default::default(),
        })];

        refresh_select_chart_rows_from_db(
            &mut select_items,
            &verified.source.chart,
            &boot.library_db,
            &boot.score_db,
            LnPolicySetting::AutoLn,
            RuleMode::Beatoraja,
        );

        let SelectItem::Chart(row) = &select_items[0] else {
            panic!("expected chart row");
        };
        assert_eq!(row.chart.as_ref().unwrap().sha256, new_sha256);
        assert_eq!(row.best_score.as_ref().map(|b| b.ex_score), Some(4));
        assert_eq!(row.last_played_at, Some(2_500));
        assert_eq!(row.replay_slots, [false, true, false, false]);
        assert!(row.chart_analysis.is_some());

        let metadata = chart_snapshot_metadata_for_chart(&select_items, chart_id, |_| None);
        assert_eq!(metadata.as_ref().and_then(|(_, best)| *best), Some(4));
    }
}

/// G-BATTLE against an opponent that played OpenLR2's S-RANDOM: the arrangement is copied from
/// the opponent's record, through the options of the session, to the chart load.
#[cfg(test)]
mod openlr2_battle_placement_tests {
    use super::*;
    use crate::config::profile_config::{ChartReplicationModeConfig, SevenToNineRuleMode};
    use crate::screens::play_session::{
        Lr2PlacementMode, PlaySessionOptions, SRandomScheme, prepare_play_chart,
    };
    use crate::screens::play_start::{
        BattleTarget, BattleTargetArrangement, BattleTargetPlayback,
        play_session_options_from_start,
    };
    use crate::storage::library_db::LibraryDatabase;

    const TEXT: &str = "#BPM 120\n#WAV01 a.wav\n#00111:01\n#00212:01\n#00313:01\n#00414:01\n\
        #00515:01\n#00618:01\n#00719:01\n#00811:0101\n#00912:0101\n#01013:01010101\n\
        #01116:01010101\n#01215:0101\n";

    fn library() -> (tempfile::TempDir, LibraryDatabase, i64) {
        use crate::storage::import::import_chart_file;
        use crate::storage::migration::{LIBRARY_MIGRATIONS, run_migrations};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("battle.bms");
        std::fs::write(&path, TEXT).unwrap();
        let mut library = LibraryDatabase::open(std::path::Path::new(":memory:")).unwrap();
        run_migrations(library.conn_mut(), LIBRARY_MIGRATIONS).unwrap();
        let chart_id = import_chart_file(&mut library, &path, None, None, 0).unwrap().chart_id;
        (dir, library, chart_id)
    }

    fn lanes(chart: &bmz_chart::model::PlayableChart) -> Vec<(usize, bmz_core::time::TimeUs)> {
        chart
            .lane_notes
            .iter()
            .enumerate()
            .flat_map(|(lane, notes)| notes.iter().map(move |note| (lane, note.time)))
            .collect()
    }

    /// The notes of the 1P side of a G-BATTLE chart (the lanes of a single play); the 2P side
    /// holds the display copy.
    fn player_side(
        chart: &bmz_chart::model::PlayableChart,
    ) -> Vec<(usize, bmz_core::time::TimeUs)> {
        lanes(chart).into_iter().filter(|&(lane, _)| lane < 8).collect()
    }

    /// The opponent: a fresh LR2 S-RANDOM play, and its record as a replay keeps it.
    fn opponent(
        library: &LibraryDatabase,
        chart_id: i64,
    ) -> (Vec<(usize, bmz_core::time::TimeUs)>, BattleTargetArrangement) {
        let fresh = PlaySessionOptions {
            rule_mode: bmz_gameplay::rule::RuleMode::Lr2,
            arrange: ArrangeOption::SRandom,
            lr2_placement: Lr2PlacementMode::Auto,
            bms_random_seed: Some(1234),
            ..Default::default()
        };
        let played = prepare_play_chart(library, chart_id, &fresh, false).unwrap();
        let applied = played.applied_arrange;
        assert_eq!(applied.s_random_scheme, SRandomScheme::OpenLr2V1);
        let arrangement = BattleTargetArrangement {
            chart: None,
            arrange: applied.arrange,
            arrange_2p: applied.arrange_2p,
            double_option: DoubleOption::Off,
            arrange_seed: applied.seed,
            arrange_seed_2p: applied.seed_2p,
            packed_seed: None,
            lr2_seed: applied.lr2_seed,
            arrange_pattern: applied.pattern.clone(),
            legacy_arrange_seed: applied.legacy_seed,
            s_random_scheme: applied.s_random_scheme,
            s_random_scheme_2p: applied.s_random_scheme_2p,
            h_random_threshold_ms: applied.h_random_threshold_ms,
        };
        (lanes(&played.chart), arrangement)
    }

    /// The player's start options for a G-BATTLE against `arrangement`, copied as `mode` says.
    fn g_battle(
        arrangement: &BattleTargetArrangement,
        mode: ChartReplicationModeConfig,
    ) -> PlaySessionOptions {
        g_battle_in(arrangement, mode, KeyMode::K7)
    }

    /// [`g_battle`] for a chart the library lists with `key_mode`.
    fn g_battle_in(
        arrangement: &BattleTargetArrangement,
        mode: ChartReplicationModeConfig,
        key_mode: KeyMode,
    ) -> PlaySessionOptions {
        let mut start = PlayStartOptions {
            session_mode: SessionMode::GBattle,
            arrange: ArrangeOption::SRandom,
            arrange_seed: Some(77),
            lr2_placement: Lr2PlacementMode::Auto,
            bms_random_seed: Some(4321),
            battle_target: Some(BattleTarget {
                provider: "test".into(),
                score_id: "1".into(),
                player_id: "1".into(),
                player_name: "rival".into(),
                rank: 1,
                ex_score: 0,
                gauge: None,
                playback: BattleTargetPlayback::Ghost {
                    arrangement: arrangement.clone(),
                    judges: Vec::new().into(),
                },
            }),
            ..PlayStartOptions::default()
        };
        apply_battle_target_replication(
            &mut start,
            arrangement,
            mode,
            SourceKeyMode::new(key_mode),
        );
        let mut options = play_session_options_from_start(&AppConfig::default(), start);
        options.rule_mode = bmz_gameplay::rule::RuleMode::Lr2;
        options
    }

    #[test]
    fn g_battle_with_the_default_rival_chart_plays_the_opponents_openlr2_placement() {
        let (_dir, library, chart_id) = library();
        let (opponent_lanes, arrangement) = opponent(&library, chart_id);
        let options = g_battle(&arrangement, ChartReplicationModeConfig::RivalChart);
        assert_eq!(options.s_random_scheme, SRandomScheme::OpenLr2V1);
        let prepared = prepare_play_chart(&library, chart_id, &options, false).unwrap();
        assert_eq!(player_side(&prepared.chart), opponent_lanes);
        assert_eq!(
            lanes(prepared.opponent_chart.as_ref().expect("the opponent's chart")),
            opponent_lanes
        );
        assert_eq!(prepared.applied_arrange.s_random_scheme, SRandomScheme::OpenLr2V1);
    }

    /// The player's own side of a G-BATTLE that copies no chart (NONE, RIVALOPTION) is arranged
    /// anew: the same lanes as an ordinary play with the same options and seeds. A same-arrange
    /// retry then places them again.
    #[test]
    fn g_battle_without_a_chart_copy_places_the_own_side_as_an_ordinary_play_does() {
        let (_dir, library, chart_id) = library();
        let (_, mut arrangement) = opponent(&library, chart_id);
        for (mode, rival_option, own_option) in [
            (ChartReplicationModeConfig::None, ArrangeOption::SRandom, ArrangeOption::SRandom),
            (ChartReplicationModeConfig::None, ArrangeOption::SRandom, ArrangeOption::SRandomEx),
            (
                ChartReplicationModeConfig::RivalOption,
                ArrangeOption::SRandom,
                ArrangeOption::Normal,
            ),
            (
                ChartReplicationModeConfig::RivalOption,
                ArrangeOption::SRandomEx,
                ArrangeOption::Normal,
            ),
        ] {
            arrangement.arrange = rival_option;
            let mut options = g_battle(&arrangement, mode);
            if mode == ChartReplicationModeConfig::None {
                options.arrange = own_option;
            }
            assert!(options.battle_opponent.is_some());
            let played = prepare_play_chart(&library, chart_id, &options, false).unwrap();
            let ordinary = PlaySessionOptions {
                rule_mode: bmz_gameplay::rule::RuleMode::Lr2,
                arrange: options.arrange,
                arrange_2p: options.arrange_2p,
                arrange_seed: options.arrange_seed,
                bms_random_seed: options.bms_random_seed,
                lr2_placement: Lr2PlacementMode::Auto,
                ..Default::default()
            };
            let expected = prepare_play_chart(&library, chart_id, &ordinary, false).unwrap();
            assert_eq!(expected.applied_arrange.s_random_scheme, SRandomScheme::OpenLr2V1);
            assert_eq!(player_side(&played.chart), lanes(&expected.chart), "{mode:?}");
            assert_eq!(played.applied_arrange.s_random_scheme, SRandomScheme::OpenLr2V1);
            assert_eq!(played.applied_arrange.lr2_seed, Some(4321));

            let mut retry = PlayStartOptions {
                session_mode: SessionMode::GBattle,
                ..PlayStartOptions::default()
            };
            crate::screens::play_start::apply_arrange_override(&mut retry, &played.applied_arrange);
            let mut retry = play_session_options_from_start(&AppConfig::default(), retry);
            retry.rule_mode = bmz_gameplay::rule::RuleMode::Lr2;
            retry.battle_opponent = options.battle_opponent.clone();
            let again = prepare_play_chart(&library, chart_id, &retry, false).unwrap();
            assert_eq!(player_side(&again.chart), player_side(&played.chart), "{mode:?}");
        }
    }

    /// A single play with S-RANDOM beside a 2P RANDOM records that option without a 2P seed.
    /// The replay the finished play saves is accepted as a G-BATTLE opponent and places the same
    /// lanes.
    #[test]
    fn a_saved_single_play_replay_with_a_random_second_side_is_a_g_battle_opponent() {
        let five_keys = "#BPM 120\n#WAV01 a.wav\n#PLAYER 1\n#00111:01\n#00212:01\n\
            #00313:01\n#00414:01\n#00515:01\n#00611:0101\n#00712:0101\n#00813:01010101\n\
            #00914:0101\n#01015:01010101\n";
        for (text, key_mode, arrange) in [
            (TEXT, KeyMode::K7, ArrangeOption::SRandom),
            (TEXT, KeyMode::K7, ArrangeOption::SRandomEx),
            (five_keys, KeyMode::K5, ArrangeOption::SRandom),
            (five_keys, KeyMode::K5, ArrangeOption::SRandomEx),
        ] {
            let (dir, mut library, _) = library();
            let path = dir.path().join("saved.bms");
            std::fs::write(&path, format!("{text}#TITLE saved\n")).unwrap();
            let chart_id =
                crate::storage::import::import_chart_file(&mut library, &path, None, None, 0)
                    .unwrap()
                    .chart_id;
            let fresh = PlaySessionOptions {
                rule_mode: bmz_gameplay::rule::RuleMode::Lr2,
                arrange,
                arrange_2p: ArrangeOption::Random,
                arrange_seed: Some(5),
                arrange_seed_2p: Some(6),
                lr2_placement: Lr2PlacementMode::Auto,
                bms_random_seed: Some(1234),
                ..Default::default()
            };
            let played = prepare_play_chart(&library, chart_id, &fresh, false).unwrap();
            assert_eq!(played.chart.layout_key_mode().raw(), key_mode);
            assert_eq!(played.applied_arrange.arrange_2p, ArrangeOption::Random);

            let mut replay = saved_replay(dir.path(), &played);
            assert_eq!(replay.arrange_2p_option(), ArrangeOption::Random);
            assert_eq!(replay.arrange_seed_2p, None);
            crate::screens::play_start::normalize_battle_replay_for_key_mode(
                &mut replay,
                SourceKeyMode::new(key_mode),
            )
            .unwrap();
            let playback = BattleTargetPlayback::Replay(Box::new(replay));
            let arrangement = playback.arrangement();
            let mut options = g_battle(&arrangement, ChartReplicationModeConfig::RivalChart);
            let start = PlayStartOptions {
                session_mode: SessionMode::GBattle,
                battle_target: Some(BattleTarget {
                    provider: "local".into(),
                    score_id: "1".into(),
                    player_id: "1".into(),
                    player_name: "me".into(),
                    rank: 1,
                    ex_score: 0,
                    gauge: None,
                    playback,
                }),
                ..PlayStartOptions::default()
            };
            options.battle_opponent =
                play_session_options_from_start(&AppConfig::default(), start).battle_opponent;
            let battle = prepare_play_chart(&library, chart_id, &options, false).unwrap();
            assert_eq!(
                lanes(battle.opponent_chart.as_ref().expect("the opponent's chart")),
                lanes(&played.chart),
                "{key_mode:?} {arrange:?}"
            );
            assert_eq!(player_side(&battle.chart), lanes(&played.chart));
        }
    }

    /// The own replay saved after a battle keeps the 2P option OpenLR2 drew for, as the replay of
    /// a play without an opponent does: played back, it places the 1P lanes of the battle.
    #[test]
    fn the_own_replay_saved_after_a_battle_places_the_same_first_side() {
        macro_rules! case_chart {
            ($name:literal) => {
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../scripts/legacy-compare/cases/",
                    $name,
                    "/chart.bms"
                ))
            };
        }
        for (name, text, arrange_2p, seed) in [
            ("7k random", case_chart!("srandom_7k_p2_random"), ArrangeOption::Random, 7),
            ("7k s-random", case_chart!("srandom_7k_p2_notes_both"), ArrangeOption::SRandom, 1),
            ("5k random", case_chart!("srandom_5k_p2_random"), ArrangeOption::Random, 7),
        ] {
            let (dir, mut library, _) = library();
            let path = dir.path().join("own.bms");
            std::fs::write(&path, text).unwrap();
            let chart_id =
                crate::storage::import::import_chart_file(&mut library, &path, None, None, 0)
                    .unwrap()
                    .chart_id;
            let ordinary = PlaySessionOptions {
                rule_mode: bmz_gameplay::rule::RuleMode::Lr2,
                arrange: ArrangeOption::SRandom,
                arrange_2p,
                lr2_placement: Lr2PlacementMode::Auto,
                bms_random_seed: Some(seed),
                ..Default::default()
            };
            let first = prepare_play_chart(&library, chart_id, &ordinary, false).unwrap();
            let (_, opponent) = replay_opponent(saved_replay(dir.path(), &first));

            for session_mode in [SessionMode::GBattle, SessionMode::Normal] {
                let case = format!("{name} {session_mode:?}");
                let options = PlaySessionOptions {
                    session_mode,
                    battle_opponent: opponent.clone(),
                    ..ordinary.clone()
                };
                let battle = prepare_play_chart(&library, chart_id, &options, false).unwrap();
                assert!(battle.chart.metadata.key_modes.has_display_only_opponent(), "{case}");
                assert_eq!(battle.applied_arrange.s_random_scheme, SRandomScheme::OpenLr2V1);
                assert_eq!(player_side(&battle.chart), player_side(&first.chart), "{case}");

                let replay = saved_replay(dir.path(), &battle);
                assert_eq!(replay.arrange_2p_option(), arrange_2p, "{case}");
                assert_eq!(replay.arrange_seed_2p, None, "{case}");
                let mut start = PlayStartOptions::default();
                crate::screens::play_start::apply_replay(&mut start, &replay).unwrap();
                let mut playback = play_session_options_from_start(&AppConfig::default(), start);
                playback.rule_mode = bmz_gameplay::rule::RuleMode::Lr2;
                let again = prepare_play_chart(&library, chart_id, &playback, false).unwrap();
                assert_eq!(player_side(&again.chart), player_side(&battle.chart), "{case}");

                playback.arrange_2p = ArrangeOption::Normal;
                let bare = prepare_play_chart(&library, chart_id, &playback, false).unwrap();
                assert_ne!(
                    player_side(&bare.chart),
                    player_side(&battle.chart),
                    "the 2P option decides the 1P lanes: {case}"
                );
            }
        }
    }

    /// The copy of the player's own arrangement that 2P only shows is left out of the replay.
    /// Beside an opponent there is no copy, and a 2P option that took no draws is not applied to
    /// begin with.
    #[test]
    fn the_own_replay_saved_after_a_battle_leaves_the_display_side_out() {
        let (dir, library, chart_id) = library();
        let (_, arrangement) = opponent(&library, chart_id);
        let with_opponent = g_battle(&arrangement, ChartReplicationModeConfig::None);
        let alone = PlaySessionOptions { battle_opponent: None, ..with_opponent.clone() };
        for (options, arrange, arrange_2p) in [
            (&alone, ArrangeOption::Mirror, ArrangeOption::Normal),
            (&alone, ArrangeOption::SRandom, ArrangeOption::Random),
            (&with_opponent, ArrangeOption::Mirror, ArrangeOption::Random),
            (&with_opponent, ArrangeOption::SRandom, ArrangeOption::Mirror),
        ] {
            let case = format!("{arrange:?} {arrange_2p:?} {}", options.battle_opponent.is_some());
            let options = PlaySessionOptions { arrange, arrange_2p, ..options.clone() };
            let battle = prepare_play_chart(&library, chart_id, &options, false).unwrap();
            assert!(battle.chart.metadata.key_modes.has_display_only_opponent(), "{case}");
            let applied =
                if options.battle_opponent.is_none() { arrange } else { ArrangeOption::Normal };
            assert_eq!(battle.applied_arrange.arrange_2p, applied, "{case}");
            let replay = saved_replay(dir.path(), &battle);
            assert_eq!(replay.arrange_2p_option(), ArrangeOption::Normal, "{case}");
            assert_eq!(replay.arrange_seed_2p, None, "{case}");
            assert!(replay.s_random_scheme_2p.is_empty(), "{case}");
        }
    }

    /// A retry with another arrangement places 1P the same way from a failed play as from the
    /// result screen: both keep the 2P option of the selection, which a single play does not
    /// apply to notes but which decides whether, and with which draws, OpenLR2 places 1P.
    #[test]
    fn both_different_arrange_retries_of_a_single_play_place_the_first_side_alike() {
        let seven_keys = include_str!(
            "../../../../../../scripts/legacy-compare/cases/srandom_7k_seed7/chart.bms"
        );
        let five_keys = include_str!(
            "../../../../../../scripts/legacy-compare/cases/srandom_5k_p2_random/chart.bms"
        );
        for text in [seven_keys, five_keys] {
            let (dir, mut library, _) = library();
            let path = dir.path().join("retry.bms");
            std::fs::write(&path, text).unwrap();
            let chart_id =
                crate::storage::import::import_chart_file(&mut library, &path, None, None, 0)
                    .unwrap()
                    .chart_id;
            let prepare = |start: PlayStartOptions| {
                let mut options = play_session_options_from_start(&AppConfig::default(), start);
                options.rule_mode = bmz_gameplay::rule::RuleMode::Lr2;
                prepare_play_chart(&library, chart_id, &options, false).unwrap()
            };
            for (arrange_2p, scheme) in [
                (ArrangeOption::RandomEx, SRandomScheme::Lm120HzV1),
                (ArrangeOption::Normal, SRandomScheme::OpenLr2V1),
                (ArrangeOption::Random, SRandomScheme::OpenLr2V1),
                (ArrangeOption::SRandom, SRandomScheme::OpenLr2V1),
                (ArrangeOption::HRandom, SRandomScheme::OpenLr2V1),
            ] {
                // What the selection gives every start, a retry's too.
                let selected = |seed: u64| PlayStartOptions {
                    arrange: ArrangeOption::SRandom,
                    arrange_2p,
                    arrange_seed: Some(seed as i64),
                    arrange_seed_2p: Some(seed as i64 + 1),
                    bms_random_seed: Some(seed),
                    s_random_scheme: SRandomScheme::Lm120HzV1,
                    lr2_placement: Lr2PlacementMode::Auto,
                    ..PlayStartOptions::default()
                };
                let first = prepare(selected(7));
                assert_eq!(first.applied_arrange.s_random_scheme, scheme, "{arrange_2p:?}");

                let mut from_failed = selected(9);
                apply_retry_arrange(
                    &mut from_failed,
                    &first.applied_arrange,
                    ResultRetryMode::DifferentArrange,
                );
                let mut from_result = selected(9);
                apply_result_retry_different_arrange(&mut from_result, &first.applied_arrange);
                assert_eq!(from_failed.arrange_2p, arrange_2p);
                assert_eq!(from_result.arrange_2p, arrange_2p);

                let expected = prepare(selected(9));
                for (route, start) in [("failed", from_failed), ("result", from_result)] {
                    let again = prepare(start);
                    assert_eq!(
                        again.applied_arrange.s_random_scheme, scheme,
                        "{route} {arrange_2p:?}"
                    );
                    assert_eq!(
                        lanes(&again.chart),
                        lanes(&expected.chart),
                        "{route} {arrange_2p:?}"
                    );
                }
            }
        }
    }

    /// Where 2P has notes of its own the retry keeps the option they were arranged by.
    #[test]
    fn a_different_arrange_retry_keeps_the_option_of_an_arranged_second_side() {
        use crate::screens::play_session::AppliedArrange;
        let single = AppliedArrange {
            source_key_mode: Some(SourceKeyMode::K7),
            arrange: ArrangeOption::SRandom,
            arrange_2p: ArrangeOption::Mirror,
            ..AppliedArrange::default()
        };
        for (applied, expected) in [
            (single.clone(), ArrangeOption::RandomEx),
            (
                AppliedArrange {
                    source_key_mode: Some(SourceKeyMode::new(KeyMode::K14)),
                    ..single.clone()
                },
                ArrangeOption::Mirror,
            ),
            (
                AppliedArrange { double_option: DoubleOption::Battle, ..single.clone() },
                ArrangeOption::Mirror,
            ),
            (
                AppliedArrange {
                    key_mode_conversion: KeyModeConversionConfig::SpToDp,
                    ..single.clone()
                },
                ArrangeOption::Mirror,
            ),
        ] {
            let mut options =
                PlayStartOptions { arrange_2p: ArrangeOption::RandomEx, ..Default::default() };
            apply_retry_arrange(&mut options, &applied, ResultRetryMode::DifferentArrange);
            assert_eq!(options.arrange, ArrangeOption::SRandom);
            assert_eq!(options.arrange_2p, expected, "{applied:?}");
        }
    }

    type RetryRoute = fn(&mut PlayStartOptions, &crate::screens::play_session::AppliedArrange);

    /// The same arrangement again: from a failed play, and from the result screen.
    const SAME_ARRANGE_ROUTES: [RetryRoute; 2] = [
        |options, applied| apply_retry_arrange(options, applied, ResultRetryMode::SameArrange),
        apply_same_arrange_retry,
    ];

    /// Another arrangement: from a failed play, and from the result screen.
    const DIFFERENT_ARRANGE_ROUTES: [RetryRoute; 2] = [
        |options, applied| apply_retry_arrange(options, applied, ResultRetryMode::DifferentArrange),
        apply_result_retry_different_arrange,
    ];

    /// The library lists it as 7 keys, LR2 reads it as 5: `18` is in an unselected branch.
    const LISTED_AS_SEVEN_KEYS: &str = "#BPM 120\n#WAV01 a.wav\n#RANDOM 2\n#IF 2\n#00118:01\n\
        #ENDIF\n#ENDRANDOM\n#00211:01\n#00312:01\n#00413:01\n#00514:01\n#00615:01\n";

    fn imported(text: &str) -> (tempfile::TempDir, LibraryDatabase, i64, SourceKeyMode) {
        let (dir, mut library, _) = library();
        let path = dir.path().join("listed.bms");
        std::fs::write(&path, text).unwrap();
        let chart_id =
            crate::storage::import::import_chart_file(&mut library, &path, None, None, 0)
                .unwrap()
                .chart_id;
        let row = library.list_charts_by_ids(&[chart_id]).unwrap().pop().unwrap();
        let listed = SourceKeyMode::new(KeyMode::from_str_opt(&row.mode).unwrap());
        (dir, library, chart_id, listed)
    }

    /// Prepares a start as the app does, from the keys the library lists.
    fn started(
        library: &LibraryDatabase,
        chart_id: i64,
        listed: SourceKeyMode,
        mut start: PlayStartOptions,
    ) -> anyhow::Result<crate::screens::play_session::PreparedPlayChart> {
        normalize_key_mode_conversion(listed, &mut start);
        let mut options = play_session_options_from_start(&AppConfig::default(), start);
        options.rule_mode = bmz_gameplay::rule::RuleMode::Lr2;
        prepare_play_chart(library, chart_id, &options, false)
    }

    /// What the selection gives a start: 1P S-RANDOM with the given 2P option.
    fn selected(
        arrange_2p: ArrangeOption,
        conversion: KeyModeConversionConfig,
        rule: SevenToNineRuleMode,
    ) -> PlayStartOptions {
        PlayStartOptions {
            arrange: ArrangeOption::SRandom,
            arrange_2p,
            arrange_seed: Some(5),
            arrange_seed_2p: Some(6),
            bms_random_seed: Some(1),
            lr2_placement: Lr2PlacementMode::Auto,
            key_mode_conversion: conversion,
            seven_to_nine_rule_mode: rule,
            ..PlayStartOptions::default()
        }
    }

    /// The lane each lane of `from` went to, when every note of a lane went to the same one.
    fn lane_map(
        from: &bmz_chart::model::PlayableChart,
        to: &bmz_chart::model::PlayableChart,
        lanes: std::ops::RangeInclusive<usize>,
    ) -> std::collections::BTreeMap<usize, usize> {
        let mut map = std::collections::BTreeMap::new();
        for lane in lanes {
            for note in &from.lane_notes[lane] {
                let now = to
                    .lane_notes
                    .iter()
                    .position(|notes| notes.iter().any(|n| (n.id, n.time) == (note.id, note.time)))
                    .expect("the note is on the converted chart");
                assert_eq!(*map.entry(lane).or_insert(now), now, "lane {lane} was split");
            }
        }
        map
    }

    /// A replay saved without a conversion keeps its 7-key placement when it is shown on 9 keys,
    /// and so does a same-arrange retry of it.
    #[test]
    fn an_openlr2_replay_is_reproduced_before_seven_to_nine() {
        let text = include_str!(
            "../../../../../../scripts/legacy-compare/cases/srandom_7k_p2_random/chart.bms"
        );
        let (dir, library, chart_id, listed) = imported(text);
        assert_eq!(listed.raw(), KeyMode::K7);
        for arrange_2p in [ArrangeOption::Normal, ArrangeOption::Random, ArrangeOption::SRandom] {
            let off =
                selected(arrange_2p, KeyModeConversionConfig::Off, SevenToNineRuleMode::Keys7);
            let played = started(&library, chart_id, listed, off).unwrap();
            assert_eq!(played.applied_arrange.s_random_scheme, SRandomScheme::OpenLr2V1);
            let replay = saved_replay(dir.path(), &played);

            let selection = || {
                selected(
                    ArrangeOption::RandomEx,
                    KeyModeConversionConfig::SevenToNine,
                    SevenToNineRuleMode::Keys7,
                )
            };
            let mut start = selection();
            crate::screens::play_start::apply_replay(&mut start, &replay).unwrap();
            let shown = started(&library, chart_id, listed, start).unwrap();
            assert_eq!(
                shown.applied_arrange.key_mode_conversion,
                KeyModeConversionConfig::SevenToNine
            );
            let map = lane_map(&played.chart, &shown.chart, 1..=7);
            let targets: std::collections::BTreeSet<_> = map.values().collect();
            assert_eq!(targets.len(), map.len(), "{arrange_2p:?}: {map:?}");
            assert!(map.len() > 1);

            for route in SAME_ARRANGE_ROUTES {
                let mut retry = selection();
                route(&mut retry, &shown.applied_arrange);
                let again = started(&library, chart_id, listed, retry).unwrap();
                assert_eq!(lanes(&again.chart), lanes(&shown.chart), "{arrange_2p:?}");
                assert_eq!(again.applied_arrange, shown.applied_arrange, "{arrange_2p:?}");
                assert!(!again.score_save_disabled);
                // The record of the retry is a 7-key one again.
                let saved = saved_replay(dir.path(), &again);
                let mut plain = PlayStartOptions::default();
                crate::screens::play_start::apply_replay(&mut plain, &saved).unwrap();
                let plain = started(&library, chart_id, listed, plain).unwrap();
                assert_eq!(lanes(&plain.chart), lanes(&played.chart), "{arrange_2p:?}");
            }

            // A new play with the conversion is arranged by BMZ, as before.
            let fresh = started(&library, chart_id, listed, selection()).unwrap();
            assert_eq!(fresh.applied_arrange.s_random_scheme, SRandomScheme::Lm120HzV1);
        }
    }

    /// A conversion that applies to the listed keys only changes neither a replay nor what a
    /// same-arrange retry of it plays and saves.
    #[test]
    fn a_replay_and_its_retry_ignore_a_conversion_the_played_keys_do_not_take() {
        let (dir, library, chart_id, listed) = imported(LISTED_AS_SEVEN_KEYS);
        assert_eq!(listed.raw(), KeyMode::K7);
        let off = selected(
            ArrangeOption::Random,
            KeyModeConversionConfig::Off,
            SevenToNineRuleMode::Keys7,
        );
        let played = started(&library, chart_id, listed, off).unwrap();
        assert_eq!(played.chart.layout_key_mode().raw(), KeyMode::K5);
        assert_eq!(played.applied_arrange.s_random_scheme, SRandomScheme::OpenLr2V1);
        let replay = saved_replay(dir.path(), &played);
        for (conversion, rule) in [
            (KeyModeConversionConfig::Off, SevenToNineRuleMode::Keys7),
            (KeyModeConversionConfig::SevenToNine, SevenToNineRuleMode::Keys7),
            (KeyModeConversionConfig::SevenToNine, SevenToNineRuleMode::Keys9),
            (KeyModeConversionConfig::SevenToSix, SevenToNineRuleMode::Keys7),
            (KeyModeConversionConfig::SevenToEight, SevenToNineRuleMode::Keys7),
        ] {
            let selection = || selected(ArrangeOption::Normal, conversion, rule);
            let mut start = selection();
            crate::screens::play_start::apply_replay(&mut start, &replay).unwrap();
            let shown = started(&library, chart_id, listed, start).unwrap();
            assert_eq!(lanes(&shown.chart), lanes(&played.chart), "{conversion:?} {rule:?}");
            for route in SAME_ARRANGE_ROUTES {
                let mut retry = selection();
                route(&mut retry, &shown.applied_arrange);
                let again = started(&library, chart_id, listed, retry).unwrap();
                assert_eq!(lanes(&again.chart), lanes(&played.chart), "{conversion:?} {rule:?}");
                assert!(!again.score_save_disabled, "{conversion:?} {rule:?}");
            }
        }
    }

    /// The selected session mode does not apply to a replay. Where OpenLR2's placement cannot be
    /// reproduced in it, the same-arrange retry of the replay stays in the replay's session.
    #[test]
    fn a_same_arrange_retry_of_a_replay_is_not_blocked_by_the_selected_session() {
        let (dir, library, chart_id, listed) = imported(TEXT);
        let selection = |session_mode: SessionMode| PlayStartOptions {
            session_mode,
            autoplay: session_mode.primary_autoplay(),
            ..selected(
                ArrangeOption::Normal,
                KeyModeConversionConfig::Off,
                SevenToNineRuleMode::Keys7,
            )
        };
        let played = started(&library, chart_id, listed, selection(SessionMode::Normal)).unwrap();
        let mut start = PlayStartOptions::default();
        let replay = saved_replay(dir.path(), &played);
        crate::screens::play_start::apply_replay(&mut start, &replay).unwrap();
        let shown = started(&library, chart_id, listed, start).unwrap();
        for (mode, expected) in [
            (SessionMode::Normal, SessionMode::Normal),
            (SessionMode::Autoplay, SessionMode::Autoplay),
            (SessionMode::Practice, SessionMode::Normal),
            (SessionMode::GBattle, SessionMode::Normal),
            (SessionMode::AutoplayBattle, SessionMode::Normal),
        ] {
            for route in SAME_ARRANGE_ROUTES {
                let mut retry = selection(mode);
                route(&mut retry, &shown.applied_arrange);
                keep_session_of_openlr2_placement(
                    &mut retry,
                    &shown.applied_arrange,
                    SessionMode::Normal,
                );
                assert_eq!(retry.session_mode, expected);
                assert_eq!(retry.autoplay, expected.primary_autoplay());
                let again = started(&library, chart_id, listed, retry).unwrap();
                assert_eq!(lanes(&again.chart), lanes(&played.chart), "{mode:?}");
            }
        }
        // A play BMZ arranged keeps the selected session.
        let mut retry = selection(SessionMode::GBattle);
        keep_session_of_openlr2_placement(
            &mut retry,
            &crate::screens::play_session::AppliedArrange::default(),
            SessionMode::Normal,
        );
        assert_eq!(retry.session_mode, SessionMode::GBattle);
    }

    /// The retry of an ordinary play is prepared and keyed as the play was, though the conversion
    /// or the DOUBLE option selected for it does nothing on the keys LR2 reads.
    #[test]
    fn a_retry_asks_for_the_key_options_of_the_play_again() {
        let (_dir, library, chart_id, listed) = imported(LISTED_AS_SEVEN_KEYS);
        for (conversion, rule, unsaved) in [
            (KeyModeConversionConfig::SevenToNine, SevenToNineRuleMode::Keys7, false),
            (KeyModeConversionConfig::SevenToNine, SevenToNineRuleMode::Keys9, true),
            (KeyModeConversionConfig::SevenToSix, SevenToNineRuleMode::Keys7, true),
        ] {
            let selection = || selected(ArrangeOption::RandomEx, conversion, rule);
            let first = started(&library, chart_id, listed, selection()).unwrap();
            assert_eq!(first.applied_arrange.s_random_scheme, SRandomScheme::OpenLr2V1);
            assert_eq!(first.score_save_disabled, unsaved);
            for route in SAME_ARRANGE_ROUTES.into_iter().chain(DIFFERENT_ARRANGE_ROUTES) {
                let mut retry = selection();
                route(&mut retry, &first.applied_arrange);
                let again = started(&library, chart_id, listed, retry).unwrap();
                assert_eq!(lanes(&again.chart), lanes(&first.chart), "{conversion:?} {rule:?}");
                assert_eq!(again.score_save_disabled, unsaved, "{conversion:?} {rule:?}");
            }
        }

        // Listed as 7 keys, read as 14: D-BATTLE is in the key only, and the score is not saved.
        let (_dir, library, chart_id, listed) =
            imported("#BPM 120\n#WAV01 a.wav\n#00111:01\n#00118:01\n#00121:00\n");
        assert_eq!(listed.raw(), KeyMode::K7);
        let selection = || PlayStartOptions {
            double_option: DoubleOption::Battle,
            ..selected(
                ArrangeOption::Normal,
                KeyModeConversionConfig::Off,
                SevenToNineRuleMode::Keys7,
            )
        };
        let first = started(&library, chart_id, listed, selection()).unwrap();
        assert_eq!(first.chart.layout_key_mode().raw(), KeyMode::K14);
        assert_eq!(first.applied_arrange.double_option, DoubleOption::Off);
        assert!(first.score_save_disabled);
        for route in SAME_ARRANGE_ROUTES.into_iter().chain(DIFFERENT_ARRANGE_ROUTES) {
            let mut retry = selection();
            route(&mut retry, &first.applied_arrange);
            let again = started(&library, chart_id, listed, retry).unwrap();
            assert_eq!(again.score_key, first.score_key);
            assert!(again.score_save_disabled);
        }
    }

    /// The replay a finished LR2 play saves, loaded back.
    fn saved_replay(
        root: &std::path::Path,
        played: &crate::screens::play_session::PreparedPlayChart,
    ) -> crate::storage::replay::ReplayFile {
        let (_, path) = store_played(root, played, true);
        crate::storage::replay::load_replay(&root.join(path)).unwrap()
    }

    fn store_played(
        root: &std::path::Path,
        played: &crate::screens::play_session::PreparedPlayChart,
        auto_save: bool,
    ) -> (crate::storage::score_db::ScoreDatabase, String) {
        use crate::config::profile_config::{IrConfig, ReplayConfig};
        use crate::storage::migration::{NETWORK_MIGRATIONS, SCORE_MIGRATIONS, run_migrations};
        use crate::storage::network_db::NetworkDatabase;
        use crate::storage::score_db::ScoreDatabase;

        let paths = crate::paths::ProfilePaths {
            root_dir: root.to_path_buf(),
            profile_toml: root.join("profile.toml"),
            collection_db: root.join("collection.db"),
            score_db: root.join("score.db"),
            network_db: root.join("network.db"),
            replay_dir: root.join("replay"),
        };
        let mut conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::storage::common::configure_connection(&conn).unwrap();
        run_migrations(&mut conn, SCORE_MIGRATIONS).unwrap();
        let mut score_db = ScoreDatabase::from_connection(conn);
        let mut network = rusqlite::Connection::open_in_memory().unwrap();
        crate::storage::common::configure_connection(&network).unwrap();
        run_migrations(&mut network, NETWORK_MIGRATIONS).unwrap();
        let mut network_db = NetworkDatabase::from_connection(network);
        let mut session = crate::screens::play_finish::fixture_finished_session();
        session.chart = std::sync::Arc::clone(&played.chart);
        if !auto_save {
            let notes = bmz_gameplay::score::scored_note_count(&session.chart);
            session.scored_total_notes = notes;
            session.score.judges.fast_pgreat = notes;
            session.score.past_notes = notes;
            session.score.ghost = vec![0; notes as usize];
        }
        session.rule_mode = bmz_gameplay::rule::RuleMode::Lr2;
        session.replay_recorder.record(bmz_core::input::InputEvent {
            lane: Lane::Key1,
            kind: bmz_core::input::InputKind::Press,
            time: bmz_core::time::TimeUs(10),
            source: bmz_core::input::InputSource::Human,
            device_kind: bmz_core::input::InputDeviceKind::Keyboard,
            scratch_direction: None,
        });
        let stored = crate::screens::play_finish::store_session_result(
            &mut score_db,
            &mut network_db,
            &paths,
            &ReplayConfig {
                auto_save,
                slot_rules: crate::config::profile_config::default_slot_rules(),
            },
            &IrConfig::default(),
            &session,
            1_700_000_100,
            &played.applied_arrange,
            played.score_key,
            false,
        )
        .unwrap();
        (score_db, stored.replay_path)
    }

    #[test]
    fn saved_replay_keeps_native_adds_separate_from_the_battle_player() {
        use crate::config::profile_config::{AssistLongNoteMode, AssistMineMode, AssistScrollMode};
        use bmz_gameplay::rule::RuleMode;
        let (dir, library, id, listed) = imported(
            "#BPM 120\n#WAV01 a.wav\n#RANDOM 2\n#IF 1\n#00111:0101\n#ENDIF\n#IF 2\n#00113:0101\n#ENDIF\n#ENDRANDOM\n#00112:00010001\n#00219:0101\n#00312:01\n",
        );
        let mut options = PlayStartOptions {
            arrange: ArrangeOption::Random,
            arrange_seed: Some(42),
            random_trainer_seed: Some(555),
            bms_random_seed: Some(1),
            ..Default::default()
        };
        options.assist.long_note_mode = AssistLongNoteMode::AddLn;
        options.assist.long_note_rate = 1.0;
        options.assist.mine_mode = AssistMineMode::AddRandom;
        options.assist.scroll_mode = AssistScrollMode::Add;
        options.assist.scroll_section = 1;
        let original = started(&library, id, listed, options).unwrap();
        assert!(!original.chart.long_notes.is_empty());
        assert!(original.assist_runtime.score_update_enabled());
        let mut file = saved_replay(dir.path(), &original);
        assert_eq!(file.rule_mode, Some(RuleMode::Lr2));
        assert_eq!(file.bmz_chart_modifiers.unwrap().seed, 42);
        assert_eq!(file.arrange_seed, Some(555));
        assert!(!file.bms_random_choices.as_ref().unwrap().is_empty() || file.lr2_seed.is_some());
        let mut start = PlayStartOptions::default();
        crate::screens::play_start::apply_replay(&mut start, &file).unwrap();
        let shown = started(&library, id, listed, start).unwrap();
        let objects = |chart: &bmz_chart::model::PlayableChart| {
            chart
                .lane_notes
                .iter()
                .flatten()
                .map(|n| (n.lane, n.time, n.kind, n.damage))
                .collect::<Vec<_>>()
        };
        assert_eq!(objects(&shown.chart), objects(&original.chart));
        assert_eq!(shown.chart.scroll_events, original.chart.scroll_events);

        file.rule_mode = Some(RuleMode::Dx);
        let (_, battle_opponent) = replay_opponent(file);
        let battle = PlaySessionOptions {
            rule_mode: RuleMode::Lr2,
            session_mode: SessionMode::GBattle,
            battle_opponent,
            ..Default::default()
        };
        let prepared = prepare_play_chart(&library, id, &battle, false).unwrap();
        let opponent = prepared.opponent_chart.unwrap();
        assert_eq!(objects(&opponent), objects(&original.chart));
        assert_eq!(opponent.scroll_events, original.chart.scroll_events);
        assert!(prepared.chart.long_notes.iter().all(|p| p.lane.index() >= 8));
        assert!(prepared.chart.lane_notes[..8].iter().flatten().all(|n| n.damage.is_none()));
        assert_eq!(prepared.score_key.rule_mode, RuleMode::Lr2);
        assert!(prepared.assist_runtime.score_update_enabled());
        assert!(!prepared.score_save_disabled);
    }

    /// The opponent of a G-BATTLE from a replay, as the replay is launched.
    fn replay_opponent(
        replay: crate::storage::replay::ReplayFile,
    ) -> (BattleTargetArrangement, Option<crate::screens::play_session::BattleOpponentOptions>)
    {
        let playback = BattleTargetPlayback::Replay(Box::new(replay));
        let arrangement = playback.arrangement();
        let start = PlayStartOptions {
            session_mode: SessionMode::GBattle,
            battle_target: Some(BattleTarget {
                provider: "local".into(),
                score_id: "1".into(),
                player_id: "1".into(),
                player_name: "me".into(),
                rank: 1,
                ex_score: 0,
                gauge: None,
                playback,
            }),
            ..PlayStartOptions::default()
        };
        let options = play_session_options_from_start(&AppConfig::default(), start);
        (arrangement, options.battle_opponent)
    }

    /// An LR2 play of `text` with 1P S-RANDOM and 2P RANDOM, and the chart it was played from.
    fn played_with_a_random_second_side(
        text: &str,
    ) -> (
        tempfile::TempDir,
        LibraryDatabase,
        i64,
        KeyMode,
        crate::screens::play_session::PreparedPlayChart,
    ) {
        let (dir, mut library, _) = library();
        let path = dir.path().join("second.bms");
        std::fs::write(&path, text).unwrap();
        let chart_id =
            crate::storage::import::import_chart_file(&mut library, &path, None, None, 0)
                .unwrap()
                .chart_id;
        let row = library.list_charts_by_ids(&[chart_id]).unwrap().pop().unwrap();
        let fresh = PlaySessionOptions {
            rule_mode: bmz_gameplay::rule::RuleMode::Lr2,
            arrange: ArrangeOption::SRandom,
            arrange_2p: ArrangeOption::Random,
            arrange_seed: Some(5),
            arrange_seed_2p: Some(6),
            lr2_placement: Lr2PlacementMode::Auto,
            bms_random_seed: Some(1234),
            ..Default::default()
        };
        let played = prepare_play_chart(&library, chart_id, &fresh, false).unwrap();
        (dir, library, chart_id, KeyMode::from_str_opt(&row.mode).unwrap(), played)
    }

    fn check_battle_replay(
        library: &LibraryDatabase,
        chart_id: i64,
        replay: &mut crate::storage::replay::ReplayFile,
    ) -> anyhow::Result<()> {
        let chart = crate::screens::play_session::load_source_chart_for_chart_with_verified_bytes(
            library, chart_id, None, None,
        )?;
        crate::app::play_flow_practice::prepare_battle_replay(
            library,
            chart_id,
            &chart,
            &crate::config::profile_config::ProfileConfig::new_default("test", "Test", 1),
            replay,
            None,
        )
    }

    const DSC_NINE: &str = "#BPM 120\n#WAV01 a.wav\n#FP/DSC\n#00116:01\n#00211:01\n\
        #00312:01\n#00413:01\n#00514:01\n#00615:01\n#00718:01\n#00819:01\n#00926:01\n";

    fn assert_same_objects(
        actual: &bmz_chart::model::PlayableChart,
        expected: &bmz_chart::model::PlayableChart,
    ) {
        let objects = |chart: &bmz_chart::model::PlayableChart| {
            chart
                .lane_notes
                .iter()
                .flatten()
                .map(|n| (n.lane, n.time, n.kind, n.sound, n.damage))
                .collect::<Vec<_>>()
        };
        let holds = |chart: &bmz_chart::model::PlayableChart| {
            chart
                .long_notes
                .iter()
                .map(|ln| (ln.lane, ln.start_time, ln.end_time, ln.style, ln.sound))
                .collect::<Vec<_>>()
        };
        assert_eq!(objects(actual), objects(expected));
        assert_eq!(holds(actual), holds(expected));
        assert_eq!(actual.scroll_events, expected.scroll_events);
    }

    /// Both ways of reading the saved EX attempt must resolve the same chart as
    /// the input replay, including SP draws which aren't visible on the host.
    fn check_lr2_battle_paths(
        root: &std::path::Path,
        library: &LibraryDatabase,
        id: i64,
        listed: SourceKeyMode,
        played: &crate::screens::play_session::PreparedPlayChart,
    ) {
        use crate::app::select_ir_battle::{mybest_ghost_target, mybest_seed_playback};
        use ChartReplicationModeConfig::{None as NoCopy, RivalChart, RivalOption};

        let replay = saved_replay(root, played);
        let (db, path) = store_played(root, played, false);
        assert!(path.is_empty());
        let record = || db.best_battle_ghost(played.score_key).unwrap().unwrap();
        let seed = mybest_seed_playback(record()).unwrap();
        assert!(matches!(seed, BattleTargetPlayback::RecordedSeed(_)));
        let target = mybest_ghost_target(record()).unwrap();
        assert!(matches!(target.playback, BattleTargetPlayback::Ghost { .. }));
        assert_eq!(target.playback.arrangement(), seed.arrangement());
        let input = BattleTargetPlayback::Replay(Box::new(replay));
        let play = |playback: BattleTargetPlayback, replication| {
            let arrangement = playback.arrangement();
            let mut start = PlayStartOptions {
                session_mode: SessionMode::GBattle,
                battle_target: Some(BattleTarget { playback, ..target.clone() }),
                arrange: ArrangeOption::Mirror,
                arrange_seed: Some(77),
                arrange_seed_2p: Some(78),
                bms_random_seed: Some(4321),
                lr2_placement: Lr2PlacementMode::Auto,
                ..Default::default()
            };
            apply_battle_target_replication(&mut start, &arrangement, replication, listed);
            if !replication.copies_chart() {
                assert_eq!(start.arrange_seed, Some(77));
                assert_eq!(start.arrange_seed_2p, Some(78));
                assert_eq!(start.lr2_seed, None);
                assert_eq!(start.bms_random_choices, None);
                assert_eq!(start.lr2_placement, Lr2PlacementMode::Auto);
                assert_eq!(
                    start.arrange,
                    if replication == NoCopy { ArrangeOption::Mirror } else { arrangement.arrange }
                );
            }
            let result = started(library, id, listed, start).unwrap();
            assert_same_objects(result.opponent_chart.as_deref().unwrap(), &played.chart);
            result
        };
        let reference = play(input, RivalChart);
        if played.chart.source_key_mode() == SourceKeyMode::K9 {
            assert!(reference.chart.lane_notes.iter().flatten().all(|n| n.damage.is_none()));
        }
        for playback in [seed, target.playback.clone()] {
            let copy = play(playback, RivalChart);
            assert_same_objects(&copy.chart, &reference.chart);
            assert_eq!(copy.applied_arrange.lr2_seed, played.applied_arrange.lr2_seed);
            assert_eq!(
                copy.applied_arrange.s_random_scheme,
                played.applied_arrange.s_random_scheme
            );
            assert_eq!(copy.applied_arrange.double_option, played.applied_arrange.double_option);
        }
        if played.chart.source_key_mode().is_double() {
            assert_same_objects(&reference.chart, &played.chart);
        } else if played.chart.source_key_mode() != SourceKeyMode::K9 {
            assert_eq!(player_side(&reference.chart), player_side(&played.chart));
        }
        for setting in [NoCopy, RivalOption] {
            play(target.playback.clone(), setting);
        }
    }

    #[test]
    fn s_random_mybest_restores_openlr2_draws_including_the_unplayed_side() {
        use ArrangeOption::{Random, SRandom, SRandomEx};
        for (text, first, second) in [
            (LISTED_AS_SEVEN_KEYS, SRandom, Random),
            (TEXT, SRandom, Random),
            (SECOND_SIDE_TEXT, SRandom, SRandom),
            (SECOND_SIDE_TEXT, SRandom, SRandomEx),
            ("#PLAYER 3\n#BPM 120\n#00111:0101\n#00225:0101\n", Random, SRandom),
            (DP_BATTLE_TEXT, Random, SRandom),
            (DP_BATTLE_TEXT, SRandom, Random),
        ] {
            let (dir, library, id, listed) = imported(text);
            let start = PlayStartOptions {
                arrange: first,
                arrange_2p: second,
                arrange_seed: Some(5),
                arrange_seed_2p: Some(6),
                bms_random_seed: Some(1),
                lr2_placement: Lr2PlacementMode::Auto,
                ..Default::default()
            };
            let played = started(&library, id, listed, start).unwrap();
            let applied = &played.applied_arrange;
            assert_eq!(applied.arrange_2p, second);
            assert!(
                applied.s_random_scheme == SRandomScheme::OpenLr2V1
                    || applied.s_random_scheme_2p == Some(SRandomScheme::OpenLr2V1)
            );
            check_lr2_battle_paths(dir.path(), &library, id, listed, &played);
        }
    }

    fn assert_battle_input_kept(
        library: &LibraryDatabase,
        id: i64,
        mut replay: crate::storage::replay::ReplayFile,
        press: Lane,
        hold: Lane,
    ) {
        replay.events[0].lane = press;
        replay.ready_holds.push(bmz_core::replay::ReplayReadyHold {
            lane: hold,
            alternate_scratch: false,
            started_at: bmz_core::time::TimeUs(0),
            scratch_direction: None,
        });
        check_battle_replay(library, id, &mut replay).unwrap();
        assert_eq!(replay.events[0].lane, press);
        assert_eq!(replay.ready_holds[0].lane, hold);
    }

    #[test]
    fn bmz_s_random_under_lr2_keeps_the_extra_keys_of_a_five_key_listing() {
        let (dir, library, id, listed) =
            imported("#BPM 120\n#WAV01 a.wav\n#00111:01010101\n#00118:00\n");
        assert_eq!(listed, SourceKeyMode::K5);
        let start = PlayStartOptions {
            arrange: ArrangeOption::SRandom,
            arrange_seed: Some(52),
            bms_random_seed: Some(1),
            s_random_scheme: SRandomScheme::Legacy40MsV1,
            lr2_placement: Lr2PlacementMode::Recorded,
            ..Default::default()
        };
        let played = started(&library, id, listed, start).unwrap();
        assert_eq!(played.chart.source_key_mode(), SourceKeyMode::K7);
        assert_eq!(played.applied_arrange.double_option, DoubleOption::Off);
        assert_eq!(played.applied_arrange.s_random_scheme, SRandomScheme::Legacy40MsV1);
        let mut replay = saved_replay(dir.path(), &played);
        assert_battle_input_kept(&library, id, replay.clone(), Lane::Key6, Lane::Key7);
        replay.version = 3;
        replay.lr2_seed = None;
        replay.bms_random_choices = None;
        replay.bms_switch_choices = None;
        assert_battle_input_kept(&library, id, replay, Lane::Key6, Lane::Key7);
    }

    const LISTED_AS_SP: &str =
        "#BPM 120\n#WAV01 a.wav\n#00111:01\n#00218:01\n#00319:01\n#00121:00\n";

    #[test]
    fn fixed_flip_mybest_restores_the_played_dp_layout_and_branches() {
        use ArrangeOption::{Mirror, Normal, Random};
        let branch = format!(
            "{LISTED_AS_SP}#RANDOM 2\n#IF 1\n#00413:01\n#ENDIF\n#IF 2\n#00414:01\n#ENDIF\n#ENDRANDOM\n"
        );
        let ten = "#BPM 120\n#WAV01 a.wav\n#00111:01\n#00222:01\n#00314:01\n";
        for (text, first, second, choices, mode) in [
            (LISTED_AS_SP, Normal, Normal, None, SourceKeyMode::K14),
            (branch.as_str(), Mirror, Mirror, Some(vec![2]), SourceKeyMode::K14),
            (branch.as_str(), Normal, Random, None, SourceKeyMode::K14),
            (DP_BATTLE_TEXT, Random, Mirror, None, SourceKeyMode::K14),
            (ten, Random, Random, None, SourceKeyMode::K10),
        ] {
            let (dir, library, id, listed) = imported(text);
            let start = PlayStartOptions {
                arrange: first,
                arrange_2p: second,
                double_option: DoubleOption::Flip,
                bms_random_seed: Some(1),
                bms_random_choices: choices,
                lr2_placement: Lr2PlacementMode::Auto,
                ..Default::default()
            };
            let played = started(&library, id, listed, start).unwrap();
            assert_eq!(played.chart.source_key_mode(), mode);
            assert_eq!(played.applied_arrange.double_option, DoubleOption::Flip);
            check_lr2_battle_paths(dir.path(), &library, id, listed, &played);
        }
    }

    #[test]
    fn fixed_flip_mybest_keeps_old_dp_seeds_and_mirrors_after_the_lr2_read() {
        use crate::app::select_ir_battle::mybest_ghost_target;
        use ArrangeOption::{Mirror, Normal, Random};
        use ChartReplicationModeConfig::{RivalChart, RivalChartMirror};
        let (dir, library, id, listed) = imported(LISTED_AS_SP);
        assert_eq!(listed, SourceKeyMode::K7);
        for (second, seed) in
            [(Normal, None), (Mirror, None), (Random, Some(0)), (Random, Some(109))]
        {
            let start = PlayStartOptions {
                arrange_2p: second,
                double_option: DoubleOption::Flip,
                arrange_seed: Some(42),
                arrange_seed_2p: seed,
                bms_random_choices: Some(Vec::new()),
                ..Default::default()
            };
            let played = started(&library, id, listed, start).unwrap();
            assert_eq!(played.chart.source_key_mode(), SourceKeyMode::K14);
            let (db, path) = store_played(dir.path(), &played, false);
            assert!(path.is_empty());
            // Neither the layout row nor the fallback belongs to imported scores.
            db.conn().execute("UPDATE score_history SET source_kind = 'Beatoraja'", []).unwrap();
            let imported = db.best_battle_ghost(played.score_key).unwrap().unwrap();
            assert!(imported.lr2_layout.is_none());
            db.conn().execute("UPDATE score_history SET source_kind = 'Local'", []).unwrap();
            db.conn().execute("DELETE FROM score_history_lr2_s_random", []).unwrap();
            if seed.is_none() {
                db.conn().execute("UPDATE score_history SET random_seed = NULL", []).unwrap();
            }
            let record = db.best_battle_ghost(played.score_key).unwrap().unwrap();
            assert_eq!(record.random_seed, seed.map(|p2| 42 + (p2 << 24)));
            let arrangement = mybest_ghost_target(record).unwrap().playback.arrangement();
            for mode in [
                RivalChart,
                RivalChartMirror,
                ChartReplicationModeConfig::RivalOption,
                ChartReplicationModeConfig::None,
            ] {
                let options = g_battle_in(&arrangement, mode, listed.raw());
                let copy = prepare_play_chart(&library, id, &options, false).unwrap();
                assert_same_objects(copy.opponent_chart.as_ref().unwrap(), &played.chart);
                if mode == ChartReplicationModeConfig::None {
                    assert_eq!(copy.applied_arrange.double_option, DoubleOption::Off);
                    continue;
                }
                assert_eq!(copy.applied_arrange.double_option, DoubleOption::Flip);
                match mode {
                    RivalChart => assert_same_objects(&copy.chart, &played.chart),
                    RivalChartMirror => {
                        assert_eq!(
                            sorted(lanes(&copy.chart)),
                            mirrored_keys(&lanes(&played.chart))
                        );
                    }
                    _ => {
                        let own = PlayStartOptions {
                            arrange_2p: second,
                            double_option: DoubleOption::Flip,
                            bms_random_seed: Some(4321),
                            ..Default::default()
                        };
                        assert_same_objects(
                            &copy.chart,
                            &started(&library, id, listed, own).unwrap().chart,
                        );
                    }
                }
            }
            db.conn().execute("UPDATE score_history SET source_kind = 'Beatoraja'", []).unwrap();
            let imported = db.best_battle_ghost(played.score_key).unwrap().unwrap();
            let target = mybest_ghost_target(imported).unwrap();
            assert!(target.playback.arrangement().chart.is_none());
        }
    }

    #[test]
    fn old_flip_mybest_keeps_the_selected_branch_on_same_arrangement_retry() {
        use crate::app::select_ir_battle::mybest_ghost_target;
        // LR2 scans #IF 1 for the mode. The two seeds select different notes.
        let (dir, library, id, listed) = imported(&SECOND_SIDE_TEXT.replace("#IF 2", "#IF 1"));
        let played = started(
            &library,
            id,
            listed,
            PlayStartOptions {
                double_option: DoubleOption::Flip,
                arrange_2p: ArrangeOption::Random,
                bms_random_seed: Some(391),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(played.chart.source_key_mode(), SourceKeyMode::K14);
        let (db, _) = store_played(dir.path(), &played, false);
        db.conn().execute("DELETE FROM score_history_lr2_s_random", []).unwrap();
        for packed in [true, false] {
            if !packed {
                db.conn().execute("UPDATE score_history SET random_seed = NULL", []).unwrap();
            }
            let record = db.best_battle_ghost(played.score_key).unwrap().unwrap();
            assert_eq!(record.random_seed.is_some(), packed);
            let target = mybest_ghost_target(record).unwrap();
            let start = |seed| PlayStartOptions {
                session_mode: SessionMode::GBattle,
                battle_target: Some(target.clone()),
                bms_random_seed: Some(seed),
                ..Default::default()
            };
            let mut first = start(391);
            apply_battle_target_replication(
                &mut first,
                &target.playback.arrangement(),
                ChartReplicationModeConfig::RivalChart,
                listed,
            );
            let initial = started(&library, id, listed, first).unwrap();
            assert_eq!(initial.applied_arrange.bms_random_choices, [1]);
            let opponent = initial.opponent_chart.as_ref().unwrap();
            assert_eq!(opponent.source_key_mode(), SourceKeyMode::K14);
            assert_same_objects(&initial.chart, opponent);
            for retry in SAME_ARRANGE_ROUTES {
                let mut again = start(1);
                retry(&mut again, &initial.applied_arrange);
                let retried = started(&library, id, listed, again).unwrap();
                assert_same_objects(&retried.chart, &initial.chart);
                assert_same_objects(retried.opponent_chart.as_ref().unwrap(), opponent);
            }
        }
    }

    #[test]
    fn old_flip_mybest_without_a_seed_mirrors_only_the_fixed_options() {
        use crate::app::select_ir_battle::mybest_ghost_target;
        use ChartReplicationModeConfig::{RivalChart, RivalChartMirror};
        let (dir, library, id, listed) = imported(LISTED_AS_SP);
        let played = started(
            &library,
            id,
            listed,
            PlayStartOptions {
                double_option: DoubleOption::Flip,
                arrange_2p: ArrangeOption::Random,
                ..Default::default()
            },
        )
        .unwrap();
        let (db, _) = store_played(dir.path(), &played, false);
        db.conn().execute("DELETE FROM score_history_lr2_s_random", []).unwrap();
        for seed in [None, Some(-1_i64)] {
            db.conn().execute("UPDATE score_history SET random_seed = ?1", [seed]).unwrap();
            let record = db.best_battle_ghost(played.score_key).unwrap().unwrap();
            let arrangement = mybest_ghost_target(record).unwrap().playback.arrangement();
            let play = |mode| {
                let options = g_battle_in(&arrangement, mode, listed.raw());
                prepare_play_chart(&library, id, &options, false).unwrap()
            };
            let copy = play(RivalChart);
            let mirror = play(RivalChartMirror);
            assert_eq!(mirror.applied_arrange.arrange, ArrangeOption::Mirror);
            assert_eq!(mirror.applied_arrange.arrange_2p, ArrangeOption::Random);
            assert_same_objects(&mirror.chart, &copy.chart);
            assert_same_objects(mirror.opponent_chart.as_ref().unwrap(), &copy.chart);
        }
    }

    #[test]
    fn lr2_fixed_battle_replays_keep_the_played_keys_without_flip() {
        let five = "#BPM 120\n#WAV01 a.wav\n#00111:01010101\n#00118:00\n";
        for (text, expected_list, played_mode, press, hold) in [
            (five, SourceKeyMode::K5, SourceKeyMode::K7, Lane::Key6, Lane::Key7),
            (LISTED_AS_SP, SourceKeyMode::K7, SourceKeyMode::K14, Lane::Key8, Lane::Scratch2),
        ] {
            let (dir, library, id, listed) = imported(text);
            assert_eq!(listed, expected_list);
            for arrange in [ArrangeOption::Normal, ArrangeOption::Mirror, ArrangeOption::Random] {
                let start =
                    PlayStartOptions { arrange, bms_random_seed: Some(1), ..Default::default() };
                let played = started(&library, id, listed, start).unwrap();
                assert_eq!(played.chart.source_key_mode(), played_mode);
                let mut replay = saved_replay(dir.path(), &played);
                assert_eq!(replay.double_option(), DoubleOption::Off);
                assert_eq!(replay.arrange_option(), arrange);
                assert_battle_input_kept(&library, id, replay.clone(), press, hold);
                replay.lr2_seed = None;
                assert_battle_input_kept(&library, id, replay.clone(), press, hold);
                replay.version = 3;
                replay.bms_random_choices = None;
                replay.bms_switch_choices = None;
                assert_battle_input_kept(&library, id, replay, press, hold);
            }
        }
    }

    #[test]
    fn lr2_fixed_battle_replay_filters_display_inputs_on_a_double_listing() {
        let (dir, library, id, listed) = imported(SECOND_SIDE_TEXT);
        assert_eq!(listed, SourceKeyMode::K14);
        let start = PlayStartOptions { bms_random_seed: Some(1), ..Default::default() };
        let played = started(&library, id, listed, start).unwrap();
        assert_eq!(played.chart.source_key_mode(), SourceKeyMode::K7);
        let mut replay = saved_replay(dir.path(), &played);
        replay.events.push(bmz_core::replay::ReplayEvent { lane: Lane::Key8, ..replay.events[0] });
        replay.ready_holds.push(bmz_core::replay::ReplayReadyHold {
            lane: Lane::Scratch2,
            alternate_scratch: false,
            started_at: bmz_core::time::TimeUs(0),
            scratch_direction: None,
        });
        check_battle_replay(&library, id, &mut replay).unwrap();
        assert_eq!(replay.events.len(), 1);
        assert_eq!(replay.events[0].lane, Lane::Key1);
        assert!(replay.ready_holds.is_empty());
    }

    #[test]
    fn a_recorded_dp_flip_survives_an_sp_listing_in_battle() {
        let (dir, library, id, listed) = imported(LISTED_AS_SP);
        assert_eq!(listed, SourceKeyMode::K7);
        for (mode, choices) in [
            (Lr2PlacementMode::Auto, None),
            (Lr2PlacementMode::Recorded, None),
            (Lr2PlacementMode::Recorded, Some(Vec::new())),
        ] {
            let start = PlayStartOptions {
                arrange_2p: ArrangeOption::SRandom,
                double_option: DoubleOption::Flip,
                arrange_seed_2p: Some(109),
                bms_random_seed: Some(1),
                bms_random_choices: choices,
                lr2_placement: mode,
                ..Default::default()
            };
            let played = started(&library, id, listed, start).unwrap();
            assert_eq!(played.chart.source_key_mode(), SourceKeyMode::K14);
            assert_eq!(played.applied_arrange.double_option, DoubleOption::Flip);
            assert!(
                played
                    .chart
                    .lane_notes
                    .iter()
                    .flatten()
                    .all(|n| KeyMode::K14.is_second_player(n.lane))
            );
            let replay = saved_replay(dir.path(), &played);
            assert_battle_input_kept(&library, id, replay, Lane::Key8, Lane::Key14);
            check_lr2_battle_paths(dir.path(), &library, id, listed, &played);
        }
    }

    #[test]
    fn dp_flip_mirrors_the_actual_second_side_when_only_branches_are_recorded() {
        use crate::app::select_ir_battle::mybest_ghost_target;
        use bmz_core::time::TimeUs;
        let (dir, library, id, listed) = imported(LISTED_AS_SP);
        let start = PlayStartOptions {
            arrange: ArrangeOption::SRandom,
            double_option: DoubleOption::Flip,
            arrange_seed: Some(52),
            bms_random_choices: Some(Vec::new()),
            lr2_placement: Lr2PlacementMode::Recorded,
            ..Default::default()
        };
        let original = started(&library, id, listed, start).unwrap();
        assert_eq!(original.applied_arrange.lr2_seed, None);
        // This local replay predates the rule field. Resolve it from the selected slot.
        let mut replay = saved_replay(dir.path(), &original);
        replay.rule_mode = None;
        replay.events[0].lane = Lane::Key14;
        let chart = crate::screens::play_session::load_source_chart_for_chart_with_verified_bytes(
            &library, id, None, None,
        )
        .unwrap();
        let mut profile =
            crate::config::profile_config::ProfileConfig::new_default("test", "Test", 1);
        profile.activate_play_mode(bmz_core::key_mode::InputKeyMode::K7);
        profile.play.rule_mode = bmz_gameplay::rule::RuleMode::Lr2;
        crate::app::play_flow_practice::prepare_battle_replay(
            &library,
            id,
            &chart,
            &profile,
            &mut replay,
            None,
        )
        .unwrap();
        assert_eq!(replay.events[0].lane, Lane::Key14);
        let (db, _) = store_played(dir.path(), &original, false);
        let target =
            mybest_ghost_target(db.best_battle_ghost(original.score_key).unwrap().unwrap())
                .unwrap();
        for playback in [BattleTargetPlayback::Replay(Box::new(replay)), target.playback.clone()] {
            let mut copy = PlayStartOptions {
                session_mode: SessionMode::GBattle,
                battle_target: Some(BattleTarget { playback: playback.clone(), ..target.clone() }),
                ..Default::default()
            };
            apply_battle_target_replication(
                &mut copy,
                &playback.arrangement(),
                ChartReplicationModeConfig::RivalChartMirror,
                listed,
            );
            let mirrored = started(&library, id, listed, copy).unwrap();
            assert_same_objects(mirrored.opponent_chart.as_ref().unwrap(), &original.chart);
            assert_eq!(mirrored.applied_arrange.arrange_2p, ArrangeOption::Mirror);
            assert_eq!(
                lanes(&mirrored.chart),
                [
                    (Lane::Key8.index(), TimeUs(6_000_000)),
                    (Lane::Key9.index(), TimeUs(4_000_000)),
                    (Lane::Key14.index(), TimeUs(2_000_000))
                ]
            );
        }
    }

    #[test]
    fn dp_flip_restores_both_sides_and_branches_in_replays_retries_and_battles() {
        use ArrangeOption::{Random, SRandom};
        use SRandomScheme::{Legacy40MsV1, OpenLr2V1};
        let cases = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../scripts/legacy-compare/cases");
        for (name, first, second, scheme) in [
            ("dp_flip_10k", SRandom, Random, OpenLr2V1),
            ("dp_flip_10k", Random, SRandom, OpenLr2V1),
            ("dp_flip_14k", SRandom, Random, OpenLr2V1),
            ("dp_flip_14k", Random, SRandom, OpenLr2V1),
            ("dp_flip_14k", SRandom, SRandom, OpenLr2V1),
            // FLIP used BMZ's per-note placement before OpenLR2 supported it here.
            ("dp_flip_14k", SRandom, Random, Legacy40MsV1),
            ("dp_flip_10k", Random, SRandom, Legacy40MsV1),
        ] {
            let text = std::fs::read_to_string(cases.join(name).join("chart.bms")).unwrap();
            let (dir, library, id, listed) = imported(&text);
            let start = PlayStartOptions {
                arrange: first,
                arrange_2p: second,
                double_option: DoubleOption::Flip,
                arrange_seed: Some(52),
                arrange_seed_2p: Some(109),
                bms_random_seed: Some(1),
                s_random_scheme: Legacy40MsV1,
                lr2_placement: if scheme == OpenLr2V1 {
                    Lr2PlacementMode::Auto
                } else {
                    Lr2PlacementMode::Recorded
                },
                ..Default::default()
            };
            let played = started(&library, id, listed, start).unwrap();
            let applied = &played.applied_arrange;
            assert_eq!(applied.double_option, DoubleOption::Flip);
            assert_eq!(applied.bms_random_choices.len(), 1);
            let mut replay = saved_replay(dir.path(), &played);
            assert_eq!(replay.double_option(), DoubleOption::Flip);
            assert_eq!(replay.double_option_bucket(), DoubleOption::Off.score_bucket());
            assert_eq!((replay.arrange_option(), replay.arrange_2p_option()), (first, second));
            assert_eq!(replay.lr2_seed, Some(1));
            assert_eq!(replay.bms_random_choices.as_ref(), Some(&applied.bms_random_choices));
            if first == SRandom {
                assert_eq!(replay.effective_s_random_scheme().unwrap(), scheme);
            }
            if second == SRandom {
                assert_eq!(replay.effective_s_random_scheme_2p().unwrap(), scheme);
            }
            let check = |start| {
                let same = started(&library, id, listed, start).unwrap();
                assert_same_objects(&same.chart, &played.chart);
                assert_eq!(same.applied_arrange.double_option, DoubleOption::Flip);
                assert_eq!(same.applied_arrange.lr2_seed, Some(1));
                assert_eq!(same.applied_arrange.bms_random_choices, applied.bms_random_choices);
            };
            let mut playback = PlayStartOptions::default();
            crate::screens::play_start::apply_replay(&mut playback, &replay).unwrap();
            check(playback);
            for route in SAME_ARRANGE_ROUTES {
                let mut retry = PlayStartOptions::default();
                route(&mut retry, applied);
                check(retry);
            }
            check_battle_replay(&library, id, &mut replay).unwrap();
            check_lr2_battle_paths(dir.path(), &library, id, listed, &played);
        }
    }

    #[test]
    fn s_random_mybest_keeps_bmz_schemes_and_explicit_branches_under_lr2() {
        let with_switch = format!(
            "{LISTED_AS_SEVEN_KEYS}#SWITCH 2\n#CASE 1\n#00711:01\n#SKIP\n#CASE 2\n#00712:01\n#ENDSW\n"
        );
        for (text, choices) in [(DP_BATTLE_TEXT, None), (with_switch.as_str(), Some(vec![2]))] {
            let (dir, library, id, listed) = imported(text);
            let start = PlayStartOptions {
                arrange: ArrangeOption::SRandom,
                arrange_2p: ArrangeOption::SRandom,
                arrange_seed: Some(52),
                arrange_seed_2p: Some(109),
                bms_random_seed: Some(214),
                bms_random_choices: choices.clone(),
                bms_switch_choices: choices.as_ref().map(|_| vec![2]),
                s_random_scheme: SRandomScheme::Legacy40MsV1,
                s_random_scheme_2p: Some(SRandomScheme::NoThresholdV1),
                lr2_placement: Lr2PlacementMode::Recorded,
                ..Default::default()
            };
            let played = started(&library, id, listed, start).unwrap();
            assert_eq!(played.applied_arrange.s_random_scheme, SRandomScheme::Legacy40MsV1);
            if let Some(choices) = choices {
                assert_eq!(played.applied_arrange.lr2_seed, None);
                assert_eq!(played.applied_arrange.bms_random_choices, choices);
                assert_eq!(played.applied_arrange.bms_switch_choices, [2]);
            } else {
                assert_eq!(played.applied_arrange.lr2_seed, Some(214));
                assert_eq!(
                    played.applied_arrange.s_random_scheme_2p,
                    Some(SRandomScheme::NoThresholdV1)
                );
            }
            check_lr2_battle_paths(dir.path(), &library, id, listed, &played);
        }
    }

    #[test]
    fn legacy_battle_uses_the_shared_seed_for_a_missing_second_side() {
        use crate::app::select_ir_battle::mybest_seed_playback;
        let (dir, library, id, listed) = imported(DP_BATTLE_TEXT);
        for arrange in [ArrangeOption::Normal, ArrangeOption::Mirror] {
            let start = PlayStartOptions {
                arrange,
                arrange_2p: ArrangeOption::SRandom,
                arrange_seed: Some(52),
                legacy_arrange_seed: true,
                s_random_scheme: SRandomScheme::Legacy40MsV1,
                lr2_placement: Lr2PlacementMode::Recorded,
                ..Default::default()
            };
            let mut played = started(&library, id, listed, start).unwrap();
            assert!(played.applied_arrange.legacy_seed);
            assert_eq!(played.applied_arrange.pattern.is_some(), arrange == ArrangeOption::Mirror);
            let second = played.applied_arrange.seed_2p.take().unwrap();
            let mut replay = saved_replay(dir.path(), &played);
            assert!(replay.uses_legacy_seed_scheme());
            assert_eq!(replay.arrange_seed_2p, None);
            check_battle_replay(&library, id, &mut replay).unwrap();
            check_lr2_battle_paths(dir.path(), &library, id, listed, &played);

            // A side seed cannot replace a missing shared seed. Conversely, a
            // current record must supply the independent seed of the per-note side.
            for (legacy, first, second) in [(true, None, Some(second)), (false, Some(52), None)] {
                played.applied_arrange.legacy_seed = legacy;
                played.applied_arrange.seed = first;
                played.applied_arrange.seed_2p = second;
                let mut replay = saved_replay(dir.path(), &played);
                assert!(check_battle_replay(&library, id, &mut replay).is_err());
                let (db, _) = store_played(dir.path(), &played, false);
                let record = db.best_battle_ghost(played.score_key).unwrap().unwrap();
                assert!(matches!(
                    mybest_seed_playback(record),
                    Some(BattleTargetPlayback::Seed { .. })
                ));
            }
        }
    }

    #[test]
    fn incomplete_s_random_history_never_infers_openlr2_or_disables_a_valid_ghost() {
        let (dir, library, id, listed) = imported(DP_BATTLE_TEXT);
        let start = PlayStartOptions {
            arrange: ArrangeOption::SRandom,
            arrange_2p: ArrangeOption::SRandom,
            arrange_seed: Some(5),
            arrange_seed_2p: Some(6),
            bms_random_seed: Some(321),
            lr2_placement: Lr2PlacementMode::Auto,
            ..Default::default()
        };
        let played = started(&library, id, listed, start).unwrap();
        let (db, _) = store_played(dir.path(), &played, false);
        let saved: String = db
            .conn()
            .query_row("SELECT layout_json FROM score_history_lr2_s_random", [], |r| r.get(0))
            .unwrap();
        let fallback = || {
            let record = db.best_battle_ghost(played.score_key).unwrap().unwrap();
            let target = crate::app::select_ir_battle::mybest_ghost_target(record).unwrap();
            let layout = target.playback.arrangement();
            assert_eq!(layout.s_random_scheme, SRandomScheme::default());
            assert_eq!(layout.lr2_seed, None);
            assert_eq!(
                layout.packed_seed,
                played.applied_arrange.packed_beatoraja_seed_from_sides()
            );
        };
        for invalid in [
            saved.replace("openlr2_v1", "unknown_v1"),
            saved.replace("\"lr2_seed\":321", "\"lr2_seed\":null"),
            saved.replace("\"lr2_seed\":321", "\"lr2_seed\":32767"),
            saved.replace("\"s_random_scheme_2p\":\"openlr2_v1\"", "\"s_random_scheme_2p\":null"),
            "{".into(),
        ] {
            assert_ne!(invalid, saved);
            db.conn()
                .execute("UPDATE score_history_lr2_s_random SET layout_json = ?1", [invalid])
                .unwrap();
            fallback();
        }
        db.conn()
            .execute("UPDATE score_history_lr2_s_random SET layout_json = ?1", [saved])
            .unwrap();
        db.conn().execute("UPDATE score_history SET arrange_2p = 'RRandom'", []).unwrap();
        fallback();
        db.conn().execute("UPDATE score_history_lr2_s_random SET layout_json = x'ff'", []).unwrap();
        fallback();
        db.conn().execute("DELETE FROM score_history_lr2_s_random", []).unwrap();
        fallback();
    }

    #[test]
    fn s_random_mybest_restores_nine_key_modifiers_only_on_the_opponent() {
        let (dir, library, id, listed) = imported(DSC_NINE);
        let mut start = PlayStartOptions {
            arrange: ArrangeOption::SRandom,
            arrange_2p: ArrangeOption::Random,
            arrange_seed: Some(11),
            bms_random_seed: Some(313),
            lr2_placement: Lr2PlacementMode::Auto,
            ..Default::default()
        };
        start.assist.mine_mode = crate::config::profile_config::AssistMineMode::AddBlank;
        let played = started(&library, id, listed, start).unwrap();
        assert!(played.chart.lane_notes.iter().flatten().any(|n| n.damage.is_some()));
        check_lr2_battle_paths(dir.path(), &library, id, SourceKeyMode::K9, &played);
    }

    #[test]
    fn pms_mybest_ghost_restores_the_ex_layout_without_a_replay() {
        use ArrangeOption::{Mirror, Normal, Random, SRandom};
        for (first, second) in [
            (Normal, Random),
            (Random, Normal),
            (Mirror, Normal),
            (Normal, Normal),
            (SRandom, Mirror),
            (SRandom, Random),
        ] {
            let (dir, library, id, listed) = imported(DSC_NINE);
            let played = started(
                &library,
                id,
                listed,
                PlayStartOptions {
                    arrange: first,
                    lr2_placement: Lr2PlacementMode::Auto,
                    arrange_2p: second,
                    bms_random_seed: Some(313),
                    ..Default::default()
                },
            )
            .unwrap();
            let (db, path) = store_played(dir.path(), &played, false);
            assert!(path.is_empty());
            let record = db.best_battle_ghost(played.score_key).unwrap().unwrap();
            let target = crate::app::select_ir_battle::mybest_ghost_target(record).unwrap();
            assert_eq!(target.ex_score, 18);
            let arrangement = target.playback.arrangement();
            assert_eq!(arrangement.lr2_seed, Some(313));
            assert_eq!(arrangement.arrange_pattern, played.applied_arrange.pattern);
            assert_eq!((arrangement.arrange, arrangement.arrange_2p), (first, second));
            if first == SRandom {
                assert_eq!(arrangement.s_random_scheme, SRandomScheme::OpenLr2V1);
            }
            let mut start = PlayStartOptions {
                session_mode: SessionMode::GBattle,
                battle_target: Some(target),
                bms_random_seed: Some(1),
                ..Default::default()
            };
            apply_battle_target_replication(
                &mut start,
                &arrangement,
                ChartReplicationModeConfig::RivalChart,
                SourceKeyMode::K9,
            );
            let copy = started(&library, id, listed, start).unwrap();
            assert_eq!(lanes(&copy.chart), lanes(&played.chart));
            assert_eq!(copy.applied_arrange.lr2_seed, Some(313));
        }
    }

    #[test]
    fn pms_both_options_survive_a_saved_replay_retries_and_battle_copy() {
        use ArrangeOption::{Mirror, Normal, Random};
        for (first, second) in [(Normal, Mirror), (Normal, Random), (Random, Random)] {
            let (dir, library, id, listed) = imported(DSC_NINE);
            let start = PlayStartOptions {
                arrange: first,
                arrange_2p: second,
                bms_random_seed: Some(313),
                arrange_seed: Some(91),
                arrange_seed_2p: Some(17),
                ..Default::default()
            };
            let played = started(&library, id, listed, start).unwrap();
            let applied = &played.applied_arrange;
            let original = lanes(&played.chart);
            assert_eq!(original.len(), 9);
            assert_eq!(played.chart.source_key_mode(), SourceKeyMode::K9);
            let mut file = saved_replay(dir.path(), &played);
            assert_eq!(file.arrange_option(), first);
            assert_eq!(file.arrange_2p_option(), second);
            assert_eq!(file.lr2_seed, Some(313));
            assert_eq!((file.arrange_seed, file.arrange_seed_2p), (None, None));
            assert!(file.lane_shuffle_pattern.is_some());
            assert_eq!(file.lane_shuffle_pattern, applied.pattern);
            let mut start = PlayStartOptions::default();
            crate::screens::play_start::apply_replay(&mut start, &file).unwrap();
            assert_eq!(lanes(&started(&library, id, listed, start).unwrap().chart), original);
            for again in SAME_ARRANGE_ROUTES {
                let mut retry = PlayStartOptions::default();
                again(&mut retry, applied);
                let same = started(&library, id, listed, retry).unwrap();
                assert_eq!(lanes(&same.chart), original);
                assert_eq!(same.applied_arrange.arrange_2p, second);
                assert_eq!(same.applied_arrange.pattern, applied.pattern);
            }
            for again in DIFFERENT_ARRANGE_ROUTES {
                let mut retry = PlayStartOptions {
                    arrange_2p: second,
                    bms_random_seed: Some(1),
                    ..Default::default()
                };
                again(&mut retry, applied);
                let other = started(&library, id, listed, retry).unwrap();
                assert_eq!(other.applied_arrange.lr2_seed, Some(1));
                assert_eq!(lanes(&other.chart) == original, second == Mirror);
            }
            check_battle_replay(&library, id, &mut file).unwrap();
            let (target, opponent) = replay_opponent(file);
            let preview = crate::screens::play_session::preview_arrange_pattern;
            assert_eq!(preview(SourceKeyMode::K9, &target), applied.pattern);
            let mut seed_only = target.clone();
            seed_only.arrange_pattern = None;
            assert_eq!(preview(SourceKeyMode::K9, &seed_only), applied.pattern);
            for (mode, reflected) in [
                (ChartReplicationModeConfig::RivalChart, false),
                (ChartReplicationModeConfig::RivalChartMirror, true),
            ] {
                let mut options = g_battle_in(&target, mode, KeyMode::K9);
                options.battle_opponent = opponent.clone();
                let copied = prepare_play_chart(&library, id, &options, false).unwrap();
                assert_eq!(lanes(copied.opponent_chart.as_ref().unwrap()), original);
                let mut expected = original.clone();
                if reflected {
                    for (lane, _) in &mut expected {
                        *lane = 10 - *lane;
                    }
                    expected.sort_unstable();
                }
                assert_eq!(lanes(&copied.chart), expected);
                let mirrored_replay = saved_replay(dir.path(), &copied);
                let mut start = PlayStartOptions::default();
                crate::screens::play_start::apply_replay(&mut start, &mirrored_replay).unwrap();
                assert_eq!(lanes(&started(&library, id, listed, start).unwrap().chart), expected);
            }
        }
    }

    #[test]
    fn pms_s_random_replay_retries_and_battle_replay_use_the_recorded_draws() {
        use ArrangeOption::{Mirror, Normal, Random, SRandom};
        for second in [Normal, Mirror, Random] {
            let (dir, library, id, listed) = imported(DSC_NINE);
            let fresh = PlayStartOptions {
                arrange: SRandom,
                arrange_2p: second,
                bms_random_seed: Some(16),
                arrange_seed: Some(35),
                lr2_placement: Lr2PlacementMode::Auto,
                ..Default::default()
            };
            let played = started(&library, id, listed, fresh).unwrap();
            let applied = &played.applied_arrange;
            let original = lanes(&played.chart);
            assert_eq!(original.len(), 9);
            assert_eq!(applied.s_random_scheme, SRandomScheme::OpenLr2V1);
            assert_eq!(applied.arrange_2p, second);
            let mut replay = saved_replay(dir.path(), &played);
            assert_eq!(replay.arrange_option(), SRandom);
            assert_eq!(replay.arrange_2p_option(), second);
            assert_eq!(replay.lr2_seed, Some(16));
            assert!(replay.lane_shuffle_pattern.is_none());
            let mut next = PlayStartOptions::default();
            crate::screens::play_start::apply_replay(&mut next, &replay).unwrap();
            assert_eq!(lanes(&started(&library, id, listed, next).unwrap().chart), original);
            for retry in SAME_ARRANGE_ROUTES {
                let mut next = PlayStartOptions::default();
                retry(&mut next, applied);
                let same = started(&library, id, listed, next).unwrap();
                assert_eq!(lanes(&same.chart), original);
                assert_eq!(same.applied_arrange.arrange_2p, second);
            }
            for retry in DIFFERENT_ARRANGE_ROUTES {
                let mut next = PlayStartOptions {
                    bms_random_seed: Some(313),
                    arrange_2p: second,
                    lr2_placement: Lr2PlacementMode::Auto,
                    ..Default::default()
                };
                retry(&mut next, applied);
                let different = started(&library, id, listed, next).unwrap();
                assert_ne!(lanes(&different.chart), original);
                assert_eq!(different.applied_arrange.lr2_seed, Some(313));
                assert_eq!(different.applied_arrange.s_random_scheme, SRandomScheme::OpenLr2V1);
            }
            check_battle_replay(&library, id, &mut replay).unwrap();
            let (arrangement, opponent) = replay_opponent(replay);
            let mut start =
                g_battle_in(&arrangement, ChartReplicationModeConfig::RivalChart, KeyMode::K9);
            start.battle_opponent = opponent;
            let copied = prepare_play_chart(&library, id, &start, false).unwrap();
            assert_eq!(lanes(&copied.chart), original);
            assert_eq!(lanes(copied.opponent_chart.as_ref().unwrap()), original);
            let battle_file = saved_replay(dir.path(), &copied);
            assert_eq!(battle_file.arrange_2p_option(), second);
            let mut next = PlayStartOptions::default();
            crate::screens::play_start::apply_replay(&mut next, &battle_file).unwrap();
            assert_eq!(lanes(&started(&library, id, listed, next).unwrap().chart), original);
        }
    }

    #[test]
    fn an_old_dsc_replay_keeps_the_second_side_of_the_recorded_branch() {
        for (branch, arrange_2p, double_option) in [
            (1, ArrangeOption::Normal, DoubleOption::Off),
            (2, ArrangeOption::SRandom, DoubleOption::Flip),
        ] {
            let text = format!(
                "#BPM 120\n#WAV01 a.wav\n#FP/DSC\n#RANDOM 2\n#IF {branch}\n#00321:01\n\
                 #ENDIF\n#ENDRANDOM\n#00111:01\n#00216:01\n"
            );
            let (dir, library, id, _) = imported(&text);
            let old = PlaySessionOptions {
                rule_mode: RuleMode::Lr2,
                lr2_read_version: bmz_chart::import::Lr2ReadVersion::BeforeNineKeys,
                bms_random_choices: Some(vec![branch]),
                arrange_2p,
                arrange_seed_2p: Some(109),
                double_option,
                lr2_placement: Lr2PlacementMode::Recorded,
                ..Default::default()
            };
            let played = prepare_play_chart(&library, id, &old, false).unwrap();
            assert_eq!(played.chart.source_key_mode(), SourceKeyMode::K10);
            let mut replay = saved_replay(dir.path(), &played);
            replay.judge_revision = 9;
            assert_battle_input_kept(&library, id, replay, Lane::Key8, Lane::Scratch2);
        }
    }

    #[test]
    fn pms_dsc_battle_input_validation_uses_the_recorded_five_key_scan() {
        let text = "#PLAYER 1\n#BPM 120\n#WAV01 a.wav\n#RANDOM 2\n#IF 1\n#FP/DSC\n#ENDIF\n#IF 2\n#00321:01\n#ENDIF\n#ENDRANDOM\n#00111:01\n#00216:01\n";
        let (dir, library, id, listed) = imported(text);
        assert_eq!(listed, SourceKeyMode::K10);
        let old = PlaySessionOptions {
            rule_mode: RuleMode::Lr2,
            lr2_read_version: bmz_chart::import::Lr2ReadVersion::BeforeNineKeys,
            lr2_seed: Some(1),
            arrange: ArrangeOption::SRandom,
            arrange_2p: ArrangeOption::Random,
            s_random_scheme: SRandomScheme::OpenLr2V1,
            lr2_placement: Lr2PlacementMode::Recorded,
            ..Default::default()
        };
        let played = prepare_play_chart(&library, id, &old, false).unwrap();
        assert_eq!(played.chart.source_key_mode(), SourceKeyMode::K5);
        let mut replay = saved_replay(dir.path(), &played);
        replay.judge_revision = 9;
        assert_eq!(replay.arrange_2p_option(), ArrangeOption::Random);
        assert_eq!(replay.arrange_seed_2p, None);
        check_battle_replay(&library, id, &mut replay).unwrap();
    }

    /// The library reads a 2P note under an unselected `#RANDOM` branch and lists the chart as
    /// DP, while LR2 plays it as 7 keys. The record of that single play is judged as single.
    #[test]
    fn a_replay_of_a_chart_listed_as_double_is_judged_by_the_key_mode_lr2_plays() {
        let text = format!("{TEXT}#RANDOM 2\n#IF 2\n#01621:01010101\n#ENDIF\n");
        let (dir, library, chart_id, listed, played) = played_with_a_random_second_side(&text);
        assert_eq!(listed, KeyMode::K14);
        assert_eq!(played.chart.layout_key_mode().raw(), KeyMode::K7);
        assert_eq!(played.applied_arrange.s_random_scheme, SRandomScheme::OpenLr2V1);
        let mut replay = saved_replay(dir.path(), &played);
        assert_eq!(replay.arrange_seed_2p, None);
        check_battle_replay(&library, chart_id, &mut replay).unwrap();

        let (arrangement, opponent) = replay_opponent(replay);
        let mut options = g_battle_in(&arrangement, ChartReplicationModeConfig::RivalChart, listed);
        options.battle_opponent = opponent;
        let battle = prepare_play_chart(&library, chart_id, &options, false).unwrap();
        assert_eq!(
            lanes(battle.opponent_chart.as_ref().expect("the opponent's chart")),
            lanes(&played.chart)
        );
        // The branch's 2P note stays in the chart of the 7-key play; the own side of the battle
        // shows the 1P lanes.
        assert_eq!(player_side(&battle.chart), player_side(&played.chart));
    }

    /// A chart LR2 also plays as DP needs both sides' arrangement data.
    #[test]
    fn a_double_play_replay_without_a_second_seed_is_still_refused() {
        let text = format!("{TEXT}#01621:01010101\n");
        let (dir, library, chart_id, listed, played) = played_with_a_random_second_side(&text);
        assert_eq!(listed, KeyMode::K14);
        assert_eq!(played.chart.layout_key_mode().raw(), KeyMode::K14);
        let mut replay = saved_replay(dir.path(), &played);
        check_battle_replay(&library, chart_id, &mut replay.clone()).unwrap();
        replay.arrange_seed_2p = None;
        replay.lane_shuffle_pattern = None;
        assert!(check_battle_replay(&library, chart_id, &mut replay).is_err());
    }

    /// OpenLR2's placement cannot be read with another rule's chart load: the opponent's lanes
    /// would not be the recorded ones, so the play does not start.
    #[test]
    fn an_openlr2_opponent_under_another_rule_is_refused() {
        for arrange_2p in [ArrangeOption::Normal, ArrangeOption::Random] {
            let (dir, library, chart_id) = library();
            let fresh = PlaySessionOptions {
                rule_mode: bmz_gameplay::rule::RuleMode::Lr2,
                arrange: ArrangeOption::SRandom,
                arrange_2p,
                lr2_placement: Lr2PlacementMode::Auto,
                bms_random_seed: Some(1234),
                ..Default::default()
            };
            let played = prepare_play_chart(&library, chart_id, &fresh, false).unwrap();
            let (arrangement, opponent) = replay_opponent(saved_replay(dir.path(), &played));
            for mode in [ChartReplicationModeConfig::None, ChartReplicationModeConfig::RivalChart] {
                let mut options = g_battle(&arrangement, mode);
                options.battle_opponent = opponent.clone();
                options.rule_mode = bmz_gameplay::rule::RuleMode::Beatoraja;
                let error = match prepare_play_chart(&library, chart_id, &options, false) {
                    Ok(_) => panic!("{arrange_2p:?} {mode:?}: the opponent was accepted"),
                    Err(error) => format!("{error:#}"),
                };
                assert!(error.contains("opponent") && error.contains("LR2 rule"), "{error}");
            }
        }
    }

    /// The opponent's RANDOM comes from the opponent's seed, not from a layout this player chose
    /// in the Random Trainer.
    #[test]
    fn the_opponents_random_ignores_the_players_random_trainer() {
        let (_dir, library, chart_id) = library();
        let arrangement = BattleTargetArrangement {
            chart: None,
            arrange: ArrangeOption::Random,
            arrange_2p: ArrangeOption::Normal,
            double_option: DoubleOption::Off,
            arrange_seed: Some(5),
            arrange_seed_2p: None,
            packed_seed: None,
            lr2_seed: None,
            arrange_pattern: None,
            legacy_arrange_seed: false,
            s_random_scheme: SRandomScheme::NoThresholdV1,
            s_random_scheme_2p: None,
            h_random_threshold_ms: None,
        };
        for rule in [bmz_gameplay::rule::RuleMode::Lr2, bmz_gameplay::rule::RuleMode::Beatoraja] {
            let mut options = g_battle(&arrangement, ChartReplicationModeConfig::None);
            options.rule_mode = rule;
            options.arrange = ArrangeOption::Random;
            let plain = prepare_play_chart(&library, chart_id, &options, false).unwrap();
            let opponent = lanes(plain.opponent_chart.as_ref().expect("the opponent's chart"));
            let mut own_side_changed = false;
            for seed in 1..=8 {
                options.random_trainer_seed = Some(seed);
                let trained = prepare_play_chart(&library, chart_id, &options, false).unwrap();
                own_side_changed |= player_side(&trained.chart) != player_side(&plain.chart);
                assert_eq!(
                    lanes(trained.opponent_chart.as_ref().expect("the opponent's chart")),
                    opponent,
                    "{rule:?} trainer seed {seed}"
                );
            }
            assert!(own_side_changed, "{rule:?}: the trainer applies to the own side");
        }
    }

    /// The BATTLE option does nothing to a G-BATTLE with an opponent chart, so the own side is
    /// placed as an ordinary single play, and its saved replay plays the same lanes.
    #[test]
    fn g_battle_with_the_battle_option_places_the_own_side_as_an_ordinary_play_does() {
        for double_option in [DoubleOption::Battle, DoubleOption::BattleAutoScratch] {
            let (dir, library, chart_id) = library();
            let (_, arrangement) = opponent(&library, chart_id);
            let mut options = g_battle(&arrangement, ChartReplicationModeConfig::None);
            let ordinary = PlaySessionOptions {
                rule_mode: bmz_gameplay::rule::RuleMode::Lr2,
                arrange: options.arrange,
                arrange_seed: options.arrange_seed,
                bms_random_seed: options.bms_random_seed,
                lr2_placement: Lr2PlacementMode::Auto,
                ..Default::default()
            };
            let expected = prepare_play_chart(&library, chart_id, &ordinary, false).unwrap();
            options.double_option = double_option;
            let played = prepare_play_chart(&library, chart_id, &options, false).unwrap();
            assert_eq!(player_side(&played.chart), lanes(&expected.chart), "{double_option:?}");
            assert_eq!(played.applied_arrange.s_random_scheme, SRandomScheme::OpenLr2V1);

            let replay = saved_replay(dir.path(), &played);
            let mut start = PlayStartOptions::default();
            crate::screens::play_start::apply_replay(&mut start, &replay).unwrap();
            let mut playback = play_session_options_from_start(&AppConfig::default(), start);
            playback.rule_mode = bmz_gameplay::rule::RuleMode::Lr2;
            let again = prepare_play_chart(&library, chart_id, &playback, false).unwrap();
            assert_eq!(lanes(&again.chart), lanes(&expected.chart), "{double_option:?}");
        }
    }

    #[test]
    fn g_battle_with_a_mirrored_copy_falls_back_to_bmz_and_keeps_the_opponents_chart() {
        let (_dir, library, chart_id) = library();
        let (opponent_lanes, arrangement) = opponent(&library, chart_id);
        let options = g_battle(&arrangement, ChartReplicationModeConfig::RivalChartMirror);
        assert!(options.mirror_lr2_arrangement);
        let prepared = prepare_play_chart(&library, chart_id, &options, false).unwrap();
        // The player's own side is not OpenLR2's placement and is not recorded as it.
        assert_ne!(prepared.applied_arrange.s_random_scheme, SRandomScheme::OpenLr2V1);
        assert_eq!(prepared.applied_arrange.arrange, ArrangeOption::SRandom);
        assert_eq!(player_side(&prepared.chart).len(), 21);
        // The opponent's side still shows what the opponent played.
        assert_eq!(
            lanes(prepared.opponent_chart.as_ref().expect("the opponent's chart")),
            opponent_lanes
        );

        // The saved replay and a same-arrange retry play the same lanes.
        assert!(prepared.applied_arrange.seed.is_some());
        let dir = tempfile::tempdir().unwrap();
        let replay = saved_replay(dir.path(), &prepared);
        let mut played_back = PlayStartOptions::default();
        crate::screens::play_start::apply_replay(&mut played_back, &replay).unwrap();
        let mut retry = PlayStartOptions::default();
        crate::screens::play_start::apply_arrange_override(&mut retry, &prepared.applied_arrange);
        for start in [played_back, retry] {
            let mut again = play_session_options_from_start(&AppConfig::default(), start);
            again.rule_mode = bmz_gameplay::rule::RuleMode::Lr2;
            let again = prepare_play_chart(&library, chart_id, &again, false).unwrap();
            assert_eq!(lanes(&again.chart), player_side(&prepared.chart));
        }
    }

    /// A 2P note under a `#RANDOM` branch stays in the chart LR2 plays as 7 keys.
    const SECOND_SIDE_TEXT: &str = "#BPM 120\n#WAV01 a.wav\n#RANDOM 2\n#IF 2\n#00121:01\n\
        #ENDIF\n#ENDRANDOM\n#00219:01\n#00311:01\n";

    /// Both sides S-RANDOM on a single play with a 2P note: the record keeps the 2P option, and
    /// the replay, the G-BATTLE opponent and the retry draw for that note again.
    #[test]
    fn a_single_play_replay_with_an_s_random_second_side_can_be_the_opponent() {
        let (dir, mut library, _) = library();
        let path = dir.path().join("second.bms");
        std::fs::write(&path, SECOND_SIDE_TEXT).unwrap();
        let chart_id =
            crate::storage::import::import_chart_file(&mut library, &path, None, None, 0)
                .unwrap()
                .chart_id;
        let row = library.list_charts_by_ids(&[chart_id]).unwrap().pop().unwrap();
        let listed = KeyMode::from_str_opt(&row.mode).unwrap();
        let fresh = PlaySessionOptions {
            rule_mode: bmz_gameplay::rule::RuleMode::Lr2,
            arrange: ArrangeOption::SRandom,
            arrange_2p: ArrangeOption::SRandom,
            lr2_placement: Lr2PlacementMode::Auto,
            bms_random_seed: Some(1),
            ..Default::default()
        };
        let played = prepare_play_chart(&library, chart_id, &fresh, false).unwrap();
        let replay = saved_replay(dir.path(), &played);
        assert_eq!(replay.arrange_2p_option(), ArrangeOption::SRandom);
        assert!(replay.s_random_scheme_2p.is_empty());

        let (arrangement, opponent) = replay_opponent(replay.clone());
        let mut options = g_battle_in(&arrangement, ChartReplicationModeConfig::RivalChart, listed);
        options.battle_opponent = opponent;
        let battle = prepare_play_chart(&library, chart_id, &options, false).unwrap();
        let opponent_chart = battle.opponent_chart.as_ref().expect("the opponent's chart");
        assert_eq!(lanes(opponent_chart), lanes(&played.chart));
        assert!(lanes(opponent_chart).contains(&(1, bmz_core::time::TimeUs(4_000_000))));
        assert_eq!(player_side(&battle.chart), player_side(&played.chart));

        let mut played_back = PlayStartOptions::default();
        crate::screens::play_start::apply_replay(&mut played_back, &replay).unwrap();
        let mut retry = PlayStartOptions::default();
        crate::screens::play_start::apply_arrange_override(&mut retry, &played.applied_arrange);
        for start in [played_back, retry] {
            let mut again = play_session_options_from_start(&AppConfig::default(), start);
            again.rule_mode = bmz_gameplay::rule::RuleMode::Lr2;
            let again = prepare_play_chart(&library, chart_id, &again, false).unwrap();
            assert_eq!(lanes(&again.chart), lanes(&played.chart));
        }
    }

    /// [`TEXT`] with the same notes on the 2P side: a 14-key chart.
    const DP_BATTLE_TEXT: &str = "#BPM 120\n#WAV01 a.wav\n#00111:01\n#00212:01\n#00313:01\n\
        #00414:01\n#00515:01\n#00618:01\n#00719:01\n#00811:0101\n#00912:0101\n\
        #01013:01010101\n#01116:01010101\n#01215:0101\n#00121:01\n#00222:01\n#00323:01\n\
        #00424:01\n#00525:01\n#00628:01\n#00729:01\n#00821:0101\n#00922:0101\n\
        #01023:01010101\n#01126:01010101\n#01225:0101\n";

    /// The notes of one side of a double-play chart (0: 1P, 1: 2P).
    fn side_lanes(
        notes: &[(usize, bmz_core::time::TimeUs)],
        side: usize,
    ) -> Vec<(usize, bmz_core::time::TimeUs)> {
        notes
            .iter()
            .copied()
            .filter(|&(lane, _)| usize::from((8..=15).contains(&lane)) == side)
            .collect()
    }

    /// `notes` of a 14-key chart with the keys of each side mirrored; the scratches stay.
    fn mirrored_keys(
        notes: &[(usize, bmz_core::time::TimeUs)],
    ) -> Vec<(usize, bmz_core::time::TimeUs)> {
        let mut mirrored: Vec<_> = notes
            .iter()
            .map(|&(lane, time)| match lane {
                1..=7 => (8 - lane, time),
                8..=14 => (22 - lane, time),
                _ => (lane, time),
            })
            .collect();
        mirrored.sort();
        mirrored
    }

    fn sorted(
        mut notes: Vec<(usize, bmz_core::time::TimeUs)>,
    ) -> Vec<(usize, bmz_core::time::TimeUs)> {
        notes.sort();
        notes
    }

    fn per_note(arrange: ArrangeOption) -> bool {
        matches!(
            arrange,
            ArrangeOption::SRandom | ArrangeOption::SRandomEx | ArrangeOption::HRandom
        )
    }

    /// A DP G-BATTLE that copies a fresh LR2 play, and what it was copied from.
    struct DoubleCopy {
        dir: tempfile::TempDir,
        library: LibraryDatabase,
        chart_id: i64,
        opponent: crate::screens::play_session::PreparedPlayChart,
        played: crate::screens::play_session::PreparedPlayChart,
    }

    fn double_copy(
        first: ArrangeOption,
        second: ArrangeOption,
        double_option: DoubleOption,
        mode: ChartReplicationModeConfig,
    ) -> DoubleCopy {
        let (dir, mut library, _) = library();
        let path = dir.path().join("double.bms");
        std::fs::write(&path, DP_BATTLE_TEXT).unwrap();
        let chart_id =
            crate::storage::import::import_chart_file(&mut library, &path, None, None, 0)
                .unwrap()
                .chart_id;
        let fresh = PlaySessionOptions {
            rule_mode: bmz_gameplay::rule::RuleMode::Lr2,
            arrange: first,
            arrange_2p: second,
            double_option,
            arrange_seed: Some(5),
            arrange_seed_2p: Some(6),
            lr2_placement: Lr2PlacementMode::Auto,
            bms_random_seed: Some(1234),
            ..Default::default()
        };
        let opponent = prepare_play_chart(&library, chart_id, &fresh, false).unwrap();
        assert_eq!(opponent.chart.layout_key_mode().raw(), KeyMode::K14);
        let (arrangement, battle_opponent) = replay_opponent(saved_replay(dir.path(), &opponent));
        let mut options = g_battle_in(&arrangement, mode, KeyMode::K14);
        options.battle_opponent = battle_opponent;
        let played = prepare_play_chart(&library, chart_id, &options, false).unwrap();
        DoubleCopy { dir, library, chart_id, opponent, played }
    }

    impl DoubleCopy {
        /// The saved replay and a same-arrange retry of the copy play the same lanes, from the
        /// seeds of both sides.
        fn check_reproducible(&self, label: &str) {
            let applied = &self.played.applied_arrange;
            assert!(
                applied.seed.is_some() && applied.seed_2p.is_some(),
                "{label}: seeds {:?} {:?}",
                applied.seed,
                applied.seed_2p
            );
            let replay = saved_replay(self.dir.path(), &self.played);
            let mut start = PlayStartOptions::default();
            crate::screens::play_start::apply_replay(&mut start, &replay).unwrap();
            self.check_same_lanes(start, label, "replay");
            let mut start = PlayStartOptions::default();
            crate::screens::play_start::apply_arrange_override(&mut start, applied);
            self.check_same_lanes(start, label, "retry");
        }

        fn check_same_lanes(&self, start: PlayStartOptions, label: &str, what: &str) {
            let mut options = play_session_options_from_start(&AppConfig::default(), start);
            options.rule_mode = bmz_gameplay::rule::RuleMode::Lr2;
            let again = prepare_play_chart(&self.library, self.chart_id, &options, false).unwrap();
            for side in 0..2 {
                assert_eq!(
                    side_lanes(&lanes(&again.chart), side),
                    side_lanes(&lanes(&self.played.chart), side),
                    "{label}: {what}, {side}P side (0 based)"
                );
            }
        }

        fn check_opponent_chart(&self, label: &str) {
            if let Some(chart) = &self.played.opponent_chart {
                assert_eq!(lanes(chart), lanes(&self.opponent.chart), "{label}");
            }
        }
    }

    /// RIVALCHART MIRROR of a DP play: the fixed sides are mirrored, the per-note sides are
    /// BMZ's, and both can be played again.
    fn check_mirrored_copy(first: ArrangeOption, second: ArrangeOption) {
        let label = format!("{first:?} / {second:?}");
        let copy = double_copy(
            first,
            second,
            DoubleOption::Off,
            ChartReplicationModeConfig::RivalChartMirror,
        );
        let applied = &copy.played.applied_arrange;
        let schemes = [
            applied.s_random_scheme,
            applied.s_random_scheme_2p.unwrap_or(applied.s_random_scheme),
        ];
        for (side, (source, copied)) in
            [(first, applied.arrange), (second, applied.arrange_2p)].into_iter().enumerate()
        {
            let own = sorted(side_lanes(&lanes(&copy.played.chart), side));
            let theirs = side_lanes(&lanes(&copy.opponent.chart), side);
            if per_note(source) {
                assert_eq!(copied, source, "{label}");
                if source != ArrangeOption::HRandom {
                    assert_ne!(schemes[side], SRandomScheme::OpenLr2V1, "{label}");
                }
            } else {
                assert_eq!(own, mirrored_keys(&theirs), "{label}: side {side}");
                let expected = match source {
                    ArrangeOption::Normal => ArrangeOption::Mirror,
                    ArrangeOption::Mirror => ArrangeOption::Normal,
                    other => other,
                };
                assert_eq!(copied, expected, "{label}");
            }
        }
        copy.check_reproducible(&label);
        copy.check_opponent_chart(&label);
    }

    #[test]
    fn a_mirrored_copy_mirrors_the_random_side_beside_an_s_random_side() {
        check_mirrored_copy(ArrangeOption::SRandom, ArrangeOption::Random);
    }

    #[test]
    fn a_mirrored_copy_mirrors_the_random_side_with_the_sides_swapped() {
        check_mirrored_copy(ArrangeOption::Random, ArrangeOption::SRandom);
    }

    #[test]
    fn a_mirrored_copy_mirrors_a_mirror_side_beside_an_s_random_side() {
        check_mirrored_copy(ArrangeOption::SRandom, ArrangeOption::Mirror);
        check_mirrored_copy(ArrangeOption::Mirror, ArrangeOption::SRandom);
    }

    #[test]
    fn a_mirrored_copy_mirrors_a_normal_side_beside_an_s_random_side() {
        check_mirrored_copy(ArrangeOption::SRandom, ArrangeOption::Normal);
        check_mirrored_copy(ArrangeOption::Normal, ArrangeOption::SRandom);
    }

    #[test]
    fn a_mirrored_copy_keeps_both_s_random_sides_reproducible() {
        check_mirrored_copy(ArrangeOption::SRandom, ArrangeOption::SRandom);
    }

    #[test]
    fn a_mirrored_copy_with_s_random_ex_is_reproducible() {
        check_mirrored_copy(ArrangeOption::SRandomEx, ArrangeOption::Random);
        check_mirrored_copy(ArrangeOption::Random, ArrangeOption::SRandomEx);
    }

    #[test]
    fn a_rival_chart_copy_of_an_s_random_and_random_play_keeps_its_seeds() {
        let copy = double_copy(
            ArrangeOption::SRandom,
            ArrangeOption::Random,
            DoubleOption::Off,
            ChartReplicationModeConfig::RivalChart,
        );
        let applied = &copy.played.applied_arrange;
        assert_eq!(applied.s_random_scheme, SRandomScheme::OpenLr2V1);
        assert_eq!(lanes(&copy.played.chart), lanes(&copy.opponent.chart));
        assert_eq!((applied.seed, applied.seed_2p), (Some(5), Some(1035)));
        copy.check_reproducible("RIVALCHART");
    }

    /// A per-note side OpenLR2 does not place (H-RANDOM) beside a RANDOM side.
    #[test]
    fn a_copy_of_a_bmz_placed_per_note_side_keeps_its_seeds() {
        for (first, second) in [
            (ArrangeOption::HRandom, ArrangeOption::Random),
            (ArrangeOption::Random, ArrangeOption::HRandom),
        ] {
            check_copy_and_mirrored_copy(first, second);
        }
    }

    /// An S-RANDOM side beside a fixed option OpenLR2 does not have.
    #[test]
    fn a_copy_beside_a_bmz_only_fixed_option_keeps_its_seeds() {
        for (first, second) in [
            (ArrangeOption::SRandom, ArrangeOption::RRandom),
            (ArrangeOption::RRandom, ArrangeOption::SRandom),
        ] {
            check_copy_and_mirrored_copy(first, second);
        }
    }

    /// Both copies of a play BMZ placed: RIVALCHART is the same chart, RIVALCHART MIRROR mirrors
    /// the fixed side and keeps the per-note one, and both can be played again.
    fn check_copy_and_mirrored_copy(first: ArrangeOption, second: ArrangeOption) {
        for mode in
            [ChartReplicationModeConfig::RivalChart, ChartReplicationModeConfig::RivalChartMirror]
        {
            let label = format!("{first:?} / {second:?} {mode:?}");
            let copy = double_copy(first, second, DoubleOption::Off, mode);
            for (side, source) in [first, second].into_iter().enumerate() {
                let own = sorted(side_lanes(&lanes(&copy.played.chart), side));
                let theirs = sorted(side_lanes(&lanes(&copy.opponent.chart), side));
                if mode == ChartReplicationModeConfig::RivalChart || per_note(source) {
                    assert_eq!(own, theirs, "{label}: side {side}");
                } else {
                    assert_eq!(own, mirrored_keys(&theirs), "{label}: side {side}");
                }
            }
            copy.check_reproducible(&label);
            copy.check_opponent_chart(&label);
        }
    }

    #[test]
    fn a_mirrored_copy_with_the_dp_flip_is_reproducible() {
        let copy = double_copy(
            ArrangeOption::SRandom,
            ArrangeOption::Random,
            DoubleOption::Flip,
            ChartReplicationModeConfig::RivalChartMirror,
        );
        assert_eq!(copy.opponent.applied_arrange.s_random_scheme, SRandomScheme::OpenLr2V1);
        assert_ne!(copy.played.applied_arrange.s_random_scheme, SRandomScheme::OpenLr2V1);
        assert_eq!(copy.played.applied_arrange.double_option, DoubleOption::Flip);
        copy.check_opponent_chart("FLIP");
        copy.check_reproducible("FLIP");
    }

    /// An opponent without an LR2 seed (an IR seed or ghost) is arranged from its own seed, not
    /// from the LR2 seed of this player's play.
    #[test]
    fn an_opponent_without_an_lr2_seed_is_not_placed_from_the_players_seed() {
        let (_dir, library, chart_id) = library();
        let arrangement = BattleTargetArrangement {
            chart: None,
            arrange: ArrangeOption::SRandom,
            arrange_2p: ArrangeOption::Normal,
            double_option: DoubleOption::Off,
            arrange_seed: Some(5),
            arrange_seed_2p: None,
            packed_seed: None,
            lr2_seed: None,
            arrange_pattern: None,
            legacy_arrange_seed: false,
            s_random_scheme: SRandomScheme::NoThresholdV1,
            s_random_scheme_2p: None,
            h_random_threshold_ms: None,
        };
        let options = g_battle(&arrangement, ChartReplicationModeConfig::RivalChart);
        let prepared = prepare_play_chart(&library, chart_id, &options, false).unwrap();
        let alone = PlaySessionOptions {
            rule_mode: bmz_gameplay::rule::RuleMode::Lr2,
            arrange: ArrangeOption::SRandom,
            arrange_seed: Some(5),
            s_random_scheme: SRandomScheme::NoThresholdV1,
            bms_random_seed: options.bms_random_seed,
            ..Default::default()
        };
        let expected = prepare_play_chart(&library, chart_id, &alone, false).unwrap();
        assert_eq!(
            lanes(prepared.opponent_chart.as_ref().expect("the opponent's chart")),
            lanes(&expected.chart)
        );
    }
}
