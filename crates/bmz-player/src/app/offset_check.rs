//! App side of the judge timing checker: it plays a generated chart in the
//! Select viewer, so that notes and presses take the same way as in any play.
//! The viewer puts the profile back when it closes, so nothing adjusted here is
//! saved.

use bmz_core::key_mode::PlayKeyModes;
use bmz_core::lane::KeyMode;
use bmz_gameplay::session::PlayState;

use super::*;
use crate::config::profile_config::{AssistOptionConfig, GaugeTypeConfig, KeyModeConversionConfig};
use crate::input::winit::physical_key_to_control;
use crate::offset_check as check;
use crate::screens::play_start::PlayStartOptions;
use crate::ui::offset_check::StartError;

/// Keys the check or the viewer uses. A lane bound to one of them does not
/// react while the check plays.
const CHECK_KEYS: [KeyCode; 8] = [
    KeyCode::ArrowLeft,
    KeyCode::ArrowRight,
    KeyCode::ArrowUp,
    KeyCode::ArrowDown,
    KeyCode::Escape,
    KeyCode::Space,
    KeyCode::F5,
    KeyCode::Home,
];

/// The play screen of a running check.
pub(super) struct OffsetCheckPlay {
    pub(super) dir: PathBuf,
    /// An abort that has not closed the viewer yet.
    closing: bool,
    /// Whether the session has been told that it is a check.
    session_set: bool,
    /// The BGM volume of the profile, for the clicks while they are wanted.
    bgm_volume: u32,
}

impl WinitApp {
    /// True from the start of the play screen until it is gone.
    pub(super) fn offset_check_playing(&self) -> bool {
        self.offset_check_play.is_some()
    }

    pub(super) fn offset_check_available(&self) -> bool {
        self.can_start_offset_check()
            && !self.ui.egui.as_ref().is_some_and(EguiLayer::profile_operations_busy)
    }

    fn can_start_offset_check(&self) -> bool {
        matches!(self.view_state(), AppViewState::Select)
            && !self.viewer_mode
            && !self.viewer_waiting
            && self.select_viewer.is_none()
            && self.offset_check_play.is_none()
            && self.play.active_play.is_none()
            && self.play.pending_play_start.is_none()
            && self.play.pending_decide.is_none()
            && self.play.play_ending.is_none()
            && self.play.practice_session.is_none()
            && self.play.active_course.is_none()
            && self.result.result_exit.is_none()
            && self.select.autoplay_folder.is_none()
            && self.select.course_builder.is_none()
            && !self.select.ir_battle.active
            && self.select.ir_battle.hold_started_at.is_none()
            && !self.select.ir_battle.loading
            && !self.select.select_exit_requested
            && self.jobs.profile_change.is_none()
            && self.jobs.dropped_replay.is_none()
            && self.deferred_boot.is_none()
            && !self.select_navigation_pending()
            && !self.renderer_recovery.pending()
            && !self.shutdown_requested.load(Ordering::SeqCst)
            && !self.arena_blocks_ordinary_play()
            && self.audio.system_audio.is_some()
            && self.boot.profile_config.cli_play.is_none()
    }

    /// Runs every frame: starts the play screen, feeds it the edited offset and
    /// cleans up after it.
    pub(super) fn sync_offset_check(&mut self) {
        if let Some(leftover) = self.offset_check_leftover.take() {
            self.offset_check_leftover = leftover.retry(Instant::now());
        }
        if let Some(play) = &self.offset_check_play {
            if self.select_viewer.is_none() {
                self.finish_offset_check_play();
            } else if play.closing {
                self.abort_offset_check();
                return;
            } else {
                self.update_offset_check_play();
                return;
            }
        }
        let available = self.offset_check_available();
        let in_select = matches!(self.view_state(), AppViewState::Select);
        let Some(egui) = self.ui.egui.as_mut() else { return };
        egui.set_offset_check_available(available);
        if let Some(mode) = egui.offset_check.starting() {
            let started = self.start_offset_check_play(mode);
            let Some(egui) = self.ui.egui.as_mut() else { return };
            match started {
                Ok(()) => egui.offset_check.started(),
                Err(error) => {
                    tracing::warn!(?error, "judge timing check did not start");
                    egui.offset_check.start_failed(error);
                }
            }
        } else if !in_select {
            // The dialog is modal, so it must not follow into another scene.
            egui.offset_check.close();
        }
    }

    fn start_offset_check_play(&mut self, mode: KeyMode) -> Result<(), StartError> {
        if self.audio.system_audio.is_none() {
            return Err(StartError::Audio);
        }
        if !self.offset_check_available() {
            return Err(StartError::Open);
        }
        let dir = check::temp_dir();
        // A pending retry must not delete the files written now.
        self.offset_check_leftover = None;
        check::remove_stale_dirs(&std::env::temp_dir(), std::process::id(), process_is_running);
        let path = check::write_chart(&dir, mode).map_err(|error| {
            tracing::warn!(%error, "failed to write the judge timing check chart");
            StartError::Open
        })?;
        let options = self.offset_check_options();
        // Set before the viewer starts, so that Discord keeps showing Select.
        let bgm_volume = self.boot.profile_config.audio_mix.bgm_volume;
        self.offset_check_play =
            Some(OffsetCheckPlay { dir, closing: false, session_set: false, bgm_volume });
        if let Err(error) = self.open_select_viewer_with(&path, Some(options)) {
            tracing::warn!(%error, "failed to open the judge timing check");
            self.return_from_select_viewer();
            self.discard_offset_check_files();
            return Err(StartError::Open);
        }
        // The working copy of the viewer: nothing adjusts an offset by itself,
        // no guide sound is added and the clicks, which are the music of the
        // chart, are off. Automatic adjustment is set for each key mode.
        let profile = &mut self.boot.profile_config;
        profile.activate_play_mode(PlayKeyModes::from_import(mode).input());
        profile.judge.visual_offset_auto_adjust = false;
        profile.sync_active_play_mode();
        profile.play.guide_se = false;
        profile.audio_mix.bgm_volume = 0;
        tracing::info!(key_mode = mode.as_str(), "judge timing check started");
        Ok(())
    }

    /// The viewer plays by itself; the check is played by the person.
    pub(super) fn adjust_offset_check_viewer_options(&mut self, options: &mut PlayStartOptions) {
        if self.offset_check_playing() {
            self.select.session_mode = SessionMode::Normal;
            options.session_mode = SessionMode::Normal;
            options.autoplay = false;
        }
    }

    /// The Select options, without anything that moves or removes notes.
    fn offset_check_options(&self) -> PlayStartOptions {
        let mut options = self.play_start_options();
        options.arrange = ArrangeOption::Normal;
        options.arrange_2p = ArrangeOption::Normal;
        options.double_option = DoubleOption::Off;
        options.key_mode_conversion = KeyModeConversionConfig::Off;
        options.assist = AssistOptionConfig::default();
        // A gauge that never ends a play before the chart does.
        options.gauge = Some(GaugeTypeConfig::Normal);
        options.course_gauge_override = None;
        options.gauge_auto_shift = GaugeAutoShiftConfig::Off;
        options.random_trainer_seed = None;
        options
    }

    fn update_offset_check_play(&mut self) {
        let Some(request) = self.ui.egui.as_ref().map(|egui| egui.offset_check.request()) else {
            return;
        };
        // Fades out like the viewer's Escape; the next frames find it gone.
        if request.is_some() {
            self.begin_viewer_exit_transition("judge timing check closed");
            return;
        }
        let Some(active_play) = &mut self.play.active_play else { return };
        if let Some(play) = &mut self.offset_check_play
            && !play.session_set
        {
            let ignored = CHECK_KEYS
                .into_iter()
                .filter_map(|code| physical_key_to_control(PhysicalKey::Code(code)))
                .collect();
            play.session_set = active_play.running.gameplay.edit(move |session| {
                session.use_for_offset_check(ignored);
            });
        }
        self.sync_offset_check_click();
        let Some(active_play) = &mut self.play.active_play else { return };
        if let Some(snapshot) = &self.play.last_play_snapshot
            && let Some(egui) = self.ui.egui.as_mut()
            && active_play.running.session.state == PlayState::Playing
        {
            egui.offset_check.presses(&snapshot.hit_error_ring);
        }
        // The value is shown once the notes flow.
        if active_play.running.session.state != PlayState::Playing {
            return;
        }
        let key_mode = active_play.running.session.key_modes().input();
        let Some(snapshot) = &self.play.last_play_snapshot else { return };
        // Measuring builds the skin state, so it is done until it succeeds once.
        let lanes = self
            .ui
            .egui
            .as_ref()
            .is_some_and(|egui| egui.offset_check.needs_lanes())
            .then(|| self.renderer.play_lane_extent(snapshot))
            .flatten();
        let Some(egui) = self.ui.egui.as_mut() else { return };
        let Some(visual_us) = egui.offset_check.play_update(lanes) else { return };
        // The working copy of the viewer. It is thrown away when it closes.
        self.boot.profile_config.activate_play_mode(key_mode);
        if self.boot.profile_config.judge.visual_offset_us != visual_us {
            self.boot.profile_config.judge.visual_offset_us = visual_us;
            self.boot.profile_config.sync_active_play_mode();
            self.sync_realtime_profile_settings();
        }
    }

    /// Follows the click checkbox through the BGM volume of the viewer's working
    /// copy.
    fn sync_offset_check_click(&mut self) {
        let (Some(play), Some(egui)) = (&self.offset_check_play, self.ui.egui.as_ref()) else {
            return;
        };
        let volume = if egui.offset_check.click_sound() { play.bgm_volume } else { 0 };
        if self.boot.profile_config.audio_mix.bgm_volume == volume {
            return;
        }
        self.boot.profile_config.audio_mix.bgm_volume = volume;
        self.sync_realtime_profile_settings();
        // Clicks are scheduled 100 ms ahead at most, and later ones take the new
        // volume. Those already with the engine are silenced there.
        if volume == 0
            && let Some(active_play) = &self.play.active_play
            && let Some(snapshot) = &self.play.last_play_snapshot
        {
            let clicks = &active_play.running.session.chart.bgm_events;
            for click in check::clicks_near(clicks, snapshot.time) {
                active_play.running.audio.engine.set_sound_volume(click.sound, 0.0);
            }
        }
    }

    /// Arrows change the value; the viewer's seek, pause and
    /// reload would restart the sound. Escape is left to the viewer.
    pub(super) fn capture_offset_check_key(&mut self, event: &Stroke) -> bool {
        if !self.offset_check_playing() || event.state != ElementState::Pressed {
            return false;
        }
        let PhysicalKey::Code(code) = event.physical_key else { return false };
        match code {
            KeyCode::ArrowLeft | KeyCode::ArrowRight | KeyCode::ArrowUp | KeyCode::ArrowDown => {
                if let Some(egui) = self.ui.egui.as_mut() {
                    egui.offset_check.key(code);
                }
                true
            }
            KeyCode::Space | KeyCode::F5 | KeyCode::Home => true,
            _ => false,
        }
    }

    /// Closes a running check at once. A value already decided is still
    /// offered for applying; anything else is dropped.
    pub(super) fn abort_offset_check(&mut self) {
        let Some(play) = &mut self.offset_check_play else { return };
        let retrying = std::mem::replace(&mut play.closing, true);
        tracing::info!(retrying, "judge timing check interrupted");
        if !self.finish_viewer_exit("judge timing check interrupted") && retrying {
            self.return_from_select_viewer();
        }
        // While the viewer is still there the check stays, and the next frame
        // tries again.
        if self.select_viewer.is_none() {
            self.finish_offset_check_play();
        }
    }

    /// The viewer is closed and the profile is back.
    fn finish_offset_check_play(&mut self) {
        self.discard_offset_check_files();
        if let Some(egui) = self.ui.egui.as_mut() {
            egui.offset_check.play_ended();
        }
    }

    pub(super) fn discard_offset_check_files(&mut self) {
        if let Some(play) = self.offset_check_play.take() {
            self.offset_check_leftover = check::Leftover::remove(play.dir, Instant::now());
        }
    }
}

#[cfg(windows)]
fn process_is_running(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_INVALID_PARAMETER, GetLastError, STILL_ACTIVE,
    };
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    // SAFETY: the handle is checked before use and closed once.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            // Only an unknown PID is surely gone.
            return GetLastError() != ERROR_INVALID_PARAMETER;
        }
        let mut code = 0;
        let queried = GetExitCodeProcess(process, &mut code) != 0;
        CloseHandle(process);
        !queried || code == STILL_ACTIVE as u32
    }
}

/// Without a way to ask, the folder is kept.
#[cfg(not(windows))]
fn process_is_running(pid: u32) -> bool {
    !cfg!(target_os = "linux") || Path::new(&format!("/proc/{pid}")).exists()
}
