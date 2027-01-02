use super::*;
use crate::config::profile_config::MouseCursorMode;

#[derive(Clone, Copy)]
struct CursorPolicy {
    active: bool,
    focused: bool,
    system_only: bool,
}

impl CursorPolicy {
    fn new(
        mode: MouseCursorMode,
        scene: AppSceneKind,
        idle: Duration,
        focused: bool,
        system_only: bool,
    ) -> Self {
        let active = match mode {
            MouseCursorMode::AlwaysShow => true,
            MouseCursorMode::HideDuringPlay
                if matches!(scene, AppSceneKind::Decide | AppSceneKind::Play) && !system_only =>
            {
                false
            }
            _ => idle < Duration::from_secs(2),
        };
        Self { active, focused, system_only }
    }

    fn skin_hidden(self) -> bool {
        !self.focused || !self.active || self.system_only
    }

    fn system_visible(self, skin_drawn: bool) -> bool {
        !self.focused || (self.active && (self.system_only || !skin_drawn))
    }
}

pub(super) fn clear_window_cursor_state(
    position: &mut Option<PhysicalPosition<f64>>,
    slider_drag: &mut SkinSliderDrag,
) {
    *position = None;
    *slider_drag = SkinSliderDrag::Idle;
}

fn select_drop_scene(view: AppViewState, viewer: bool, navigating: bool, modal: bool) -> bool {
    view == AppViewState::Select && !viewer && !navigating && !modal
}

#[test]
fn file_drop_requires_idle_select() {
    use AppViewState::*;
    assert!(select_drop_scene(Select, false, false, false));
    for view in [Decide, Play, Result] {
        assert!(!select_drop_scene(view, false, false, false));
    }
    assert!(!select_drop_scene(Select, true, false, false));
    assert!(!select_drop_scene(Select, false, true, false));
    assert!(!select_drop_scene(Select, false, false, true));
}

#[test]
fn mouse_cursor_mode_visibility_policy() {
    use AppSceneKind::*;
    use MouseCursorMode::*;
    for mode in MouseCursorMode::ORDER {
        for scene in [Select, Decide, Play, Result] {
            for idle in [Duration::ZERO, Duration::from_millis(1999), Duration::from_secs(2)] {
                for system_only in [false, true] {
                    for focused in [false, true] {
                        let policy = CursorPolicy::new(mode, scene, idle, focused, system_only);
                        let active = mode == AlwaysShow
                            || (idle < Duration::from_secs(2)
                                && (mode != HideDuringPlay
                                    || !matches!(scene, Decide | Play)
                                    || system_only));
                        assert_eq!(policy.skin_hidden(), !focused || !active || system_only);
                        assert_eq!(policy.system_visible(false), !focused || active);
                        assert_eq!(
                            policy.system_visible(true),
                            !focused || (active && system_only)
                        );
                    }
                }
            }
        }
    }
}

impl WinitApp {
    fn cursor_policy(&self) -> CursorPolicy {
        let practice_overlay = self
            .play
            .practice_session
            .as_ref()
            .is_some_and(|practice| practice.phase == PracticePhase::Config);
        let system_only =
            self.ui.egui.as_ref().is_some_and(|egui| practice_overlay || egui.uses_system_cursor());
        CursorPolicy::new(
            self.boot.profile_config.ui.mouse_cursor_mode,
            self.current_scene_kind(),
            self.ui.last_cursor_action_at.elapsed(),
            self.ui.focused,
            system_only,
        )
    }

    pub(super) fn skin_cursor_hidden(&self) -> bool {
        self.cursor_policy().skin_hidden()
    }

    fn update_system_cursor(&mut self) {
        let policy = self.cursor_policy();
        let drawn = !policy.skin_hidden()
            && self.ui.last_cursor_position.is_some()
            && match self.current_scene_kind() {
                AppSceneKind::Select => self.renderer.select_skin_cursor_drawn(),
                AppSceneKind::Result => self.renderer.result_skin_cursor_drawn(),
                _ => false,
            };
        let visible = policy.system_visible(drawn);
        // egui-winit can independently change window visibility when its cursor icon changes.
        // Reassert the game policy after that change, even if our desired value stayed the same.
        let egui_changed =
            self.ui.egui.as_mut().is_some_and(|egui| egui.take_cursor_icon_changed());
        if self.ui.cursor_visible != Some(visible) || egui_changed {
            if let Some(window) = &self.window {
                window.set_cursor_visible(visible);
            }
            self.ui.cursor_visible = Some(visible);
        }
    }
}

impl ApplicationHandler<AppUserEvent> for WinitApp {
    fn new_events(&mut self, event_loop: &ActiveEventLoop, cause: StartCause) {
        match cause {
            StartCause::Init => {
                tracing::info!(
                    startup_elapsed_ms = self.smoke.startup_started_at.elapsed().as_millis(),
                    "winit app init"
                );
                self.ensure_window(event_loop);
            }
            StartCause::ResumeTimeReached { start, requested_resume } => {
                let actual_wake_at = Instant::now();
                let effective_frame_limit = self.current_frame_limit();
                self.frame.record_wait_wake(
                    start,
                    requested_resume,
                    actual_wake_at,
                    effective_frame_limit,
                );
                // `WaitUntil` の deadline 到達時だけ描画を要求する。待機中に届いた
                // keyboard/device/user event は redraw を発生させず、その場で処理できる。
                self.request_redraw();
            }
            StartCause::WaitCancelled { .. } | StartCause::Poll => {}
        }
    }

    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        tracing::info!("winit app resumed");
        if let Some(probe) = &mut self.event_loop_probe {
            probe.reset("resumed");
        }
        self.ensure_window(event_loop);
        #[cfg(target_os = "linux")]
        if let Some(inhibitor) = &self.ui.idle_inhibitor {
            inhibitor.set_focused(self.window.as_ref().is_some_and(|window| window.has_focus()));
        }
    }

    fn suspended(&mut self, _event_loop: &ActiveEventLoop) {
        #[cfg(target_os = "linux")]
        if let Some(inhibitor) = &self.ui.idle_inhibitor {
            inhibitor.set_focused(false);
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        if self.window.as_ref().map(|window| window.id()) != Some(window_id) {
            return;
        }

        let select_navigation_pending = self.select_navigation_pending();
        let backend = self.effective_keyboard();
        let raw = backend == KeyboardInputBackend::RawInput;
        let stroke = match &event {
            WindowEvent::KeyboardInput { event, is_synthetic, .. } if backend.accepts(false) => {
                let key = Stroke::window(event);
                if self.prepare_keyboard(&key, *is_synthetic) {
                    return;
                }
                Some(key)
            }
            _ => None,
        };

        // すべてのウィンドウイベントを egui へ供給する。RedrawRequested など
        // egui が関知しないイベントは egui_winit 側で無視される。
        let practice_overlay = self
            .play
            .practice_session
            .as_ref()
            .is_some_and(|practice| practice.phase == PracticePhase::Config);
        let select_course_builder = self.select.course_builder.is_some();
        let has_play_context = self.play.active_play.is_some()
            || self.play.pending_play_start.is_some()
            || self.viewer_waiting;
        let play_owns_keyboard_input = match &event {
            WindowEvent::KeyboardInput { .. } => {
                stroke.as_ref().is_some_and(|e| self.play_owns_stroke(e))
            }
            WindowEvent::Ime(_) => has_play_context && self.play_lane_value_changing(),
            _ => false,
        };
        // Press を egui へ渡すと、E1/E2 を押しながら行うプレイ操作が UI も
        // 同時に動かしてしまう。Release は egui の押下状態を残さないため供給する。
        let suppress_egui_event = match &event {
            WindowEvent::KeyboardInput { event, .. } => {
                if raw {
                    // Raw owns game and GUI navigation, even if WM_KEYDOWN arrives first.
                    let allowed = keyboard::window_text_allowed(
                        self.search_text_active(),
                        self.ui.egui.as_ref().is_some_and(|ui| ui.editing_text()),
                        self.play_lane_value_changing(),
                        self.select.key_config_edit.is_some()
                            || self.ui.egui.as_ref().is_some_and(|ui| ui.key_config_listening()),
                    );
                    !self.input.deliver_to_editor(event.physical_key, event.state, allowed)
                } else {
                    let allowed =
                        !play_owns_keyboard_input || event.state == ElementState::Released;
                    if cfg!(windows) {
                        self.input.deliver_to_editor(event.physical_key, event.state, allowed);
                    }
                    !allowed
                }
            }
            WindowEvent::Ime(_) => play_owns_keyboard_input || select_navigation_pending,
            WindowEvent::MouseInput { state, .. } => {
                select_navigation_pending && *state == ElementState::Pressed
            }
            WindowEvent::MouseWheel { .. }
            | WindowEvent::PinchGesture { .. }
            | WindowEvent::RotationGesture { .. }
            | WindowEvent::PanGesture { .. }
            | WindowEvent::DoubleTapGesture { .. } => select_navigation_pending,
            WindowEvent::Touch(touch) => {
                use winit::event::TouchPhase;
                select_navigation_pending
                    && matches!(touch.phase, TouchPhase::Started | TouchPhase::Moved)
            }
            _ => false,
        };
        #[cfg(windows)]
        if raw
            && has_play_context
            && !suppress_egui_event
            && matches!(&event, WindowEvent::KeyboardInput { .. } | WindowEvent::Ime(_))
            && let (Some(window), Some(ui), Some(capture)) =
                (&self.window, &mut self.ui.egui, &self.gamepad)
            && (ui.editing_text() || ui.has_deferred_editor_events())
        {
            ui.defer_editor_event(window, &event, &capture.keyboard_ui);
            return;
        }
        let (egui_consumed, search_paste) = if suppress_egui_event {
            (false, None)
        } else {
            let search_active = !select_navigation_pending
                && self.search_text_active()
                && self.ui.focused
                && self.jobs.profile_change.is_none()
                && matches!(self.view_state(), AppViewState::Select)
                && !in_settings_stack(&self.select.folder_stack);
            match (self.window.clone(), self.ui.egui.as_mut()) {
                (Some(window), Some(egui)) => egui.on_window_event(
                    &window,
                    &event,
                    practice_overlay,
                    select_course_builder,
                    search_active,
                ),
                _ => (false, None),
            }
        };

        if matches!(
            &event,
            WindowEvent::Moved(_)
                | WindowEvent::Resized(_)
                | WindowEvent::Focused(_)
                | WindowEvent::ScaleFactorChanged { .. }
        ) {
            self.frame.display_timing.invalidate();
        }
        match event {
            WindowEvent::CloseRequested => {
                self.save_configs_for_exit(self.active_hispeed(), "game exit");
                event_loop.exit();
            }
            WindowEvent::Destroyed =>
            {
                #[cfg(target_os = "linux")]
                if let Some(inhibitor) = &self.ui.idle_inhibitor {
                    inhibitor.set_focused(false);
                }
            }
            WindowEvent::DroppedFile(path) => self.open_dropped_file(&path),
            WindowEvent::KeyboardInput { event, is_synthetic, .. } => {
                if let Some(key) = stroke {
                    self.dispatch_keyboard(
                        &key,
                        is_synthetic,
                        play_owns_keyboard_input,
                        egui_consumed,
                        search_paste,
                    );
                } else if raw
                    && !is_synthetic
                    && event.state == ElementState::Pressed
                    && self.ui.focused
                    && matches!(self.view_state(), AppViewState::Select)
                    && !in_settings_stack(&self.select.folder_stack)
                {
                    #[cfg(windows)]
                    {
                        let editable = !egui_consumed
                            && !select_navigation_pending
                            && self.jobs.profile_change.is_none()
                            && self.select.key_config_edit.is_none()
                            && !self.ui.egui.as_ref().is_some_and(|ui| {
                                ui.editing_text()
                                    || ui.key_config_listening()
                                    || ui.blocks_game_input(false)
                            });
                        self.window_search_edit(editable.then(|| {
                            super::search_input::Edit::Key(Stroke::window(&event), search_paste)
                        }));
                    }
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                self.ui.last_cursor_action_at = Instant::now();
                if egui_consumed {
                    return;
                }
                self.route_mouse_wheel(delta);
            }
            WindowEvent::CursorMoved { position, .. } => {
                if self.ui.last_cursor_position.is_none() {
                    self.ui.cursor_visible = None;
                }
                self.ui.last_cursor_position = Some(position);
                self.input.skin_pointer_position = Some(position);
                self.ui.last_cursor_action_at = Instant::now();
                if !egui_consumed {
                    self.route_select_slider_drag();
                }
            }
            WindowEvent::CursorLeft { .. } => {
                clear_window_cursor_state(
                    &mut self.ui.last_cursor_position,
                    &mut self.select.slider_drag,
                );
            }
            WindowEvent::MouseInput { state, button, .. } => {
                if state == ElementState::Released || (self.ui.focused && !egui_consumed) {
                    self.input.record_skin_mouse(button, state == ElementState::Pressed);
                }
                self.ui.last_cursor_action_at = Instant::now();
                if !egui_consumed
                    || (state == ElementState::Released && button == MouseButton::Left)
                {
                    self.route_mouse_input(state, button);
                }
            }
            WindowEvent::Ime(ime) => {
                if select_navigation_pending
                    || self.jobs.profile_change.is_some()
                    || play_owns_keyboard_input
                    || practice_overlay
                    || egui_consumed
                {
                    return;
                }
                #[cfg(windows)]
                if raw && self.search_text_active() {
                    self.window_search_edit(Some(super::search_input::Edit::Ime(ime)));
                    return;
                }
                self.route_ime_event(&ime);
            }
            WindowEvent::Resized(size) => {
                if let Err(error) = self
                    .renderer
                    .resize_surface(SurfaceSize { width: size.width, height: size.height })
                {
                    tracing::error!(
                        width = size.width,
                        height = size.height,
                        error = %format_error_chain(&error),
                        "failed to reconfigure renderer surface after resize"
                    );
                }
                // 検索モード中はリサイズに合わせて IME 候補ウィンドウ位置を再計算する。
                self.refresh_skin_screen_size();
                self.update_search_ime_cursor_area();
            }
            WindowEvent::Focused(focused) => {
                let event_focused = focused;
                let native_focused = self.window.as_ref().is_some_and(|window| window.has_focus());
                let previous_effective_focused = self.ui.focused;
                let focus_update = resolve_window_focus_update(
                    previous_effective_focused,
                    event_focused,
                    native_focused,
                    cfg!(target_os = "macos"),
                );
                // The inhibitor starts from Window::has_focus(), while ui.focused
                // initially defaults to true. Publish even an unchanged UI focus.
                #[cfg(target_os = "linux")]
                if let Some(inhibitor) = &self.ui.idle_inhibitor {
                    inhibitor.set_focused(focus_update.effective_focused);
                }
                if event_focused != native_focused {
                    tracing::warn!(
                        event_focused,
                        native_focused,
                        previous_effective_focused,
                        effective_focused = focus_update.effective_focused,
                        "window focus state mismatch"
                    );
                }
                if previous_effective_focused != focus_update.effective_focused {
                    let previous_effective_frame_limit = self.current_frame_limit();
                    self.ui.focused = focus_update.effective_focused;
                    self.sync_keyboard_boundary();
                    // Wayland can stop RedrawRequested while hidden. Publish
                    // both focus loss and regain without waiting for rendering.
                    if let Some(capture) = &self.gamepad {
                        capture.set_focused(self.ui.focused);
                    }
                    self.midi.set_focused(self.ui.focused);
                    let effective_frame_limit = self.current_frame_limit();
                    tracing::info!(
                        previous_effective_focused,
                        effective_focused = focus_update.effective_focused,
                        previous_effective_frame_limit,
                        effective_frame_limit,
                        "effective window focus and frame limit changed"
                    );
                }
                if focus_update.focus_lost {
                    self.select.slider_drag = SkinSliderDrag::Idle;
                    if let Some(egui) = self.ui.egui.as_mut() {
                        egui.cancel_key_config_listening();
                        #[cfg(windows)]
                        egui.reset_raw_keys();
                    }
                    self.cancel_key_config_edit();
                    self.input.window_egui.clear();
                    let releases = self.input.handle_focus_lost();
                    for event in releases {
                        self.route_play_device_input(event);
                    }
                    self.sync_select_holds_from_pressed_controls();
                    self.clear_select_hold();
                    self.reset_select_analog_scroll();
                    self.reset_play_analog_scroll();
                    self.clear_result_ir_scroll_input();
                    self.clear_play_control_holds();
                }
                if !previous_effective_focused && focus_update.effective_focused {
                    // Lane covers may have been added from the opened folder.
                    self.forget_qwilight_skin_defs();
                }
            }
            WindowEvent::RedrawRequested => {
                // Windows' move/resize modal loop delivers redraws without
                // about_to_wait. Keep the same bounded recovery active there.
                self.update_surface_recovery(event_loop);
                if self.shutdown_requested.load(Ordering::SeqCst) {
                    event_loop.exit();
                    return;
                }
                let limit_start = Instant::now();
                if !self.begin_scheduled_frame(event_loop) {
                    return;
                }
                self.chart_drop_since_redraw = false;
                if !self.smoke.first_present_logged && self.smoke.first_present_phase.is_none() {
                    self.smoke.first_present_phase = Some(StartupPhase::begin(
                        self.smoke.startup_started_at,
                        "first_surface_frame",
                    ));
                }
                // 通常起動は最初の Select 描画後に direct boot するが、Viewer は
                // 初回 surface frame から Play を描く。system sound を待たず、
                // window/surface 準備直後に audio と preload を開始する。
                if !self.first_frame_startup_completed && self.viewer_mode {
                    self.ensure_audio_output();
                    self.start_deferred_boot();
                }
                let pacing_timings = self.frame.current_pacing_timings();
                let limit_us = instant_elapsed_us_u64(limit_start);
                let redraw_started_at = Instant::now();
                let scene_before = self.current_scene_kind();
                let pending_skin_before = self.has_pending_skin_reload();
                let render_probe_before = self.skin.pending_skin_render_probe.is_some();
                self.start_deferred_skin_uploads_if_ready();
                // Worker completion should be applied before intentional frame pacing sleep;
                // otherwise reload latency includes the frame limiter wait.
                let drain_start = Instant::now();
                let skin_drain_stats = self.drain_pending_skins();
                self.poll_scene_skin_entries();
                let drain_us = instant_elapsed_us_u64(drain_start);
                let input_start = Instant::now();
                self.sync_input_capture_target();
                if crate::cli::latency_stall_test_enabled() {
                    thread_local! { static LAST_STALL: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) }; }
                    let due = LAST_STALL.with(|last| {
                        let now = Instant::now();
                        if last
                            .get()
                            .is_none_or(|at| now.duration_since(at) >= Duration::from_secs(2))
                        {
                            last.set(Some(now));
                            true
                        } else {
                            false
                        }
                    });
                    if due {
                        // Only winit's window thread sleeps; capture, gameplay and
                        // audio keep their own clocks and wake sources.
                        std::thread::sleep(Duration::from_millis(100));
                    }
                }
                #[cfg(windows)]
                self.poll_keyboard();
                self.reconcile_keyboard_modifier_releases();
                self.consume_captured_gamepad_events();
                self.sync_keyboard_boundary();
                if !self.viewer_waiting {
                    if !self.select_navigation_pending() {
                        self.advance_select_option_session();
                        self.update_select_option_panel();
                        if self.arena_select_locked() {
                            self.clear_select_hold();
                        } else {
                            self.advance_select_hold_move(Instant::now());
                            self.advance_select_ir_battle_hold();
                        }
                        self.advance_select_analog_scroll();
                        self.advance_detail_value_repeat();
                    }
                    self.flush_select_slider_saves();
                }
                self.advance_result_ir_scroll_hold();
                self.advance_result_ir_analog_scroll();
                let input_us = instant_elapsed_us_u64(input_start);
                let background_start = Instant::now();
                // 通常はworker完了eventで反映するが、worker panicなどでeventが届かない
                // 場合もdirect bootを待たせ続けないよう、frame側でもchannelをpollする。
                self.poll_system_sound_load();
                self.poll_chart_bga_texture_load();
                self.poll_play_preload();
                self.refresh_play_target_from_source();
                self.poll_select_maintenance();
                self.poll_select_list();
                self.poll_select_ir_battle_replay();
                self.poll_dropped_replay();
                self.poll_arena();
                self.poll_select_battle_preview();
                let background_us = instant_elapsed_us_u64(background_start);
                let transition_start = Instant::now();
                self.advance_decide_transition();
                self.advance_play_ending();
                self.advance_result_exit();
                self.poll_play_control();
                let transition_us = instant_elapsed_us_u64(transition_start);
                let egui_start = Instant::now();
                let song_scan_status = self.active_song_scan_text();
                self.run_egui_frame(song_scan_status.as_deref());
                let egui_us = instant_elapsed_us_u64(egui_start);
                if !self.first_frame_startup_completed {
                    self.ensure_audio_output();
                }
                let consume_active_play_start = Instant::now();
                self.consume_active_play();
                self.publish_playback_events();
                let consume_active_play_us = instant_elapsed_us_u64(consume_active_play_start);
                let scene_start = Instant::now();
                let scene_profile = self.render_current_scene(song_scan_status.as_deref());
                self.input.clear_skin_press_edges();
                let scene_us = instant_elapsed_us_u64(scene_start);
                let cursor_start = Instant::now();
                self.update_system_cursor();
                let cursor_us = instant_elapsed_us_u64(cursor_start);
                let post_scene_start = Instant::now();
                if !self.first_frame_startup_completed {
                    self.first_frame_startup_completed = true;
                    if !self.system_sound_load_blocks_deferred_boot() {
                        self.start_deferred_boot();
                    }
                    self.sync_select_maintenance_gate();
                    if self.current_scene_kind() == AppSceneKind::Result {
                        self.ensure_result_skin_ready(self.current_result_skin_slot());
                    }
                    // render_current_scene() が既に last_scene_kind を更新済み。
                    // None に戻すと次フレームの start_scene_timers_before_snapshot が
                    // result_scene_started_at を再初期化し、動画 decode 時計が巻き戻って
                    // clocked decode thread が古い loop_base で待ち続けることがある。
                }
                self.advance_draining_audio();
                if let Some(runtime) = &self.audio.audio_runtime {
                    // chart sample bank を保持する source の破棄は、CPAL callback
                    // ではなく app thread 側で回収する。
                    runtime.reap_retired_sources();
                }
                self.log_audio_diagnostics();
                let post_scene_us = instant_elapsed_us_u64(post_scene_start);
                let total_us = instant_elapsed_us_u64(redraw_started_at);
                if let Some(sample) = scene_profile {
                    self.frame.record_profile(
                        sample,
                        AppLoopFrameTimings {
                            total_redraw_us: total_us,
                            input_us,
                            background_us,
                            transition_us,
                            egui_us,
                            consume_active_play_us,
                            post_scene_us,
                            pacing: pacing_timings,
                        },
                    );
                }
                let pending_skin_after = self.has_pending_skin_reload();
                if skin_drain_stats.received_count > 0
                    || render_probe_before
                    || (pending_skin_before
                        && total_us >= duration_us_u64(SKIN_RELOAD_REDRAW_PROFILE_THRESHOLD))
                {
                    tracing::debug!(
                        scene_before = ?scene_before,
                        scene_after = ?self.current_scene_kind(),
                        pending_before = pending_skin_before,
                        pending_after = pending_skin_after,
                        render_probe_before,
                        received_uploads = skin_drain_stats.received_count,
                        applied_uploads = skin_drain_stats.applied_count,
                        max_upload_wait_us = skin_drain_stats.max_upload_wait_us,
                        total_us,
                        cursor_us,
                        drain_us,
                        limit_us,
                        input_us,
                        background_us,
                        transition_us,
                        egui_us,
                        scene_us,
                        post_scene_us,
                        "skin reload redraw timings"
                    );
                }
                // In an arena room the same long press leaves the room.
                if self.should_exit_app_via_select_hold() {
                    tracing::info!("select escape exit requested; exiting app");
                    self.save_configs_for_exit(self.active_hispeed(), "select exit hold");
                    event_loop.exit();
                    return;
                }
                self.handle_smoke_exit_after_redraw(event_loop);
            }
            _ => {}
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: AppUserEvent) {
        match event {
            AppUserEvent::ChartQuery(request) => request.capture(self),
            AppUserEvent::PlayControl(request) => request.dispatch(self),
            AppUserEvent::LatencyProbe(ticket) => {
                self.update_event_loop_probe_context();
                if let Some(probe) = &mut self.event_loop_probe {
                    probe.receive(ticket);
                }
            }
            AppUserEvent::Player2SaveFailed => {
                let text = Localizer::new(self.boot.profile_config.ui.locale());
                self.show_left_overlay_toast(text.text("toast-local-battle-save-failed"));
                self.request_redraw();
            }
            AppUserEvent::ProfileChangeReady => {
                self.poll_select_maintenance();
                self.request_redraw();
            }
            AppUserEvent::SkinUpload { sent_at } => {
                let event_received_at = Instant::now();
                let pending_before = self.has_pending_skin_reload();
                let drain_start = Instant::now();
                let skin_drain_stats = self.drain_pending_skins();
                let drain_us = instant_elapsed_us_u64(drain_start);
                self.request_redraw();
                tracing::debug!(
                    event_delay_us = instant_duration_us_u64(sent_at, event_received_at),
                    pending_before,
                    pending_after = self.has_pending_skin_reload(),
                    received_uploads = skin_drain_stats.received_count,
                    applied_uploads = skin_drain_stats.applied_count,
                    max_upload_wait_us = skin_drain_stats.max_upload_wait_us,
                    drain_us,
                    "skin upload ready event timings"
                );
            }
            AppUserEvent::SystemSoundReady { generation } => {
                self.poll_system_sound_load();
                self.request_redraw();
                tracing::debug!(generation, "handled system sound ready event");
            }
            AppUserEvent::CourseLinkRepair => {
                self.poll_pending_course_link_repair();
                self.request_redraw();
            }
            AppUserEvent::TableFetch => {
                self.poll_select_maintenance();
                self.request_redraw();
            }
            AppUserEvent::IrManual => {
                self.poll_select_maintenance();
                self.request_redraw();
            }
            AppUserEvent::VideoExportFinished => {
                let text = Localizer::new(self.boot.profile_config.ui.locale());
                if let Some(message) = self.ui.video_export.poll(text) {
                    self.show_left_overlay_toast(message);
                }
                self.request_redraw();
            }
            AppUserEvent::RivalSync => {
                self.poll_select_maintenance();
                self.request_redraw();
            }
            #[cfg(target_os = "windows")]
            AppUserEvent::ShellOpen(complete) => {
                complete(self);
                self.request_redraw();
            }
            AppUserEvent::ViewerCommand(_) if !self.viewer_mode || self.select_viewer.is_some() => {
            }
            AppUserEvent::ViewerCommand(crate::viewer_ipc::ViewerCommand::Quit) => {
                tracing::info!("external viewer exit requested");
                event_loop.exit();
            }
            AppUserEvent::ViewerCommand(command) => {
                if self.renderer_recovery.pending() {
                    // A chart started now would load its skin into a missing device.
                    tracing::info!(
                        "deferring an external viewer command until the renderer is recreated"
                    );
                    self.renderer_recovery.defer_viewer_command(command);
                    return;
                }
                self.run_viewer_command(command);
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.update_surface_recovery(event_loop);
        if self.shutdown_requested.load(Ordering::SeqCst) {
            tracing::info!("shutdown requested; exiting cleanly");
            event_loop.exit();
            return;
        }
        self.apply_pending_viewer_seek(false);
        self.update_event_loop_probe_context();
        let pending_before = self.has_pending_skin_reload();
        if pending_before {
            let drain_start = Instant::now();
            let skin_drain_stats = self.drain_pending_skins();
            let drain_us = instant_elapsed_us_u64(drain_start);
            if skin_drain_stats.received_count > 0 {
                self.request_redraw();
            }
            if skin_drain_stats.received_count > 0
                || drain_us >= duration_us_u64(SKIN_RELOAD_REDRAW_PROFILE_THRESHOLD)
            {
                tracing::debug!(
                    pending_before,
                    pending_after = self.has_pending_skin_reload(),
                    received_uploads = skin_drain_stats.received_count,
                    applied_uploads = skin_drain_stats.applied_count,
                    max_upload_wait_us = skin_drain_stats.max_upload_wait_us,
                    drain_us,
                    "skin reload about_to_wait timings"
                );
            }
        }
        self.schedule_next_frame(event_loop);
        self.schedule_pending_viewer_seek(event_loop);
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        self.prepare_for_process_exit(true, "winit event loop exit");
    }
}

impl WinitApp {
    /// Plays or stops a chart requested by an external editor. `Quit` needs the
    /// event loop and is handled where the command arrives.
    pub(super) fn run_viewer_command(&mut self, command: crate::viewer_ipc::ViewerCommand) {
        match command {
            crate::viewer_ipc::ViewerCommand::Stop => {
                tracing::info!("external viewer playback stopped; waiting for next command");
                if self.integrations.applied_obs_config.rules.is_some()
                    && !self.viewer_waiting
                    // ViewerWait already sent PLAY_END. Stop cancels ViewerExit
                    // before its completion handler can send the notification.
                    && !self.play.play_ending.as_ref().is_some_and(|ending| {
                        ending.completion == PlayEndingCompletion::ViewerWait
                    })
                    && (self.play.active_play.is_some() || self.play.pending_play_start.is_some())
                {
                    self.notify_obs_play_ended();
                }
                self.stop_viewer_playback();
                self.request_redraw();
            }
            crate::viewer_ipc::ViewerCommand::Play {
                path,
                measure,
                battle,
                play_overrides,
                window_overrides,
            } => {
                if let Some(id) = &window_overrides.monitor
                    && id != "primary"
                    && self.window.as_ref().is_some_and(|w| {
                        !crate::window_config::configured_monitor_exists(id, w.available_monitors())
                    })
                {
                    tracing::error!(monitor = %id, "viewer monitor not found; use monitors list");
                    return;
                }
                if let Err(error) = self.boot.app_config.set_cli_window(window_overrides.clone()) {
                    tracing::error!(%error, "invalid viewer window options");
                    return;
                }
                // Each external request replaces the preceding chart's CLI settings.
                self.boot.profile_config.set_cli_play(play_overrides);
                self.sync_select_play_options_from_profile();
                if !window_overrides.is_empty()
                    && let Some(window) = self.window.clone()
                {
                    let video = &self.boot.app_config.video;
                    let selection = resolve_monitor(
                        &video.monitor_name,
                        window.available_monitors(),
                        window.primary_monitor(),
                    );
                    selection.log("viewer window options");
                    let monitor = selection.handle();
                    window.set_fullscreen(fullscreen_from_config(video, monitor.clone()));
                    if matches!(video.mode, WindowMode::Windowed) {
                        if window_overrides.monitor.is_some()
                            && let Some(monitor) = monitor
                        {
                            window.set_outer_position(monitor.position());
                        }
                        let _ =
                            window.request_inner_size(PhysicalSize::new(video.width, video.height));
                    }
                    self.ui.applied_window_mode = video.mode.clone();
                    self.ui.applied_monitor_name = video.monitor_name.clone();
                }
                if let Err(error) = self.play_viewer_chart(&path, measure, battle) {
                    tracing::error!(path = %path.display(), measure, battle, %error, "external viewer play request failed");
                }
                self.request_redraw();
            }
            crate::viewer_ipc::ViewerCommand::Quit => {
                tracing::warn!("external viewer quit reached the command runner; ignoring it");
            }
        }
    }

    fn update_event_loop_probe_context(&mut self) {
        if self.event_loop_probe.is_none() {
            return;
        }
        let context = event_loop_probe::Context {
            scene: match self.current_scene_kind() {
                AppSceneKind::Select => "select",
                AppSceneKind::Decide => "decide",
                AppSceneKind::Play => "play",
                AppSceneKind::Result => "result",
            },
            focused: self.ui.focused,
            generation: self.play_input_backend().map(|input| input.generation()),
        };
        if let Some(probe) = &mut self.event_loop_probe {
            probe.set_context(context);
        }
    }

    /// Rust の drop cascade に依存せず、プロセス終了前に必要な永続化と停止を完了する。
    ///
    /// Sparkle の延期 handler を呼ぶ前にも通常の `exiting` からも通るため、再入可能にする。
    pub(super) fn prepare_for_process_exit(&mut self, pause_update: bool, reason: &'static str) {
        if self.integrations.exit_prepared {
            tracing::debug!(reason, "exit preparation already completed");
            return;
        }
        self.integrations.exit_prepared = true;
        self.integrations.playback = None;
        self.ui.video_export.shutdown();
        #[cfg(target_os = "linux")]
        {
            self.ui.idle_inhibitor = None;
        }
        self.event_loop_probe = None;
        tracing::info!(reason, "exit preparation started");
        if pause_update {
            crate::update::sparkle::pause();
        }
        if let Some(progress) = &self.jobs.updates.progress {
            progress.cancel.store(true, Ordering::Relaxed);
        }
        if let Some(handle) = self.integrations.discord_presence.take() {
            handle.shutdown();
        }
        // 処理中の1件だけ待って止める。待ち切れなくてもjobはlease経由で再送される。
        self.jobs.ir_manual.shutdown(std::time::Duration::from_secs(3));
        self.flush_pending_screenshots("app exit");
        self.save_configs_for_exit(self.active_hispeed(), "game exit");
        self.jobs.config_saver.shutdown();
        self.wait_for_pending_play_result_on_exit();
        // The PulseAudio workaround below may intentionally retain active_play.
        // Retire the producer explicitly before draining its statistics writer.
        if let Some(profile) = self.play.key_press_profile.take() {
            if let Some(active) = &mut self.play.active_play {
                active.running.gameplay.shutdown();
            }
            profile.finish();
        }
        // Queue screenshot/replay retention decisions before closing the OBS worker.
        if let Some(obs) = &self.integrations.obs_controller {
            obs.request_shutdown();
        }
        self.release_audio_for_process_exit();
        self.skin.skin_pipeline.shutdown_workers();
        self.play.bga_preload.shutdown_workers();
        // Linux の winit/wgpu backend では Window より後に Surface を drop すると
        // native 側で落ちることがあるため、Window を保持したまま GPU 資源を解放する。
        self.ui.egui = None;
        #[cfg(target_os = "linux")]
        {
            self.ui.wayland_clipboard = None;
        }
        if let Ok(mut cache) = self.skin.skin_pipeline.gpu_texture_cache.lock() {
            cache.clear();
        }
        self.renderer.detach_surface();
        tracing::info!(reason, "exit preparation completed");
    }
}

impl WinitApp {
    pub(super) fn can_open_select_drop(&self) -> bool {
        !self.arena_blocks_ordinary_play() && self.select_scene_ready()
    }

    pub(super) fn select_scene_ready(&self) -> bool {
        select_drop_scene(
            self.view_state(),
            self.viewer_mode || self.viewer_waiting,
            self.select_navigation_pending()
                || self.jobs.profile_change.is_some()
                || self.deferred_boot.is_some()
                || self.select.ir_battle.active
                || self.select.ir_battle.hold_started_at.is_some()
                || self.select.ir_battle.loading
                || self.select.autoplay_folder.is_some()
                || self.play.practice_session.is_some()
                || self.play.active_course.is_some()
                || self.play.play_ending.is_some()
                || self.result.result_exit.is_some()
                || self.renderer_recovery.pending()
                || self.select.select_exit_requested
                || self.shutdown_requested.load(Ordering::SeqCst),
            self.select.select_option_panel != 0
                || self.select.key_config_edit.is_some()
                || in_settings_stack(&self.select.folder_stack)
                || self.select.course_builder.is_some()
                || self.select.delete_score_dialog.is_some()
                || self.jobs.song_scan.review.is_some()
                || self.jobs.updates.has_dialog()
                || self.ui.egui.as_ref().is_some_and(|ui| ui.menu_or_modal_open()),
        )
    }

    pub(super) fn open_dropped_file(&mut self, path: &Path) {
        if self.arena_refuses_ordinary_play() {
            return;
        }
        if crate::storage::replay::is_replay_file_path(path) {
            if self.can_open_select_drop() {
                self.open_external_replay(path);
            }
            return;
        }
        if self.chart_drop_since_redraw {
            return;
        }
        let result = if self.viewer_mode {
            if self.deferred_boot.is_some()
                || self.play.pending_play_start.is_some()
                || self.play.play_ending.is_some()
                || self.renderer_recovery.pending()
                || self.shutdown_requested.load(Ordering::SeqCst)
            {
                return;
            }
            let battle = self.select.session_mode == SessionMode::AutoplayBattle;
            self.play_viewer_chart(path, 0, battle)
        } else if self.can_open_select_drop()
            && !self.search_text_active()
            && self.jobs.dropped_replay.is_none()
            && !self.ui.egui.as_ref().is_some_and(EguiLayer::profile_operations_busy)
        {
            self.open_select_viewer(path)
        } else {
            return;
        };
        if let Err(error) = result {
            tracing::warn!(path = %path.display(), %error, "failed to open dropped viewer chart");
            self.show_play_load_error(&format!("{error:#}"));
        } else {
            self.chart_drop_since_redraw = true;
            self.request_redraw();
        }
    }

    fn wait_for_pending_play_result_on_exit(&mut self) {
        let pending = self
            .play
            .active_play
            .as_mut()
            .and_then(|active| active.running.pending_finished.take());
        let left_by_renderer_loss =
            std::mem::take(&mut self.play.result_saves_left_by_renderer_loss);
        for pending in pending.into_iter().chain(left_by_renderer_loss) {
            let elapsed_ms = pending.elapsed().as_millis();
            match pending.wait_for_completion() {
                Ok(()) => tracing::info!(elapsed_ms, "play result save completed during app exit"),
                Err(error) => {
                    tracing::error!(%error, elapsed_ms, "play result save failed during app exit")
                }
            }
        }
    }

    fn release_audio_for_process_exit(&mut self) {
        if self.audio.audio_runtime.as_ref().is_some_and(AudioRuntime::uses_pulseaudio_host) {
            // cpal 0.18 の PulseAudio backend は stream Drop 時に pulseaudio crate の
            // reactor 切断と stream delete が重なり、終了時に native 側で abort する
            // 環境がある。プロセス終了直前だけ handle を残し、通常の drop cascade
            // に戻らずプロセスを終了する。
            if let Some(audio) = self.audio.draining_audio.take() {
                std::mem::forget(audio);
            }
            if let Some(active_play) = self.play.active_play.take() {
                std::mem::forget(active_play);
            }
            if let Some(system_audio) = self.audio.system_audio.take() {
                std::mem::forget(system_audio);
            }
            if let Some(runtime) = self.audio.audio_runtime.take() {
                std::mem::forget(runtime);
            }
            tracing::debug!("released audio with PulseAudio shutdown workaround");
            return;
        }

        // プロセス終了前に音声出力を確実に Drop し、ASIO の停止・後処理を走らせる。
        self.audio.draining_audio = None;
        self.play.active_play = None;
        self.audio.system_audio = None;
        self.audio.audio_runtime = None;
    }
}
