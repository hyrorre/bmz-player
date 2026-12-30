use super::*;

impl WinitApp {
    /// upload worker を起動する。surface 接続後に一度だけ呼ぶ。
    /// decode worker からの receiver (`skin_decode_rx`) と GPU uploader を worker へ
    /// move し、worker は decode 結果を受けて GPU アップロードし `skin_upload_tx` で
    /// main へ返す。
    pub(super) fn start_skin_upload_worker(&mut self) {
        if self.skin.skin_pipeline.upload_worker.is_some() {
            return;
        }
        let Some(decode_rx) = self.skin.skin_pipeline.decode_rx.take() else {
            return;
        };
        let Some(uploader) = self.renderer.gpu_uploader() else {
            // surface 未接続。次回接続時に再試行できるよう receiver を戻す。
            self.skin.skin_pipeline.decode_rx = Some(decode_rx);
            return;
        };
        let upload_tx = self.skin.skin_pipeline.upload_tx.clone();
        let texture_cache = self.skin.skin_pipeline.gpu_texture_cache.clone();
        let event_proxy = self.event_proxy.clone();
        let control = self.skin.skin_pipeline.decode_control.clone();
        let worker = thread::Builder::new()
            .name("skin-upload".to_string())
            .spawn(move || {
                skin_upload_worker(
                    decode_rx,
                    upload_tx,
                    uploader,
                    texture_cache,
                    event_proxy,
                    control,
                )
            })
            .expect("failed to spawn skin upload thread");
        self.skin.skin_pipeline.upload_worker = Some(worker);
    }

    /// 起動直後の Select が表示されている間は、非表示の Decide / Result skin が
    /// GPU queue と main-thread install を奪わないよう upload worker を保留する。
    /// Select skin の input 時刻を過ぎた後、または別 scene が必要になった時点で開始する。
    pub(super) fn start_deferred_skin_uploads_if_ready(&mut self) {
        if self.skin.skin_pipeline.upload_worker.is_some() {
            return;
        }
        let select_startup_active = matches!(self.view_state(), AppViewState::Select);
        let select_input_ms =
            self.renderer.select_skin_document().map(|document| document.input.max(0)).unwrap_or(0);
        let select_elapsed_ms = (self.select_time().0 / 1_000).clamp(0, i32::MAX as i64) as i32;
        if should_defer_initial_skin_uploads(
            select_startup_active,
            self.first_frame_startup_completed,
            select_elapsed_ms,
            select_input_ms,
        ) {
            return;
        }
        self.start_skin_upload_worker();
    }

    /// upload worker が GPU アップロードまで終えたスキンを非ブロッキングで取り込む。
    /// 毎フレーム呼ぶ。テクスチャ挿入 + フォント登録 + SkinContext 構築のみで軽量。
    pub(super) fn drain_pending_skins(&mut self) -> SkinDrainStats {
        let mut stats = SkinDrainStats::default();
        for _ in 0..MAX_SKIN_UPLOADS_PER_REDRAW {
            match self.skin.skin_pipeline.upload_rx.try_recv() {
                Ok(result) => {
                    stats.received_count += 1;
                    stats.max_upload_wait_us = stats
                        .max_upload_wait_us
                        .max(instant_elapsed_us_u64(result.upload_finished_at));
                    let Some(result) = self.hold_prewarmed_upload(result) else {
                        continue;
                    };
                    if self.apply_uploaded_skin(result) {
                        stats.applied_count += 1;
                    }
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => break,
            }
        }
        stats
    }

    /// Startup only: install Select before the first frame. Interactive scene
    /// transitions use request_scene_skin and keep dispatching frames/events.
    pub(super) fn ensure_skin_ready(&mut self, kind: SkinKind) {
        // Select の開始演出中でも、scene 遷移が skin を要求した場合は待機中の
        // decode 結果を直ちに GPU upload へ流す。
        self.start_skin_upload_worker();
        let mut published_play_chart = false;
        while self.is_kind_pending_decode(kind) {
            match self.skin.skin_pipeline.upload_rx.recv_timeout(Duration::from_millis(2)) {
                Ok(result) => {
                    let _ = self.apply_uploaded_skin(result);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if kind == SkinKind::Play && !published_play_chart {
                        self.publish_prepared_play_chart();
                        published_play_chart = self.play.preloaded_play_session.is_some()
                            || self
                                .play
                                .pending_play_preload
                                .as_ref()
                                .is_some_and(|pending| pending.prepared_chart.get().is_some());
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        if kind == SkinKind::Play {
            self.skin.skin_pipeline.lr2_assets.previous_scene = Some(SkinKind::Play);
        }
        self.poll_scene_skin_entries();
    }

    pub(super) fn ensure_result_skin_ready(&mut self, slot: ResultSkinSlot) {
        self.refresh_result_favorites();
        self.spawn_result_skin_decode_for(slot);
        self.request_scene_skin(SkinKind::Result);
        if !self.scene_skin_entry_waiting(SkinKind::Result) {
            self.finish_result_skin_entry();
        }
    }

    pub(super) fn finish_result_skin_entry(&mut self) {
        self.renderer.reset_result_skin_runtime();
        let (skin_bgm_volume, skin_se_volume) = self.result_skin_audio_volumes();
        let started = self.result.result_skin_audio.as_mut().is_some_and(|audio| {
            audio.reset();
            audio.start_scene(skin_bgm_volume, skin_se_volume)
        });
        if started {
            self.start_audio_output_stream();
        }
        self.result.result_panel_changed_at_ms = None;
        self.result.result_panel = self
            .renderer
            .result_skin_document()
            .and_then(|document| {
                document
                    .result_panel
                    .map(|config| match config.default {
                        bmz_render::skin::ResultPanelDefault::Graph => 2,
                        // A ranking task may only be created on the first Result frame.
                        bmz_render::skin::ResultPanelDefault::Ranking => {
                            i32::from(self.result_ranking_available())
                        }
                    })
                    .or(document.result_panel_default)
            })
            .filter(|panel| (0..=2).contains(panel))
            .unwrap_or(0);
        self.clear_result_ir_scroll_input();
        self.skin.skin_pipeline.lr2_assets.previous_scene = Some(SkinKind::Result);
        self.prewarm_select_skin_for_result_exit();
    }

    pub(super) fn ensure_result_skin_ready_for_entry(&mut self, slot: ResultSkinSlot) {
        if slot == ResultSkinSlot::Normal && self.enter_result_with_prewarmed_skin() {
            return;
        }
        self.discard_skin_prewarm(SkinKind::Result);
        self.begin_result_skin_load_for_entry(slot);
        self.ensure_result_skin_ready(slot);
    }

    pub(super) fn begin_result_skin_load_for_entry(&mut self, slot: ResultSkinSlot) {
        self.skin.skin_pipeline.begin_lr2_result_entry(
            slot == ResultSkinSlot::Course,
            self.result.finished_play.is_some() || self.result.finished_course.is_some(),
        );
        self.skin.skin_pipeline.lr2_assets.continue_fallback = self.lr2_continue_fallback(slot);
        self.skin.skin_pipeline.result_refresh_generation = None;
        self.skin.skin_pipeline.result_load_dependencies = None;
        self.skin.skin_pipeline.result_source_selections.clear();
        self.skin.skin_pipeline.result_random_file_selections.clear();
        self.skin.last_result_skin_signature = None;
    }

    /// An LR2 Result inherits CONTINUE assets from the Play skin. When the attempt was
    /// played with a Lua / JSON skin or an LR2 skin of another theme, an LR2 Play skin
    /// of the Result's theme stands in (BMZ extension), loaded with its default options
    /// and the pre-play best clear like the Play scene.
    fn lr2_continue_fallback(&self, slot: ResultSkinSlot) -> Option<Lr2ContinueFallback> {
        let assets = &self.skin.skin_pipeline.lr2_assets;
        if !assets.inherited_from_play {
            return None;
        }
        let skin = &self.boot.profile_config.skin;
        let result_ref = match slot {
            ResultSkinSlot::Normal => &skin.result,
            ResultSkinSlot::Course => &skin.course_result,
        };
        let result_skin = self.boot.app_paths.resolve_path_ref(result_ref.trim()).ok()?;
        if !is_lr2_skin_path(&result_skin) {
            return None;
        }
        let summary = match slot {
            ResultSkinSlot::Course => self.result.finished_course_skin_summary.as_deref(),
            ResultSkinSlot::Normal => {
                self.result.finished_play.as_ref().map(|finished| &finished.summary)
            }
        }?;
        let slot = summary.skin_attempt.keys.modes().map(|m| m.input()).unwrap_or_default();
        let candidates: Vec<PathBuf> = lr2_play_skin_candidates(self.skin.skin_catalog.get(), slot)
            .into_iter()
            .filter_map(|path| self.boot.app_paths.resolve_path_ref(path).ok())
            .collect();
        let (played_skin, played_lr2) = match &assets.play_skin {
            Some((path, lr2)) => (Some(path.as_path()), *lr2),
            None => (None, false),
        };
        let play_skin = lr2_continue_fallback_play_skin(
            &result_skin,
            played_skin,
            played_lr2,
            candidates.iter().map(PathBuf::as_path),
            &self.boot.app_paths.skin_library_roots(),
        )?;
        let mut runtime_state = bmz_skin::LuaLoadRuntimeState::default();
        apply_lr2_best_clear_load_options(&mut runtime_state, summary.previous_best_clear_type);
        tracing::info!(
            result_skin = %result_skin.display(),
            play_skin = %play_skin.display(),
            "using same-theme LR2 play skin for result CONTINUE assets"
        );
        Some(Lr2ContinueFallback { play_skin, runtime_state })
    }

    pub(super) fn refresh_result_favorites(&mut self) {
        self.result.result_favorite_song = false;
        if self.result.finished_course.is_some() {
            self.result.result_favorite_chart = false;
            return;
        }
        let Some(finished) = self.result.finished_play.as_ref() else {
            self.result.result_favorite_chart = false;
            return;
        };
        self.result.result_favorite_chart =
            match self.boot.collection_db.is_favorite_chart(finished.result.chart_sha256) {
                Ok(favorite) => favorite,
                Err(error) => {
                    tracing::warn!(%error, "failed to load favorite chart state for result");
                    false
                }
            };
        let song_favorite = (|| -> Result<bool> {
            let hints = result_favorite_hints(
                &self.boot.library_db,
                finished,
                self.play.last_started_chart_id,
            )?;
            if hints.folder.is_empty() {
                return Ok(false);
            }
            Ok(!favorite_song_representatives_for_folder(
                &self.boot.library_db,
                &self.boot.collection_db,
                &hints.folder,
            )?
            .is_empty())
        })();
        match song_favorite {
            Ok(favorite) => self.result.result_favorite_song = favorite,
            Err(error) => tracing::warn!(%error, "failed to load favorite song state for result"),
        }
    }

    pub(super) fn current_result_skin_slot(&self) -> ResultSkinSlot {
        if self.result.finished_course.is_some() {
            ResultSkinSlot::Course
        } else {
            ResultSkinSlot::Normal
        }
    }

    pub(super) fn spawn_result_skin_decode_for(&mut self, slot: ResultSkinSlot) {
        self.spawn_result_skin_decode(slot, false);
    }

    fn spawn_result_skin_decode(&mut self, slot: ResultSkinSlot, refresh: bool) {
        let skin = &self.boot.profile_config.skin;
        let table_song = !self.play.play_table_text_primary.is_empty();
        let ir_name = result_ir_skin_name(&self.boot.profile_config.ir);
        let runtime_state = self.result_lua_runtime_state(slot, table_song, ir_name);
        let signature = result_skin_signature_for_config(skin, slot, runtime_state);
        if self.skin.last_result_skin_signature.as_deref() == Some(&signature) {
            tracing::debug!(?slot, "result skin reuse (signature unchanged)");
            return;
        }

        let (_, trimmed, options, files, mut runtime_state) = signature.clone();
        self.skin.last_result_skin_signature = Some(Box::new(signature));
        let generation = self.skin.skin_pipeline.begin_result_load(refresh);

        let (path, path_label, options, files) = if trimmed.is_empty() {
            (
                default_skin_document_path_from_paths(&self.boot.app_paths, SkinKind::Result),
                "default result skin".to_string(),
                BTreeMap::new(),
                BTreeMap::new(),
            )
        } else {
            let path = match self.boot.app_paths.resolve_path_ref(&trimmed) {
                Ok(path) => path,
                Err(error) => {
                    self.set_empty_result_skin_context();
                    tracing::warn!(
                        ?slot,
                        path = %trimmed,
                        error = %format_error_chain(&error),
                        "failed to resolve result skin path; using fallback result drawing"
                    );
                    return;
                }
            };
            (path, trimmed.clone(), options, files)
        };
        if !is_decodable_skin_path(&path) {
            self.set_empty_result_skin_context();
            tracing::warn!(
                ?slot,
                path = %path.display(),
                "result skin path is not a supported beatoraja skin file; using fallback result drawing"
            );
            return;
        }

        if refresh {
            runtime_state
                .pinned_random_file_paths
                .clone_from(&self.skin.skin_pipeline.result_random_file_selections);
        }
        let mut request = SkinDecodeRequest::new(
            generation,
            path,
            SkinKind::Result,
            options,
            files,
            runtime_state,
        )
        .with_skin_access(&self.boot.app_paths, &self.boot.profile_config.skin)
        .reuse_installed_fonts(&self.skin.skin_pipeline)
        .with_lr2_continue_fallback(self.skin.skin_pipeline.lr2_assets.continue_fallback.clone());
        if refresh {
            request.pinned_sources = self.skin.skin_pipeline.result_source_selections.clone();
        }
        spawn_skin_decode(&self.skin.skin_pipeline, request);
        self.skin.skin_pipeline.set_pending(SkinKind::Result, true);
        tracing::info!(?slot, path = %path_label, generation, "result skin decode queued");
    }

    pub(super) fn result_lua_runtime_state(
        &self,
        slot: ResultSkinSlot,
        table_song: bool,
        ir_name: Option<&str>,
    ) -> bmz_skin::LuaLoadRuntimeState {
        let summary = match slot {
            ResultSkinSlot::Course => self.result.finished_course_skin_summary.as_deref(),
            ResultSkinSlot::Normal => {
                self.result.finished_play.as_ref().map(|finished| finished.displayed_summary())
            }
        };
        let keys = summary.map(|summary| summary.skin_attempt.keys).unwrap_or_default();
        let autoplay = self.current_result_autoplay();
        let number_values = summary
            .map(|summary| result_lua_runtime_number_values_for_summary(summary, autoplay))
            .unwrap_or_default();
        let mut runtime_state = lua_runtime_state_for_result(
            table_song,
            ir_name,
            self.result_score_save_enabled_for_slot(slot),
            autoplay,
            keys,
            number_values,
            self.result_lane_scores_for_slot(slot),
            &self.boot.profile_config.display_name,
        );
        if let Some(summary) = summary {
            let rules = match slot {
                ResultSkinSlot::Course => {
                    self.result.finished_course.as_ref().map(|c| (c.rule_mode, None))
                }
                ResultSkinSlot::Normal => self.result.finished_play.as_ref().map(|play| {
                    (play.rule_mode, play.comparison().map(|comparison| comparison.rule))
                }),
            };
            if let Some((primary, comparison)) = rules {
                apply_scoring_rule_lua_load_state(
                    &mut runtime_state,
                    primary,
                    comparison,
                    matches!(slot, ResultSkinSlot::Normal)
                        .then_some(self.result.result_gauge_graph_type),
                );
            }
            runtime_state.freq_semitones = self.freq_for_scene(AppSceneKind::Result);
            let raw_clear_type = self
                .is_course_intermediate_result()
                .then(|| self.result.finished_play.as_ref().map(|play| play.result.clear_type))
                .flatten();
            let failed = result_failed_for_skin_ops(summary.clear_type, raw_clear_type);
            runtime_state.option_values.extend([(90, !failed), (91, failed)]);
            let attempt = match slot {
                ResultSkinSlot::Normal => self
                    .result
                    .finished_play
                    .as_ref()
                    .map_or(summary.skin_attempt, |p| p.displayed_skin_attempt()),
                ResultSkinSlot::Course => summary.skin_attempt,
            };
            apply_skin_attempt_lua_load_state(&mut runtime_state, attempt);
            apply_result_summary_lua_load_state(
                &mut runtime_state,
                summary,
                &self.play.play_table_text_primary,
                &self.play.play_table_text_secondary,
                &self.play.play_table_text_fallback,
            );
        }
        if summary.is_none() {
            runtime_state.event_index_values.insert(
                54,
                i32::try_from(bmz_render::skin::select_double_option_index(
                    self.result_double_option_for_slot(slot).as_str(),
                ))
                .unwrap_or_default(),
            );
        }
        if let Some(stage) = self.result_course_stage_marker() {
            apply_course_mode_lua_options(&mut runtime_state, Some(stage));
        }
        if let ResultSkinSlot::Course = slot
            && let Some(course) = &self.result.finished_course
        {
            apply_course_mode_lua_options(&mut runtime_state, None);
            apply_course_result_lua_load_state(&mut runtime_state, course);
        }
        runtime_state.runtime_mode = self.skin.lua_runtime_mode;
        runtime_state.screen_size = self.renderer.render_target_size();
        runtime_state.mixer = self.boot.profile_config.audio_mix.mixer;
        runtime_state.mixer_supported = self.audio.audio_runtime.is_some();
        runtime_state.event_index_values.extend(
            skin_display_events::skin_display_options(&self.boot.app_config.video).button_indices(),
        );
        let binding = self
            .renderer
            .result_skin_document()
            .map(|document| document.result_ir_scope_binding)
            .unwrap_or_default();
        let ir = self
            .result
            .result_ir
            .as_ref()
            .filter(|_| self.result.finished_play.as_ref().is_none_or(|p| p.comparison().is_none()))
            .map(|state| state.skin_snapshot_for_binding(binding))
            .unwrap_or_default();
        apply_result_ir_lua_load_numbers(&mut runtime_state, ir);
        apply_shared_result_options(&mut runtime_state, self.renderer.select_skin_document());
        runtime_state.lr2_continue_assets = self.skin.skin_pipeline.lr2_assets.inherited.clone();
        runtime_state
    }

    pub(super) fn refresh_result_skin_load_numbers(&mut self) {
        let Some((slot, path, ..)) = self.skin.last_result_skin_signature.as_deref() else {
            return;
        };
        let slot = *slot;
        let Ok(resolved) = self.boot.app_paths.resolve_path_ref(path) else { return };
        if !crate::skin_loader::is_lua_skin_path(&resolved) {
            return;
        }
        let current = self.result_lua_runtime_state(
            slot,
            !self.play.play_table_text_primary.is_empty(),
            result_ir_skin_name(&self.boot.profile_config.ir),
        );
        let Some(signature) = self.skin.last_result_skin_signature.as_mut() else {
            return;
        };
        if self.skin.skin_pipeline.result_load_numbers_need_refresh(&mut signature.4, current) {
            self.spawn_result_skin_decode(slot, true);
        }
    }

    pub(super) fn result_double_option_for_slot(&self, slot: ResultSkinSlot) -> DoubleOption {
        match slot {
            ResultSkinSlot::Normal => self
                .result
                .finished_play
                .as_ref()
                .map(|finished| finished.applied_arrange.double_option)
                .unwrap_or(DoubleOption::Off),
            ResultSkinSlot::Course => DoubleOption::Off,
        }
    }

    pub(super) fn current_result_score_save_enabled(&self) -> bool {
        self.result_score_save_enabled_for_slot(self.current_result_skin_slot())
    }

    pub(super) fn current_result_autoplay(&self) -> bool {
        self.result.finished_play.as_ref().is_some_and(|finished| finished.result.autoplay)
    }

    pub(super) fn result_score_save_enabled_for_slot(&self, slot: ResultSkinSlot) -> bool {
        match slot {
            ResultSkinSlot::Course => self
                .result
                .finished_course
                .as_ref()
                .is_some_and(|course| course.course_score_id.is_some()),
            ResultSkinSlot::Normal => self.result.finished_play.as_ref().is_some_and(|finished| {
                finished.comparison().is_none() && finished.stored.score_history_id > 0
            }),
        }
    }

    pub(super) fn set_empty_result_skin_context(&mut self) {
        let context = self
            .skin
            .default_skin_manifest
            .clone()
            .map(SkinContext::from_manifest)
            .unwrap_or_default();
        self.renderer.set_result_skin_context(context);
        self.skin.skin_video_sources.remove(&SkinKind::Result);
    }

    pub(super) fn is_kind_pending_decode(&self, kind: SkinKind) -> bool {
        self.skin.skin_pipeline.is_pending(kind)
    }

    pub(super) fn has_pending_skin_reload(&self) -> bool {
        self.skin.skin_pipeline.has_pending()
    }

    /// upload worker から届いた `UploadedSkin` を Renderer へ取り込む。
    /// stale generation は破棄。GPU アップロードは worker で完了済みなので、
    /// ここではハンドル挿入・フォント登録・SkinContext 構築のみ (軽量)。
    pub(super) fn apply_uploaded_skin(&mut self, pending: PendingUploadResult) -> bool {
        // Without a device the upload failed or went to the lost one; neither
        // says anything about the skin. The recreated renderer loads again.
        if self.renderer_recovery.pending() {
            tracing::debug!(
                path = %pending.path.display(),
                kind = ?pending.kind,
                "discarding a skin upload made while the renderer is being recreated"
            );
            return false;
        }
        if self.entry_mixer_is_stale(&pending) {
            self.retry_skin_for_mixer(pending.kind);
            return false;
        }
        if self.skin.skin_pipeline.uploaded_screen_size_is_stale(&pending) {
            self.retry_skin_for_screen_size(pending.kind);
            return false;
        }
        let pending = if let Some(change) = self.jobs.profile_change.as_mut() {
            let Some(pending) = change.stage_uploaded_skin(pending) else {
                return false;
            };
            pending
        } else {
            pending
        };
        let PendingUploadResult {
            generation,
            path,
            kind,
            queued_at,
            decode_started_at,
            decode_finished_at,
            upload_started_at,
            upload_finished_at,
            uploaded,
        } = pending;
        let apply_started_at = Instant::now();
        let current_generation = self.skin.skin_pipeline.generation(kind);
        if !self.skin.skin_pipeline.finish_upload(kind, generation) {
            tracing::debug!(
                path = %path.display(),
                kind = ?kind,
                generation,
                current = current_generation,
                total_us = instant_elapsed_us_u64(queued_at),
                decode_us = instant_duration_us_u64(decode_started_at, decode_finished_at),
                upload_us = instant_duration_us_u64(upload_started_at, upload_finished_at),
                "discarding stale uploaded skin"
            );
            return false;
        }
        self.skin
            .skin_pipeline
            .record_load_result(&path, uploaded.as_ref().err().map(|error| format!("{error:#}")));
        let uploaded = match uploaded {
            Ok(uploaded) => uploaded,
            Err(error) => {
                tracing::warn!(
                    path = %path.display(),
                    kind = ?kind,
                    total_us = instant_elapsed_us_u64(queued_at),
                    decode_us = instant_duration_us_u64(decode_started_at, decode_finished_at),
                    upload_us = instant_duration_us_u64(upload_started_at, upload_finished_at),
                    error = %format_error_chain(&error),
                    "failed to decode/upload beatoraja skin in background"
                );
                if kind == SkinKind::Select {
                    // The skin shown stays; a later install must restart the scene.
                    self.take_lr2_skin_settings_reload();
                }
                return false;
            }
        };
        let Some(manifest) = self.skin.default_skin_manifest.clone() else {
            self.skin
                .skin_pipeline
                .record_load_result(&path, Some("default skin manifest is unavailable".into()));
            tracing::warn!(
                path = %path.display(),
                kind = ?kind,
                "skipping uploaded skin because default skin manifest is unavailable"
            );
            return false;
        };
        let UploadedSkin {
            load_dependencies,
            kind,
            mut document,
            detail_menu_warning,
            lua_runtime,
            fonts,
            prepared,
            audio_assets,
            decode_stats,
            upload_stats,
        } = uploaded;
        if kind == SkinKind::Play
            && let Some((key_mode, session_mode, ..)) = &self.skin.last_play_skin_signature
        {
            let selection = play_skin_selection_for_session(
                &self.boot.profile_config.skin,
                *key_mode,
                *session_mode,
            );
            let values = qwilight_offset_values_from_config(selection.offsets, &document);
            document.apply_qwilight_offsets(&values);
        }
        let shared = self
            .renderer
            .select_skin_document()
            .map_or(&[][..], |select| select.sharedop.as_slice());
        let shared_changed = kind == SkinKind::Select && shared != document.sharedop;
        if kind == SkinKind::Result {
            document.internal_enabled_options.extend(shared.iter().copied().filter(|&op| op > 0));
        }
        let result_refresh = kind == SkinKind::Result
            && self.skin.skin_pipeline.result_refresh_generation == Some(generation);
        if matches!(kind, SkinKind::Play | SkinKind::Result) {
            let assets = lr2_resolved_assets(&document, &prepared, &fonts);
            if kind == SkinKind::Play {
                self.skin.skin_pipeline.lr2_assets.play = assets.into();
                self.skin.skin_pipeline.lr2_assets.play_skin = Some((path.clone(), document.lr2));
            } else {
                self.skin.skin_pipeline.lr2_assets.result = assets.into();
            }
        }
        self.skin.skin_pipeline.record_screen_dependencies(kind, load_dependencies.clone());
        if kind == SkinKind::Result {
            self.skin
                .skin_pipeline
                .install_result_load_dependencies(load_dependencies, result_refresh);
        }
        if kind == SkinKind::Result && !result_refresh {
            self.skin.skin_pipeline.result_source_selections = document
                .source
                .iter()
                .filter_map(|source| {
                    let prepared = prepared.iter().find(|item| item.source_id == source.id)?;
                    Some((source.path.clone(), prepared.path.to_string_lossy().into_owned()))
                })
                .collect();
        }
        if kind == SkinKind::Result && !result_refresh {
            self.result.result_skin_audio = self.audio.system_audio.as_ref().map(|audio| {
                crate::skin_audio::SkinAudioRuntime::install(
                    audio.engine(),
                    &document,
                    audio_assets,
                )
            });
        } else if kind != SkinKind::Result {
            self.audio
                .skin_lua_audio
                .reset(super::skin_lua_effects::skin_runtime_scene_for_kind(kind));
        }
        let font_count = fonts.len();
        let font_install_start = Instant::now();
        let mut font_install_count = 0usize;
        let mut font_install_skip_count = 0usize;
        let mut font_install_failed_count = 0usize;
        // フォント登録。reload 間で同一 font key の場合は text atlas reset ごと避ける。
        for font in fonts {
            let stored_id = font.stored_id.clone();
            let cache_key = font.cache_key.clone();
            if let Some(cache_key) = cache_key.as_ref()
                && self.skin.skin_pipeline.installed_font_cache.get(&stored_id) == Some(cache_key)
            {
                // フォント本体が同じでも fallback 指定は変わりうる。
                self.renderer.set_font_fallbacks(stored_id, font.fallbacks);
                font_install_skip_count += 1;
                continue;
            }
            if install_decoded_font(&mut self.renderer, font) {
                font_install_count += 1;
                if let Some(cache_key) = cache_key {
                    self.skin.skin_pipeline.installed_font_cache.insert(stored_id, cache_key);
                } else {
                    self.skin.skin_pipeline.installed_font_cache.remove(&stored_id);
                }
            } else {
                font_install_failed_count += 1;
                self.skin.skin_pipeline.installed_font_cache.remove(&stored_id);
            }
        }
        let font_install_us = instant_elapsed_us_u64(font_install_start);
        // アップロード済みテクスチャを差し込み、SkinDocumentTexture を組む。
        let mut document_textures = Vec::with_capacity(prepared.len());
        let mut video_sources = Vec::new();
        let mut previous_videos = if result_refresh {
            self.skin.skin_video_sources.remove(&kind).unwrap_or_default()
        } else {
            Vec::new()
        };
        for source in prepared {
            let PreparedSource {
                poster,
                deferred,
                source_id,
                path,
                texture,
                prepared,
                size,
                is_video,
                cache_key,
                texture_lease: _texture_lease,
            } = source;
            if let Some(deferred) = deferred {
                self.renderer.upsert_deferred_image(TextureId(texture.0), deferred);
            }
            let options =
                is_video.then(|| crate::skin_loader::document_video_options(&document, &source_id));
            let reused_video = options.and_then(|options| {
                ActiveSkinVideoSource::take_matching(&mut previous_videos, &path, options)
            });
            let texture = reused_video.as_ref().map(|old| old.texture).unwrap_or(texture);
            // A texture of a replaced GPU device is never cached under its key.
            if reused_video.is_none()
                && let Some(prepared) = prepared
                && self.renderer.insert_prepared_texture(TextureId(texture.0), prepared)
                && let Some(cache_key) = cache_key
                && let Ok(mut cache) = self.skin.skin_pipeline.gpu_texture_cache.lock()
            {
                cache.insert(cache_key, texture, size);
            }
            if let Some(options) = options {
                let gating = skin_video_source_gating(&document, &source_id);
                if let Some(mut old) = reused_video {
                    old.active = gating.active;
                    old.gating_op_sets = gating.op_sets;
                    old.enabled_options = document.enabled_options();
                    old.result_ranktime_ms = document.ranktime;
                    video_sources.push(old);
                    document_textures.push(SkinDocumentTexture {
                        source_id,
                        texture,
                        source_size: size,
                    });
                    continue;
                }
                video_sources.push(ActiveSkinVideoSource {
                    texture,
                    path,
                    decoder: None,
                    last_pts: None,
                    loop_start_us: 0,
                    options,
                    poster,
                    active: gating.active,
                    gating_op_sets: gating.op_sets,
                    enabled_options: document.enabled_options(),
                    result_ranktime_ms: document.ranktime,
                    failed: false,
                });
            }
            document_textures.push(SkinDocumentTexture { source_id, texture, source_size: size });
        }
        if video_sources.is_empty() {
            self.skin.skin_video_sources.remove(&kind);
        } else {
            self.skin.skin_video_sources.insert(kind, video_sources);
        }
        let preserve_dynamic_timers =
            (kind == SkinKind::Play && self.play.active_play.is_some()) || result_refresh;
        let installed_sources = document_textures.len();
        if kind == SkinKind::Select {
            self.select.slider_drag = SkinSliderDrag::Idle;
        }
        set_decoded_skin_context(
            &mut self.renderer,
            kind,
            manifest,
            document,
            lua_runtime,
            document_textures,
            preserve_dynamic_timers,
        );
        if kind == SkinKind::Select {
            let owned = self.owned_key_filter_active();
            self.select.list_loader.set_owned_keys(owned, &self.boot);
            self.sync_detail_menu_order();
            if shared_changed && self.current_scene_kind() == AppSceneKind::Result {
                // A Select setting can finish loading while Result is already on screen.
                self.spawn_result_skin_decode(self.current_result_skin_slot(), true);
            }
            if let Some(reason) = detail_menu_warning {
                let mut args = FluentArgs::new();
                let message = if let Some((path, field)) = reason.split_once(": unknown field `")
                    && let Some(field) = field.strip_suffix('`')
                {
                    args.set("path", path);
                    args.set("field", field);
                    "toast-select-detail-menu-unknown-field"
                } else {
                    args.set("reason", reason.as_str());
                    "toast-select-detail-menu-fallback"
                };
                self.show_left_overlay_toast(
                    Localizer::new(self.boot.profile_config.ui.locale()).format(message, &args),
                );
            }
        }
        self.skin.pending_skin_render_probe =
            Some(PendingSkinRenderProbe { kind, generation, applied_at: Instant::now() });
        // Reclaim both cache metadata and GPU resources after replacing the scene.
        // Pending worker results hold leases, including cache hits without pixels.
        let active = self.renderer.active_skin_texture_ids();
        if let Ok(mut cache) = self.skin.skin_pipeline.gpu_texture_cache.lock() {
            for texture in cache.evict_unused(&active) {
                self.renderer.remove_image_texture(TextureId(texture.0));
            }
        }
        self.frame.request_immediate_frame();
        tracing::debug!(
            path = %path.display(),
            kind = ?kind,
            generation,
            total_us = instant_elapsed_us_u64(queued_at),
            decode_queue_us = instant_duration_us_u64(queued_at, decode_started_at),
            decode_thread_us = instant_duration_us_u64(decode_started_at, decode_finished_at),
            upload_queue_us = instant_duration_us_u64(decode_finished_at, upload_started_at),
            upload_thread_us = instant_duration_us_u64(upload_started_at, upload_finished_at),
            apply_queue_us = instant_duration_us_u64(upload_finished_at, apply_started_at),
            apply_us = instant_elapsed_us_u64(apply_started_at),
            document_us = decode_stats.document_us,
            document_cache_hits = decode_stats.document_cache_hits,
            document_cache_misses = decode_stats.document_cache_misses,
            document_cache_uncacheable = decode_stats.document_cache_uncacheable,
            document_cache_disabled = decode_stats.document_cache_disabled,
            font_count,
            font_decode_us = decode_stats.font_decode_us,
            font_payload_skipped = decode_stats.font_payload_skipped,
            font_cache_hits = decode_stats.font_cache_hits,
            font_cache_misses = decode_stats.font_cache_misses,
            font_cache_uncacheable = decode_stats.font_cache_uncacheable,
            font_cache_disabled = decode_stats.font_cache_disabled,
            font_install_us,
            font_installed = font_install_count,
            font_install_skipped = font_install_skip_count,
            font_install_failed = font_install_failed_count,
            source_task_count = decode_stats.source_task_count,
            source_decode_us = decode_stats.source_decode_us,
            decoded_sources = decode_stats.decoded_source_count,
            decoded_source_bytes = decode_stats.decoded_source_bytes,
            builtin_sources = decode_stats.builtin_source_count,
            image_sources = decode_stats.image_source_count,
            video_sources = decode_stats.video_source_count,
            source_cache_hits = decode_stats.source_cache_hits,
            source_cache_misses = decode_stats.source_cache_misses,
            source_cache_uncacheable = decode_stats.source_cache_uncacheable,
            source_cache_disabled = decode_stats.source_cache_disabled,
            video_source_cache_hits = decode_stats.video_source_cache_hits,
            video_source_cache_misses = decode_stats.video_source_cache_misses,
            video_source_cache_uncacheable = decode_stats.video_source_cache_uncacheable,
            video_source_cache_disabled = decode_stats.video_source_cache_disabled,
            source_texture_cache_hits = decode_stats.source_texture_cache_hits,
            source_texture_cache_hit_bytes = decode_stats.source_texture_cache_hit_bytes,
            video_source_texture_cache_hits = decode_stats.video_source_texture_cache_hits,
            video_source_texture_cache_hit_bytes =
                decode_stats.video_source_texture_cache_hit_bytes,
            uploaded_sources = upload_stats.uploaded_source_count,
            uploaded_source_bytes = upload_stats.uploaded_source_bytes,
            uploaded_video_sources = upload_stats.uploaded_video_source_count,
            uploaded_video_source_bytes = upload_stats.uploaded_video_source_bytes,
            texture_cache_hits = upload_stats.texture_cache_hits,
            texture_cache_misses = upload_stats.texture_cache_misses,
            texture_cache_uncacheable = upload_stats.texture_cache_uncacheable,
            texture_cache_disabled = upload_stats.texture_cache_disabled,
            video_texture_cache_hits = upload_stats.video_texture_cache_hits,
            video_texture_cache_misses = upload_stats.video_texture_cache_misses,
            video_texture_cache_uncacheable = upload_stats.video_texture_cache_uncacheable,
            video_texture_cache_disabled = upload_stats.video_texture_cache_disabled,
            installed_sources,
            "beatoraja skin reload timings"
        );
        if kind == SkinKind::Select
            && matches!(self.view_state(), AppViewState::Select)
            && !self.scene_skin_entry_waiting(SkinKind::Select)
            && !self.take_lr2_skin_settings_reload()
        {
            self.restart_select_scene_timers();
        }
        true
    }
}

fn should_defer_initial_skin_uploads(
    select_view: bool,
    first_frame_startup_completed: bool,
    select_elapsed_ms: i32,
    select_input_ms: i32,
) -> bool {
    select_view && (!first_frame_startup_completed || select_elapsed_ms < select_input_ms.max(0))
}

fn lr2_resolved_assets(
    document: &SkinDocument,
    sources: &[crate::skin_loader::PreparedSource],
    fonts: &[crate::skin_loader::DecodedFont],
) -> bmz_skin::Lr2ContinueAssets {
    if !document.lr2 {
        return Default::default();
    }
    bmz_skin::Lr2ContinueAssets {
        sources: document
            .source
            .iter()
            .filter_map(|source| {
                let resolved = sources.iter().find(|resolved| resolved.source_id == source.id)?;
                let mut source = source.clone();
                if !source.path.starts_with("bmz://") {
                    source.path = std::path::absolute(&resolved.path)
                        .unwrap_or_else(|_| resolved.path.clone())
                        .to_string_lossy()
                        .into_owned();
                }
                Some((source.id.clone(), source))
            })
            .collect(),
        fonts: document
            .font
            .iter()
            .filter_map(|font| {
                let suffix = format!(":{}", font.id);
                let resolved =
                    fonts.iter().find(|resolved| resolved.stored_id.ends_with(&suffix))?;
                let mut font = font.clone();
                font.path = std::path::absolute(&resolved.path)
                    .unwrap_or_else(|_| resolved.path.clone())
                    .to_string_lossy()
                    .into_owned();
                Some((font.id.clone(), font))
            })
            .collect(),
        system_fonts: document.lr2_system_fonts.clone(),
    }
}

fn apply_shared_result_options(
    state: &mut bmz_skin::LuaLoadRuntimeState,
    select: Option<&SkinDocument>,
) {
    if let Some(select) = select {
        for &op in &select.sharedop {
            if op > 0 {
                state.option_values.entry(op).or_insert(true);
            }
        }
    }
    // Explicit false also invalidates a previously true load dependency.
    state.option_values.entry(2340).or_insert(false);
}

#[cfg(test)]
mod deferred_upload_tests {
    use super::*;

    #[test]
    fn kaleid_shared_options_follow_the_installed_select_and_keep_runtime_flags() {
        let select: SkinDocument =
            serde_json::from_str(r#"{"type":5,"sharedop":[2340,2401,290,-45]}"#).unwrap();
        let mut state = bmz_skin::LuaLoadRuntimeState::default();
        state.option_values.insert(290, false);
        apply_shared_result_options(&mut state, Some(&select));
        assert!(state.option_values[&2340] && state.option_values[&2401]);
        assert!(!state.option_values[&290]);
        assert!(!state.option_values.contains_key(&-45));
        let mut off = bmz_skin::LuaLoadRuntimeState::default();
        apply_shared_result_options(&mut off, None);
        assert!(!off.option_values[&2340]);
    }

    #[test]
    fn lr2_continue_assets_capture_resolved_paths_instead_of_wildcards() {
        // Resolved paths are absolute; "C:/..." is only absolute on Windows, so build a
        // platform-absolute root (no file is created).
        let root = std::env::temp_dir().join("skins/play");
        let image = root.join("frame/selected.png");
        let font = root.join("font/selected.lr2font");
        let document: SkinDocument = serde_json::from_value(serde_json::json!({
            "lr2":true,
            "source":[{"id":"0","path":"frame/*.png","lr2ColorKey":[255,0,255]}],
            "font":[{"id":"lr2font-0","path":"font/*.lr2font","type":1}],
            "lr2SystemFonts":[{"size":24,"thickness":2,"type":1}]
        }))
        .unwrap();
        let sources = [crate::skin_loader::PreparedSource {
            poster: None,
            deferred: None,
            texture_lease: None,
            source_id: "0".into(),
            path: image.clone(),
            texture: bmz_render::skin::SkinTextureId(1),
            prepared: None,
            size: bmz_render::skin::SkinImageSize { width: 1.0, height: 1.0 },
            is_video: false,
            cache_key: None,
        }];
        let fonts = [crate::skin_loader::DecodedFont {
            stored_id: "Play:lr2font-0".into(),
            path: font.clone(),
            data: None,
            cache_key: None,
            fallbacks: Vec::new(),
        }];
        let inherited = lr2_resolved_assets(&document, &sources, &fonts);
        assert_eq!(Path::new(&inherited.sources["0"].path), image);
        assert_eq!(inherited.sources["0"].lr2_color_key, Some([255, 0, 255]));
        assert_eq!(Path::new(&inherited.fonts["lr2font-0"].path), font);
        assert_eq!(inherited.system_fonts, document.lr2_system_fonts);
        let mut json_document = document;
        json_document.lr2 = false;
        assert_eq!(lr2_resolved_assets(&json_document, &sources, &fonts), Default::default());
    }

    #[test]
    fn lr2_continue_paths_become_absolute_but_builtin_uris_stay_intact() {
        let mut document: SkinDocument = serde_json::from_value(serde_json::json!({
            "lr2":true,"source":[{"id":"0","path":"frame/*.png"}]
        }))
        .unwrap();
        let sources = [crate::skin_loader::PreparedSource {
            poster: None,
            deferred: None,
            texture_lease: None,
            source_id: "0".into(),
            path: "data/skins/play/frame/selected.png".into(),
            texture: bmz_render::skin::SkinTextureId(1),
            prepared: None,
            size: bmz_render::skin::SkinImageSize { width: 1.0, height: 1.0 },
            is_video: false,
            cache_key: None,
        }];
        let inherited = lr2_resolved_assets(&document, &sources, &[]);
        assert!(Path::new(&inherited.sources["0"].path).is_absolute());
        document.source[0].path = "bmz://lr2/empty".into();
        assert_eq!(
            lr2_resolved_assets(&document, &sources, &[]).sources["0"].path,
            "bmz://lr2/empty"
        );
    }

    #[test]
    fn initial_select_defers_background_skin_uploads_until_input_time() {
        assert!(should_defer_initial_skin_uploads(true, false, 0, 2_000));
        assert!(should_defer_initial_skin_uploads(true, true, 1_999, 2_000));
        assert!(!should_defer_initial_skin_uploads(true, true, 2_000, 2_000));
    }

    #[test]
    fn non_select_scene_does_not_defer_required_skin_uploads() {
        assert!(!should_defer_initial_skin_uploads(false, false, 0, 2_000));
    }
}
