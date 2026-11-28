use super::{encoder::DirectFailure, prepare::DirectInputs, *};
use anyhow::bail;
use serde::{Deserialize, Serialize};
use std::{
    io::{BufReader, BufWriter, Write},
    os::windows::process::CommandExt,
    process::{Command, ExitCode, Stdio},
};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

const WORKER_ARG: &str = "--internal-dx12-video-export";
const EXPORT_ERROR: u8 = 2;
const DX12_ERROR: u8 = 3;

#[derive(Serialize, Deserialize)]
struct Request {
    options: VideoExportOptions,
    inputs: DirectInputs,
}

pub(super) fn run_direct(
    options: &VideoExportOptions,
    paths: &AppPaths,
    inputs: DirectInputs,
) -> Result<()> {
    let mut child = Command::new(std::env::current_exe()?)
        .arg(WORKER_ARG)
        .env("BMZ_RESOURCE_DIR", &paths.resource_dir)
        .env("BMZ_DATA_DIR", &paths.data_dir)
        .env("BMZ_CACHE_DIR", &paths.cache_dir)
        .env("BMZ_LOGS_DIR", &paths.logs_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|error| DirectFailure(format!("could not start DX12 worker: {error}")))?;
    let sent = (|| -> Result<()> {
        let mut stdin = BufWriter::new(child.stdin.take().expect("worker stdin is piped"));
        serde_json::to_writer(&mut stdin, &Request { options: options.clone(), inputs })?;
        stdin.flush()?;
        Ok(())
    })();
    let output = child.wait_with_output().context("could not wait for DX12 export worker")?;
    if output.status.success() {
        return sent;
    }
    let diagnostic = String::from_utf8_lossy(&output.stdout);
    match output.status.code() {
        Some(code) if code == i32::from(EXPORT_ERROR) => {
            bail!("DX12 export worker: {}", diagnostic.trim())
        }
        Some(code) if code == i32::from(DX12_ERROR) => {
            Err(DirectFailure(diagnostic.trim().into()).into())
        }
        _ => Err(DirectFailure(format!("DX12 export worker exited with {}", output.status)).into()),
    }
}

pub fn direct_worker_entry(args: &[String]) -> Option<ExitCode> {
    if args != [WORKER_ARG] {
        return None;
    }
    let result = (|| -> Result<()> {
        let Request { options, inputs } =
            serde_json::from_reader(BufReader::new(std::io::stdin().lock()))?;
        // The coordinator sets only the worker's paths. Workers may read archive assets,
        // but avoid reloading the profile, library, scores or application configuration.
        let paths = crate::paths::resolve_app_paths()?;
        crate::archive_resources::install_fallback();
        let inputs =
            inputs.preload(&options).map_err(|error| DirectFailure(format!("{error:#}")))?;
        run_attempt(&options, &paths, &inputs, true)
    })();
    Some(match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            crate::stdio::stdout_line(format_args!("{error:#}"));
            if error.is::<DirectFailure>() {
                ExitCode::from(DX12_ERROR)
            } else {
                ExitCode::from(EXPORT_ERROR)
            }
        }
    })
}
