use super::*;
use crate::screens::practice::PracticeCursorAction;
use crate::screens::select_model::SelectCourseRow;
use crate::ui::{
    EguiChartTools, EguiDeviceStatus, EguiLibraryActions, EguiLibraryInput, EguiOutput,
    EguiResultInput, EguiSelectInput, EguiSettingsInput, SkinConfigAction, SongRescan,
};
use bmz_core::key_mode::InputKeyMode;
use bmz_core::key_mode::SourceKeyMode;
use bmz_render::renderer::WgpuPresentMode;

mod render;

struct EguiProfileBefore {
    experimental_detail_options: bool,
    app_input: GlobalInputConfig,
    settings: ProfileSettingsSnapshot,
}

fn egui_scene_name(scene_kind: AppSceneKind) -> &'static str {
    match scene_kind {
        AppSceneKind::Select => "Select",
        AppSceneKind::Decide => "Decide",
        AppSceneKind::Play => "Play",
        AppSceneKind::Result => "Result",
    }
}

fn skin_settings_paths(
    skin: &SkinConfig,
    requested: Option<&str>,
) -> [(String, bool, BTreeMap<String, String>); 17] {
    // Only the requested path needs its slot options (Qwilight option visibility).
    let slot = |kind: SkinSlot, path: &String, options: &BTreeMap<String, String>| {
        let options =
            if requested == Some(path.as_str()) { options.clone() } else { BTreeMap::new() };
        (path.clone(), kind.is_play(), options)
    };
    [
        slot(SkinSlot::Select, &skin.select, &skin.select_options),
        slot(SkinSlot::Decide, &skin.decide, &skin.decide_options),
        slot(SkinSlot::Result, &skin.result, &skin.result_options),
        slot(SkinSlot::Play4, &skin.play4, &skin.play4_options),
        slot(SkinSlot::Play5, &skin.play5, &skin.play5_options),
        slot(SkinSlot::Play6, &skin.play6, &skin.play6_options),
        slot(SkinSlot::Play7, &skin.play7, &skin.play7_options),
        slot(SkinSlot::Play8, &skin.play8, &skin.play8_options),
        slot(SkinSlot::Play9, &skin.play9, &skin.play9_options),
        slot(SkinSlot::Play10, &skin.play10, &skin.play10_options),
        slot(SkinSlot::Play14, &skin.play14, &skin.play14_options),
        slot(SkinSlot::Play24, &skin.play24, &skin.play24_options),
        slot(SkinSlot::Play48, &skin.play48, &skin.play48_options),
        slot(SkinSlot::Battle5, &skin.battle5, &skin.battle5_options),
        slot(SkinSlot::Battle7, &skin.battle7, &skin.battle7_options),
        slot(SkinSlot::Battle24, &skin.battle24, &skin.battle24_options),
        slot(SkinSlot::CourseResult, &skin.course_result, &skin.course_result_options),
    ]
}

fn practice_panel_context(
    practice: Option<&mut PracticeSession>,
    media_ready: bool,
    input_enabled: bool,
    default_position: Option<(f32, f32)>,
) -> Option<PracticePanelContext<'_>> {
    let practice = practice.filter(|practice| practice.phase == PracticePhase::Config)?;
    Some(PracticePanelContext {
        property: &mut practice.property,
        rules: practice.rules,
        graph: &practice.last_graph,
        graph_start_time_ms: practice.graph_start_time_ms,
        is_double: practice.is_double,
        cursor: &mut practice.cursor,
        chart_title: &practice.chart_title,
        media_ready,
        input_enabled,
        max_end_time_ms: practice.max_end_time_ms,
        default_position,
    })
}

impl WinitApp {
    pub(super) fn discard_cli_play_on_select(&mut self) {
        if !self.viewer_mode && self.boot.profile_config.clear_cli_play().is_some() {
            self.sync_select_play_options_from_profile();
        }
    }
    pub(super) fn restart_select_scene_timers(&mut self) {
        // A restarted scene has nothing left for a pending customize reload to keep.
        self.take_lr2_skin_settings_reload();
        self.cancel_select_option_session();
        let now = Instant::now();
        self.select.select_scene_timer_armed = false;
        self.select.select_scene_started_at = now;
        self.restart_select_bar_timer_without_scroll(now);
        self.select.option_panel_started_at = now;
        self.select.option_panel_off_started_at = [None; 7];
    }

    pub(super) fn arm_select_scene_timers_after_render(
        &mut self,
        select_view: bool,
        render_status: Option<RenderSurfaceStatus>,
    ) {
        if !should_arm_select_scene_timers(
            select_view,
            self.select.select_scene_timer_armed,
            render_status,
        ) {
            return;
        }
        let now = Instant::now();
        self.select.select_scene_timer_armed = true;
        self.select.select_scene_started_at = now;
        self.restart_select_bar_timer_without_scroll(now);
        self.select.option_panel_started_at = now;
        self.select.option_panel_off_started_at = [None; 7];
    }

    pub(super) fn current_frame_limit(&self) -> u32 {
        self.current_frame_pacing_state().effective_frame_limit
    }

    fn current_frame_pacing_state(&self) -> FramePacingState {
        let configured_limit = if self.ui.focused {
            self.boot.app_config.video.target_fps
        } else {
            self.boot.app_config.video.frame_limit_in_background
        };
        let suspended = self.presentation_suspended();
        // Keep CPU/egui updates alive without raising a lower user limit,
        // including when a zero-size surface has suspended presentation.
        let frame_limit = if suspended {
            suspended_frame_limit(
                configured_limit,
                self.boot.app_config.video.frame_limit_in_background,
            )
        } else {
            configured_limit
        };
        let effective_mode = self.renderer.surface_presentation_status().and_then(|status| {
            match status.effective_mode {
                "Fifo" => Some(WgpuPresentMode::Fifo),
                "FifoRelaxed" => Some(WgpuPresentMode::FifoRelaxed),
                "Immediate" => Some(WgpuPresentMode::Immediate),
                "Mailbox" => Some(WgpuPresentMode::Mailbox),
                _ => None,
            }
        });
        let (effective_frame_limit, display_revision) =
            frame_runtime::display::resolve_display_frame_limit(
                frame_limit,
                self.ui.focused,
                suspended,
                effective_mode,
                || self.frame.display_timing.refresh_rate(self.window.as_deref()),
            );
        let window_mode = match &self.ui.applied_window_mode {
            WindowMode::Windowed => FrameWindowMode::Windowed,
            WindowMode::BorderlessFullscreen => FrameWindowMode::BorderlessFullscreen,
            WindowMode::ExclusiveFullscreen => FrameWindowMode::ExclusiveFullscreen,
        };
        FramePacingState {
            focused: self.ui.focused,
            effective_frame_limit,
            display_revision,
            present_mode: effective_mode
                .unwrap_or_else(|| config_present_mode(&self.boot.app_config.video)),
            window_mode,
        }
    }

    /// `RedrawRequested` が現在の deadline に到達していればフレームを開始する。
    ///
    /// 長い待機はwinitへ返す。Windowsのfocused Immediateだけは起床ジッターを
    /// 吸収するため期限直前の短い区間をrender threadで待つ。
    pub(super) fn begin_scheduled_frame(&mut self, event_loop: &ActiveEventLoop) -> bool {
        let pacing_state = self.current_frame_pacing_state();
        let now = Instant::now();
        match self.frame.begin_scheduled_frame(now, pacing_state) {
            FrameSchedule::Start => true,
            FrameSchedule::WaitUntil(deadline) => {
                match pacing_state.wait_plan(
                    now,
                    deadline,
                    cfg!(windows) && !self.presentation_suspended(),
                ) {
                    frame_runtime::FrameWait::SleepUntil(wake) => {
                        event_loop.set_control_flow(ControlFlow::WaitUntil(wake));
                        false
                    }
                    frame_runtime::FrameWait::FinishAt(deadline) => {
                        // At most min(600us, frame budget / 8), with no gameplay,
                        // input or GPU lock held. All longer waits stay in winit.
                        while Instant::now() < deadline {
                            std::hint::spin_loop();
                        }
                        matches!(
                            self.frame.begin_scheduled_frame(Instant::now(), pacing_state),
                            FrameSchedule::Start
                        )
                    }
                }
            }
        }
    }

    /// 次の frame deadline まで winit に待機させ、到達時に redraw を要求する。
    /// FPS が 0、設定変更直後、明示的な skip 時は即座に次フレームを要求する。
    pub(super) fn schedule_next_frame(&mut self, event_loop: &ActiveEventLoop) {
        let state = self.current_frame_pacing_state();
        let now = Instant::now();
        self.frame.sync_pacing_state(now, state);
        let fps = state.effective_frame_limit;
        let deadline = earlier_frame_deadline(
            self.frame.next_deadline(now, fps),
            self.presentation_retry_deadline(),
        );
        if let Some(deadline) = deadline.filter(|deadline| *deadline > now) {
            match state.wait_plan(now, deadline, cfg!(windows) && !self.presentation_suspended()) {
                frame_runtime::FrameWait::SleepUntil(wake) => {
                    event_loop.set_control_flow(ControlFlow::WaitUntil(wake));
                }
                frame_runtime::FrameWait::FinishAt(_) => {
                    event_loop.set_control_flow(ControlFlow::Wait);
                    self.request_redraw();
                }
            }
            return;
        }

        event_loop
            .set_control_flow(frame_idle_control_flow(fps, self.uses_wayland_frame_callbacks()));
        self.request_redraw();
    }

    /// egui の 1 フレームを構築し、renderer へ描画データを渡す。
    /// `render_current_scene` の前に呼ぶこと。
    pub(super) fn run_egui_frame(&mut self, song_scan_status: Option<&str>) {
        let keyboard_backend_status = self.keyboard_backend_status();
        let profile_change_available = self.profile_change_allowed();
        if let Some(egui) = self.ui.egui.as_mut() {
            egui.set_profile_change_available(profile_change_available);
            egui.set_profile_switch_locked(self.arena.session.is_some());
        }
        let Some(window) = self.window.clone() else {
            return;
        };
        let scene_kind = self.current_scene_kind();
        let can_delete_imports = self.can_delete_imports();
        if scene_kind == AppSceneKind::Select {
            if self.play.active_play.is_none() && self.play.pending_play_start.is_none() {
                if std::mem::take(&mut self.audio.pending_audio_apply) {
                    self.reopen_audio_output();
                }
                if std::mem::take(&mut self.jobs.pending_locale_refresh) {
                    self.reload_select_items();
                }
            }
            self.sync_selected_play_mode();
            if let Some(egui) = &self.ui.egui {
                egui.observe_play_mode(
                    &self.boot.profile_config.id,
                    self.selected_source_key_mode().map(SourceKeyMode::raw),
                    self.select.select_mode_filter.key_mode(),
                    self.select.list_loader.loading(),
                );
            }
        }
        let scene = egui_scene_name(scene_kind);
        let is_result = scene_kind == AppSceneKind::Result;
        let course_result_active = is_result && self.result.finished_course.is_some();
        let course_stage_result = is_result && self.is_course_intermediate_result();

        // Result IR is consumed by both the skin snapshot and the optional egui panel.
        // Keep its async state moving even while the hidden menu uses an idle egui frame.
        self.update_result_ir_for_frame(scene_kind, course_result_active);
        // Select IR is consumed by the select skin snapshot. Keep its debounce,
        // request, and completion handling moving while the hidden menu uses an idle frame.
        self.update_egui_select_ir(scene_kind);
        self.update_egui_course_editor_data(scene_kind);
        // A failed window setup or a direct launch into Play/Result may never reach Select.
        // Check before choosing an idle frame so the notice itself can request a full frame.
        #[cfg(target_os = "linux")]
        if self.jobs.updates.linux_notice_pending
            && self.smoke.first_present_logged
            && self.ui.egui.is_some()
            && self.select_maintenance_allowed()
        {
            self.jobs.updates.linux_notice_pending = false;
            self.show_linux_tar_update_notice();
        }
        if self.run_idle_egui_frame_if_available(&window, scene_kind, scene) {
            return;
        }
        let info = self.egui_debug_info(&window, scene);
        let skin_meta = self.egui_skin_meta();

        // コース graph は egui を Option から取り出した後、clone せず参照で渡す。
        let download_scope = self.bulk_download_scope();
        let arena = self.arena_ui_view();
        let course_result = self.result.finished_course.as_ref().filter(|_| is_result);
        let play_result = self.result.finished_play.as_ref().filter(|_| is_result);
        let course_preview = self.egui_course_preview(scene_kind);
        use crate::ui::chart_tools::VideoExportTarget;
        let chart_tool_target = match self.select.select_items.get(self.select.selected_index) {
            Some(SelectItem::Chart(row))
                if scene_kind == AppSceneKind::Select && row.chart.is_some() =>
            {
                Some(VideoExportTarget::Select(row))
            }
            _ if !course_stage_result && !course_result_active => {
                let ready =
                    is_result && self.result.result_exit.is_none() && self.result_input_ready();
                play_result.map(|play| VideoExportTarget::Result {
                    play,
                    chart_id: self.play.last_started_chart_id,
                    table: &self.play.play_table_text_secondary,
                    ready,
                })
            }
            _ => None,
        };
        let export_options = self.current_select_play_options();
        let export_source_mode = self.selected_source_key_mode();
        let export_play_mode = self.selected_play_config_key_mode();
        let export_profile = |profile: &ProfileConfig| {
            select_video_export_profile(
                profile,
                export_source_mode,
                export_play_mode,
                export_options,
            )
        };
        let course_editor = &self.course_editor_cache.data;
        let practice_media_ready = self.practice_media_ready();
        let practice_input_enabled = self.play.play_ending.is_none();
        let practice_default_position = self.renderer.play_skin_practice_position();
        let update_allowed = self.select_maintenance_allowed();
        let system_progress_visible = scene_kind != AppSceneKind::Play;
        let table_fetch_status = if system_progress_visible {
            let text = Localizer::new(self.boot.profile_config.ui.locale());
            self.jobs.table_fetch.status_text(text, update_allowed)
        } else {
            None
        };
        let practice = practice_panel_context(
            self.play.practice_session.as_mut(),
            practice_media_ready,
            practice_input_enabled,
            practice_default_position,
        );
        let update_dialog = self.jobs.updates.dialog().filter(|_| update_allowed);
        let obs_connection_status = self
            .integrations
            .obs_controller
            .as_ref()
            .map(crate::obs::ObsController::status)
            .unwrap_or_else(crate::obs::ObsConnectionStatus::disabled);
        let connected_gamepads =
            self.gamepad.as_ref().map(|gamepad| gamepad.connected_gamepads()).unwrap_or_default();
        let Some(mut egui) = self.ui.egui.take() else {
            return;
        };
        let profile_before = EguiProfileBefore {
            experimental_detail_options: self.boot.app_config.select.experimental_detail_options,
            app_input: self.boot.app_config.input.clone(),
            settings: ProfileSettingsSnapshot::capture(&self.boot.profile_config),
        };
        egui.sync_midi(&mut self.midi);
        let mut output = egui.run(
            &window,
            EguiRunContext {
                info: &info,
                log_buffer: &self.ui.log_buffer,
                settings: EguiSettingsInput {
                    app_config: &mut self.boot.app_config,
                    profile_config: &mut self.boot.profile_config,
                    app_paths: &self.boot.app_paths,
                    profile_root: &self.boot.profile_paths.root_dir,
                    skin_meta: &skin_meta,
                    skin_catalog: self.skin.skin_catalog.get(),
                },
                devices: EguiDeviceStatus {
                    obs_connection_status: &obs_connection_status,
                    connected_gamepads: &connected_gamepads,
                    active_keyboard_backend: keyboard_backend_status,
                    active_gamepad_backend: self
                        .gamepad
                        .as_ref()
                        .map(crate::input::capture::InputCapture::name),
                    audio_stream_info: self
                        .audio
                        .audio_runtime
                        .as_ref()
                        .map(AudioRuntime::stream_info),
                    audio_open_error: self.audio.audio_open_error.as_deref(),
                },
                library: EguiLibraryInput {
                    can_delete_imports,
                    downloads: &self.jobs.chart_downloads,
                    download_preview: &self.jobs.bulk_download,
                    download_scope,
                    difficulty_tables: &self.select.difficulty_tables,
                    song_scan_status: song_scan_status.filter(|_| system_progress_visible),
                    table_fetch_status: table_fetch_status.as_deref(),
                },
                select: EguiSelectInput {
                    random_trainer: &mut self.select.random_trainer,
                    course_preview: course_preview.as_ref(),
                    course_editor,
                    course_builder: self.select.course_builder.as_mut().map(|builder| {
                        SelectCourseBuilderData {
                            definition: &mut builder.definition,
                            chart_titles: &builder.chart_titles,
                            max_entries: crate::course::LOCAL_COURSE_MAX_ENTRIES,
                        }
                    }),
                    removal_review: self
                        .jobs
                        .song_scan
                        .review
                        .as_ref()
                        .and_then(|r| r.approved.as_ref())
                        .map(|files| files.len()),
                    delete_score_dialog: self.select.delete_score_dialog.as_mut(),
                },
                result: EguiResultInput {
                    course: course_result,
                    play: play_result,
                    started_at: self.result.result_scene_started_at,
                    course_stage: course_stage_result,
                    ir: self.result.result_ir.as_mut(),
                },
                practice,
                update_dialog,
                arena,
                chart_tools: EguiChartTools {
                    target: chart_tool_target,
                    profile: &export_profile,
                    video_export: &mut self.ui.video_export,
                },
            },
        );
        if self.finish_egui_profile_edits(&profile_before.settings, |profile, paths, flush| {
            egui.finish_ir_auth(profile, paths, flush)
        }) {
            // The auth commit already saved this frame's profile edits.
            output.settings.save_profile = false;
            egui.settings_save_finished(false, Ok(()));
        }
        self.ui.egui = Some(egui);
        self.sync_keyboard_boundary();
        // Commands carry IDs/data only; UI reads task references without cloning
        // the queue on every frame.
        self.apply_egui_output(&window, output, profile_before);
    }

    fn run_idle_egui_frame_if_available(
        &mut self,
        window: &Window,
        scene_kind: AppSceneKind,
        scene: &'static str,
    ) -> bool {
        if crate::cli::latency_validation_enabled()
            || (scene_kind != AppSceneKind::Play && self.ui.video_export.is_running())
        {
            return false;
        }
        let practice_overlay = self
            .play
            .practice_session
            .as_ref()
            .is_some_and(|practice| practice.phase == PracticePhase::Config);
        let scene_allows_idle = scene_kind != AppSceneKind::Play || self.play.play_ending.is_none();
        let select_course_builder = self.select.course_builder.is_some();
        let use_idle_frame = scene_allows_idle
            && self.ui.egui.as_ref().is_some_and(|egui| {
                !egui.needs_full_frame(
                    scene,
                    practice_overlay,
                    select_course_builder,
                    self.jobs.updates.has_dialog()
                        || self.select.delete_score_dialog.is_some()
                        || self.jobs.song_scan.review.is_some(),
                )
            });
        if !use_idle_frame {
            return false;
        }

        let Some(mut egui) = self.ui.egui.take() else {
            return true;
        };
        let frame =
            egui.run_idle_frame(window, self.boot.profile_config.ui.locale().font_coverage());
        self.ui.egui = Some(egui);
        self.renderer.set_egui_frame(frame);
        true
    }

    fn egui_debug_info(&self, window: &Window, scene: &'static str) -> DebugInfo {
        let size = window.inner_size();
        let presentation = self.renderer.surface_presentation_status();
        DebugInfo {
            scene,
            current_fps: self.frame.current_fps(),
            width: size.width,
            height: size.height,
            effective_present_mode: presentation.map(|status| status.effective_mode),
            maximum_frame_latency: presentation.map(|status| status.maximum_frame_latency),
        }
    }

    fn egui_skin_meta(&mut self) -> SkinConfigMeta {
        if self.ui.egui.as_ref().is_some_and(|egui| egui.take_skin_catalog_refresh()) {
            self.skin.skin_catalog =
                SkinCatalogState::ready(scan_skin_catalog(&self.boot.app_paths));
            self.clear_skin_header_caches();
        }
        if self.ui.egui.as_ref().is_some_and(|egui| egui.take_qwilight_lane_covers_changed()) {
            self.forget_qwilight_skin_defs();
        }
        let skin = &self.boot.profile_config.skin;
        let requested =
            self.ui.egui.as_ref().and_then(|egui| egui.skin_settings_path(skin)).map(str::to_owned);
        let paths = skin_settings_paths(skin, requested.as_deref());
        let [
            select,
            decide,
            result,
            play4,
            play5,
            play6,
            play7,
            play8,
            play9,
            play10,
            play14,
            play24,
            play48,
            battle5,
            battle7,
            battle24,
            course_result,
        ] = paths.map(|(path, play, options)| {
            if requested.as_deref() == Some(path.as_str()) {
                // Settings definitions belong to the selected path, independently of
                // the renderer's currently installed skin and background reloads.
                self.skin_defs_for_path(&path, play, &options)
            } else {
                SceneSkinDefs::default()
            }
        });
        let load_error = requested.filter(|path| !path.trim().is_empty()).and_then(|path| {
            let check = self.skin.skin_header_checks.entry(path.clone()).or_insert_with(|| {
                self.boot
                    .app_paths
                    .resolve_path_ref(&path)
                    .and_then(|resolved| {
                        let context = self
                            .boot
                            .app_paths
                            .skin_path_context(&self.boot.profile_config.skin, &resolved)?;
                        read_skin_header_document_with_context(&context)
                    })
                    .map(|_| ())
                    .map_err(|error| format!("{error:#}"))
            });
            let runtime_error = self
                .boot
                .app_paths
                .resolve_path_ref(&path)
                .ok()
                .and_then(|resolved| self.skin.skin_pipeline.load_error(&resolved));
            let definitions_loaded = check.is_ok();
            let error = runtime_error.or_else(|| check.as_ref().err().cloned())?;
            Some(SkinLoadErrorMeta { path, error, definitions_loaded })
        });
        SkinConfigMeta {
            load_error,
            select,
            decide,
            play4,
            play5,
            play6,
            play7,
            play8,
            play9,
            play10,
            play14,
            play24,
            play48,
            battle5,
            battle7,
            battle24,
            result,
            course_result,
        }
    }

    fn update_result_ir_for_frame(&mut self, scene_kind: AppSceneKind, course_result_active: bool) {
        if scene_kind == AppSceneKind::Result
            && self
                .result
                .result_ir
                .as_ref()
                .is_some_and(|state| state.is_course() != course_result_active)
        {
            self.result.result_ir = None;
        }
        if course_result_active {
            self.spawn_course_result_ir_if_needed();
        } else if scene_kind == AppSceneKind::Result {
            self.spawn_play_result_ir_if_needed();
        }

        if scene_kind == AppSceneKind::Result || self.play.play_ending.is_some() {
            self.poll_result_ir_into_select_cache();
            if scene_kind == AppSceneKind::Result {
                if let Some(config) =
                    self.renderer.result_skin_document().and_then(|doc| doc.result_panel)
                {
                    let panel = resolved_result_panel(
                        self.result.result_panel,
                        config,
                        self.result_ranking_available(),
                    );
                    if self.result.result_panel == 0 {
                        self.result.result_panel = panel;
                    } else if panel != self.result.result_panel {
                        self.record_result_panel_change(panel);
                    }
                }
                self.refresh_result_skin_load_numbers();
            }
        } else {
            self.result.result_ir = None;
        }
    }

    fn spawn_course_result_ir_if_needed(&mut self) {
        if self.result.result_ir.is_some() || self.result.finished_course_ir_attempted {
            return;
        }
        // 無効設定や未解決 identity でも、この Result 滞在中の判定は一度にする。
        self.result.finished_course_ir_attempted = true;
        let Some(course) = self.result.finished_course.as_ref() else {
            return;
        };
        let Some(target) = self.course_result_ir_target(course) else {
            return;
        };
        self.result.result_ir = crate::screens::result_ir::spawn_course_result_ir_task(
            self.boot.profile_paths.root_dir.clone(),
            self.boot.profile_paths.score_db.clone(),
            self.boot.profile_paths.network_db.clone(),
            self.boot.app_paths.logs_dir.clone(),
            &self.boot.profile_config.ir,
            target,
            self.course_kaleid_provenance(course),
        );
        if let Some(state) = self.result.result_ir.as_mut() {
            state.apply_local_submission_outcome(None, &course.ir_ineligible);
        }
    }

    fn spawn_play_result_ir_if_needed(&mut self) {
        if self.result.result_ir.as_ref().is_some_and(|state| state.awaiting_select_cache()) {
            self.update_cached_result_ir();
            return;
        }
        if self.result.result_ir.is_some() {
            return;
        }
        let Some(finished) = &self.result.finished_play else {
            return;
        };
        if finished.summary.folder_ir_disabled {
            return;
        }
        if finished.stored.score_history_id <= 0 {
            if super::result_support::cached_result_ir_applies(
                finished.result.autoplay,
                finished.replay_playback,
                self.viewer_mode || crate::cli::latency_validation_enabled(),
            ) {
                self.start_cached_result_ir();
            }
            return;
        }
        self.result.result_ir = crate::screens::result_ir::spawn_result_ir_task(
            &self.boot.profile_paths,
            self.boot.app_paths.logs_dir.clone(),
            &self.boot.profile_config.ir,
            finished.stored.score_history_id,
            crate::storage::common::hash_to_hex(&finished.result.chart_sha256),
            finished.summary.chart_md5.as_ref().map(|md5| crate::storage::common::hash_to_hex(md5)),
            finished.ranking_total_notes(),
            finished.ln_policy,
            finished.double_option,
            finished.rule_mode,
        );
        if let Some(state) = self.result.result_ir.as_mut() {
            state.apply_local_submission_outcome(
                finished.summary.ir_last_error.clone(),
                &finished.summary.ir_ineligible,
            );
        }
    }

    /// オートプレイ・リプレイ再生のリザルトで、選曲キャッシュのランキングを表示する。
    ///
    /// beatoraja と同じく送信はせず、選曲で取得したランキングを使い回す。キャッシュに
    /// 無い場合は1回だけ取得して選曲キャッシュへ入れる。コース中の単曲リザルトも同じ。
    /// 対象の判定は [`super::result_support::cached_result_ir_applies`]。
    fn start_cached_result_ir(&mut self) {
        let Some(finished) = &self.result.finished_play else {
            return;
        };
        let chart_sha256_hex = crate::storage::common::hash_to_hex(&finished.result.chart_sha256);
        let state = crate::screens::result_ir::cached_result_ir_state(
            self.boot.profile_paths.root_dir.clone(),
            &self.boot.profile_config.ir,
            chart_sha256_hex,
            finished.summary.chart_md5.as_ref().map(|md5| crate::storage::common::hash_to_hex(md5)),
            finished.ranking_total_notes(),
            finished.ln_policy,
            finished.double_option,
            finished.rule_mode,
            finished.kaleid.clone(),
        );
        let Some(mut state) = state else {
            return;
        };
        if let Some(lookup) = self.cached_result_ir_lookup() {
            state.apply_select_cache(lookup);
        }
        self.result.result_ir = Some(state);
    }

    fn update_cached_result_ir(&mut self) {
        let Some(lookup) = self.cached_result_ir_lookup() else {
            return;
        };
        if let Some(state) = &mut self.result.result_ir {
            state.apply_select_cache(lookup);
        }
    }

    fn cached_result_ir_lookup(
        &mut self,
    ) -> Option<crate::screens::select_ir::SelectIrResultLookup> {
        let finished = self.result.finished_play.as_ref()?;
        if finished.summary.folder_ir_disabled {
            return None;
        }
        let context = select_ir_cache_context(
            self.boot.profile_config.play.ln_mode_policy,
            finished.ln_policy,
            finished.double_option,
            finished.rule_mode,
        );
        let (ln_policy, double_option, rule_mode, sha256, md5) = (
            finished.ln_policy,
            finished.double_option,
            finished.rule_mode,
            finished.result.chart_sha256,
            finished.summary.chart_md5,
        );
        Some(self.select.select_ir.result_chart_ranking(
            &self.boot.profile_config.ir,
            &self.boot.profile_paths.root_dir,
            &context,
            ln_policy,
            double_option,
            rule_mode,
            sha256,
            md5,
            finished.ranking_total_notes(),
        ))
    }

    fn poll_result_ir_into_select_cache(&mut self) {
        let rankings = self.result.result_ir.as_mut().map(|state| state.poll()).unwrap_or_default();
        for ranking in rankings {
            self.select.select_ir.cache_loaded_result(&self.boot.profile_config.ir, ranking);
        }
    }

    fn egui_course_preview(&self, scene_kind: AppSceneKind) -> Option<SelectCourseRow> {
        if scene_kind != AppSceneKind::Select {
            return None;
        }
        match self.select.select_items.get(self.select.selected_index) {
            Some(SelectItem::Course(row)) => Some(row.clone()),
            _ => None,
        }
    }

    fn update_egui_course_editor_data(&mut self, scene_kind: AppSceneKind) {
        let query = self
            .ui
            .egui
            .as_ref()
            .filter(|egui| scene_kind == AppSceneKind::Select && egui.course_editor_visible())
            .map(|egui| egui.course_editor_search_query().trim().to_string());
        let visible = query.is_some();
        let query = query.unwrap_or_default();
        let (reload_courses, reload_charts) =
            self.course_editor_cache.reload_requirements(visible, &query);

        if reload_courses {
            let courses = self.boot.library_db.list_courses().unwrap_or_else(|error| {
                tracing::error!(%error, "failed to load courses for editor");
                Vec::new()
            });
            let titles = self.boot.library_db.course_chart_titles().unwrap_or_else(|error| {
                tracing::error!(%error, "failed to load course chart titles for editor");
                ChartTitles::new()
            });
            self.course_editor_cache.set_courses(courses, titles);
            if let Some(egui) = &mut self.ui.egui {
                egui.refresh_course_editor_selection(&self.course_editor_cache.data);
            }
        }

        if reload_charts {
            let charts = if query.is_empty() {
                self.boot.library_db.list_charts(COURSE_EDITOR_CHART_LIMIT as u32, 0)
            } else {
                self.boot.library_db.search_charts_limited(&query, COURSE_EDITOR_CHART_LIMIT as u32)
            }
            .unwrap_or_else(|error| {
                tracing::error!(%error, query, "failed to search charts for course editor");
                Vec::new()
            })
            .into_iter()
            .filter(|chart| !chart.mode.contains("24") && !chart.mode.contains("48"))
            .map(|chart| CourseEditorChart {
                chart_id: chart.chart_id,
                title: chart.title,
                subtitle: chart.subtitle,
                artist: chart.artist,
                play_level: chart.play_level,
                mode: chart.mode,
                md5: crate::storage::common::hash_to_hex(&chart.md5),
                sha256: crate::storage::common::hash_to_hex(&chart.sha256),
            })
            .collect();
            let draft = self.ui.egui.as_ref().map_or(&[][..], EguiLayer::course_editor_entries);
            self.course_editor_cache.set_charts(query, charts, draft);
        }
    }

    pub(super) fn update_local_rival(&mut self) {
        if let Some(error) = self
            .select
            .select_ir
            .update_local_rival(&self.boot.profile_config, &self.boot.app_paths)
        {
            tracing::warn!(%error, "failed to load local rival scores");
            self.show_left_overlay_toast(
                Localizer::new(self.boot.profile_config.ui.locale()).text(error.message_key()),
            );
        }
    }

    fn update_egui_select_ir(&mut self, scene_kind: AppSceneKind) {
        if scene_kind != AppSceneKind::Select || self.jobs.profile_change.is_some() {
            return;
        }
        self.update_local_rival();
        let rival_target = crate::screens::select_ir::SelectRivalFetchTarget::from_profile(
            &self.boot.profile_config,
        );
        self.select.select_ir.update_rival(rival_target, &self.boot.profile_paths.root_dir);
        let selected_course = self.selected_course_ir_target();
        let ir_config = self.boot.profile_config.ir.clone();
        if let Some(course) = selected_course {
            let context = format!(
                "course:{}:{}:{}:{}:{}:{}",
                course.course_hash,
                course.rian_course_hash_v1,
                course.double_option.ir_value(),
                course.gauge,
                course.ln_policy,
                course.rule_mode.as_str()
            );
            self.select.select_ir.update_course(
                &ir_config,
                &self.boot.profile_paths.root_dir,
                &context,
                Some(course),
            );
            return;
        }

        let filter = self.selected_chart_ir_filter();
        let context = select_ir_cache_context(
            self.boot.profile_config.play.ln_mode_policy,
            filter.ln_policy,
            filter.double_option,
            filter.rule_mode,
        );
        self.select.select_ir.update(
            &ir_config,
            &self.boot.profile_paths.root_dir,
            &context,
            filter.ln_policy,
            filter.double_option,
            filter.rule_mode,
            self.selected_chart_ir_sha256(),
            filter.md5,
            filter.total_notes,
        );
    }

    /// The cursor and play options can change between two egui frames.
    pub(super) fn selected_ranking_sha256(&self) -> Option<[u8; 32]> {
        let sha256 = self.selected_chart_ir_sha256()?;
        self.select
            .select_ir
            .matches_selection(
                &self.boot.profile_config.ir,
                sha256,
                self.selected_chart_ir_filter(),
            )
            .then_some(sha256)
    }

    fn selected_chart_ir_filter(&self) -> crate::ir::ranking::BmsIrChartFilter {
        let row = self.selected_chart_row();
        let chart = row.and_then(|row| row.chart.as_ref());
        let ln_profile = chart.map(|chart| chart.ln_profile).unwrap_or_default();
        let key_mode = chart.and_then(|chart| chart.source_key_mode());
        let configured_ln_policy = self.boot.profile_config.play.ln_mode_policy;
        let ln_policy = crate::ln_policy::score_ln_policy(configured_ln_policy, ln_profile);
        let bms_ir = crate::ir::provider_key::primary_provider_config(&self.boot.profile_config.ir)
            .is_some_and(crate::ir::bms_ir::is_bms_ir_config);
        let source = key_mode.unwrap_or(SourceKeyMode::K7);
        let (double_option, conversion) = if bms_ir {
            let auto_scratch = self.boot.profile_config.play.assist.auto_scratch
                || self.boot.profile_config.cli_auto_scratch();
            // Opening the opponent picker must keep the ranking it was opened from.
            let resolved = crate::play_key_modes::PlayKeyOptions::for_profile(
                self.select.session_mode,
                false,
                self.select.double_option.apply_auto_scratch_assist(auto_scratch),
                self.boot.profile_config.play.key_mode_conversion,
            )
            .resolve(source);
            (resolved.double_option(), resolved.conversion())
        } else {
            (self.select.double_option.normalize_for_key_mode(source), Default::default())
        };
        let double_option = double_option.score_bucket();
        crate::ir::ranking::BmsIrChartFilter {
            ln_policy,
            double_option,
            rule_mode: self.boot.profile_config.play.rule_mode,
            md5: row.and_then(|row| row.score_md5()),
            total_notes: chart.and_then(|chart| {
                crate::ir::ranking::library_total_notes(chart, ln_policy, double_option, conversion)
            }),
        }
    }

    /// Runs as soon as the BMZ menu has taken this frame's input. An IR login or logout that
    /// finishes now writes the profile to disk by itself, so the arena's FREQ limit comes first.
    pub(super) fn finish_egui_profile_edits(
        &mut self,
        before: &ProfileSettingsSnapshot,
        finish_ir_auth: impl FnOnce(&mut ProfileConfig, &crate::paths::ProfilePaths, &dyn Fn()) -> bool,
    ) -> bool {
        self.arena_limit_freq(before.freq_semitones());
        let saver = &self.jobs.config_saver;
        finish_ir_auth(&mut self.boot.profile_config, &self.boot.profile_paths, &|| saver.flush())
    }

    fn apply_egui_output(
        &mut self,
        window: &Window,
        output: EguiOutput,
        profile_before: EguiProfileBefore,
    ) {
        let EguiOutput { frame, settings, library, scene } = output;
        self.reconcile_rian_table_identity();
        if profile_before.experimental_detail_options
            != self.boot.app_config.select.experimental_detail_options
        {
            self.cancel_select_option_session();
            self.reload_skins(SkinReloadRequest { select: true, ..Default::default() });
        }
        self.arena_limit_freq(profile_before.settings.freq_semitones());
        self.apply_profile_settings_changes(&profile_before.settings, None);
        self.apply_egui_input_config(window, &profile_before.app_input);
        self.renderer.set_egui_frame(frame);
        if let Some(action) = settings.devices.key_config {
            self.apply_egui_key_config_action(action);
        }
        match scene.practice {
            PracticeCursorAction::Leave => {
                self.stop_play_like_escape("practice egui leave requested");
                return;
            }
            PracticeCursorAction::Start => self.start_practice_round(),
            PracticeCursorAction::None => self.refresh_practice_preview_snapshot(),
        }
        for action in scene.arena {
            self.apply_arena_ui_action(action);
        }
        if let Some(action) = scene.course_editor {
            self.apply_course_editor_action(action);
        }
        if let Some(action) = scene.course_builder {
            self.apply_select_course_builder_action(action);
        }
        self.apply_egui_video_config(window);

        if settings.save_app {
            let result = self.save_app_config_now();
            if let Some(egui) = self.ui.egui.as_mut() {
                egui.settings_save_finished(
                    true,
                    result.as_ref().map(|_| ()).map_err(|error| format!("{error:#}")),
                );
            }
            match result {
                Ok(()) => {
                    tracing::info!("app config saved from egui settings panel");
                    if let Err(error) = self.publish_song_scope() {
                        tracing::error!(%error, "failed to update library song scope");
                    }
                }
                Err(error) => tracing::error!(%error, "failed to save app config"),
            }
        }
        if settings.devices.sync_obs {
            self.sync_obs_controller();
        }
        if settings.check_for_update {
            self.spawn_update_check("manual update check", true);
        }
        if let Some(action) = settings.update_dialog {
            self.handle_update_dialog_action(action);
        }
        if let Some(action) = scene.removal_action {
            self.review_song_removals(action);
        }
        if scene.open_delete_score_dialog {
            self.open_delete_score_dialog_for_selected();
        }
        if let Some(action) = scene.delete_score_dialog {
            self.handle_delete_score_dialog_action(action);
        }
        if settings.devices.reopen_audio {
            self.reopen_audio_output();
        }
        self.apply_egui_library_actions(library);
        if settings.save_profile {
            let result = self.save_profile_config_now();
            if let Some(egui) = self.ui.egui.as_mut() {
                egui.settings_save_finished(
                    false,
                    result.as_ref().map(|_| ()).map_err(|error| format!("{error:#}")),
                );
            }
            match result {
                Ok(()) => tracing::info!("profile config saved from egui skin panel"),
                Err(error) => tracing::error!(%error, "failed to save profile config"),
            }
        }
        match settings.skin {
            SkinConfigAction::None => {}
            SkinConfigAction::Reset => self.reset_skin_config_from_disk(),
            SkinConfigAction::Apply(request) => {
                if request.offsets {
                    self.apply_profile_skin_offsets_to_active_play();
                }
                if request.any_reload() {
                    self.reload_skins(request);
                }
            }
        }
        // Apply all edits against the profile that produced this frame before switching.
        if let Some(action) = settings.profile_change {
            self.request_profile_change(action);
        }
    }

    fn apply_egui_library_actions(&mut self, library: EguiLibraryActions) {
        if !library.table_fetch_urls.is_empty() {
            self.spawn_table_fetches(library.table_fetch_urls, "egui table fetch".to_string());
        }
        for command in library.downloads {
            self.apply_download_command(command);
        }
        if library.refresh_select {
            self.reload_select_items();
        }
        for request in library.song_scans {
            self.spawn_song_scan_request(request);
        }
        if let Some(mode) = library.rescan {
            self.load_songs_and_reload(mode == SongRescan::All);
        }
        if let Some(request) = library.imports.delete {
            self.start_import_deletion(request);
        }
        if let Some(request) = library.imports.score {
            self.import_external_scores(request);
        }
        if let Some(request) = library.imports.replay {
            self.spawn_beatoraja_replay_import(request);
        }
        if library.imports.cancel_replay {
            self.cancel_beatoraja_replay_import();
        }
    }

    pub(super) fn apply_egui_video_config(&mut self, window: &Window) {
        if let Err(error) =
            self.renderer.set_present_mode(config_present_mode(&self.boot.app_config.video))
        {
            tracing::error!(
                error = %format_error_chain(&error),
                "failed to reconfigure renderer present mode"
            );
        }
        if let Err(error) = self
            .renderer
            .set_frame_latency_mode(config_frame_latency_mode(&self.boot.app_config.video))
        {
            tracing::error!(
                error = %format_error_chain(&error),
                "failed to reconfigure renderer frame latency"
            );
        }
        self.renderer.set_internal_resolution_mode(config_internal_resolution_mode(
            &self.boot.app_config.video,
        ));
        let configured_mode = self.boot.app_config.video.mode.clone();
        if self.ui.exclusive_fullscreen_fallback_active
            && configured_mode != WindowMode::ExclusiveFullscreen
        {
            self.ui.exclusive_fullscreen_fallback_active = false;
        }
        let desired_mode = if self.ui.exclusive_fullscreen_fallback_active {
            WindowMode::BorderlessFullscreen
        } else {
            configured_mode.clone()
        };
        let monitor_changed =
            self.boot.app_config.video.monitor_name != self.ui.applied_monitor_name;
        if desired_mode == self.ui.applied_window_mode && !monitor_changed {
            return;
        }
        self.ui.applied_monitor_name = self.boot.app_config.video.monitor_name.clone();
        // ウィンドウモードではモニター設定を使わないため、モニターだけの変更では動かさない。
        if desired_mode == self.ui.applied_window_mode && desired_mode == WindowMode::Windowed {
            return;
        }
        let selection = resolve_monitor(
            &self.boot.app_config.video.monitor_name,
            window.available_monitors(),
            window.primary_monitor(),
        );
        selection.log("video config changed");
        let mut effective_video = self.boot.app_config.video.clone();
        effective_video.mode = desired_mode.clone();
        self.frame.display_timing.invalidate();
        window.set_fullscreen(fullscreen_from_config(&effective_video, selection.handle()));
        tracing::info!(
            requested_window_mode = ?configured_mode,
            effective_window_mode = ?desired_mode,
            monitor_changed,
            "window mode updated"
        );
        self.ui.applied_window_mode = desired_mode;
    }

    /// リザルト遷移後も鳴らし続けている音声出力を監視し、スケジュール済みの
    /// BGM/キー音がすべて鳴り切ったら出力を解放する。
    pub(super) fn advance_draining_audio(&mut self) {
        let Some(audio) = &self.audio.draining_audio else {
            return;
        };
        if audio.engine.is_idle() {
            tracing::info!("play audio drained after result; releasing output");
            self.audio.draining_audio = None;
        }
    }

    pub(super) fn show_left_overlay_toast(&mut self, message: impl Into<String>) {
        self.show_left_overlay_toast_for(message, LEFT_OVERLAY_TOAST_DURATION);
    }

    pub(super) fn show_left_overlay_toast_for(
        &mut self,
        message: impl Into<String>,
        duration: std::time::Duration,
    ) {
        self.set_left_overlay_toast(message.into(), duration, false);
    }

    pub(super) fn show_play_toast(&mut self, message: impl Into<String>) {
        self.set_left_overlay_toast(message.into(), LEFT_OVERLAY_TOAST_DURATION, true);
    }

    fn set_left_overlay_toast(
        &mut self,
        message: String,
        duration: Duration,
        visible_during_play: bool,
    ) {
        self.smoke.left_overlay_toast = Some(LeftOverlayToast {
            message,
            shown_at: Instant::now(),
            duration,
            visible_during_play,
        });
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }

    pub(super) fn flush_pending_screenshots(&mut self, reason: &'static str) {
        if let Err(error) = self.renderer.flush_pending_screenshots() {
            tracing::warn!(%error, reason, "failed to flush pending screenshots");
        }
    }

    pub(super) fn handle_smoke_exit_after_redraw(&mut self, event_loop: &ActiveEventLoop) {
        if self.scene_skin_entry_loading() {
            return;
        }
        if self.smoke.smoke_exit_on_result && self.result.finished_play.is_some() {
            self.smoke.smoke_exit_on_result = false;
            tracing::info!("smoke result reached; leaving event loop");
            self.save_configs_for_exit(None, "game exit");
            self.flush_pending_screenshots("smoke result exit");
            event_loop.exit();
            return;
        }

        if !self.frame.last_frame_rendered {
            return;
        }

        if let Some(exit_after_result_frames) = self.smoke.smoke_exit_after_result_frames
            && self.result.finished_play.is_some()
        {
            self.smoke.rendered_result_frames = self.smoke.rendered_result_frames.saturating_add(1);
            if self.smoke.rendered_result_frames >= exit_after_result_frames {
                self.smoke.smoke_exit_after_result_frames = None;
                tracing::info!(
                    frames = self.smoke.rendered_result_frames,
                    "smoke result frame count reached; leaving event loop"
                );
                self.save_configs_for_exit(None, "game exit");
                self.flush_pending_screenshots("smoke result frame exit");
                event_loop.exit();
                return;
            }
        }

        if let Some(exit_after_play_frames) = self.smoke.smoke_exit_after_play_frames
            && self.current_scene_kind() == AppSceneKind::Play
        {
            let (frames, should_exit) =
                count_smoke_play_frame(self.smoke.rendered_play_frames, exit_after_play_frames);
            self.smoke.rendered_play_frames = frames;
            if should_exit {
                self.smoke.smoke_exit_after_play_frames = None;
                tracing::info!(
                    frames = self.smoke.rendered_play_frames,
                    "smoke play frame count reached; leaving event loop"
                );
                self.save_configs_for_exit(self.active_hispeed(), "smoke play frame exit");
                self.flush_pending_screenshots("smoke play frame exit");
                event_loop.exit();
                return;
            }
        }

        let Some(exit_after_frames) = self.smoke.smoke_exit_after_frames else {
            return;
        };

        self.smoke.rendered_frames = self.smoke.rendered_frames.saturating_add(1);
        if self.smoke.rendered_frames >= exit_after_frames {
            self.smoke.smoke_exit_after_frames = None;
            tracing::info!(
                frames = self.smoke.rendered_frames,
                "smoke exit frame count reached; leaving event loop"
            );
            self.save_configs_for_exit(self.active_hispeed(), "game exit");
            self.flush_pending_screenshots("smoke frame exit");
            event_loop.exit();
        }
    }

    pub(super) fn active_hispeed(&self) -> Option<f32> {
        self.play.active_play.as_ref().map(|active| active.running.session.display_hispeed).or_else(
            || self.play.pending_play_start.as_ref().map(|pending| pending.lane.display_hispeed()),
        )
    }

    pub(super) fn start_scene_timers_before_snapshot(
        &mut self,
        select_view: bool,
        result_view: bool,
    ) {
        match self.integrations.last_scene_kind {
            Some(AppSceneKind::Select) if select_view => {}
            _ if select_view => self.restart_select_scene_timers(),
            Some(AppSceneKind::Result) if result_view => {}
            _ if result_view => {
                self.result.result_scene_started_at = Instant::now();
            }
            _ => {}
        }
    }

    pub(super) fn active_lane_state(&self) -> Option<ActiveLaneState> {
        self.play
            .active_play
            .as_ref()
            .map(|active| active_lane_state_for_observation(&active.running.session))
            .or_else(|| {
                self.play.pending_play_start.as_ref().map(|pending| ActiveLaneState {
                    lane_cover: pending.lane.lane_cover,
                    lift: pending.lane.lift,
                    hidden_cover: pending.lane.hidden_cover,
                    sudden_enabled: pending.lane.sudden_enabled,
                    lift_enabled: pending.lane.lift_enabled,
                    hidden_enabled: pending.lane.hidden_enabled,
                    hispeed_mode: pending.lane.hispeed_mode,
                    base_hispeed_mode: pending.lane.base_hispeed_mode,
                    floating_policy: pending.lane.floating_policy,
                    normal_hispeed_level: pending.lane.normal_hispeed_level,
                    target_green_number: pending.lane.target_green_number,
                })
            })
    }

    pub(super) fn commit_pending_play_lane_state_to_profile(&mut self) {
        let Some(pending) = &self.play.pending_play_start else {
            return;
        };
        if pending.options.speed_constraint == bmz_core::course::CourseSpeedConstraint::NoSpeed {
            return;
        }
        if pending.lane_actions.is_empty() {
            return;
        }
        self.boot.profile_config.activate_input_mode(pending.key_modes.input());
        apply_lane_state_to_profile(
            &mut self.boot.profile_config,
            Some(pending.lane.display_hispeed()),
            Some(ActiveLaneState {
                lane_cover: pending.lane.lane_cover,
                lift: pending.lane.lift,
                hidden_cover: pending.lane.hidden_cover,
                sudden_enabled: pending.lane.sudden_enabled,
                lift_enabled: pending.lane.lift_enabled,
                hidden_enabled: pending.lane.hidden_enabled,
                hispeed_mode: pending.lane.hispeed_mode,
                base_hispeed_mode: pending.lane.base_hispeed_mode,
                floating_policy: pending.lane.floating_policy,
                normal_hispeed_level: pending.lane.normal_hispeed_level,
                target_green_number: pending.lane.target_green_number,
            }),
        );
        self.boot.profile_config.updated_at = now_unix_seconds();
    }

    pub(super) fn commit_active_play_lane_state_to_profile(&mut self) -> bool {
        if active_course_speed_locked(self.play.active_course.as_ref()) {
            return true;
        }
        let Some(active_play) = &self.play.active_play else {
            return false;
        };
        let session = &active_play.running.session;
        self.boot.profile_config.activate_input_mode(session.key_modes().input());
        apply_lane_state_to_profile(
            &mut self.boot.profile_config,
            Some(session.hispeed),
            Some(active_lane_state_for_observation(session)),
        );
        self.boot.profile_config.updated_at = now_unix_seconds();
        true
    }

    pub(super) fn save_current_play_options(&mut self, hispeed: Option<f32>, reason: &'static str) {
        let key_mode = self
            .play
            .active_play
            .as_ref()
            .map(|active| active.running.session.key_modes().input())
            .or_else(|| {
                self.play.pending_play_start.as_ref().map(|pending| pending.key_modes.input())
            })
            .or_else(|| {
                if self.select.select_option_panel == 2 && self.detail_options_enabled() {
                    Some(self.detail_options_mode())
                } else {
                    self.selected_play_config_key_mode()
                }
            })
            .unwrap_or(InputKeyMode::K7);
        self.save_play_options_for_mode(key_mode, hispeed, reason);
    }

    pub(super) fn save_play_options_for_mode(
        &mut self,
        key_mode: InputKeyMode,
        hispeed: Option<f32>,
        reason: &'static str,
    ) {
        self.boot.profile_config.activate_input_mode(key_mode);
        let (hispeed, lane_state) = lane_state_for_profile_save(
            active_course_speed_locked(self.play.active_course.as_ref()),
            hispeed,
            self.active_lane_state(),
        );
        let options = self.current_select_play_options();
        self.sync_profile_visual_offset_from_active_play();
        apply_current_play_options_to_profile(
            &mut self.boot.profile_config,
            hispeed,
            lane_state,
            options,
            now_unix_seconds(),
        );
        self.boot.profile_config.sync_active_play_mode();
        self.queue_profile_config_save(reason);
    }

    pub(super) fn save_configs_for_exit(&mut self, hispeed: Option<f32>, reason: &'static str) {
        if self.integrations.exit_configs_saved {
            return;
        }
        let restored_select = self.restore_select_viewer_state();
        self.save_configs_after_play(if restored_select { None } else { hispeed }, reason);
        self.jobs.config_saver.flush();
        self.integrations.exit_configs_saved = true;
    }

    /// Queued: play end and quick retry must not wait for TOML serialization.
    pub(super) fn save_configs_after_play(&mut self, hispeed: Option<f32>, reason: &'static str) {
        if self.viewer_mode && !self.viewer_resident {
            return;
        }
        self.save_current_play_options(hispeed, reason);
        self.queue_app_config_save(reason);
    }
}

fn should_arm_select_scene_timers(
    select_view: bool,
    timer_armed: bool,
    render_status: Option<RenderSurfaceStatus>,
) -> bool {
    select_view && !timer_armed && render_status == Some(RenderSurfaceStatus::Rendered)
}

fn suspended_frame_limit(frame_limit: u32, background_limit: u32) -> u32 {
    // Zero means unlimited. Still wake for CPU updates without busy polling.
    [frame_limit, background_limit].into_iter().filter(|&limit| limit != 0).fold(30, u32::min)
}

fn earlier_frame_deadline(frame: Option<Instant>, retry: Option<Instant>) -> Option<Instant> {
    // None means the CPU frame is already due; do not delay it until a retry.
    frame.map(|deadline| retry.map_or(deadline, |retry| deadline.min(retry)))
}

fn frame_idle_control_flow(fps: u32, wayland_frame_callbacks: bool) -> ControlFlow {
    if fps == 0 && !wayland_frame_callbacks {
        ControlFlow::Poll
    } else {
        // A compositor callback wakes winit. Poll would spin at Unlimited FPS
        // while Wayland is withholding RedrawRequested until that callback.
        ControlFlow::Wait
    }
}

#[cfg(all(test, target_os = "windows"))]
#[test]
#[ignore = "creates a Winit event loop; run alone with --ignored"]
fn select_ir_inputs_recheck_options_before_the_next_frame() {
    use crate::config::profile_config::IrProviderConfig;
    use winit::platform::windows::EventLoopBuilderExtWindows;

    let event_loop =
        EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
    let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
    let mut boot = data.boot();
    boot.app_config.input.gamepad_enabled = false;
    let (maintenance_tx, _) = tokio::sync::watch::channel(false);
    let mut app = WinitApp::new(
        boot,
        AppOptions { viewer_play: true, ..Default::default() },
        Instant::now(),
        None,
        None,
        Arc::new(AtomicBool::new(false)),
        event_loop.create_proxy(),
        LogBuffer::default(),
        maintenance_tx,
        None,
    )
    .unwrap();
    app.viewer_mode = false;
    app.viewer_waiting = false;
    app.ui.focused = true;
    let mut provider = IrProviderConfig::bms_ir();
    provider.provider_key = provider.provider.clone();
    provider.enabled = true;
    provider.base_url = "https://select-input.test".into();
    provider.account_id = "123".into();
    app.boot.profile_config.ir.primary_provider = provider.provider_key.clone();
    app.boot.profile_config.ir.providers = vec![provider];
    app.select.select_items = vec![SelectItem::Chart(super::tests::select_chart_row(1))];
    app.select.selected_index = 0;
    app.select.double_option = DoubleOption::Off;

    // Only queue the first request. All following inputs precede the next frame.
    app.update_egui_select_ir(AppSceneKind::Select);
    assert_eq!(app.selected_ranking_sha256(), Some([1; 32]));
    app.select.double_option = DoubleOption::Battle;
    assert_eq!(app.selected_ranking_sha256(), None);
    app.select.double_option = DoubleOption::Off;
    app.boot.profile_config.play.key_mode_conversion = KeyModeConversionConfig::SevenToSix;
    assert_eq!(app.selected_ranking_sha256(), None);
    app.boot.profile_config.play.key_mode_conversion = KeyModeConversionConfig::Off;
    assert!(app.open_select_ir_battle());
    assert!(app.select.ir_battle.active);
    assert_eq!(app.selected_ranking_sha256(), Some([1; 32]));
    // Without an IR response the seven fixed choices still fill the whole slider.
    app.apply_select_scroll_slider(1.0);
    assert_eq!(app.select.ir_battle.cursor, 6);
    app.apply_select_scroll_slider(0.0);
    assert_eq!(app.select.ir_battle.cursor, 0);
}

#[cfg(test)]
mod skin_settings_tests {
    use super::*;
    use crate::app::skin_catalog::skin_defs_from_path;

    #[test]
    fn skin_settings_classify_common_and_play_slots() {
        let skin = SkinConfig {
            select: "select".into(),
            decide: "decide".into(),
            result: "result".into(),
            play4: "play4".into(),
            play5: "play5".into(),
            play6: "play6".into(),
            play7: "play7".into(),
            play8: "play8".into(),
            play9: "play9".into(),
            play10: "play10".into(),
            play14: "play14".into(),
            play24: "play24".into(),
            play48: "play48".into(),
            battle5: "battle5".into(),
            battle7: "battle7".into(),
            battle24: "battle24".into(),
            course_result: "course_result".into(),
            ..Default::default()
        };
        let paths = skin_settings_paths(&skin, None);
        assert_eq!(
            paths.each_ref().map(|(path, play, _)| (path.as_str(), *play)),
            [
                ("select", false),
                ("decide", false),
                ("result", false),
                ("play4", true),
                ("play5", true),
                ("play6", true),
                ("play7", true),
                ("play8", true),
                ("play9", true),
                ("play10", true),
                ("play14", true),
                ("play24", true),
                ("play48", true),
                ("battle5", true),
                ("battle7", true),
                ("battle24", true),
                ("course_result", false),
            ]
        );
    }

    #[test]
    fn course_result_settings_only_load_declared_offsets() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join("skins")).unwrap();
        let course = root.join("skins/course.json");
        let play = root.join("skins/play.json");
        std::fs::write(&course, r#"{"type":15,"w":640,"h":480}"#).unwrap();
        std::fs::write(&play, r#"{"type":0,"w":640,"h":480}"#).unwrap();
        let app_paths = crate::paths::AppPaths::from_dirs(
            root.to_path_buf(),
            root.to_path_buf(),
            root.to_path_buf(),
            root.to_path_buf(),
        );
        let skin = SkinConfig {
            course_result: course.to_string_lossy().into_owned(),
            play7: play.to_string_lossy().into_owned(),
            ..Default::default()
        };
        let load = |requested: &str| {
            let (path, play, options) = skin_settings_paths(&skin, Some(requested))
                .into_iter()
                .find(|(path, _, _)| path == requested)
                .unwrap();
            skin_defs_from_path(&app_paths, &skin, &path, play, Some(&options))
        };
        assert!(load(&skin.course_result).offset.is_empty());
        std::fs::write(
            &course,
            r#"{"type":15,"w":640,"h":480,"offset":[{"name":"Course label","id":123,"x":true}]}"#,
        )
        .unwrap();
        let offsets = load(&skin.course_result).offset;
        assert_eq!(offsets.len(), 1);
        assert_eq!((offsets[0].id, offsets[0].name.as_str()), (123, "Course label"));
        assert!(offsets[0].x);
        assert!(load(&skin.play7).offset.iter().any(|offset| offset.id == 10));
    }
}

#[cfg(test)]
mod select_scene_timer_tests {
    use super::{
        ControlFlow, RenderSurfaceStatus, frame_idle_control_flow, should_arm_select_scene_timers,
        suspended_frame_limit,
    };

    #[test]
    fn suspended_frames_preserve_lower_limits_and_bound_unlimited_updates() {
        for (frame_limit, background_limit, expected) in
            [(240, 60, 30), (1, 1, 1), (240, 10, 10), (10, 60, 10), (0, 10, 10), (0, 0, 30)]
        {
            assert_eq!(suspended_frame_limit(frame_limit, background_limit), expected);
        }
    }

    #[test]
    fn surface_retry_wakes_without_resize_and_does_not_delay_cpu_frames() {
        let now = std::time::Instant::now();
        let retry = now + std::time::Duration::from_millis(250);
        let frame = now + std::time::Duration::from_secs(1);
        assert_eq!(super::earlier_frame_deadline(Some(frame), Some(retry)), Some(retry));
        assert_eq!(super::earlier_frame_deadline(Some(retry), Some(frame)), Some(retry));
        assert_eq!(super::earlier_frame_deadline(None, Some(retry)), None);
        assert_eq!(super::earlier_frame_deadline(Some(frame), None), Some(frame));
    }

    #[test]
    fn unlimited_wayland_frames_wait_for_the_compositor_without_spinning() {
        assert_eq!(frame_idle_control_flow(0, true), ControlFlow::Wait);
        assert_eq!(frame_idle_control_flow(0, false), ControlFlow::Poll);
        assert_eq!(frame_idle_control_flow(240, true), ControlFlow::Wait);
        assert_eq!(frame_idle_control_flow(240, false), ControlFlow::Wait);
    }

    #[test]
    fn select_timer_arms_only_after_first_rendered_surface() {
        assert!(!should_arm_select_scene_timers(
            true,
            false,
            Some(RenderSurfaceStatus::Recovering)
        ));
        assert!(!should_arm_select_scene_timers(
            true,
            false,
            Some(RenderSurfaceStatus::Reconfigured)
        ));
        assert!(!should_arm_select_scene_timers(true, false, Some(RenderSurfaceStatus::TimedOut)));
        assert!(should_arm_select_scene_timers(true, false, Some(RenderSurfaceStatus::Rendered)));
        assert!(!should_arm_select_scene_timers(true, true, Some(RenderSurfaceStatus::Rendered)));
        assert!(!should_arm_select_scene_timers(false, false, Some(RenderSurfaceStatus::Rendered)));
    }
}
