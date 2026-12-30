use super::*;
use crate::screens::select_model::ReplaySlotSelection;
use serde::{Deserialize, Serialize};
use std::{io, process::ExitCode};

pub(crate) const WORKER_ARG: &str = "--internal-queued-video-export";
pub(crate) const STAGED_OUTPUT: &str = "ready.mp4";

#[derive(Serialize, Deserialize)]
pub(crate) struct QueuedExport {
    #[serde(flatten)]
    pub(crate) profile: QueuedExportProfile,
    pub(crate) workspace: Option<PathBuf>,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct QueuedExportProfile {
    /// Chart bytes selected in the GUI, including autoplay without a replay.
    pub(crate) chart_sha256: [u8; 32],
    pub(crate) profile_toml: String,
    pub(crate) ir_table_source_prefix: Option<String>,
    pub(crate) slot_selection: Option<ReplaySlotSelection>,
    /// Frozen before restoring the K7 mirror. The worker can initially import
    /// a different branch than the one chosen for the recorded attempt.
    pub(crate) result_source_mode: Option<bmz_core::lane::KeyMode>,
    pub(crate) result_replay: Option<Box<crate::storage::replay::ReplayFile>>,
}

impl QueuedExportProfile {
    pub(crate) fn verify_chart(&self, actual: [u8; 32]) -> Result<()> {
        if let Some(slot) = self.slot_selection {
            ensure!(slot.key.chart_sha256 == actual, "replay slot chart changed");
        }
        ensure!(self.chart_sha256 == actual, "queued chart changed");
        Ok(())
    }

    pub(crate) fn frozen_modes(&self) -> Option<bmz_core::key_mode::PlayKeyModes> {
        self.result_source_mode
            .or_else(|| self.slot_selection.map(|selection| selection.source_mode))
            .map(bmz_core::key_mode::PlayKeyModes::from_import)
    }
}

pub fn queued_worker_entry(args: &[String]) -> Option<ExitCode> {
    let (marker, args) = args.split_first()?;
    if marker != WORKER_ARG {
        return None;
    }
    let result = run_worker(|| {
        let mut line = String::new();
        io::stdin().read_line(&mut line)?;
        ensure!(line.ends_with('\n'), "video export request was interrupted");
        let request: QueuedExport = serde_json::from_str(&line)?;
        #[cfg(unix)]
        cancel_on_owner_exit()?;
        let invocation = crate::cli::parse_cli_command(args.iter().cloned())?;
        let crate::cli::Command::Export(options) = &invocation.command else {
            anyhow::bail!("queued export requires a video export command");
        };
        let _update_guard = crate::update::startup_guard(false)?;
        let paths = crate::paths::resolve_app_paths()?;
        let profile_id = invocation.profile_id.as_deref();
        crate::archive_resources::install_fallback();
        if options.print_effective_options {
            return crate::cli::print_effective_with_profile(
                &invocation.command,
                &paths,
                profile_id,
                Some(&request.profile),
            );
        }
        let _logging = initialize_worker_logging(&paths)?;
        let crate::cli::Command::Export(options) = invocation.command else { unreachable!() };
        let workspace = request.workspace.context("video export needs a staging folder")?;
        run_with_snapshot(
            options,
            &paths,
            profile_id,
            Some(request.profile),
            Some(&workspace.join(STAGED_OUTPUT)),
        )
    });
    Some(match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            crate::stdio::stderr_line(format_args!("Error: {error:#}"));
            ExitCode::FAILURE
        }
    })
}

#[cfg(unix)]
fn cancel_on_owner_exit() -> Result<()> {
    use std::io::Read;

    let pid = unsafe { libc::getpid() };
    ensure!(pid == unsafe { libc::getpgrp() }, "video export needs its own process group");
    std::thread::Builder::new().name("video-export-owner".into()).spawn(move || {
        // Nothing else is sent after the request. EOF means the owner stopped the job.
        let _ = io::stdin().read_exact(&mut [0]);
        unsafe { libc::kill(-pid, libc::SIGKILL) };
        std::process::exit(1);
    })?;
    Ok(())
}
