use super::*;
use serde::{Deserialize, Serialize};
use std::{io, process::ExitCode};

use crate::screens::course_session::ActiveCourseSession;
use crate::screens::play_session::{Lr2CourseGauge, PlaySessionOptions};
use bmz_core::clear::GaugeType;
use bmz_gameplay::gauge::{GaugeCarryValue, LegacyCourseType};
use bmz_gameplay::rule::RuleMode;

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
    pub(crate) profile_toml: String,
    pub(crate) ir_table_source_prefix: Option<String>,
    /// Frozen before restoring the K7 mirror. The worker can initially import
    /// a different branch than the one chosen for the recorded attempt.
    pub(crate) result_source_mode: Option<bmz_core::lane::KeyMode>,
    pub(crate) result_replay: Option<Box<crate::storage::replay::ReplayFile>>,
    /// Set for an LR2 course stage, which the replay file alone does not describe.
    #[serde(default)]
    pub(crate) course_stage: Option<ExportCourseStage>,
}

/// An LR2 course stage as it was played: the course table and the gauges
/// carried into it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct ExportCourseStage {
    grade: bool,
    gauge: GaugeType,
    /// Gauge, value bits and LR2 HP bits. JSON does not keep every double.
    carried: Option<Vec<(GaugeType, u32, Option<u64>)>>,
}

impl ExportCourseStage {
    /// The stage whose result is being shown: the last one of `course`.
    pub(crate) fn last_played(course: &ActiveCourseSession) -> Option<Self> {
        let index = course.entry_results.len().checked_sub(1)?;
        let lr2 = course
            .entry_start_options
            .get(index)?
            .lr2_course
            .filter(|_| course.rule_mode == RuleMode::Lr2)?;
        let carried = index.checked_sub(1).map(|previous| {
            course.entry_results[previous]
                .finished
                .gauge_carry
                .iter()
                .map(|carry| {
                    (carry.gauge_type, carry.value.to_bits(), carry.legacy_hp.map(f64::to_bits))
                })
                .collect()
        });
        Some(Self { grade: lr2.course == LegacyCourseType::Grade, gauge: lr2.gauge, carried })
    }

    pub(crate) fn apply(&self, options: &mut PlaySessionOptions) {
        let course = if self.grade { LegacyCourseType::Grade } else { LegacyCourseType::Other };
        options.lr2_course = Some(Lr2CourseGauge { course, gauge: self.gauge });
        options.initial_gauge_values = self.carried.as_ref().map(|carried| {
            carried
                .iter()
                .map(|&(gauge_type, value, legacy_hp)| GaugeCarryValue {
                    gauge_type,
                    value: f32::from_bits(value),
                    legacy_hp: legacy_hp.map(f64::from_bits),
                })
                .collect()
        });
    }
}

impl QueuedExportProfile {
    pub(super) fn result_modes(&self) -> Option<bmz_core::key_mode::PlayKeyModes> {
        self.result_source_mode.map(bmz_core::key_mode::PlayKeyModes::from_import)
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
                Some(toml::from_str(&request.profile.profile_toml)?),
                request.profile.result_replay.as_deref(),
                request.profile.result_modes(),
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
