use crate::config::app_config::RendererBackend;
use anyhow::{Context, Result, bail};

pub const BOOT_PLAY_SAMPLE_ARG: &str = "--boot-play-sample";
pub const BOOT_RESULT_SAMPLE_ARG: &str = "--boot-result-sample";
pub const AUTOPLAY_ON_START_ARG: &str = "--autoplay-on-start";
pub const AUTOPLAY_SHORT_ARG: &str = "-a";
pub const PLAY_ARG: &str = "--play";
pub const PLAY_SHORT_ARG: &str = "-s";
pub const VIEWER_PLAY_ARG: &str = "--viewer-play";
pub const VIEWER_PLAY_SHORT_ARG: &str = "-P";
pub const VIEWER_BATTLE_ARG: &str = "--battle";
pub const LOCAL_BATTLE_ARG: &str = "--local-battle";
pub const VIEWER_BATTLE_SHORT_ARG: &str = "-B";
pub const VIEWER_PROFILE_ARG: &str = "--profile";
pub const VIEWER_STOP_ARG: &str = "--viewer-stop";
pub const VIEWER_STOP_SHORT_ARG: &str = "-S";
pub const START_MEASURE_ARG: &str = "--start-measure";
pub const START_MEASURE_SHORT_ARG: &str = "-N";
pub const SKIP_DECIDE_ARG: &str = "--skip-decide";
pub const SKIP_RESULT_ARG: &str = "--skip-result";
pub const SMOKE_EXIT_AFTER_FRAMES_ARG: &str = "--smoke-exit-after-frames";
pub const SMOKE_EXIT_AFTER_PLAY_FRAMES_ARG: &str = "--smoke-exit-after-play-frames";
pub const SMOKE_EXIT_AFTER_RESULT_FRAMES_ARG: &str = "--smoke-exit-after-result-frames";
pub const SMOKE_EXIT_ON_RESULT_ARG: &str = "--smoke-exit-on-result";
pub const SMOKE_SCREENSHOT_ARG: &str = "--smoke-screenshot";
pub const BOOT_REPLAY_ARG: &str = "--boot-replay";
pub const BOOT_REPLAY_FILE_ARG: &str = "--boot-replay-file";
pub const BOOT_COURSE_REPLAY_ARG: &str = "--boot-course-replay";
pub const BOOT_COURSE_ARG: &str = "--boot-course";
pub const PRACTICE_SHORT_ARG: &str = "-p";
pub const PRACTICE_ARG: &str = "--practice";
pub const PRACTICE_START_MS_ARG: &str = "--practice-start-ms";
pub const PRACTICE_END_MS_ARG: &str = "--practice-end-ms";
pub const LUA_SKIN_RUNTIME_ARG: &str = "--lua-skin-runtime";
pub const LATENCY_STALL_TEST_ARG: &str = "--latency-stall-test";
pub const LATENCY_EVENT_LOOP_PROBE_ARG: &str = "--latency-event-loop-probe";
pub const LATENCY_LEGACY_WAYLAND_PRESENT_ARG: &str = "--latency-legacy-wayland-present";
pub const SIMULATE_DEVICE_LOSS_ARG: &str = "--simulate-device-loss";
static LATENCY_STALL_TEST: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
static LATENCY_EVENT_LOOP_PROBE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
static LATENCY_LEGACY_WAYLAND_PRESENT: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
pub(crate) fn latency_legacy_wayland_present_enabled() -> bool {
    LATENCY_LEGACY_WAYLAND_PRESENT.load(std::sync::atomic::Ordering::Relaxed)
}
pub(crate) fn configure_latency_legacy_wayland_present(enabled: bool) {
    LATENCY_LEGACY_WAYLAND_PRESENT.store(enabled, std::sync::atomic::Ordering::Relaxed);
}
pub(crate) fn latency_event_loop_probe_enabled() -> bool {
    LATENCY_EVENT_LOOP_PROBE.load(std::sync::atomic::Ordering::Relaxed)
}
pub(crate) fn latency_validation_enabled() -> bool {
    latency_stall_test_enabled()
        || latency_event_loop_probe_enabled()
        || latency_legacy_wayland_present_enabled()
}
pub(crate) fn configure_latency_event_loop_probe(enabled: bool) {
    LATENCY_EVENT_LOOP_PROBE.store(enabled, std::sync::atomic::Ordering::Relaxed);
}
pub(crate) fn latency_stall_test_enabled() -> bool {
    LATENCY_STALL_TEST.load(std::sync::atomic::Ordering::Relaxed)
}
pub(crate) fn configure_latency_stall_test(enabled: bool) {
    LATENCY_STALL_TEST.store(enabled, std::sync::atomic::Ordering::Relaxed);
}

mod export;
mod help;
pub use export::{DEFAULT_VIDEO_OUTPUT, FrameRate, VideoCodec, VideoEncoder, VideoExportOptions};
pub(crate) use export::{ffmpeg_option_names, parse_ffmpeg_args};
pub(crate) use export::{resolve_video_output, resolve_video_output_with_stamp};
pub mod audio_probe;
mod ir;
mod model;
mod options;
mod parse;

#[cfg(test)]
use help::parse_beatoraja_replay_flag;
pub use help::{
    app_help_text, args_request_help, args_request_version, dev_help_text, help_text_for_args,
    version_text,
};
pub use model::{
    Command, CourseCommand, DataCommand, IrCommand, ParsedCommand, ProfileCommand, ReplayCommand,
    RivalAction, SongsCommand, TableCommand, TableImportOptions,
};
pub use options::AppOptions;
pub use parse::{parse_cli_command, parse_command};

mod overrides;
#[cfg(test)]
#[path = "cli/tests.rs"]
mod tests;
#[cfg(test)]
pub(crate) use overrides::effective_options;
pub(crate) use overrides::print_effective_with_profile;
pub use overrides::{PlayOverrides, WindowOverrides, print_effective};
