use super::*;
use crate::app::difficulty_table_memberships::ChartTableHashes;

impl WinitApp {
    pub(super) fn prepare_play_skin_for_scene(
        &mut self,
        chart_id: i64,
        options: &PlayStartOptions,
    ) {
        let prepared = self.play_preload_prepared_chart(chart_id);
        self.queue_play_skin_for_chart(chart_id, options, None, prepared.as_ref());
        self.request_scene_skin(SkinKind::Play);
    }

    /// 既に開始済みの preload を維持したまま Play シーンへ入場する。
    ///
    /// Decide 中の通常 preload、Result retry、中間リザルト中のコース次曲先読みで
    /// 共通利用する。ここでは preload generation を更新せず、未完了なら Play の
    /// ロード演出中も同じ worker を継続する。
    pub(super) fn begin_preloaded_play_scene(&mut self, chart_id: i64, options: PlayStartOptions) {
        self.begin_preloaded_play_scene_with_presentation(
            chart_id,
            options,
            PlayEntryPresentation::Normal,
        );
    }

    pub(super) fn begin_preloaded_play_scene_with_presentation(
        &mut self,
        chart_id: i64,
        mut options: PlayStartOptions,
        presentation: PlayEntryPresentation,
    ) {
        self.normalize_key_mode_conversion_options(chart_id, &mut options);
        self.resolve_play_target_from_cache(chart_id, &mut options);
        self.request_scene_skin(SkinKind::Decide);
        self.prepare_play_skin_for_scene(chart_id, &options);
        if self.play.play_media_cache.as_ref().is_some_and(|cache| cache.chart_id != chart_id) {
            self.play.play_media_cache = None;
        }
        self.play.play_ending = None;
        self.result.result_exit = None;
        self.result.result_key5_held = false;
        self.result.result_key7_held = false;
        self.play.play_ready_sound_started_at = None;
        self.play.play_ready_last_control_hold_at = None;
        self.play.pre_start_rearrange_requested = false;
        self.play.decide_sound_stopped_for_chart_start = false;
        if options.chart_zero_time == TimeUs(0) {
            options.chart_zero_time = self.play_skin_playstart_offset();
        }
        self.audio.draining_audio = None;
        self.enter_play_scene_with_presentation(
            chart_id,
            options,
            self.decide_snapshot_for_chart(chart_id),
            presentation,
        );
        self.poll_play_preload();
    }

    pub(super) fn start_chart_with_options(&mut self, chart_id: i64, options: PlayStartOptions) {
        let Some(resolved) = self.resolve_play_chart(chart_id) else {
            return;
        };
        self.start_resolved_chart_with_options_and_bytes(
            resolved.chart_id,
            options,
            resolved.verified_bytes,
        );
    }

    pub(super) fn start_resolved_chart_with_options(
        &mut self,
        chart_id: i64,
        options: PlayStartOptions,
    ) {
        self.start_resolved_chart_with_options_and_bytes(chart_id, options, None);
    }

    pub(super) fn start_resolved_chart_with_options_and_bytes(
        &mut self,
        chart_id: i64,
        mut options: PlayStartOptions,
        verified_chart_bytes: Option<Arc<Vec<u8>>>,
    ) {
        self.normalize_key_mode_conversion_options(chart_id, &mut options);
        self.resolve_play_target_from_cache(chart_id, &mut options);
        self.request_scene_skin(SkinKind::Decide);
        // Decide preload を通らない direct boot / replay / retry も新しい
        // Play scene entry として必ずロード時Randomを再評価する。
        self.skin.last_play_skin_signature = None;
        // Direct starts use the same on_chart notification as Decide / retry /
        // course. Lua sees the selected branch without a second parse or waiting
        // for WAV completion, including ordinary (non-archive) charts.
        self.play.play_media_cache = None;
        self.start_play_preload_with_bytes(chart_id, options.clone(), verified_chart_bytes);
        self.begin_preloaded_play_scene(chart_id, options);
    }

    pub(super) fn play_skin_playstart_offset(&self) -> TimeUs {
        let playstart_ms =
            self.renderer.play_skin_document().map(|document| document.playstart).unwrap_or(0);
        TimeUs(-i64::from(playstart_ms.max(0)) * 1_000)
    }

    /// beatoraja は `DST_NOTE2` (`note.dst2`) があるプレイスキンで見逃しノーツを落として描く。
    pub(super) fn play_skin_has_missed_note_target(&self) -> bool {
        self.renderer
            .play_skin_document()
            .and_then(|document| document.note.as_ref())
            .is_some_and(|note| note.dst2 != i32::MIN)
    }

    pub(super) fn play_skin_ready_delay(&self) -> Duration {
        let ready_delay_ms = self.renderer.play_skin_document().map_or(0, |document| {
            document.loadstart.max(0).saturating_add(document.loadend.max(0))
        });
        skin_duration_ms(ready_delay_ms)
    }

    pub(super) fn play_ready_animation_elapsed_time(&self) -> Option<TimeUs> {
        play_ready_skin_elapsed_time(
            self.play.play_entry_presentation,
            self.play.play_ready_sound_started_at.map(elapsed_since),
            self.play.viewer_ready_timer_offset,
        )
    }

    pub(super) fn clear_play_meta_image_state(&mut self) {
        self.play.presentation = Default::default();
        self.clear_play_stagefile_state();
        self.clear_play_backbmp_state();
    }

    pub(super) fn clear_play_stagefile_state(&mut self) {
        let source = self.play.play_stagefile_source.take();
        self.forget_play_meta_animation(SELECT_STAGE_TEXTURE, source);
        self.play.play_stagefile_loaded = false;
        self.play.play_stagefile_size = None;
    }

    pub(super) fn clear_play_backbmp_state(&mut self) {
        let source = self.play.play_backbmp_source.take();
        self.forget_play_meta_animation(PLAY_BACKBMP_TEXTURE, source);
        self.play.play_backbmp_loaded = false;
    }

    /// Stops the animation this scene started; another scene may already own the texture.
    fn forget_play_meta_animation(&mut self, texture: TextureId, source: Option<String>) {
        if source.is_some() && self.meta_animations.key(texture) == source.as_deref() {
            self.meta_animations.forget(texture);
        }
    }

    /// Records the uploaded still image and decodes its animation in the background.
    fn track_play_meta_animation(&mut self, texture: TextureId, key: &str, path: Option<PathBuf>) {
        match path.filter(|path| bmz_render::assets::may_animate(path)) {
            Some(path) => self.meta_animations.request(texture, key, path),
            None => self.meta_animations.replace(texture, key, None),
        }
    }

    pub(super) fn prepare_play_meta_image_textures(&mut self, chart_id: i64) {
        let chart = self
            .play_library()
            .list_charts_by_ids(&[chart_id])
            .ok()
            .and_then(|mut charts| charts.pop());
        let Some(chart) = chart else {
            self.clear_play_meta_image_state();
            return;
        };
        self.prepare_play_meta_image_textures_from_chart(&chart);
    }

    pub(super) fn prepare_play_meta_image_textures_from_chart(&mut self, chart: &ChartListItem) {
        if crate::chart_source::ChartLocator::parse(Path::new(&chart.folder_path))
            .is_ok_and(|locator| locator.is_archive())
        {
            // The play worker publishes absolute generation paths after extraction.
            self.clear_play_meta_image_state();
            return;
        }
        self.sync_play_stagefile_texture(&chart.folder_path, &chart.stage_file);
        self.sync_play_backbmp_texture(&chart.folder_path, &chart.backbmp_file);
    }

    pub(super) fn sync_play_stagefile_texture(&mut self, folder: &str, relative: &str) {
        let stagefile_key = format!("{folder}|{relative}");
        // Select may have written another image to the shared texture since.
        if self.play.play_stagefile_source.as_deref() == Some(stagefile_key.as_str())
            && self.meta_animations.key(SELECT_STAGE_TEXTURE) == Some(stagefile_key.as_str())
        {
            return;
        }
        let loaded =
            load_chart_meta_texture(&mut self.renderer, SELECT_STAGE_TEXTURE, folder, relative);
        self.play.play_stagefile_size = loaded.as_ref().map(|(size, _)| *size);
        self.play.play_stagefile_loaded = loaded.is_some();
        self.track_play_meta_animation(
            SELECT_STAGE_TEXTURE,
            &stagefile_key,
            loaded.map(|(_, path)| path),
        );
        self.play.play_stagefile_source = Some(stagefile_key);
    }

    pub(super) fn sync_play_backbmp_texture(&mut self, folder: &str, relative: &str) {
        let backbmp_key = format!("{folder}|{relative}");
        if self.play.play_backbmp_source.as_deref() == Some(backbmp_key.as_str())
            && self.meta_animations.key(PLAY_BACKBMP_TEXTURE) == Some(backbmp_key.as_str())
        {
            return;
        }
        let loaded =
            load_chart_meta_texture(&mut self.renderer, PLAY_BACKBMP_TEXTURE, folder, relative);
        self.play.play_backbmp_loaded = loaded.is_some();
        self.track_play_meta_animation(
            PLAY_BACKBMP_TEXTURE,
            &backbmp_key,
            loaded.map(|(_, path)| path),
        );
        self.play.play_backbmp_source = Some(backbmp_key);
    }

    pub(super) fn enter_play_scene(
        &mut self,
        chart_id: i64,
        options: PlayStartOptions,
        snapshot: RenderSnapshot,
    ) {
        self.enter_play_scene_with_presentation(
            chart_id,
            options,
            snapshot,
            PlayEntryPresentation::Normal,
        );
    }

    pub(super) fn enter_play_scene_with_presentation(
        &mut self,
        chart_id: i64,
        mut options: PlayStartOptions,
        mut snapshot: RenderSnapshot,
        presentation: PlayEntryPresentation,
    ) {
        self.refresh_preloaded_play_mixer();
        if !self.scene_skin_entry_waiting(SkinKind::Play) {
            self.skin.skin_pipeline.lr2_assets.previous_scene = Some(SkinKind::Play);
        }
        self.normalize_key_mode_conversion_options(chart_id, &mut options);
        self.resolve_play_target_from_cache(chart_id, &mut options);
        let score_key = self.apply_pending_chart_scoring(
            &mut snapshot,
            self.play_skin_chart(chart_id).as_ref(),
            &options,
        );
        // active sessionのinstall前からref 150とFIRST_PLAYを正しいScoreKeyで
        // 評価できるよう、選曲行の集約値を今回のプレイ条件の値で置き換える。
        let prepared_chart = self.play_preload_prepared_chart(chart_id);
        let score_key = prepared_chart.as_ref().map(|prepared| prepared.score_key).or(score_key);
        // Select previews the operation slot and exposes raw settings. A direct
        // launch must rebuild the attempt from its own options, even on the same slot.
        if matches!(snapshot.skin_attempt.keys, bmz_render::snapshot::SkinKeyState::Select { .. }) {
            snapshot.skin_attempt = Default::default();
        }
        let previous_best = self.play_entry_best(score_key);
        let previous_best_ex_score = previous_best.as_ref().map(|best| best.ex_score);
        snapshot.skin_attempt.chart_records =
            previous_best.as_ref().map(|best| best.skin_chart_records()).unwrap_or_default();
        snapshot.skin_attempt.best_score_options = previous_best.and_then(|best| best.play_options);
        snapshot.best_ex_score = previous_best_ex_score;
        snapshot.projected_best_ex_score = previous_best_ex_score.map(|_| 0);
        // Decide / retry / direct boot のどの経路でも、Play 入場後の常時表示が
        // pending state の破棄に左右されないよう、ここで今回の mode を記録する。
        self.result.last_play_session_mode = options.session_mode;
        self.play.started_with_local_setting = self.select.session_mode == SessionMode::LocalBattle;
        self.result.last_play_freq_semitones = options.freq_semitones;
        self.play.last_battle_target = options.battle_target.clone();
        self.play.last_player2_profile = options
            .local_battle
            .as_ref()
            .and_then(|player| player.participant())
            .map(|(id, created)| (id.to_owned(), created));
        // リザルトの非同期 IR state は今回の試行だけを表す。retry 中にも残すと
        // 同じ chart hash の前回スコアを次の Result で表示し得るため、Play へ
        // 入る時点で直ちに手放す（バックグラウンド送信自体は継続する）。
        self.result.result_ir = None;
        self.discard_skin_prewarm(SkinKind::Result);
        self.discard_skin_prewarm(SkinKind::Select);
        self.clear_result_ir_scroll_input();
        self.play.play_ending = None;
        self.result.result_exit = None;
        self.play.play_ready_sound_started_at = None;
        self.play.play_ready_last_control_hold_at = None;
        self.play.pre_start_rearrange_requested = false;
        self.play.decide_sound_stopped_for_chart_start = false;
        self.play.active_play = None;
        // Discard the previous result before it can be published during retry loading.
        if let Some(events) = &mut self.integrations.playback {
            events.cancel();
        }
        self.clear_play_control_holds();
        // begin_decide_for_chart_with_snapshot で先行ロードした stagefile / backbmp は保持する。
        // boot / retry など Decide を通らない経路でも、この呼び出しで補完する。
        self.prepare_play_meta_image_textures(chart_id);
        self.result.finished_play = None;
        self.audio.draining_audio = None;
        self.play.play_entry_presentation = presentation;
        if !presentation.is_seamless() {
            self.play.presentation.enter();
        }
        self.play.viewer_ready_timer_offset = TimeUs(0);
        if !presentation.is_seamless() {
            self.play.play_scene_started_at = Instant::now();
        }
        snapshot.arrange = options.arrange.as_str().to_string();
        snapshot.arrange_2p = options.arrange_2p.as_str().to_string();
        snapshot.play_elapsed_time =
            play_entry_elapsed_time(presentation, self.play_elapsed_time());
        snapshot.ready_elapsed_time = None;
        snapshot.seamless_play_entry = presentation.is_seamless();
        snapshot.time = self.play_skin_playstart_offset();
        snapshot.stagefile_background = self.play.play_stagefile_loaded;
        snapshot.stagefile_image_size = self.play.play_stagefile_size;
        snapshot.backbmp_background = self.play.play_backbmp_loaded;
        // preload 完了で install_active_play がフル snapshot に置き換えるまでの間、
        // 初期ゲージや緑数字が空表示にならないようセッション開始時相当の値を埋める。
        let key_modes = prepared_chart
            .as_ref()
            .map(|prepared| prepared.key_modes())
            .or_else(|| snapshot.skin_attempt.keys.modes())
            .unwrap_or_else(|| self.planned_key_modes_for_chart(chart_id, &options));
        let key_mode = key_modes.input();
        if self.play.active_course.is_none() {
            // OpenLR2 can rescan a different layout. Keep the source used to
            // choose the preload's rule and score key, regardless of load timing.
            self.activate_chart_profile(self.key_mode_for_chart(chart_id), key_mode);
        }
        self.activate_play_start_key_mode(key_mode, &mut options);
        // Decide を経由しない入場 (quick retry / direct boot) や譜面パース完了前でも
        // double_option / session_mode 等の skin_attempt が欠けないよう補完する。
        if snapshot.skin_attempt.keys.modes().is_none()
            && let Some(chart) = self.skin_attempt_chart(chart_id)
        {
            let entry_skin_attempt = self.skin_attempt_from_options(&chart, &options);
            if entry_skin_attempt.keys.source_key_mode().is_some() {
                snapshot.skin_attempt.merge_known(entry_skin_attempt);
            }
        }
        let mut session_options =
            play_session_options_from_start(&self.play_session_app_config(), options.clone());
        // ノーツ入力は preload したセッションの割り当てで動くので、E1〜E4 や補助操作も
        // 同じ割り当てに揃える。
        if let Some(slots) = self.play_preload_gamepad_slots(chart_id) {
            session_options.gamepad_slots = slots;
        }
        if let Some(prepared) = &prepared_chart {
            if !snapshot.skin_attempt.keys.matches_play(prepared.skin_attempt.keys) {
                self.queue_play_skin_for_chart(chart_id, &options, None, Some(prepared));
                self.wait_for_requested_skin(SkinKind::Play);
            }
            Self::apply_prepared_play_visuals(
                &mut snapshot,
                prepared,
                &self.boot.profile_config,
                Some(&session_options),
            );
        } else {
            crate::screens::play_session::apply_placeholder_session_visuals(
                &mut snapshot,
                &self.boot.profile_config,
                key_modes,
                &session_options,
            );
        }
        let local_battle = options.local_battle.is_some();
        self.play.battle_bests = options
            .local_battle
            .as_ref()
            .zip(score_key)
            .map(|(player, key)| self.battle_bests(key, player.participant()))
            .unwrap_or_default();
        let mut pending_play_start = PendingPlayStart::from_snapshot(
            chart_id,
            options,
            &snapshot,
            &self.boot.profile_config,
            key_modes,
            session_options.gamepad_slots,
        );
        if local_battle {
            pending_play_start.initialize_player2(
                &mut snapshot,
                &self.boot.profile_config,
                &session_options,
            );
        }
        if let Some(prepared) = &prepared_chart {
            // Decide中に譜面の準備が済んだ場合も、Play入場後に済んだ場合と同じく
            // placeholderの初期HSを実sessionの値へ揃える。
            pending_play_start.rebase_lane_to_prepared_chart(
                &prepared.chart,
                prepared.opponent_chart.as_deref(),
                &mut snapshot,
                &self.boot.profile_config,
                &self.play_session_app_config(),
                active_course_speed_locked(self.play.active_course.as_ref()),
            );
        } else {
            pending_play_start.lane.apply_to_snapshot(&mut snapshot);
        }
        self.play.play_option_input = Some(
            pending_play_start
                .play_option_input(&self.boot.profile_config.input, session_options.gamepad_slots),
        );
        self.capture_play_table_text_for_chart(chart_id);
        self.capture_play_difficulty_tables(ChartTableHashes::from_snapshot(&snapshot));
        self.apply_course_skin_context(&mut snapshot);
        self.apply_play_table_text(&mut snapshot);
        self.play.last_play_snapshot = Some(snapshot.clone());
        self.play.pending_play_start = Some(pending_play_start);
        self.sync_play_control_holds_from_pressed_controls();
        self.play.last_started_chart_id = Some(chart_id);
    }

    /// 譜面が入場前後のどちらで確定しても、正確なノーツ数・BPM・判定ランクで
    /// 初期表示を組み立てる。同じモードの再公開ではロード中の操作を維持する。
    pub(super) fn apply_prepared_play_visuals(
        snapshot: &mut RenderSnapshot,
        prepared: &PreparedPlayChart,
        profile: &ProfileConfig,
        initialize: Option<&crate::screens::play_session::PlaySessionOptions>,
    ) {
        snapshot.rule_mode_index =
            crate::skin_extension::rule_mode_index(prepared.score_key.rule_mode);
        snapshot.ln_score_policy_index =
            Some(crate::skin_extension::ln_score_policy_index(prepared.score_key.ln_policy));
        apply_prepared_chart_to_render_snapshot(
            snapshot,
            &prepared.chart,
            &prepared.render_snapshot_cache,
            prepared.score_key.rule_mode,
        );
        if let Some(options) = initialize {
            crate::screens::play_session::apply_placeholder_session_visuals(
                snapshot,
                profile,
                prepared.key_modes(),
                options,
            );
            // placeholder は譜面未着時に現在 BPM を使う。実譜面では開始時の変速と区別する。
            snapshot.main_bpm = prepared.chart.metadata.initial_bpm;
        }
        snapshot.skin_attempt.merge_known(prepared.skin_attempt);
        // The worker may have started with a different slot. Keep the HS-FIX
        // already applied to the actual input profile (also on late arrival).
        snapshot.skin_attempt.hsfix_index = usize::try_from(snapshot.hsfix_index).ok();
        apply_play_arrange_to_snapshot(snapshot, &prepared.applied_arrange);
    }

    /// D-BATTLE は 10K/14K の slot、G-BATTLE は元譜面の slot を使う。
    pub(super) fn activate_play_profile(
        &mut self,
        mode: bmz_core::key_mode::InputKeyMode,
        options: &mut PlayStartOptions,
    ) {
        self.boot.profile_config.activate_input_mode(mode);
        self.select.hs_fix_option =
            hs_fix_option_from_profile(self.boot.profile_config.play.hs_fix);
        options.hs_fix = self.select.hs_fix_option;
    }

    /// 新規開始時だけ量を補完する。Practice 設定への復帰では直前の調整値を保持する。
    pub(super) fn activate_play_start_key_mode(
        &mut self,
        mode: bmz_core::key_mode::InputKeyMode,
        options: &mut PlayStartOptions,
    ) {
        self.activate_play_profile(mode, options);
        // CLIの一時上書き中とコースのNoSpeed制約中は、profileの量を書き換えない。
        if self.boot.profile_config.cli_play.is_none()
            && options.speed_constraint != bmz_core::course::CourseSpeedConstraint::NoSpeed
            && self.boot.profile_config.fill_zero_lane_cover_amounts()
        {
            self.boot.profile_config.sync_active_play_mode();
            tracing::info!(key_mode = ?mode, "filled zero lane cover amounts for play start");
        }
    }

    /// FAST/SLOW 表示モード (Auto / ThresholdMs) を snapshot へ適用する。
    /// プレイ snapshot を `last_play_snapshot` に入れる全パスで呼ぶこと。
    pub(super) fn apply_profile_fast_slow_filter(&self, snapshot: &mut RenderSnapshot) {
        apply_player_fast_slow_display_filter(
            snapshot,
            &self.boot.profile_config,
            &self.local_battle.player,
        );
    }

    pub(in crate::app) fn apply_active_ir_folder_policy(&mut self) {
        if self.viewer_mode {
            return;
        }
        let root = &self.boot.profile_paths.root_dir;
        if let Some(course) = &mut self.play.active_course {
            course.folder_ir_disabled |= crate::ir::folder_privacy::FolderPrivacy::load(root)
                .and_then(|policy| policy.blocks_course(&self.boot.library_db, &course.ir_charts))
                .unwrap_or(true);
        }
        if let Some(play) = &mut self.play.active_play {
            let hash = crate::storage::common::hash_to_hex(
                &play.running.session.chart.identity.file_sha256,
            );
            let privacy = &mut play.running.ir_privacy;
            privacy.disabled |=
                crate::ir::folder_privacy::check_play(root, privacy, &hash).is_err();
        }
    }

    pub(super) fn install_active_play(
        &mut self,
        chart_id: i64,
        mut active_play: StartedInputPlaySession,
    ) {
        let arena_tag = self
            .play
            .pending_play_start
            .as_ref()
            .filter(|pending| pending.chart_id == chart_id)
            .and_then(|pending| pending.options.arena);
        if self.arena_refuses_at_lowest_level(chart_id, arena_tag) {
            return;
        }
        let chart_sha256 = active_play.running.session.chart.identity.file_sha256;
        let privacy = &mut active_play.running.ir_privacy;
        if let Some(course) = &mut self.play.active_course {
            if let Some(entry) = course.ir_charts.get_mut(course.current_index) {
                entry.source.clone_from(&privacy.source);
            }
            privacy.course.clone_from(&course.ir_charts);
            privacy.disabled = course.folder_ir_disabled;
        }
        if !self.viewer_mode {
            let hash = crate::storage::common::hash_to_hex(&chart_sha256);
            privacy.disabled |= crate::ir::folder_privacy::check_play(
                &self.boot.profile_paths.root_dir,
                privacy,
                &hash,
            )
            .is_err();
        }
        if let Some(course) = &mut self.play.active_course {
            course.folder_ir_disabled |= privacy.disabled;
        }
        if !self.viewer_mode {
            let profile = self.play.key_press_profile.get_or_insert_with(|| {
                crate::gameplay_runtime::KeyPressProfile::load(&self.boot.score_db)
            });
            active_play.running.gameplay.track_key_presses(profile);
        }
        if let Some(pcm) = active_play.running.stretch_pcm_release() {
            self.play.previous_play_pcm = Some(pcm);
        }
        let mut lane_target = PlayLaneTarget::Lift;
        let visual_now = self.play_elapsed_time();
        if let Some(pending) =
            self.play.pending_play_start.as_mut().filter(|pending| pending.chart_id == chart_id)
        {
            let speed_locked = active_course_speed_locked(self.play.active_course.as_ref());
            active_play.running.gameplay.configure_prepared(|session| {
                replay_pending_play_lane_actions(
                    session,
                    &mut lane_target,
                    &pending.lane_actions,
                    &self.boot.profile_config,
                    speed_locked,
                )
            });
            debug_assert_eq!(lane_target, pending.lane.lane_target);
            if let Some(second) = pending.local_lane.as_ref() {
                second.commit_cover_defaults(
                    &mut self.local_battle.player,
                    active_play.running.session.chart.metadata.key_modes.input(),
                );
                let mut target = PlayLaneTarget::Lift;
                active_play.running.gameplay.configure_prepared(|session| {
                    if let Some(player) = &mut session.opponent.local {
                        player.lane_edited = second.settings_edited();
                        replay_pending_play_lane_actions(
                            &mut player.session,
                            &mut target,
                            &second.actions,
                            &second.profile,
                            false,
                        );
                    }
                });
                self.play.player2_controls.lane_target = target;
            }
            // 最終描画後に届いた入力も表示に一度だけ反映し、押下開始時刻を保って引き継ぐ。
            active_play.running.gameplay.configure_prepared(|session| {
                handoff_pending_play_visual_input(
                    session,
                    &active_play.input,
                    &mut pending.visual_input,
                    visual_now,
                )
            });
        }
        let changing = self.play_lane_value_changing();
        let second_changing = self.play.player2_controls.changing();
        let missed_note_fall = self.play_skin_has_missed_note_target();
        active_play.running.gameplay.edit(move |session| {
            session.lane_cover_changing = changing;
            if let Some(other) = session.local_player_mut() {
                other.lane_cover_changing = second_changing;
            }
            session.missed_note_fall = missed_note_fall;
        });
        let active_bga_assets = &active_play.running.session.chart.bga_assets;
        let preload_matches_active_chart =
            self.play.bga_preload.matches_chart(chart_id, active_bga_assets);
        if self.play.bga_preload.chart_id == Some(chart_id) && !preload_matches_active_chart {
            tracing::warn!(
                chart_id,
                preloaded_assets = self.play.bga_preload.assets.as_ref().map_or(0, Vec::len),
                active_assets = active_bga_assets.len(),
                "discarding BGA preload because its asset manifest does not match the active chart"
            );
        }
        active_play.running.bga_frames = if preload_matches_active_chart {
            self.play.bga_preload.frames.clone()
        } else {
            self.start_chart_bga_texture_load_for_chart(
                chart_id,
                &active_play.running.session.chart,
            )
        };
        crate::animated_bga::release_channel_textures(&mut self.renderer);
        active_play.running.animated_bga = crate::animated_bga::AnimatedBgaState::from_catalog(
            self.play.bga_preload.animations.clone(),
        );
        if let Some(cache) = self.play.play_media_cache.as_mut()
            && cache.chart_id == chart_id
        {
            let mut videos = std::mem::take(&mut cache.video_bga_decoders);
            if !videos.is_empty() {
                crate::video_bga::prepare_reused_video_decoders(&mut videos);
                active_play.running.video_bga_decoders = videos;
                tracing::info!(
                    chart_id,
                    decoders = active_play.running.video_bga_decoders.len(),
                    "installed reused video BGA decoders"
                );
            }
        }
        let chart = &active_play.running.session.chart;
        let folder = chart_asset_folder(chart, active_play.running.ir_privacy.source.as_deref())
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.sync_play_stagefile_texture(&folder, &chart.metadata.stage_file);
        self.sync_play_backbmp_texture(&folder, &chart.metadata.backbmp_file);
        let render_now = self.play_skin_playstart_offset();
        let mut snapshot = build_render_snapshot_with_target_and_bga_frames_cached(
            active_play.running.gameplay.prepared_session().expect("installing prepared session"),
            render_now,
            &active_play.running.session.recent_judgements,
            active_play.running.best_ex_score,
            active_play.running.best_ghost.as_deref(),
            active_play.running.effective_target.as_ref().map(|target| target.ex_score),
            &active_play.running.bga_frames,
            &active_play.running.render_snapshot_cache,
        );
        self.apply_profile_fast_slow_filter(&mut snapshot);
        // READY前から実際の配置・ターゲット・モード情報をスキンへ渡す。
        // arrange名だけでは RANDOM lane ref (450..469) を解決できないため確定patternも必要で、
        // skin_attempt / practice_mode 等もロード完了〜READY間で欠落させない。
        crate::screens::play_loop::apply_running_play_metadata_to_snapshot(
            &mut snapshot,
            &active_play.running,
        );
        snapshot.stagefile_background = self.play.play_stagefile_loaded;
        snapshot.stagefile_image_size = self.play.play_stagefile_size;
        snapshot.backbmp_background = self.play.play_backbmp_loaded;
        let play_elapsed_time = self.play_elapsed_time();
        snapshot.play_elapsed_time = play_elapsed_time;
        snapshot.ready_elapsed_time = self.play_ready_animation_elapsed_time();
        snapshot.seamless_play_entry = self.play.play_entry_presentation.is_seamless();
        let hashes = ChartTableHashes::from_snapshot(&snapshot);
        self.refresh_play_difficulty_tables(hashes);
        self.apply_course_skin_context(&mut snapshot);
        self.apply_play_table_text(&mut snapshot);
        crate::screens::play_snapshot::refresh_play_skin_visuals_with_input_elapsed(
            &mut snapshot,
            active_play.running.gameplay.prepared_session().expect("installing prepared session"),
            play_elapsed_time,
        );
        self.play.play_lane_target = lane_target;
        if snapshot.opponent.as_ref().is_some_and(|o| o.local.is_some()) {
            self.play.battle_bests = self.battle_bests(
                active_play.running.score_key,
                self.play
                    .last_player2_profile
                    .as_ref()
                    .map(|(id, created)| (id.as_str(), *created)),
            );
        }
        self.play.last_play_snapshot = Some(snapshot);
        self.play.active_play = Some(active_play);
        if let Some(events) = &mut self.integrations.playback {
            events.cancel();
        }
        self.publish_helper_play();
        if self.integrations.applied_obs_config.rules.is_some() {
            // Course stages/practice attempts may replace Play without another screen.
            self.integrations.last_obs_event_key = None;
        }
        // preload 経路では Play シーンへの遷移後にここで曲メタデータが確定する。
        // 曲情報なしで送った Presence を実際の譜面情報で置き換える。
        self.publish_discord_presence_for_scene(AppSceneKind::Play);
        self.update_play_exit_hold_timer();
        self.arena_announce_play();
    }
}
