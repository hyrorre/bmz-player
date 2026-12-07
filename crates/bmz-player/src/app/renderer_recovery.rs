//! Recreates the renderer on the same window after its GPU device or window
//! surface fails, instead of ending the process.
//!
//! Nothing can be drawn until a new renderer exists, so the scene on screen is
//! left the moment the failure is detected, the way a cancel would leave it:
//! Decide, Play and practice return to Select without a result, and Result
//! returns to Select (its score is already saved). A result save that had
//! already started is kept. A profile switch is cancelled too, and ends once
//! its workers stop. While the recreation waits for a retry, a play started by
//! input is cancelled the same way, no profile switch starts, scene skins are
//! not loaded and external viewer commands wait. Select loads its skin once
//! the renderer is back. Repeated failures still end in the orderly shutdown
//! with the surface error dialog.

use super::*;
use bmz_render::renderer::{SurfaceFailure, SurfaceFailureKind};

/// Recreations admitted within `RECREATION_WINDOW`. A device that keeps failing
/// falls back to the shutdown dialog instead of a recreate loop.
const MAX_RECREATIONS: usize = 3;
const RECREATION_WINDOW: Duration = Duration::from_secs(60);
/// Attempts per failure; a driver reset can take a moment to finish.
const MAX_ATTEMPTS: u32 = 3;
const RETRY_INTERVAL: Duration = Duration::from_secs(1);

struct RecoveryEpisode {
    failure: SurfaceFailure,
    attempts: u32,
    retry_at: Instant,
}

/// `--simulate-device-loss`: loses the device at a fixed interval of
/// presenting time, so the budget and its shutdown dialog can be reached too.
struct SimulatedDeviceLoss {
    interval: Duration,
    next_at: Option<Instant>,
}

/// Bounds renderer recreation: how often it may happen and how long one
/// failure may be retried.
#[derive(Default)]
pub(super) struct RendererRecovery {
    recent: VecDeque<(Instant, SurfaceFailureKind)>,
    episode: Option<RecoveryEpisode>,
    simulated_loss: Option<SimulatedDeviceLoss>,
    /// External viewer Play/Stop requests received while recreation is pending,
    /// in arrival order.
    deferred_viewer_commands: Vec<crate::viewer_ipc::ViewerCommand>,
}

impl RendererRecovery {
    pub(super) fn new(simulated_loss_interval: Option<Duration>) -> Self {
        Self {
            simulated_loss: simulated_loss_interval
                .map(|interval| SimulatedDeviceLoss { interval, next_at: None }),
            ..Self::default()
        }
    }

    /// The interval counts from the first presenting frame and restarts after
    /// each loss; nothing is due while a recreation is pending.
    fn simulated_loss_due(&mut self, presenting: bool, now: Instant) -> bool {
        let Some(simulation) = &mut self.simulated_loss else {
            return false;
        };
        if !presenting || self.episode.is_some() {
            return false;
        }
        let due_at = *simulation.next_at.get_or_insert(now + simulation.interval);
        if now < due_at {
            return false;
        }
        simulation.next_at = Some(now + simulation.interval);
        true
    }

    /// Starts recovering from `failure`, or returns the message for the
    /// shutdown dialog when the budget is spent. A configuration that kept
    /// failing gets one recreation per window: a new device rarely fixes it.
    pub(super) fn begin(&mut self, failure: SurfaceFailure, now: Instant) -> Result<(), String> {
        while self
            .recent
            .front()
            .is_some_and(|(at, _)| now.saturating_duration_since(*at) >= RECREATION_WINDOW)
        {
            self.recent.pop_front();
        }
        let repeated_configure_failure = failure.kind == SurfaceFailureKind::ConfigureExhausted
            && self.recent.iter().any(|(_, kind)| *kind == SurfaceFailureKind::ConfigureExhausted);
        if self.recent.len() >= MAX_RECREATIONS || repeated_configure_failure {
            return Err(format!(
                "{}; the renderer was already recreated {} times in the last {} seconds",
                failure.message,
                self.recent.len(),
                RECREATION_WINDOW.as_secs(),
            ));
        }
        self.recent.push_back((now, failure.kind));
        self.episode = Some(RecoveryEpisode { failure, attempts: 0, retry_at: now });
        Ok(())
    }

    pub(super) fn pending(&self) -> bool {
        self.episode.is_some()
    }

    pub(super) fn retry_deadline(&self) -> Option<Instant> {
        self.episode.as_ref().map(|episode| episode.retry_at)
    }

    pub(super) fn due(&self, now: Instant) -> bool {
        self.episode.as_ref().is_some_and(|episode| now >= episode.retry_at)
    }

    /// Schedules another attempt, or returns the shutdown message after the last.
    pub(super) fn attempt_failed(&mut self, error: &str, now: Instant) -> Option<String> {
        let episode = self.episode.as_mut()?;
        episode.attempts += 1;
        if episode.attempts < MAX_ATTEMPTS {
            episode.retry_at = now + RETRY_INTERVAL;
            return None;
        }
        let episode = self.episode.take()?;
        Some(format!(
            "{}; renderer recreation failed {} times: {error}",
            episode.failure.message, episode.attempts
        ))
    }

    pub(super) fn succeeded(&mut self) -> Option<SurfaceFailure> {
        self.episode.take().map(|episode| episode.failure)
    }

    pub(super) fn defer_viewer_command(&mut self, command: crate::viewer_ipc::ViewerCommand) {
        self.deferred_viewer_commands.push(command);
    }

    fn take_deferred_viewer_commands(&mut self) -> Vec<crate::viewer_ipc::ViewerCommand> {
        std::mem::take(&mut self.deferred_viewer_commands)
    }
}

impl WinitApp {
    /// Presentation stopped for good when `take_surface_failure` reports; the
    /// event loop calls this before building each frame.
    pub(super) fn update_surface_recovery(&mut self, event_loop: &ActiveEventLoop) {
        let presenting = self.renderer.gpu_attached();
        if self.renderer_recovery.simulated_loss_due(presenting, Instant::now()) {
            self.renderer.simulate_device_loss(crate::cli::SIMULATE_DEVICE_LOSS_ARG);
        }
        if self.renderer.surface_drawing_suspended()
            && let Some(window) = &self.window
        {
            let size = window.inner_size();
            self.renderer.update_surface_physical_size(SurfaceSize {
                width: size.width,
                height: size.height,
            });
        }
        if self.renderer.retry_surface_configuration(Instant::now()) {
            self.refresh_skin_screen_size();
            self.update_search_ime_cursor_area();
            self.frame.request_immediate_frame();
        }
        if let Some(failure) = self.renderer.take_surface_failure() {
            self.begin_renderer_recovery(failure);
        }
        // Input handled since the last frame may have started a play.
        self.cancel_play_started_during_renderer_recovery();
        self.poll_result_saves_left_by_renderer_loss();
        if self.renderer_recovery.due(Instant::now()) {
            self.recreate_renderer(event_loop.owned_display_handle());
        }
    }

    /// Drawing has no target: the surface is recovering or the renderer waits
    /// for recreation.
    pub(super) fn presentation_suspended(&self) -> bool {
        self.renderer.surface_drawing_suspended() || self.renderer_recovery.pending()
    }

    /// The renderer's own configure retry or the next recreation attempt.
    pub(super) fn presentation_retry_deadline(&self) -> Option<Instant> {
        match (self.renderer.surface_retry_deadline(), self.renderer_recovery.retry_deadline()) {
            (Some(surface), Some(recreation)) => Some(surface.min(recreation)),
            (surface, recreation) => surface.or(recreation),
        }
    }

    pub(super) fn begin_renderer_recovery(&mut self, failure: SurfaceFailure) {
        let physical_size = self.window.as_ref().map(|window| window.inner_size());
        tracing::error!(kind = ?failure.kind, error = %failure.message, ?physical_size, "renderer presentation failed");
        if self.window.is_none() {
            self.request_surface_failure_shutdown(failure.message);
            return;
        }
        match self.renderer_recovery.begin(failure, Instant::now()) {
            Ok(()) => {
                tracing::warn!("recreating the renderer on the existing window");
                // Loads already in flight would upload to the failed device.
                self.forget_renderer_textures();
                // Before any attempt: a failed one leaves frames running until
                // the retry, and a play must not finish or save in between.
                self.leave_scene_for_renderer_recovery();
                // Its Select skin went to the failed device under a generation
                // that was just superseded, so a switch would wait forever.
                self.cancel_profile_change_for_renderer_recovery();
            }
            Err(message) => self.request_surface_failure_shutdown(message),
        }
    }

    /// A play that is running, loading or about to start, or a result on
    /// screen. Each would advance or start another play without a renderer.
    fn scene_needs_leaving_for_renderer_recovery(&self) -> bool {
        self.play.pending_decide.is_some()
            || self.play.active_play.is_some()
            || self.play.pending_play_start.is_some()
            || self.play.pending_play_preload.is_some()
            || self.play.preloaded_play_session.is_some()
            || self.play.pending_course_stage_launch.is_some()
            || self.play.active_course.is_some()
            || self.play.practice_session.is_some()
            || self.select.autoplay_folder.is_some()
            || (!self.viewer_mode
                && (self.result.finished_play.is_some() || self.result.finished_course.is_some()))
    }

    /// Leaves the scene the way a cancel would and reports whether there was
    /// one to leave. A result save that already started keeps running and is
    /// waited for at exit; a play that had not settled is not saved.
    pub(super) fn leave_scene_for_renderer_recovery(&mut self) -> bool {
        if !self.scene_needs_leaving_for_renderer_recovery() {
            return false;
        }
        let scene = self.current_scene_kind();
        tracing::info!(?scene, "leaving the scene for renderer recovery");
        if let Some(save) =
            self.play.active_play.as_mut().and_then(|active| active.running.pending_finished.take())
        {
            self.play.result_saves_left_by_renderer_loss.push(save);
        }
        if self.play.practice_session.is_some() {
            self.leave_practice();
        }
        if self.scene_needs_leaving_for_renderer_recovery() {
            // Also ends a course or folder autoplay between its charts.
            self.abort_pending_play_start();
        }
        // A finished play whose ending was cut short still holds its result.
        if !self.viewer_mode
            && (self.result.finished_play.is_some() || self.result.finished_course.is_some())
        {
            self.leave_result();
        }
        true
    }

    /// While recreation is pending, a play started by input is cancelled before
    /// it can advance.
    pub(super) fn cancel_play_started_during_renderer_recovery(&mut self) {
        if self.renderer_recovery.pending() && self.leave_scene_for_renderer_recovery() {
            tracing::warn!("cancelled a play started while the renderer is being recreated");
        }
    }

    /// Drops kept result saves once they finish, so Select shows their records.
    pub(super) fn poll_result_saves_left_by_renderer_loss(&mut self) {
        if self.play.result_saves_left_by_renderer_loss.is_empty() {
            return;
        }
        let before = self.play.result_saves_left_by_renderer_loss.len();
        self.play.result_saves_left_by_renderer_loss.retain(|save| match save.try_recv() {
            Ok(None) => true,
            Ok(Some(_)) => {
                tracing::info!("play result save kept through renderer recovery completed");
                false
            }
            Err(error) => {
                tracing::error!(%error, "play result save kept through renderer recovery failed");
                false
            }
        });
        if self.play.result_saves_left_by_renderer_loss.len() < before
            && !self.viewer_mode
            && self.current_scene_kind() == AppSceneKind::Select
        {
            self.reload_select_items();
        }
    }

    pub(super) fn recreate_renderer(&mut self, display: winit::event_loop::OwnedDisplayHandle) {
        let Some(window) = self.window.clone() else {
            return;
        };
        let size = window.inner_size();
        let topmost = super::swapchain_topmost::SwapchainTopmostSuspension::begin(&window);
        let result = self.renderer.recreate_surface(
            Arc::clone(&window),
            display,
            SurfaceSize { width: size.width, height: size.height },
        );
        drop(topmost);
        match result {
            Ok(()) => {
                let failure = self.renderer_recovery.succeeded();
                self.restore_after_renderer_recreation(failure.map(|failure| failure.kind));
            }
            Err(error) => {
                let error = format_error_chain(&error);
                match self.renderer_recovery.attempt_failed(&error, Instant::now()) {
                    Some(message) => self.request_surface_failure_shutdown(message),
                    None => tracing::warn!(
                        %error,
                        retry_ms = RETRY_INTERVAL.as_millis(),
                        "renderer recreation failed; retry scheduled"
                    ),
                }
            }
        }
    }

    fn request_surface_failure_shutdown(&mut self, message: String) {
        tracing::error!(error = %message, "renderer recovery failed; requesting orderly shutdown");
        self.surface_error = Some(message);
        self.shutdown_requested.store(true, Ordering::SeqCst);
    }

    /// Drops every reference to textures of the failed device. Skins load
    /// again from their CPU caches; no in-flight load or prewarm can install.
    fn forget_renderer_textures(&mut self) {
        self.skin.skin_pipeline.forget_gpu_textures();
        self.skin.result_skin_prewarm = None;
        self.skin.select_skin_prewarm = None;
        self.skin.scene_entry_waits.clear();
        self.skin.skin_video_sources.clear();
        self.skin.last_play_skin_signature = None;
        self.skin.last_result_skin_signature = None;
        self.select.slider_drag = SkinSliderDrag::Idle;
        self.renderer.set_select_skin_context(SkinContext::default());
        self.sync_detail_menu_order();
        self.renderer.set_decide_skin_context(SkinContext::default());
        self.renderer.set_play_skin_context(SkinContext::default(), false);
        self.renderer.set_result_skin_context(SkinContext::default());
        // Both keep their decoded images and upload them again when next shown.
        self.select.select_assets.row_banners.deactivate();
        for slot in
            [SelectMetaImageSlot::Stage, SelectMetaImageSlot::Backbmp, SelectMetaImageSlot::Banner]
        {
            self.select.select_assets.invalidate_meta_image_upload(slot);
        }
    }

    fn restore_after_renderer_recreation(&mut self, kind: Option<SurfaceFailureKind>) {
        // Uploads during a failed attempt went nowhere; start every load again.
        self.forget_renderer_textures();
        if let Some(egui) = &mut self.ui.egui {
            egui.restore_textures_after_renderer_recreation();
        }
        let scene = self.current_scene_kind();
        tracing::info!(?kind, ?scene, "renderer recreated; reloading skins");
        // The scene was left when the failure was detected. Leaving one here
        // loads Select on the way out; a waiting Viewer shows no Select skin.
        if !self.leave_scene_for_renderer_recovery() && !self.viewer_mode {
            self.reload_skin_for_scene_entry(SkinKind::Select);
        }
        self.refresh_skin_screen_size();
        self.update_search_ime_cursor_area();
        let text = Localizer::new(self.boot.profile_config.ui.locale());
        // The scene the player was in was left for them, so keep the reason readable.
        self.show_left_overlay_toast_for(
            text.text("toast-renderer-recreated"),
            LEFT_OVERLAY_DETAIL_TOAST_DURATION,
        );
        // Editor requests that arrived during the wait load on the new device.
        for command in self.renderer_recovery.take_deferred_viewer_commands() {
            self.run_viewer_command(command);
        }
        self.frame.request_immediate_frame();
        self.request_redraw();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failure(kind: SurfaceFailureKind) -> SurfaceFailure {
        SurfaceFailure { kind, message: format!("{kind:?}: injected") }
    }

    #[test]
    fn recreations_are_bounded_per_window_and_the_window_slides() {
        let mut recovery = RendererRecovery::default();
        let start = Instant::now();
        for index in 0..MAX_RECREATIONS as u32 {
            let now = start + Duration::from_secs(index.into());
            recovery.begin(failure(SurfaceFailureKind::DeviceLost), now).unwrap();
            assert!(recovery.due(now));
            assert_eq!(recovery.succeeded().unwrap().kind, SurfaceFailureKind::DeviceLost);
            assert!(!recovery.pending());
        }
        let error = recovery
            .begin(failure(SurfaceFailureKind::SurfaceLost), start + Duration::from_secs(10))
            .unwrap_err();
        assert!(error.contains("SurfaceLost: injected"));
        assert!(error.contains("recreated 3 times"));
        assert!(!recovery.pending());
        // The first recreation leaves the window; one more is admitted.
        recovery.begin(failure(SurfaceFailureKind::DeviceLost), start + RECREATION_WINDOW).unwrap();
    }

    #[test]
    fn configure_exhaustion_is_recreated_once_per_window() {
        let mut recovery = RendererRecovery::default();
        let start = Instant::now();
        recovery.begin(failure(SurfaceFailureKind::ConfigureExhausted), start).unwrap();
        recovery.succeeded();
        recovery.begin(failure(SurfaceFailureKind::DeviceLost), start).unwrap();
        recovery.succeeded();
        assert!(
            recovery
                .begin(
                    failure(SurfaceFailureKind::ConfigureExhausted),
                    start + Duration::from_secs(1)
                )
                .is_err()
        );
        recovery
            .begin(failure(SurfaceFailureKind::ConfigureExhausted), start + RECREATION_WINDOW)
            .unwrap();
    }

    #[test]
    fn simulated_losses_repeat_only_while_presenting() {
        let interval = Duration::from_secs(5);
        let mut recovery = RendererRecovery::new(Some(interval));
        let start = Instant::now();
        assert!(!recovery.simulated_loss_due(false, start));
        assert!(!recovery.simulated_loss_due(true, start));
        assert!(!recovery.simulated_loss_due(true, start + interval - Duration::from_millis(1)));
        assert!(recovery.simulated_loss_due(true, start + interval));
        recovery.begin(failure(SurfaceFailureKind::DeviceLost), start + interval).unwrap();
        assert!(!recovery.simulated_loss_due(true, start + interval * 3));
        recovery.succeeded();
        assert!(recovery.simulated_loss_due(true, start + interval * 3));
        assert!(!RendererRecovery::default().simulated_loss_due(true, start + interval * 9));
    }

    #[test]
    fn failed_attempts_are_spaced_and_bounded() {
        let mut recovery = RendererRecovery::default();
        let start = Instant::now();
        recovery.begin(failure(SurfaceFailureKind::DeviceLost), start).unwrap();
        assert_eq!(recovery.retry_deadline(), Some(start));
        let mut now = start;
        for _ in 1..MAX_ATTEMPTS {
            assert!(recovery.due(now));
            assert!(recovery.attempt_failed("adapter unavailable", now).is_none());
            assert!(!recovery.due(now + RETRY_INTERVAL - Duration::from_millis(1)));
            now += RETRY_INTERVAL;
            assert_eq!(recovery.retry_deadline(), Some(now));
        }
        let message = recovery.attempt_failed("adapter unavailable", now).unwrap();
        assert!(message.contains("DeviceLost: injected"));
        assert!(message.contains("failed 3 times: adapter unavailable"));
        assert!(!recovery.pending());
        assert!(recovery.attempt_failed("late", now).is_none());
    }

    #[test]
    fn viewer_commands_wait_in_arrival_order_and_are_handed_over_once() {
        use crate::viewer_ipc::ViewerCommand;
        let mut recovery = RendererRecovery::default();
        recovery.begin(failure(SurfaceFailureKind::DeviceLost), Instant::now()).unwrap();
        let play = ViewerCommand::Play {
            path: "chart.bms".into(),
            measure: 3,
            battle: false,
            play_overrides: Default::default(),
            window_overrides: Default::default(),
        };
        recovery.defer_viewer_command(ViewerCommand::Stop);
        recovery.defer_viewer_command(play.clone());
        recovery.succeeded();
        assert_eq!(recovery.take_deferred_viewer_commands(), vec![ViewerCommand::Stop, play]);
        assert!(recovery.take_deferred_viewer_commands().is_empty());
    }
}
