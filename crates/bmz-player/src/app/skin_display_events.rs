//! beatoraja screen-mode and VSync buttons, shared by the four gameplay scenes.
use super::*;
use crate::config::app_config::{VideoConfig, VsyncModeConfig};
use bmz_render::snapshot::SkinDisplayOptions;

/// The two-state buttons must not forget the user's borderless, adaptive
/// or fast mode when toggled twice during a session.
#[derive(Default)]
pub(super) struct SkinDisplayToggles {
    windowed: Option<WindowMode>,
    synced: Option<VsyncModeConfig>,
}

pub(super) fn skin_display_options(video: &VideoConfig) -> SkinDisplayOptions {
    SkinDisplayOptions {
        exclusive_fullscreen: video.mode == WindowMode::ExclusiveFullscreen,
        vsync_off: video.vsync_mode == VsyncModeConfig::VsyncOff,
    }
}

impl SkinDisplayToggles {
    fn toggle(&mut self, video: &mut VideoConfig, id: i32) -> bool {
        match id {
            80 if video.mode == WindowMode::ExclusiveFullscreen => {
                video.mode = self.windowed.take().unwrap_or(WindowMode::Windowed);
            }
            80 => {
                self.windowed =
                    Some(std::mem::replace(&mut video.mode, WindowMode::ExclusiveFullscreen));
            }
            82 if video.vsync_mode == VsyncModeConfig::VsyncOff => {
                video.vsync_mode = self.synced.take().unwrap_or_default();
            }
            82 => {
                self.synced =
                    Some(std::mem::replace(&mut video.vsync_mode, VsyncModeConfig::VsyncOff));
            }
            _ => return false,
        }
        true
    }
}

impl WinitApp {
    pub(super) fn try_skin_display_event(&mut self, id: i32) -> bool {
        if !self.ui.skin_display_toggles.toggle(&mut self.boot.app_config.video, id) {
            return false;
        }
        if let Some(window) = self.window.clone() {
            self.apply_egui_video_config(&window);
        }
        self.queue_app_config_save("skin display event");
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skin_video_buttons_round_trip_bmz_display_modes() {
        let mut video = crate::config::app_config::AppConfig::default().video;
        let mut toggles = SkinDisplayToggles::default();
        for mode in [WindowMode::Windowed, WindowMode::BorderlessFullscreen] {
            for sync in
                [VsyncModeConfig::Vsync, VsyncModeConfig::AdaptiveVsync, VsyncModeConfig::FastVsync]
            {
                video.mode = mode.clone();
                video.vsync_mode = sync.clone();
                assert!(!toggles.toggle(&mut video, 81));
                assert_eq!(skin_display_options(&video), SkinDisplayOptions::default());
                assert!(toggles.toggle(&mut video, 80));
                assert!(toggles.toggle(&mut video, 82));
                assert_eq!(
                    skin_display_options(&video),
                    SkinDisplayOptions { exclusive_fullscreen: true, vsync_off: true }
                );
                assert!(toggles.toggle(&mut video, 80));
                assert_eq!(video.vsync_mode, VsyncModeConfig::VsyncOff);
                assert!(toggles.toggle(&mut video, 82));
                assert_eq!(video.mode, mode);
                assert_eq!(video.vsync_mode, sync);
            }
        }
        video.mode = WindowMode::ExclusiveFullscreen;
        video.vsync_mode = VsyncModeConfig::VsyncOff;
        assert!(toggles.toggle(&mut video, 80));
        assert!(toggles.toggle(&mut video, 82));
        assert_eq!(video.mode, WindowMode::Windowed);
        assert_eq!(video.vsync_mode, VsyncModeConfig::Vsync);
    }
}
