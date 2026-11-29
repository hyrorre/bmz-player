use super::{encoder::DirectFailure, prepare::DirectInputs, *};
use anyhow::bail;
use serde::{Deserialize, Serialize};
use std::{
    io::{self, BufReader, BufWriter, Write},
    os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    process::{Command, ExitCode, Stdio},
    ptr,
};
use windows_sys::Win32::System::{
    JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    },
    Threading::CREATE_NO_WINDOW,
};

const WORKER_ARG: &str = "--internal-dx12-video-export";
const EXPORT_ERROR: u8 = 2;
const DX12_ERROR: u8 = 3;

#[derive(Serialize, Deserialize)]
struct Request {
    options: VideoExportOptions,
    inputs: DirectInputs,
}

fn worker_job() -> io::Result<OwnedHandle> {
    // The non-inheritable handle is held only by the coordinator.
    let handle = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    let job = unsafe { OwnedHandle::from_raw_handle(handle) };
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    if unsafe {
        SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(job)
}

pub(super) fn run_direct(
    options: &VideoExportOptions,
    paths: &AppPaths,
    inputs: DirectInputs,
) -> Result<()> {
    let job = worker_job()
        .map_err(|error| DirectFailure(format!("could not create DX12 worker job: {error}")))?;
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
    // Until the request arrives, the child only reads stdin and exits on EOF.
    if unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) } == 0 {
        let error = io::Error::last_os_error();
        drop(child.stdin.take());
        child.wait().context("could not wait for the unassigned DX12 worker")?;
        return Err(DirectFailure(format!("could not assign DX12 worker job: {error}")).into());
    }
    let sent = (|| -> Result<()> {
        let mut stdin = BufWriter::new(child.stdin.take().expect("worker stdin is piped"));
        serde_json::to_writer(&mut stdin, &Request { options: options.clone(), inputs })?;
        stdin.flush()?;
        Ok(())
    })();
    let output = child.wait_with_output().context("could not wait for DX12 export worker")?;
    if output.status.success() {
        return sent.map_err(|error| {
            DirectFailure(format!("could not send DX12 export request: {error:#}")).into()
        });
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
            serde_json::from_reader(BufReader::new(io::stdin().lock())).map_err(|error| {
                DirectFailure(format!("could not read DX12 export request: {error}"))
            })?;
        // The worker reads logging configuration and media. Playback settings and replay
        // come from the coordinator's snapshot.
        let paths = crate::paths::resolve_app_paths()?;
        let logging =
            crate::logging::load_startup_logging_config(&paths.config_toml).unwrap_or_default();
        let rust_log = std::env::var("RUST_LOG").ok();
        let _logging = crate::logging::initialize_logging(&paths, logging, rust_log.as_deref())?;
        crate::archive_resources::install_fallback();
        let inputs =
            inputs.prepare(&options).map_err(|error| DirectFailure(format!("{error:#}")))?;
        run_attempt(&options, &paths, inputs, true)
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
