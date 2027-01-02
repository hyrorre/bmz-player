use super::*;

impl WinitApp {
    pub(in crate::app) fn render_current_scene(
        &mut self,
        song_scan_status: Option<&str>,
    ) -> Option<SceneFrameProfileSample> {
        if self.scene_skin_entry_loading() {
            self.sync_select_maintenance_gate();
            // Keep the last scene image and draw egui's animated loading indicator.
            // Do not run the old skin's callbacks against the next scene's state.
            let notify = self.uses_wayland_frame_callbacks();
            let window = self.window.as_deref();
            let status = self.renderer.render_last_plan_with_pre_present_notify(|| {
                if notify && let Some(window) = window {
                    window.pre_present_notify();
                }
            });
            self.frame.record_surface_status(Instant::now(), status.as_ref().ok().copied());
            log_render_status(status);
            return None;
        }
        let select_view = matches!(self.view_state(), AppViewState::Select);
        let decide_view = matches!(self.view_state(), AppViewState::Decide);
        let play_view = matches!(self.view_state(), AppViewState::Play);
        let result_view = matches!(self.view_state(), AppViewState::Result);
        let profiling_select = select_view
            && tracing::enabled!(target: "bmz_player::select_profile", tracing::Level::DEBUG);
        let profiling_decide = decide_view
            && tracing::enabled!(target: "bmz_player::decide_profile", tracing::Level::DEBUG);
        let profiling_play = play_view
            && tracing::enabled!(target: "bmz_player::play_profile", tracing::Level::DEBUG);
        let profiling_result = result_view
            && tracing::enabled!(target: "bmz_player::result_profile", tracing::Level::DEBUG);
        if select_view && !self.viewer_waiting {
            self.refresh_visible_select_folder_summaries();
            self.poll_select_asset_loads();
            self.sync_select_stage_texture();
            self.sync_select_backbmp_texture();
            self.sync_select_banner_texture();
            self.sync_select_preview_audio();
            self.update_select_preview_fade();
        }
        self.sync_select_row_banners(select_view && !self.viewer_waiting);
        self.start_scene_timers_before_snapshot(select_view, result_view);
        let snapshot_start = Instant::now();
        let mut scene = self.scene_snapshot();
        let overlay = self.build_overlay_snapshot(song_scan_status);
        self.apply_overlay_to_scene(&mut scene, overlay);
        if let Some(play) = &self.play.active_play {
            let spectrum = play.running.audio.engine.spectrum();
            let enabled = play_view
                && self.renderer.play_skin_document().is_some_and(|document| {
                    document
                        .qwilight_visualizer
                        .iter()
                        .any(|v| v.kind == bmz_render::skin::QwilightVisualizerKind::Spectrum)
                });
            spectrum.set_enabled(enabled);
            if let AppSceneSnapshot::Play(snapshot) = &mut scene {
                snapshot.audio_spectrum = spectrum.bands();
            }
        }
        if let AppSceneSnapshot::Play(snapshot) = &mut scene {
            if !snapshot.autoplay
                && !snapshot.replay_playback
                && let Some(input) = &self.play.play_option_input
            {
                for (side, lane) in [bmz_core::lane::Lane::Scratch, bmz_core::lane::Lane::Scratch2]
                    .into_iter()
                    .enumerate()
                {
                    if !snapshot.auto_note_lanes[lane.index()] {
                        snapshot.analog_rotation[side] = input.analog_rotation[side];
                    }
                }
            }
            snapshot.stagefile_override = self.draw_play_presentation(
                snapshot.ready_elapsed_time.is_some() || snapshot.seamless_play_entry,
            );
        }
        let snapshot_us = snapshot_start.elapsed().as_micros();
        let scene_kind = scene_kind(&scene);
        let detail_frame = if let AppSceneSnapshot::Select(snapshot) = &scene {
            snapshot.detail_options.as_ref().filter(|panel| panel.menu_geometry.is_some()).map(
                |panel| {
                    (Arc::clone(panel), snapshot.detail_options_scroll, snapshot.option_panel_time)
                },
            )
        } else {
            None
        };
        self.submit_manual_screenshot(&scene);
        let plan_start = Instant::now();
        self.renderer.prepare_scene(scene);
        self.collect_select_row_banner_textures();
        if play_view && let Some(play) = &mut self.play.active_play {
            // The skin has now consumed the frame, even if presentation must retry.
            play.running.gameplay.acknowledge_skin_events();
            crate::video_bga::update_video_bga_sample_sizes(
                &self.renderer,
                &mut play.running.video_bga_decoders,
            );
        }
        let plan_us = plan_start.elapsed().as_micros();
        self.apply_skin_lua_effects(scene_kind);
        self.update_meta_image_animations(scene_kind);
        let video_start = Instant::now();
        let video_profile = self.update_current_skin_video_sources(
            profiling_select || profiling_decide || profiling_play || profiling_result,
        );
        let video_us = video_start.elapsed().as_micros();
        self.update_window_title_for_scene(scene_kind);
        if let (Some(path), Some(exit_after_frames)) =
            (&self.smoke.smoke_screenshot_path, self.smoke.smoke_exit_after_frames)
            && self.smoke.rendered_frames.saturating_add(1) >= exit_after_frames
        {
            self.renderer.request_screenshot(path.clone());
        }
        let render_start = Instant::now();
        let notify = self.uses_wayland_frame_callbacks();
        let window = self.window.as_deref();
        let render_status = self.renderer.render_last_plan_with_pre_present_notify(|| {
            if notify && let Some(window) = window {
                // winit 0.30's Wayland frame callback gates redraws, while input
                // and user events remain dispatchable between display refreshes.
                window.pre_present_notify();
            }
        });
        let render_us = plan_us + render_start.elapsed().as_micros();
        let frame_timings = self.renderer.last_frame_timings();
        if profiling_select {
            tracing::trace!(target: "bmz_player::select_profile", render_us,
                ?frame_timings, "select frame timings");
        }
        let surface_status = render_status.as_ref().ok().copied();
        if surface_status == Some(RenderSurfaceStatus::Rendered) {
            self.select.detail_options.last_presented = detail_frame;
            if select_view
                && let Some(session) = &mut self.integrations.external_folders
                && session.menu_presented(&self.select.folder_stack, self.select.selected_index)
            {
                self.select.list_loader.discard_buffered_input();
            }
        }
        self.frame.record_surface_status(Instant::now(), surface_status);
        if play_view && surface_status == Some(RenderSurfaceStatus::Rendered) {
            self.record_viewer_seek_present();
        }
        if first_present(surface_status, &mut self.smoke.first_present_logged) {
            // The window of an update that started this process can close now that this
            // window is on screen.
            #[cfg(target_os = "linux")]
            crate::update::linux_tar::signal_ready();
            // Start the notice after the first present so slow skin or audio startup cannot hide it.
            if self.renderer.requested_backend() == bmz_render::WgpuBackend::Gl
                && let Some(effective) = self
                    .renderer
                    .effective_backend()
                    .filter(|backend| *backend != bmz_render::WgpuBackend::Gl)
            {
                let text = Localizer::new(self.boot.profile_config.ui.locale());
                let mut args = FluentArgs::new();
                args.set("backend", effective.label());
                self.show_left_overlay_toast(text.format("renderer-opengl-fallback", &args));
            }
            tracing::info!(
                startup_to_first_present_ms = self.smoke.startup_started_at.elapsed().as_millis(),
                "first surface frame presented"
            );
            if let Some(phase) = self.smoke.first_present_phase.take() {
                phase.complete();
            }
            self.skin.skin_pipeline.start_initial_result_decode();
            self.skin.skin_catalog.start();
        }
        self.arm_select_scene_timers_after_render(select_view, surface_status);
        self.log_pending_skin_render_probe(
            scene_kind,
            surface_status,
            snapshot_us,
            video_us,
            render_us,
            frame_timings,
        );
        log_render_status(render_status);
        let profile_kind = if profiling_select {
            Some(FrameProfileKind::Select)
        } else if profiling_decide {
            Some(FrameProfileKind::Decide)
        } else if profiling_play {
            Some(FrameProfileKind::Play)
        } else if profiling_result {
            Some(FrameProfileKind::Result)
        } else {
            None
        };
        frame_profile_sample(
            profile_kind,
            video_us,
            video_profile,
            snapshot_us,
            render_us,
            frame_timings,
        )
    }

    pub(super) fn uses_wayland_frame_callbacks(&self) -> bool {
        use winit::raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
        !crate::cli::latency_legacy_wayland_present_enabled()
            && self.window.as_ref().is_some_and(|window| {
                let wayland = window
                    .display_handle()
                    .is_ok_and(|handle| matches!(handle.as_raw(), RawDisplayHandle::Wayland(_)));
                wayland_frame_callback_required(
                    wayland,
                    self.renderer.surface_presentation_status().map(|status| status.effective_mode),
                )
            })
    }

    fn log_pending_skin_render_probe(
        &mut self,
        scene_kind: AppSceneKind,
        render_status: Option<RenderSurfaceStatus>,
        snapshot_us: u128,
        video_us: u128,
        render_us: u128,
        frame_timings: Option<bmz_render::renderer::RenderFrameTimings>,
    ) {
        let Some(probe) = self.skin.pending_skin_render_probe.take() else {
            return;
        };
        let expected_scene = match probe.kind {
            SkinKind::Select => AppSceneKind::Select,
            SkinKind::Decide => AppSceneKind::Decide,
            SkinKind::Play => AppSceneKind::Play,
            SkinKind::Result => AppSceneKind::Result,
        };
        if expected_scene != scene_kind {
            self.skin.pending_skin_render_probe = Some(probe);
            return;
        }
        let timings = frame_timings.unwrap_or_default();
        tracing::debug!(
            kind = ?probe.kind,
            generation = probe.generation,
            scene = ?scene_kind,
            status = ?render_status,
            since_apply_us = instant_elapsed_us_u64(probe.applied_at),
            snapshot_us,
            video_us,
            render_us,
            plan_us = timings.plan_us,
            draw_us = timings.draw_us,
            text_us = timings.text_us,
            geometry_us = timings.geometry_us,
            upload_us = timings.upload_us,
            submit_us = timings.submit_us,
            surface_us = timings.surface_us,
            bind_us = timings.bind_us,
            encode_us = timings.encode_us,
            queue_us = timings.queue_us,
            present_us = timings.present_us,
            commands = timings.commands,
            steps = timings.steps,
            rect_steps = timings.rect_steps,
            image_steps = timings.image_steps,
            text_steps = timings.text_steps,
            rect_instances = timings.rect_instances,
            image_instances = timings.image_instances,
            text_instances = timings.text_instances,
            "skin reload first render timings"
        );
    }
}

fn wayland_frame_callback_required(wayland: bool, effective_mode: Option<&str>) -> bool {
    // Preserve explicitly unthrottled Mailbox/Immediate behavior and all other
    // window backends. Decide from the actual display and actual present mode.
    wayland && matches!(effective_mode, Some("Fifo" | "FifoRelaxed"))
}

fn log_render_status(render_status: Result<RenderSurfaceStatus>) {
    match render_status {
        Ok(RenderSurfaceStatus::Rendered)
        | Ok(RenderSurfaceStatus::SkippedNoSurface)
        | Ok(RenderSurfaceStatus::Recovering)
        | Ok(RenderSurfaceStatus::SkippedZeroSize) => {}
        Ok(RenderSurfaceStatus::Reconfigured) => {
            tracing::debug!("renderer surface reconfigured");
        }
        Ok(RenderSurfaceStatus::TimedOut) => {
            tracing::debug!("renderer surface acquisition timed out");
        }
        Err(error) => {
            tracing::error!(%error, "failed to present render scene");
        }
    }
}

fn frame_profile_sample(
    kind: Option<FrameProfileKind>,
    video_us: u128,
    video_profile: SkinVideoFrameProfile,
    snapshot_us: u128,
    render_us: u128,
    render_timings: Option<bmz_render::renderer::RenderFrameTimings>,
) -> Option<SceneFrameProfileSample> {
    let kind = kind?;
    Some(SceneFrameProfileSample {
        kind,
        video_us,
        video_profile,
        snapshot_us,
        render_us,
        render_timings,
    })
}

/// Whether `status` is the first frame that reached the screen. A frame that could not be
/// presented (a lost surface that is being configured again, for example) does not count.
fn first_present(status: Option<RenderSurfaceStatus>, presented: &mut bool) -> bool {
    let first = status == Some(RenderSurfaceStatus::Rendered) && !*presented;
    *presented |= first;
    first
}

#[cfg(test)]
mod presentation_tests {
    use super::*;

    #[test]
    fn only_the_first_presented_frame_counts() {
        let mut presented = false;
        let firsts: Vec<bool> = [
            Some(RenderSurfaceStatus::Recovering),
            Some(RenderSurfaceStatus::Reconfigured),
            None,
            Some(RenderSurfaceStatus::Rendered),
            Some(RenderSurfaceStatus::SkippedZeroSize),
            Some(RenderSurfaceStatus::Rendered),
        ]
        .into_iter()
        .map(|status| first_present(status, &mut presented))
        .collect();
        assert_eq!(firsts, [false, false, false, true, false, false]);
    }

    #[test]
    fn only_wayland_fifo_modes_request_frame_callbacks() {
        for (wayland, mode, expected) in [
            (true, Some("Fifo"), true),
            (true, Some("FifoRelaxed"), true),
            (true, Some("Mailbox"), false),
            (true, Some("Immediate"), false),
            (true, None, false),
            (false, Some("Fifo"), false),
            (false, Some("FifoRelaxed"), false),
        ] {
            assert_eq!(wayland_frame_callback_required(wayland, mode), expected);
        }
    }
}
