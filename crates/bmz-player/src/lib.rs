pub mod stdio;

macro_rules! println {
    () => {
        $crate::stdio::stdout_line(format_args!(""))
    };
    ($($arg:tt)*) => {
        $crate::stdio::stdout_line(format_args!($($arg)*))
    };
}

macro_rules! eprintln {
    () => {
        $crate::stdio::stderr_line(format_args!(""))
    };
    ($($arg:tt)*) => {
        $crate::stdio::stderr_line(format_args!($($arg)*))
    };
}

pub mod animated_bga;
pub mod app;
pub mod archive_resources;
pub mod assist;
mod atomic_file;
pub mod audio;
pub mod bootstrap;
pub mod cache_cleanup;
pub mod chart_asset;
pub mod chart_preview;
pub mod chart_source;
pub mod cli;
pub mod config;
pub mod course;
pub mod course_cmd;
pub mod data_cmd;
mod datetime;
pub mod difficulty_table;
mod directory_scan;
pub mod discord_presence;
pub mod distribution;
#[cfg(unix)]
mod external_process;
mod filename_template;
pub mod gameplay_runtime;
pub mod generated_preview;
pub mod i18n;
#[cfg(target_os = "linux")]
mod idle_inhibit;
pub mod input;
pub mod ir;
pub mod ir_cmd;
mod latency_environment;
pub mod ln_policy;
pub mod local_battle;
pub mod logging;
pub mod obs;
pub mod paths;
mod play_key_modes;
mod play_presentation;
pub mod practice_ui;
pub mod profile_cmd;
mod random_index;
pub mod random_option_seed;
pub mod random_trainer;
pub mod replay_cmd;
pub mod screens;
mod screenshot_filename;
pub mod select_detail_options;
pub mod select_options;
pub mod skin_audio;
pub(crate) mod skin_extension;
pub mod skin_loader;
pub mod song_archive;
pub mod song_download;
pub(crate) mod song_merge;
pub mod songs_cmd;
pub mod storage;
pub mod system_sound;
pub mod system_sound_manager;
pub mod table_cmd;
pub mod table_list;
#[cfg(test)]
mod test_dir;
#[cfg(test)]
mod test_tracing;
pub mod ui;
pub mod update;
pub mod video_bga;
pub mod video_export;
pub mod viewer_ipc;
#[cfg(target_os = "linux")]
mod wayland_clipboard;
pub mod window_config;
