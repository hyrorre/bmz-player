use crate::{
    cli::{self, Command},
    config::profile_config::ProfileConfig,
    i18n::Localizer,
    ir::table::RianTableIdentity,
    paths::AppPaths,
    screens::{play_finish::FinishedPlaySession, select_model::SelectChartRow},
    storage::{library_db::LibraryDatabase, play_result::StoredPlayResult, replay::ReplayFile},
    video_export::{
        ExportPublication, ensure_output_available,
        queued::{QueuedExport, QueuedExportProfile, STAGED_OUTPUT, WORKER_ARG},
    },
};
use anyhow::{Context, Result, ensure};
use bmz_render::scene::SelectRowTaskProgress;
use fluent_bundle::FluentArgs;
use std::{
    collections::{HashMap, VecDeque},
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{ChildStdin, Command as Process, ExitStatus, Stdio},
    sync::{Arc, Mutex},
    time::Duration,
};

mod page;

const RESULT_OUTPUT: &str = "{table} {title} {subtitle} {played_at}.mp4";

#[derive(Clone, Copy)]
pub(crate) enum VideoExportTarget<'a> {
    Select(&'a SelectChartRow),
    Result { play: &'a FinishedPlaySession, chart_id: Option<i64>, table: &'a str, ready: bool },
}

impl VideoExportTarget<'_> {
    pub(crate) fn available(self) -> bool {
        match self {
            Self::Select(row) => row.chart.is_some(),
            Self::Result { play, chart_id, .. } => {
                chart_id.is_some()
                    && !play.result.autoplay
                    && !play.replay_playback
                    && (play.stored.pending_replay.is_some()
                        || (!play.stored.replay_path.is_empty()
                            && play.stored.replay_sha256.is_some()))
            }
        }
    }

    fn ready(self) -> bool {
        self.available() && !matches!(self, Self::Result { ready: false, .. })
    }
}

struct ResultSource {
    stored: StoredPlayResult,
    ln_policy: crate::ln_policy::LnScorePolicy,
    double_option: crate::select_options::DoubleOptionScoreBucket,
}

impl ResultSource {
    fn replay(
        self,
        paths: &AppPaths,
        profile_id: &str,
        sha256: [u8; 32],
    ) -> Result<Box<ReplayFile>> {
        let replay = if let Some(file) = self.stored.pending_replay {
            Arc::unwrap_or_clone(file)
        } else {
            let root = crate::paths::resolve_profile_paths(paths, profile_id)?.root_dir;
            crate::storage::replay::load_verified_history_replay(
                &root.join(self.stored.replay_path),
                self.stored.replay_sha256.as_deref().context("missing play history replay hash")?,
            )?
        };
        ensure!(
            replay.chart_sha256_bytes()? == sha256
                && replay.played_at == self.stored.played_at
                && replay.ln_policy == self.ln_policy.as_str()
                && replay.double_option_bucket() == self.double_option,
            "replay does not match the finished play"
        );
        Ok(Box::new(replay))
    }
}

#[derive(Default)]
pub(crate) struct VideoExportPanel {
    values: HashMap<&'static str, String>,
    profile: Option<String>,
    overwrite: bool,
    metadata: bool,
    skip_decide: bool,
    skip_result: bool,
    battle: bool,
    output: String,
    /// The summary key and the full text of the last page action that failed.
    action_error: Option<(&'static str, String)>,
    active: Option<ActiveExport>,
    owner: Option<ExportOwner>,
    pending: VecDeque<ExportRequest>,
    status: Arc<Mutex<ExportStatus>>,
    on_finished: Option<Arc<dyn Fn() + Send + Sync>>,
    #[cfg(all(test, windows))]
    test_worker: Option<Arc<dyn Fn() -> Process + Send + Sync>>,
}

#[derive(Clone)]
struct ActiveExport {
    sha256: [u8; 32],
    title: String,
    inspect: bool,
}

struct ExportRequest {
    chart_id: i64,
    chart_path: PathBuf,
    chart: ActiveExport,
    result: Option<ResultSource>,
    paths: AppPaths,
    table: String,
    output: PathBuf,
    use_default_directory: bool,
    args: Vec<String>,
    profile: QueuedExportProfile,
}

impl ExportRequest {
    fn chart_source(
        &self,
        db: &LibraryDatabase,
    ) -> Result<crate::storage::library_db::ChartSource> {
        let source = db.verified_chart_source(self.chart_id)?;
        // Byte-identical files can have different source formats, keysounds or BGA.
        ensure!(
            source.chart.chart_id == self.chart_id && source.path == self.chart_path,
            "the selected chart is no longer available at its original location"
        );
        ensure!(source.chart.sha256 == self.chart.sha256, "chart changed in the library");
        Ok(source)
    }
}

#[derive(Default)]
struct ExportControl {
    cancelled: bool,
    publishing: bool,
    process: Option<ExportProcess>,
}

struct ExportProcess {
    #[cfg(windows)]
    _job: crate::video_export::job::ExportJob,
    _input: ChildStdin,
}

struct ExportOwner(Arc<Mutex<ExportControl>>);

impl ExportOwner {
    fn cancel(&self) {
        let mut control = self.0.lock().unwrap();
        if !control.publishing {
            control.cancelled = true;
            control.process = None;
        }
    }
}

impl Drop for ExportOwner {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[derive(Default)]
enum ExportStatus {
    #[default]
    Idle,
    Running {
        percent: u8,
        detail: String,
    },
    Exported(String),
    Inspected(String),
    Error(String),
    Cancelled,
}

impl VideoExportPanel {
    #[cfg(all(test, windows))]
    pub(crate) fn configure_result_test(&mut self) {
        let exe = std::env::var_os("BMZ_TEST_NVENC_WORKER").unwrap();
        self.test_worker = Some(Arc::new(move || Process::new(&exe)));
        self.metadata = true;
        self.values.extend([
            ("--resolution", "320x180".into()),
            ("--fps", "12".into()),
            ("--encoder", "software".into()),
            ("--ffmpeg", std::env::var("BMZ_TEST_FFMPEG").unwrap()),
        ]);
        self.output = "result-{played_at}.mp4".into();
    }

    pub(crate) fn new(on_finished: impl Fn() + Send + Sync + 'static) -> Self {
        Self { on_finished: Some(Arc::new(on_finished)), ..Self::default() }
    }

    pub(crate) fn is_running(&self) -> bool {
        self.active.is_some()
    }

    pub(crate) fn shutdown(&mut self) {
        self.pending.clear();
        self.owner = None;
    }

    pub(crate) fn chart_progress(&self) -> Option<([u8; 32], SelectRowTaskProgress)> {
        let chart = self.active.as_ref().filter(|chart| !chart.inspect)?;
        let ExportStatus::Running { percent, .. } = *self.status.lock().unwrap() else {
            return None;
        };
        Some((
            chart.sha256,
            SelectRowTaskProgress { fraction: f32::from(percent) / 100.0, lamp: 4 },
        ))
    }

    pub(crate) fn overlay_text(&self, text: Localizer) -> Option<String> {
        let chart = self.active.as_ref()?;
        let status = self.status.lock().unwrap();
        let ExportStatus::Running { percent, .. } = *status else { return None };
        let mut message =
            format!("{} {percent}%  {}", tr!(text, "chart-tools-export"), chart.title);
        if !self.pending.is_empty() {
            message.push_str(" · ");
            message.push_str(&self.pending_text(text));
        }
        Some(message)
    }

    pub(crate) fn poll(&mut self, text: Localizer) -> Option<String> {
        let chart = self.active.as_ref()?;
        let message = match &*self.status.lock().unwrap() {
            ExportStatus::Running { .. } => return None,
            ExportStatus::Exported(path) if !chart.inspect => {
                Some(tr!(text, "chart-tools-exported", "path" => path.as_str()))
            }
            ExportStatus::Error(error) if !chart.inspect => {
                tracing::warn!(%error, chart = %chart.title, "video export failed");
                Some(format!("{} · {}\n{error}", tr!(text, "chart-tools-export"), chart.title))
            }
            ExportStatus::Cancelled if !chart.inspect => Some(tr!(text, "chart-tools-cancelled")),
            _ => None,
        };
        self.active = None;
        self.owner = None;
        if let Some(request) = self.pending.pop_front() {
            self.launch(request);
        }
        message
    }

    fn pending_text(&self, text: Localizer) -> String {
        tr!(text, "chart-tools-pending", "count" => self.pending.len() as u32)
    }

    pub(super) fn progress_overlay(&self, ctx: &egui::Context, text: Localizer) {
        if !self.is_running() {
            return;
        }
        egui::Area::new(egui::Id::new("video_export_progress"))
            .anchor(egui::Align2::LEFT_BOTTOM, egui::vec2(12.0, -24.0))
            .interactable(false)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    self.show_progress(ui, text);
                    if !self.pending.is_empty() {
                        ui.small(self.pending_text(text));
                    }
                });
            });
    }

    fn show_progress(&self, ui: &mut egui::Ui, text: Localizer) {
        let Some((percent, detail)) = self.running() else { return };
        if let Some(chart) = &self.active {
            ui.label(format!("{} · {}", tr!(text, "chart-tools-export"), chart.title));
        }
        ui.add(
            egui::ProgressBar::new(f32::from(percent) / 100.0)
                .desired_width(255.0)
                .show_percentage(),
        );
        if detail.is_empty() {
            ui.small(tr!(text, "chart-tools-running"));
        } else {
            ui.small(detail);
        }
        ui.ctx().request_repaint_after(Duration::from_millis(250));
    }

    fn args(&self, profile_id: &str, output: &Path, inspect: bool, result: bool) -> Vec<String> {
        let mut args = vec!["export".into(), "video".into()];
        let id = if result { profile_id } else { self.profile.as_deref().unwrap_or(profile_id) };
        args.push(format!("--profile={id}"));
        for field in page::export_fields(result) {
            let flag = field.flag;
            if let Some(value) = self.values.get(flag).map(|s| s.trim()).filter(|s| !s.is_empty()) {
                args.push(format!("{flag}={value}"));
            }
        }
        args.push(format!("--output={}", output.display()));
        if self.overwrite {
            args.push("--overwrite".into());
        }
        if self.metadata {
            args.push("--metadata".into());
        }
        if self.skip_decide {
            args.push(cli::SKIP_DECIDE_ARG.into());
        }
        if self.skip_result {
            args.push(cli::SKIP_RESULT_ARG.into());
        }
        if self.battle && !result {
            args.push(cli::VIEWER_BATTLE_ARG.into());
        }
        if inspect {
            args.push("--print-effective-options".into());
        }
        args
    }

    pub(crate) fn start(
        &mut self,
        target: VideoExportTarget<'_>,
        paths: &AppPaths,
        profile: &ProfileConfig,
        inspect: bool,
    ) -> Result<()> {
        ensure!(target.ready(), "no playable export target");
        for field in &page::FFMPEG_FIELDS {
            if let Some(value) = self.values.get(field.flag) {
                cli::parse_ffmpeg_args(field.flag, value)?;
            }
        }
        let output = output_path(paths, &self.output, Some(target));
        let args = self.args(
            &profile.id,
            &output,
            inspect,
            matches!(target, VideoExportTarget::Result { .. }),
        );
        let (chart_id, original_path, sha256, title, table, profile, result) = match target {
            VideoExportTarget::Select(row) => {
                let chart = row.chart.as_ref().context("select a chart to export")?;
                (
                    chart.chart_id,
                    chart.source_path.as_deref().map(Path::new),
                    chart.sha256,
                    &chart.title,
                    row.table_text.table_level.as_str(),
                    self.export_profile(paths, profile, chart)?,
                    None,
                )
            }
            VideoExportTarget::Result { play, chart_id, table, .. } => {
                let source = ResultSource {
                    stored: play.stored.clone(),
                    ln_policy: play.ln_policy,
                    double_option: play.double_option,
                };
                (
                    chart_id.context("missing played chart")?,
                    play.chart_path.as_deref(),
                    play.result.chart_sha256,
                    &play.summary.title,
                    table,
                    Self::result_snapshot(profile, play)?,
                    Some(source),
                )
            }
        };
        // SQLite may have reused the ID since selection or play, even for
        // identical bytes in a different file or archive entry.
        let chart_path = LibraryDatabase::open_read_only(&paths.library_db)?
            .primary_chart_file_path(chart_id)?
            .context("the selected chart is no longer registered")?;
        ensure!(
            Some(Path::new(&chart_path)) == original_path,
            "the selected chart is no longer available at its original location"
        );
        let request = ExportRequest {
            chart_id,
            chart_path: chart_path.into(),
            chart: ActiveExport { sha256, title: title.clone(), inspect },
            result,
            paths: paths.clone(),
            table: table.to_owned(),
            output,
            use_default_directory: !Path::new(self.output.trim()).is_absolute(),
            args,
            profile,
        };
        self.enqueue(request);
        Ok(())
    }

    fn export_profile(
        &self,
        paths: &AppPaths,
        current: &ProfileConfig,
        chart: &crate::storage::library_db::ChartListItem,
    ) -> Result<QueuedExportProfile> {
        let profile = if let Some(id) = self.profile.as_deref().filter(|id| *id != current.id) {
            let root = crate::paths::resolve_profile_paths(paths, id)?;
            crate::config::load::load_profile_config(&root.profile_toml)
                .with_context(|| format!("cannot read profile {id}"))?
        } else {
            current.clone()
        };
        let slot_chart =
            self.values.get("--replay-slot").is_some_and(|s| !s.trim().is_empty()).then_some(chart);
        Self::snapshot(profile, chart.sha256, slot_chart)
    }

    pub(crate) fn result_snapshot(
        profile: &ProfileConfig,
        play: &FinishedPlaySession,
    ) -> Result<QueuedExportProfile> {
        let snapshot = crate::app::result_video_export_profile(profile, play);
        let source = snapshot.active_source_mode;
        let mut queued = Self::snapshot(snapshot, play.result.chart_sha256, None)?;
        queued.result_source_mode = Some(source.raw());
        Ok(queued)
    }

    pub(crate) fn snapshot(
        mut profile: ProfileConfig,
        chart_sha256: [u8; 32],
        slot_chart: Option<&crate::storage::library_db::ChartListItem>,
    ) -> Result<QueuedExportProfile> {
        let slot_selection = slot_chart.map(|chart| {
            crate::screens::select_model::ReplaySlotSelection::for_chart(
                chart,
                &profile,
                crate::app::offline_play_options(&profile).double_option,
            )
        });
        // The editable mirror is deserialized as K7. Keep the mode map and mirror in sync.
        profile.sync_active_play_mode();
        profile.activate_play_mode(bmz_core::key_mode::InputKeyMode::K7);
        let ir_table_source_prefix = RianTableIdentity::from_ir_config(&profile.ir)
            .map(|identity| identity.source_prefix().to_owned());
        profile.ir = Default::default();
        Ok(QueuedExportProfile {
            chart_sha256,
            profile_toml: toml::to_string(&profile)?,
            ir_table_source_prefix,
            slot_selection,
            result_source_mode: None,
            result_replay: None,
        })
    }

    fn enqueue(&mut self, request: ExportRequest) {
        if self.is_running() {
            self.pending.push_back(request);
        } else {
            self.launch(request);
        }
    }

    fn launch(&mut self, mut request: ExportRequest) {
        let ActiveExport { sha256, .. } = request.chart;
        self.active = Some(request.chart.clone());
        let control = Arc::new(Mutex::new(ExportControl::default()));
        self.owner = Some(ExportOwner(control.clone()));
        let status = Arc::clone(&self.status);
        let on_finished = self.on_finished.clone();
        #[cfg(all(test, windows))]
        let test_worker = self.test_worker.clone();
        *status.lock().unwrap() = ExportStatus::Running { percent: 0, detail: String::new() };
        let result = std::thread::Builder::new().name("video-export".into()).spawn(move || {
            let result = (|| {
                let db = LibraryDatabase::open_read_only(&request.paths.library_db)?;
                let source = request.chart_source(&db)?;
                let path = crate::chart_asset::export_chart_path(&source.path)?;
                let stamp = play_stamp(request.result.as_ref().map(|r| r.stored.played_at));
                let output = cli::resolve_video_output_with_stamp(
                    &request.output,
                    &request.table,
                    &source.chart.title,
                    &source.chart.subtitle,
                    Some(&stamp),
                )?;
                let args = &mut request.args;
                // Validate the literal destination and the same option combinations as the CLI.
                let output_arg = args
                    .iter_mut()
                    .find(|arg| arg.starts_with("--output="))
                    .expect("output argument");
                *output_arg = format!(
                    "--output={}",
                    output.to_str().context("output path is not valid Unicode")?
                );
                args.push(path.to_str().context("chart path is not valid Unicode")?.to_owned());
                let invocation = cli::parse_cli_command(args.iter().cloned())?;
                let Command::Export(options) = invocation.command else {
                    unreachable!("export args")
                };
                if let Some(result) = request.result.take() {
                    let id = invocation.profile_id.as_deref().context("missing result profile")?;
                    request.profile.result_replay =
                        Some(result.replay(&request.paths, id, sha256)?);
                }
                let worker = Process::new(std::env::current_exe()?);
                #[cfg(all(test, windows))]
                let worker = test_worker.as_ref().map(|command| command()).unwrap_or(worker);
                run_export(worker, request, &options, &status, &control)
            })();
            let cancelled = {
                let mut control = control.lock().unwrap();
                control.process = None;
                control.cancelled
            };
            *status.lock().unwrap() = match result {
                Ok(status) => status,
                Err(_) if cancelled => ExportStatus::Cancelled,
                Err(error) => ExportStatus::Error(format!("{error:#}")),
            };
            if let Some(on_finished) = on_finished {
                on_finished();
            }
        });
        if let Err(error) = result {
            *self.status.lock().unwrap() = ExportStatus::Error(error.to_string());
            if let Some(on_finished) = &self.on_finished {
                on_finished();
            }
        }
    }
}

fn output_path(paths: &AppPaths, output: &str, target: Option<VideoExportTarget<'_>>) -> PathBuf {
    let output = output.trim();
    let result = match target {
        Some(VideoExportTarget::Result { play, .. }) => Some(play.stored.played_at),
        _ => None,
    };
    let default = if result.is_some() { RESULT_OUTPUT } else { cli::DEFAULT_VIDEO_OUTPUT };
    paths.data_dir.join("videos").join(if output.is_empty() { default } else { output })
}

fn play_stamp(played_at: Option<i64>) -> String {
    let Some(seconds) = played_at else { return String::new() };
    let d = crate::datetime::local_datetime(seconds);
    format!("{:04}{:02}{:02}_{:02}{:02}{:02}", d.year, d.month, d.day, d.hour, d.minute, d.second)
}

fn run_export(
    mut child: Process,
    request: ExportRequest,
    options: &cli::VideoExportOptions,
    status: &Mutex<ExportStatus>,
    control: &Mutex<ExportControl>,
) -> Result<ExportStatus> {
    let ExportRequest { chart, paths, args, profile, use_default_directory, .. } = request;
    let inspect = chart.inspect;
    let output_path = &options.output;
    ensure!(!control.lock().unwrap().cancelled, "video export cancelled");
    let workspace = if inspect {
        None
    } else {
        ensure_output_available(output_path, options.metadata, options.overwrite)?;
        let parent = output_path
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        if use_default_directory {
            std::fs::create_dir_all(parent).context("could not create video output folder")?;
        }
        Some(tempfile::Builder::new().prefix(".bmz-export-").tempdir_in(parent)?)
    };
    let mut payload = serde_json::to_vec(&QueuedExport {
        profile,
        workspace: workspace.as_ref().map(|dir| dir.path().to_owned()),
    })?;
    payload.push(b'\n');
    child
        .arg(WORKER_ARG)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(if inspect { Stdio::piped() } else { Stdio::null() })
        .stderr(Stdio::piped());
    child
        .env("BMZ_RESOURCE_DIR", &paths.resource_dir)
        .env("BMZ_DATA_DIR", &paths.data_dir)
        .env("BMZ_CACHE_DIR", &paths.cache_dir)
        .env("BMZ_LOGS_DIR", &paths.logs_dir);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        child.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        child.process_group(0);
    }
    #[cfg(windows)]
    let job = crate::video_export::job::ExportJob::new()?;
    let mut child = child.spawn().context("could not launch BMZ Player")?;
    #[cfg(windows)]
    if let Err(error) = job.assign(&child) {
        drop(child.stdin.take());
        child.wait()?;
        return Err(error).context("could not attach video export to its job");
    }
    let mut input = child.stdin.take().expect("stdin is piped");
    let sent = input.write_all(&payload);
    let process = ExportProcess {
        #[cfg(windows)]
        _job: job,
        _input: input,
    };
    {
        let mut control = control.lock().unwrap();
        if !control.cancelled && sent.is_ok() {
            control.process = Some(process);
        }
    }
    if inspect {
        let output = child.wait_with_output().context("could not wait for BMZ Player")?;
        check_exit(output.status, &String::from_utf8_lossy(&output.stderr))?;
        sent.context("could not send video export request")?;
        return Ok(ExportStatus::Inspected(String::from_utf8_lossy(&output.stdout).into_owned()));
    }

    let mut diagnostic = String::new();
    let mut encoder_name = None;
    let mut stderr = BufReader::new(child.stderr.take().expect("stderr is piped"));
    let mut line = Vec::new();
    let read_result = loop {
        line.clear();
        match stderr.read_until(b'\n', &mut line) {
            Ok(0) => break Ok(()),
            Ok(_) => {
                let line = String::from_utf8_lossy(&line);
                let line = line.trim();
                if line.starts_with("Error:") {
                    diagnostic = line.to_owned();
                } else if let Some(name) = line.strip_prefix("Video encoder: ") {
                    encoder_name = Some(name.to_owned());
                    if let ExportStatus::Running { percent, detail } = &mut *status.lock().unwrap()
                    {
                        *percent = 0;
                        detail.clear();
                        detail.push_str(name);
                    }
                } else if let Some((detail, percent)) = export_progress(line)
                    && let ExportStatus::Running { percent: last, detail: message } =
                        &mut *status.lock().unwrap()
                {
                    *last = (*last).max(percent);
                    *message = encoder_name
                        .as_ref()
                        .map_or_else(|| detail.to_owned(), |name| format!("{name} | {detail}"));
                } else if !diagnostic.is_empty() && diagnostic.len() < 3_500 {
                    diagnostic.push('\n');
                    diagnostic.push_str(line);
                }
            }
            Err(error) => break Err(error),
        }
    };
    drop(stderr);
    if read_result.is_err() {
        control.lock().unwrap().process = None;
    }
    let exit_status = child.wait();
    control.lock().unwrap().process = None;
    check_exit(exit_status?, &diagnostic)?;
    sent.context("could not send video export request")?;
    read_result.context("could not read BMZ Player output")?;
    let staged = workspace.as_ref().expect("export staging folder").path().join(STAGED_OUTPUT);
    publish_queued_export(&staged, options, control)
}

fn publish_queued_export(
    staged: &Path,
    options: &cli::VideoExportOptions,
    control: &Mutex<ExportControl>,
) -> Result<ExportStatus> {
    let output_path = &options.output;
    let publication = ExportPublication::acquire(
        output_path,
        Some(&|| {
            ensure!(!control.lock().unwrap().cancelled, "video export cancelled");
            Ok(())
        }),
    )?;
    {
        let mut control = control.lock().unwrap();
        ensure!(!control.cancelled, "video export cancelled");
        control.publishing = true;
    }
    ensure_output_available(output_path, options.metadata, options.overwrite)?;
    let staged_metadata = options.metadata.then(|| staged.with_extension("export.json"));
    publication.publish(staged, staged_metadata.as_deref(), options.overwrite)?;
    Ok(ExportStatus::Exported(output_path.display().to_string()))
}

fn export_progress(line: &str) -> Option<(&str, u8)> {
    if !line.contains(" frames | ") {
        return None;
    }
    let (detail, percent) = line.rsplit_once(" | ")?;
    let percent = percent.strip_suffix('%')?.parse::<u8>().ok()?.min(99);
    Some((detail, percent))
}

fn check_exit(status: ExitStatus, diagnostic: &str) -> Result<()> {
    ensure!(status.success(), "BMZ Player ({status})\n{}", diagnostic.trim());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_scene_flags_round_trip_for_select_and_result() {
        for result in [false, true] {
            let mut panel = VideoExportPanel::default();
            assert!(!panel.skip_decide && !panel.skip_result);
            for (decide, end) in [(false, false), (true, false), (false, true), (true, true)] {
                panel.skip_decide = decide;
                panel.skip_result = end;
                let mut args = panel.args("default", Path::new("out.mp4"), false, result);
                args.push("chart.bms".into());
                let Command::Export(options) = cli::parse_cli_command(args).unwrap().command else {
                    panic!()
                };
                assert_eq!((options.skip_decide, options.skip_result), (decide, end));
            }
        }
    }

    #[test]
    fn result_video_export_uses_hs_fix_from_the_played_mode() {
        use crate::config::profile_config::{HsFixConfig, KeyModeConversionConfig};
        use crate::select_options::DoubleOption;
        use bmz_core::lane::KeyMode;

        let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
        let mut profile = data.boot().profile_config;
        profile.activate_play_mode(bmz_core::key_mode::InputKeyMode::K7);
        profile.play.hs_fix = HsFixConfig::StartBpm;
        let mut play = crate::app::video_export_test_play();
        use bmz_core::key_mode::{KeyTransformation, PlayKeyModes, SourceKeyMode};
        play.applied_arrange.source_key_mode = Some(SourceKeyMode::K7);
        for (mode, double, conversion) in [
            (KeyMode::K14, DoubleOption::Battle, KeyModeConversionConfig::Off),
            (KeyMode::K9, DoubleOption::Off, KeyModeConversionConfig::SevenToNine),
        ] {
            profile.activate_play_mode(PlayKeyModes::from_import(mode).input());
            profile.play.hs_fix = HsFixConfig::MaxBpm;
            play.applied_arrange.double_option = double;
            play.applied_arrange.key_mode_conversion = conversion;
            let transformation = if double.is_battle() {
                KeyTransformation::DoubleBattle { auto_scratch: false }
            } else {
                KeyTransformation::SevenToNine { keep_seven_key_rules: true }
            };
            play.summary.skin_attempt = bmz_render::snapshot::SkinAttemptState::resolved(
                PlayKeyModes::try_new(SourceKeyMode::K7, transformation).unwrap(),
            );
            let snapshot = crate::app::result_video_export_profile(&profile, &play);
            let queued =
                VideoExportPanel::snapshot(snapshot, play.result.chart_sha256, None).unwrap();
            let export: ProfileConfig = toml::from_str(&queued.profile_toml).unwrap();
            assert_eq!(
                export.play_mode_config(bmz_core::key_mode::InputKeyMode::K7).hs_fix,
                HsFixConfig::MaxBpm
            );
            assert_eq!(
                profile.play_mode_config(bmz_core::key_mode::InputKeyMode::K7).hs_fix,
                HsFixConfig::StartBpm
            );
        }
    }

    #[test]
    fn result_video_export_survives_retry_and_ignores_select_play_options() {
        let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
        let mut boot = data.boot();
        let path = data.paths.data_dir.join("played.bms");
        std::fs::write(&path, "#TITLE Result\n#BPM 120\n#00119:01\n").unwrap();
        let id =
            crate::storage::import::import_chart_file(&mut boot.library_db, &path, None, None, 0)
                .unwrap()
                .chart_id;
        let mut panel = VideoExportPanel {
            active: Some(ActiveExport { sha256: [0; 32], title: "busy".into(), inspect: false }),
            profile: Some("missing".into()),
            battle: true,
            ..Default::default()
        };
        panel.values.insert("--fps", "30".into());
        panel.values.insert("--replay-slot", "3".into());
        panel.values.insert("--seed", "42".into());
        panel.values.insert("--arrange", "mirror".into());
        let mut play = crate::app::video_export_test_play();
        play.chart_path =
            Some(crate::chart_source::ChartLocator::parse(&path).unwrap().to_path_buf());
        play.rule_mode = bmz_gameplay::rule::RuleMode::Lr2;
        play.stored.played_at = 86400;
        fn target(play: &FinishedPlaySession, id: i64) -> VideoExportTarget<'_> {
            VideoExportTarget::Result { play, chart_id: Some(id), table: "sl1", ready: true }
        }
        assert!(!target(&play, id).available());
        let file = ReplayFile::new([0; 32], 86400, None, play.arrange, Some(7), None, vec![]);
        play.stored.pending_replay = Some(Arc::new(file));
        let ctx = egui::Context::default();
        let text = Localizer::new(crate::i18n::AppLocale::En);
        let mut frame = |events| {
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 1080.0));
            ctx.run_ui(
                egui::RawInput { screen_rect: Some(screen), events, ..Default::default() },
                |ui| {
                    panel.show(
                        ui,
                        Some(target(&play, id)),
                        &data.paths,
                        &boot.profile_config,
                        &|_| panic!("result used select options"),
                        &mut crate::ui::ProfileSummariesCache::default(),
                        text,
                    );
                },
            )
        };
        let _ = frame(vec![]);
        let output = frame(vec![]);
        let label = |key| {
            output.shapes.iter().find_map(|shape| match &shape.shape {
                egui::Shape::Text(label) if label.galley.text() == text.text(key) => {
                    Some(label.galley.rect.translate(label.pos.to_vec2()).center())
                }
                _ => None,
            })
        };
        assert!(label("chart-tools-result-replay").is_some());
        assert!(label("chart-tools-section-play").is_none());
        let pos = label("chart-tools-queue-export").unwrap();
        for pressed in [true, false] {
            let _ = frame(vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                },
            ]);
        }
        assert_eq!(panel.pending.len(), 1);
        drop(play);
        let mut request = panel.pending.pop_front().unwrap();
        assert_eq!(request.table, "sl1");
        assert_eq!(request.chart_id, id);
        assert_eq!(
            request.chart_path,
            crate::chart_source::ChartLocator::parse(&path).unwrap().to_path_buf()
        );
        assert!(request.output.ends_with(RESULT_OUTPUT));
        request.args.push("chart.bms".into());
        let invocation = cli::parse_cli_command(request.args).unwrap();
        assert_eq!(invocation.profile_id.as_deref(), Some(boot.profile_config.id.as_str()));
        let Command::Export(options) = invocation.command else { panic!() };
        assert_eq!(options.fps, cli::FrameRate::parse("30").unwrap());
        assert!(!options.battle && options.seed.is_none() && options.replay_slot.is_none());
        let snapshot: ProfileConfig = toml::from_str(&request.profile.profile_toml).unwrap();
        assert_eq!(snapshot.play.rule_mode, bmz_gameplay::rule::RuleMode::Lr2);
        assert_eq!(snapshot.play.ln_mode_policy, crate::ln_policy::LnPolicySetting::ForceLn);
        let file = request.result.unwrap().replay(&data.paths, &snapshot.id, [0; 32]).unwrap();
        assert_eq!(file.arrange_seed, Some(7));
        assert!(panel.battle && panel.values["--replay-slot"] == "3");
    }

    #[test]
    fn result_video_export_rejects_replaced_history_even_for_the_same_chart() {
        let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
        let boot = data.boot();
        let mut play = crate::app::video_export_test_play();
        let file = ReplayFile::new([0; 32], 0, None, play.arrange, Some(7), None, vec![]);
        play.stored.replay_path = "replay/history.bmzreplay".into();
        let path = boot.profile_paths.root_dir.join(&play.stored.replay_path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        play.stored.replay_sha256 =
            Some(crate::storage::replay::save_replay_with_hash(&path, &file).unwrap());
        let load = || {
            ResultSource {
                stored: play.stored.clone(),
                ln_policy: play.ln_policy,
                double_option: play.double_option,
            }
            .replay(&data.paths, &boot.profile_config.id, [0; 32])
        };
        assert_eq!(load().unwrap().arrange_seed, Some(7));
        crate::storage::replay::save_replay(&path, &file.with_freq_semitones(1)).unwrap();
        assert!(load().is_err());
    }

    #[test]
    fn cancelling_a_publication_lock_wait_leaves_files_untouched_and_allows_the_next_export() {
        let root = tempfile::tempdir().unwrap();
        let staged = root.path().join("ready.mp4");
        std::fs::write(&staged, "video").unwrap();
        std::fs::write(staged.with_extension("export.json"), "metadata").unwrap();
        let Command::Export(mut options) =
            cli::parse_command(["export", "video", "chart.bms"]).unwrap()
        else {
            panic!("expected export");
        };
        options.output = root.path().join("locked.mp4");
        options.metadata = true;
        let held = ExportPublication::acquire(&options.output, None).unwrap();
        let control = Arc::new(Mutex::new(ExportControl::default()));
        let owner = ExportOwner(Arc::clone(&control));
        let (started, start) = std::sync::mpsc::channel();
        let (done, finished) = std::sync::mpsc::channel();
        let worker = std::thread::spawn({
            let options = options.clone();
            let staged = staged.clone();
            let control = Arc::clone(&control);
            move || {
                started.send(()).unwrap();
                done.send(publish_queued_export(&staged, &options, &control)).unwrap();
            }
        });
        start.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(matches!(
            finished.recv_timeout(Duration::from_millis(100)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ));
        assert!(!control.lock().unwrap().publishing);
        owner.cancel();
        let error = finished.recv_timeout(Duration::from_secs(2)).unwrap().err().unwrap();
        assert_eq!(error.to_string(), "video export cancelled");
        worker.join().unwrap();
        assert!(!options.output.exists());
        assert!(!options.output.with_extension("export.json").exists());

        let next_options =
            cli::VideoExportOptions { output: root.path().join("next.mp4"), ..options.clone() };
        let result =
            publish_queued_export(&staged, &next_options, &Mutex::new(ExportControl::default()));
        assert!(matches!(result, Ok(ExportStatus::Exported(_))));
        assert_eq!(std::fs::read_to_string(&next_options.output).unwrap(), "video");
        assert_eq!(
            std::fs::read_to_string(next_options.output.with_extension("export.json")).unwrap(),
            "metadata"
        );
        drop(held);
    }

    #[test]
    fn export_form_preserves_values_and_uses_cli_validation() {
        let mut form = VideoExportPanel {
            profile: Some("other".into()),
            metadata: true,
            ..Default::default()
        };
        form.values.insert("--fps", "60000/1001".into());
        form.values.insert("--replay-slot", "4".into());
        form.values.insert("--ffmpeg-mux-args", r#"-metadata title="queued take""#.into());
        let parse = |form: &VideoExportPanel| {
            let mut args = form.args("current", Path::new("out file.mp4"), false, false);
            args.push("sample chart.bms".into());
            cli::parse_cli_command(args)
        };
        let invocation = parse(&form).unwrap();
        let Command::Export(options) = invocation.command else { panic!("expected export") };
        assert_eq!(invocation.profile_id.as_deref(), Some("other"));
        assert_eq!(options.output, Path::new("out file.mp4"));
        assert_eq!(options.replay_slot, Some(4));
        assert_eq!(options.fps, cli::FrameRate { numerator: 60_000, denominator: 1_001 });
        assert_eq!(options.encoder, cli::VideoEncoder::Auto);
        assert_eq!(options.ffmpeg_mux_args, ["-metadata", "title=queued take"]);
        assert!(options.metadata);
        assert!(!options.overwrite);
        form.values.insert("--seed", "42".into());
        assert!(parse(&form).is_err());
    }

    #[test]
    fn queued_autoplay_rejects_a_chart_replaced_after_launch() {
        use crate::screens::select_model::{SelectItem, load_select_items_in_folder};
        use crate::storage::import::import_chart_file;
        let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
        let mut boot = data.boot();
        let folder = data.paths.data_dir.join("songs/queued");
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("song.bms");
        std::fs::write(&path, "#TITLE Selected\n#BPM 120\n#00118:01\n").unwrap();
        let imported = import_chart_file(&mut boot.library_db, &path, None, None, 0).unwrap();
        let sha256 = imported.chart.identity.file_sha256;
        let items = load_select_items_in_folder(
            &boot.library_db,
            &boot.score_db,
            folder.to_str().unwrap(),
            crate::ln_policy::LnPolicySetting::AutoLn,
        )
        .unwrap();
        let [SelectItem::Chart(row)] = items.as_slice() else { panic!("expected chart row") };
        let mut panel = VideoExportPanel {
            active: Some(ActiveExport { sha256, title: "Busy".into(), inspect: false }),
            ..Default::default()
        };
        panel
            .start(VideoExportTarget::Select(row), &data.paths, &boot.profile_config, false)
            .unwrap();
        let mut request = panel.pending.pop_front().unwrap();
        request.chart_source(&boot.library_db).unwrap();
        assert!(
            request.profile.slot_selection.is_none() && request.profile.result_replay.is_none()
        );
        request.args.push(path.to_str().unwrap().into());
        let invocation = cli::parse_cli_command(request.args).unwrap();
        let payload =
            serde_json::to_vec(&QueuedExport { profile: request.profile, workspace: None })
                .unwrap();
        let queued: QueuedExport = serde_json::from_slice(&payload).unwrap();

        // The parent already picked the output name. Only the worker sees the replacement.
        std::fs::write(&path, "#TITLE Replacement\n#BPM 180\n#00111:01\n").unwrap();
        let inspect_error = cli::print_effective_with_profile(
            &invocation.command,
            &data.paths,
            invocation.profile_id.as_deref(),
            Some(&queued.profile),
        )
        .unwrap_err();
        assert!(inspect_error.to_string().contains("chart changed"), "{inspect_error:#}");
        let Command::Export(mut options) = invocation.command else { panic!("expected export") };
        let error = crate::video_export::queued_difficulty_tables_for_test(
            &mut options,
            &data.paths,
            invocation.profile_id.as_deref(),
            queued.profile,
        )
        .err()
        .expect("autoplay accepted a replacement chart");
        assert!(error.to_string().contains("chart changed"), "{error:#}");
    }

    #[test]
    fn video_export_queue_uses_the_selected_chart_when_bms_and_pms_have_the_same_hash() {
        use crate::screens::select_model::{SelectItem, load_select_items_in_folder};
        use crate::storage::import::import_chart_file;

        let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
        let mut boot = data.boot();
        let contents = "#TITLE SharedDP\n#BPM 240\n#WAV01 click.wav\n#00122:01\n";
        let first = data.paths.data_dir.join("a.bms");
        let folder = data.paths.data_dir.join("pms");
        std::fs::create_dir_all(&folder).unwrap();
        let selected = folder.join("a.pms");
        std::fs::write(&first, contents).unwrap();
        std::fs::write(&selected, contents).unwrap();
        let bms = import_chart_file(&mut boot.library_db, &first, None, None, 0).unwrap();
        let pms = import_chart_file(&mut boot.library_db, &selected, None, None, 0).unwrap();
        let sha256 = pms.chart.identity.file_sha256;
        assert_eq!(sha256, bms.chart.identity.file_sha256);
        assert_ne!(pms.chart.source_key_mode(), bms.chart.source_key_mode());
        let items = load_select_items_in_folder(
            &boot.library_db,
            &boot.score_db,
            folder.to_str().unwrap(),
            crate::ln_policy::LnPolicySetting::AutoLn,
        )
        .unwrap();
        let [SelectItem::Chart(row)] = items.as_slice() else { panic!("expected chart row") };
        let mut panel = VideoExportPanel {
            active: Some(ActiveExport { sha256, title: "Busy".into(), inspect: false }),
            ..Default::default()
        };
        panel.values.insert("--replay-slot", "1".into());
        panel
            .start(VideoExportTarget::Select(row), &data.paths, &boot.profile_config, false)
            .unwrap();
        let queued = panel.pending.pop_front().unwrap();
        let source = queued.chart_source(&boot.library_db).unwrap();
        assert_eq!(source.chart.chart_id, pms.chart_id);
        assert_eq!(
            source.chart.source_key_mode().unwrap().raw(),
            queued.profile.slot_selection.unwrap().source_mode
        );
        std::fs::remove_file(&selected).unwrap();
        assert!(queued.chart_source(&boot.library_db).is_err());
        // A rescan can reuse the deleted maximum SQLite rowid for another
        // file, even with a different chart format and asset directory.
        let db = &mut boot.library_db;
        db.conn()
            .execute("DELETE FROM chart_file_links WHERE chart_id = ?1", [pms.chart_id])
            .unwrap();
        db.conn().execute("DELETE FROM charts WHERE id = ?1", [pms.chart_id]).unwrap();
        let alternate = data.paths.data_dir.join("replacement.bms");
        std::fs::write(&alternate, contents).unwrap();
        let replacement = import_chart_file(db, &alternate, None, None, 1).unwrap();
        assert_eq!(replacement.chart_id, pms.chart_id);
        assert_eq!(replacement.chart.identity.file_sha256, sha256);
        assert!(queued.chart_source(db).is_err());
        // The rescan can also happen before the user opens the export panel.
        let result =
            panel.start(VideoExportTarget::Select(row), &data.paths, &boot.profile_config, false);
        assert!(result.is_err() && panel.pending.is_empty());
    }

    #[test]
    fn result_video_export_rejects_an_id_reused_before_the_first_request() {
        use crate::storage::import::import_chart_file;
        let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
        let mut boot = data.boot();
        let db = &mut boot.library_db;
        let played = data.paths.data_dir.join("old.pms");
        let replacement = data.paths.data_dir.join("new.bms");
        let bytes = "#TITLE Changed\n#BPM 240\n#00122:01\n";
        std::fs::write(&played, bytes).unwrap();
        let old = import_chart_file(db, &played, None, None, 0).unwrap();
        let mut play = crate::app::video_export_test_play();
        play.chart_path =
            Some(crate::chart_source::ChartLocator::parse(&played).unwrap().to_path_buf());
        play.result.chart_sha256 = old.chart.identity.file_sha256;
        play.stored.pending_replay = Some(Arc::new(ReplayFile::new(
            play.result.chart_sha256,
            play.stored.played_at,
            None,
            play.arrange,
            Some(7),
            None,
            vec![],
        )));
        db.conn()
            .execute("DELETE FROM chart_file_links WHERE chart_id = ?1", [old.chart_id])
            .unwrap();
        db.conn().execute("DELETE FROM charts WHERE id = ?1", [old.chart_id]).unwrap();
        std::fs::write(&replacement, bytes).unwrap();
        let new = import_chart_file(db, &replacement, None, None, 1).unwrap();
        assert_eq!(new.chart_id, old.chart_id);
        let mut panel = VideoExportPanel {
            active: Some(ActiveExport { sha256: [0; 32], title: "Busy".into(), inspect: false }),
            ..Default::default()
        };
        let target = VideoExportTarget::Result {
            play: &play,
            chart_id: Some(old.chart_id),
            table: "",
            ready: true,
        };
        assert!(target.ready());
        let result = panel.start(target, &data.paths, &boot.profile_config, false);
        assert!(result.is_err() && panel.pending.is_empty());
    }

    #[test]
    fn video_export_queue_uses_the_chosen_profiles_rule_for_replay_slots() {
        use crate::screens::select_model::{SelectItem, load_select_items_in_folder};
        use bmz_core::key_mode::InputKeyMode;
        use bmz_gameplay::rule::RuleMode;

        let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
        let mut boot = data.boot();
        let path = data.paths.data_dir.join("slot.bms");
        std::fs::write(&path, "#TITLE Slot\n#BPM 120\n#00119:01\n").unwrap();
        let imported =
            crate::storage::import::import_chart_file(&mut boot.library_db, &path, None, None, 0)
                .unwrap();
        let sha256 = imported.chart.identity.file_sha256;
        let items = load_select_items_in_folder(
            &boot.library_db,
            &boot.score_db,
            data.paths.data_dir.to_str().unwrap(),
            crate::ln_policy::LnPolicySetting::AutoLn,
        )
        .unwrap();
        let [SelectItem::Chart(row)] = items.as_slice() else { panic!("expected chart row") };
        let mut current = boot.profile_config.clone();
        current.activate_play_mode(InputKeyMode::K7);
        current.play.rule_mode = RuleMode::Beatoraja;
        let mut other = current.clone();
        other.id = "other".into();
        other.play.rule_mode = RuleMode::Dx;
        let paths = crate::paths::resolve_profile_paths(&data.paths, &other.id).unwrap();
        crate::config::save::save_profile_config(&paths.profile_toml, &other).unwrap();

        let mut panel = VideoExportPanel {
            active: Some(ActiveExport { sha256, title: "Busy".into(), inspect: false }),
            ..Default::default()
        };
        panel.values.insert("--replay-slot", "1".into());
        for (id, rule) in [(None, RuleMode::Beatoraja), (Some(other.id), RuleMode::Dx)] {
            panel.profile = id;
            panel.start(VideoExportTarget::Select(row), &data.paths, &current, false).unwrap();
            let queued = panel.pending.pop_front().unwrap();
            let key = queued.profile.slot_selection.unwrap().key;
            assert_eq!(key.chart_sha256, sha256);
            assert_eq!(key.rule_mode, rule);
        }
    }

    #[test]
    fn video_export_queue_preserves_the_selected_profiles_ir_table_memberships() {
        use crate::config::{profile_config::IrProviderConfig, save::save_profile_config};
        use crate::difficulty_table::{FetchedDifficultyTable, FetchedTableEntry};
        use crate::screens::select_model::{SelectItem, load_select_items_in_table_level};
        use crate::storage::{common::hash_to_hex, import::import_chart_file};

        let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
        let mut boot = data.boot();
        let chart_path = data.paths.data_dir.join("chart.bms");
        std::fs::write(&chart_path, "#TITLE Queued export\n#BPM 120\n#00111:01\n").unwrap();
        let imported = import_chart_file(&mut boot.library_db, &chart_path, None, None, 0).unwrap();
        let sha256 = imported.chart.identity.file_sha256;
        let mut current = boot.profile_config.clone();
        let mut provider = IrProviderConfig::rian_ir();
        provider.enabled = true;
        provider.provider_key = provider.provider.clone();
        provider.account_id = "current".into();
        current.ir.primary_provider = provider.provider.clone();
        current.ir.providers = vec![provider];
        let mut other = current.clone();
        other.id = "other".into();
        other.ir.providers[0].account_id = "other".into();
        let other_paths = crate::paths::resolve_profile_paths(&data.paths, &other.id).unwrap();
        save_profile_config(&other_paths.profile_toml, &other).unwrap();

        let store_table = |db: &mut LibraryDatabase, profile: &ProfileConfig, level: &str| {
            let account = RianTableIdentity::from_ir_config(&profile.ir).unwrap();
            let source_url = format!("{}table", account.source_prefix());
            db.upsert_difficulty_table(&FetchedDifficultyTable {
                source_url: source_url.clone(),
                head_url: source_url.clone(),
                name: "IR table".into(),
                symbol: "sl".into(),
                level_order: Vec::new(),
                entries: vec![FetchedTableEntry {
                    level: level.into(),
                    sha256: hash_to_hex(&sha256),
                    ..Default::default()
                }],
                courses: Vec::new(),
                fetched_at: 1,
            })
            .unwrap();
            source_url
        };
        let source = store_table(&mut boot.library_db, &current, "07");
        let other_source = store_table(&mut boot.library_db, &other, "08");
        let rows = load_select_items_in_table_level(
            &boot.library_db,
            &boot.score_db,
            &source,
            "07",
            crate::ln_policy::LnPolicySetting::AutoLn,
        )
        .unwrap();
        let [SelectItem::Chart(row)] = rows.as_slice() else { panic!("expected chart row") };
        assert!(row.in_library());

        let mut panel = VideoExportPanel {
            active: Some(ActiveExport { sha256, title: "Busy".into(), inspect: false }),
            ..Default::default()
        };
        panel.start(VideoExportTarget::Select(row), &data.paths, &current, false).unwrap();
        panel.profile = Some(other.id.clone());
        panel.start(VideoExportTarget::Select(row), &data.paths, &current, false).unwrap();
        // The worker uses the queued profile rather than rereading a changed account.
        other.ir.providers.clear();
        save_profile_config(&other_paths.profile_toml, &other).unwrap();

        for (source_url, label) in [(&source, "sl07"), (&other_source, "sl08")] {
            let mut request = panel.pending.pop_front().unwrap();
            request.args.push(chart_path.to_str().unwrap().into());
            let invocation = cli::parse_cli_command(request.args).unwrap();
            let Command::Export(mut options) = invocation.command else {
                panic!("expected export")
            };
            let payload =
                serde_json::to_vec(&QueuedExport { profile: request.profile, workspace: None })
                    .unwrap();
            let queued: QueuedExport = serde_json::from_slice(&payload).unwrap();
            let profile: ProfileConfig = toml::from_str(&queued.profile.profile_toml).unwrap();
            assert!(RianTableIdentity::from_ir_config(&profile.ir).is_none());
            let memberships = crate::video_export::queued_difficulty_tables_for_test(
                &mut options,
                &data.paths,
                invocation.profile_id.as_deref(),
                queued.profile,
            )
            .unwrap();
            assert_eq!(memberships.joined(), label);
            assert_eq!(&memberships.entries()[0].source_url, source_url);
        }
    }

    #[test]
    fn video_export_runs_in_queue_order_after_success_and_failure() {
        let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
        let (tx, rx) = std::sync::mpsc::channel();
        let mut form = VideoExportPanel::new(move || tx.send(()).unwrap());
        form.active = Some(ActiveExport { sha256: [1; 32], title: "First".into(), inspect: false });
        *form.status.lock().unwrap() = ExportStatus::Running { percent: 42, detail: String::new() };
        let text = Localizer::new(crate::i18n::AppLocale::En);
        for (index, profile, output) in [(2, "second", "two.mp4"), (3, "third", "three.mp4")] {
            let output = PathBuf::from(output);
            form.values.insert("--ffmpeg-mux-args", format!(r#"-metadata title="{profile} take""#));
            form.enqueue(ExportRequest {
                chart_id: i64::from(index),
                chart_path: "chart.bms".into(),
                result: None,
                chart: ActiveExport { sha256: [index; 32], title: profile.into(), inspect: false },
                paths: data.paths.clone(),
                table: String::new(),
                args: form.args(profile, &output, false, false),
                output,
                use_default_directory: true,
                profile: QueuedExportProfile {
                    chart_sha256: [index; 32],
                    result_replay: None,
                    slot_selection: None,
                    result_source_mode: None,
                    profile_toml: String::new(),
                    ir_table_source_prefix: None,
                },
            });
        }
        assert_eq!(
            form.chart_progress(),
            Some(([1; 32], SelectRowTaskProgress { fraction: 0.42, lamp: 4 }))
        );
        assert!(form.poll(text).is_none());
        assert_eq!(form.pending.len(), 2);
        assert!(rx.try_recv().is_err());
        let third_args = form.args("third", Path::new("three.mp4"), false, false);
        form.values.insert("--ffmpeg-mux-args", "-metadata title=edited".into());

        *form.status.lock().unwrap() = ExportStatus::Exported("one.mp4".into());
        assert!(form.poll(text).unwrap().contains("one.mp4"));
        assert_eq!(form.active.as_ref().unwrap().sha256, [2; 32]);
        assert_eq!(form.pending[0].args, third_args);
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(form.poll(text).unwrap().contains("second"));
        assert_eq!(form.active.as_ref().unwrap().sha256, [3; 32]);
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(form.poll(text).unwrap().contains("third"));
        assert!(!form.is_running());
        assert!(form.pending.is_empty());
        assert!(form.chart_progress().is_none());
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires NVIDIA DX12, FFmpeg and BMZ_TEST_NVENC_WORKER built with BMZ_NVENC_FAULT_TEST"]
    fn nvenc_cleanup_faults_fall_back_and_advance_the_export_queue() {
        run_nvenc_queue_faults(
            &[
                ("eos", "EOS rejected"),
                ("fence", "EOS accepted without advancing output fence"),
                ("lock", "lock rejected"),
                ("device", "D3D12 device removed"),
            ],
            false,
            None,
        );
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires BMZ_TEST_NVENC_WORKER and BMZ_TEST_NVENC_OCCUPIED_SESSIONS set to the session limit minus one"]
    fn nvenc_last_session_can_be_reused_by_readback_and_the_next_job() {
        let occupied: u32 =
            std::env::var("BMZ_TEST_NVENC_OCCUPIED_SESSIONS").unwrap().parse().unwrap();
        let assert_occupied = || {
            let sessions = Process::new("nvidia-smi")
                .args(["--query-gpu=encoder.stats.sessionCount", "--format=csv,noheader"])
                .output()
                .unwrap();
            assert!(sessions.status.success());
            assert_eq!(
                String::from_utf8(sessions.stdout).unwrap().trim().parse::<u32>().unwrap(),
                occupied
            );
        };
        assert!(occupied > 0);
        assert_occupied();
        run_nvenc_queue_faults(&[("eos", "EOS rejected")], true, None);
        assert_occupied();
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires NVIDIA DX12, FFmpeg and BMZ_TEST_NVENC_WORKER built with BMZ_NVENC_FAULT_TEST"]
    fn cancelling_video_export_stops_its_processes_and_runs_the_next_job() {
        run_nvenc_queue_faults(
            &[("eos", "awaiting input replacement")],
            false,
            Some(QueueStop::CancelActive),
        );
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires NVIDIA DX12, FFmpeg and BMZ_TEST_NVENC_WORKER built with BMZ_NVENC_FAULT_TEST"]
    fn stopping_the_game_cancels_the_active_and_waiting_export_jobs() {
        run_nvenc_queue_faults(
            &[("eos", "awaiting input replacement")],
            false,
            Some(QueueStop::Shutdown),
        );
    }

    #[cfg(windows)]
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum QueueStop {
        CancelActive,
        Shutdown,
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires a GPU, external FFmpeg with libx264 and BMZ_TEST_NVENC_WORKER"]
    fn ffmpeg_option_failure_preserves_previous_output_and_advances_queue() {
        use std::fs;

        let temp = tempfile::tempdir().unwrap();
        let (paths, profile, chart_id, sha256) = export_queue_fixture(temp.path());
        let executable = PathBuf::from(std::env::var_os("BMZ_TEST_NVENC_WORKER").unwrap());
        let ffmpeg = std::env::var("BMZ_TEST_FFMPEG").unwrap_or_else(|_| "ffmpeg".into());
        let (tx, rx) = std::sync::mpsc::channel();
        let mut panel = VideoExportPanel::new(move || tx.send(()).unwrap());
        panel.test_worker = Some(Arc::new(move || Process::new(&executable)));
        panel.overwrite = true;
        panel.metadata = true;
        panel.values.extend([
            ("--resolution", "320x180".into()),
            ("--fps", "12".into()),
            ("--encoder", "software".into()),
            ("--ffmpeg", ffmpeg),
        ]);
        let first = temp.path().join("existing.mp4");
        let sidecar = first.with_extension("export.json");
        let second = temp.path().join("next.mp4");
        fs::write(&first, "before").unwrap();
        fs::write(&sidecar, "before JSON").unwrap();
        for (title, output, video_args) in
            [("bad", &first, "-preset bmz-invalid-preset"), ("good", &second, "-preset ultrafast")]
        {
            panel.values.insert("--ffmpeg-video-args", video_args.into());
            panel.values.insert("--ffmpeg-mux-args", format!("-metadata title={title}"));
            panel.enqueue(ExportRequest {
                chart_id,
                chart_path: crate::chart_source::ChartLocator::parse(
                    &temp.path().join("chart.bms"),
                )
                .unwrap()
                .to_path_buf(),
                result: None,
                chart: ActiveExport { sha256, title: title.into(), inspect: false },
                paths: paths.clone(),
                table: String::new(),
                output: output.clone(),
                use_default_directory: false,
                args: panel.args("default", output, false, false),
                profile: VideoExportPanel::snapshot(profile.clone(), sha256, None).unwrap(),
            });
        }
        assert_eq!(panel.pending.len(), 1);
        panel.values.insert("--ffmpeg-mux-args", "-metadata title=edited".into());
        let text = Localizer::new(crate::i18n::AppLocale::En);
        rx.recv_timeout(Duration::from_secs(35)).unwrap();
        let error = panel.poll(text).unwrap();
        assert!(error.contains("bmz-invalid-preset"), "{error}");
        assert_eq!(fs::read_to_string(first).unwrap(), "before");
        assert_eq!(fs::read_to_string(sidecar).unwrap(), "before JSON");
        rx.recv_timeout(Duration::from_secs(35)).unwrap();
        let message = panel.poll(text).unwrap();
        assert!(second.is_file(), "{message}");
        let metadata: serde_json::Value =
            serde_json::from_slice(&fs::read(second.with_extension("export.json")).unwrap())
                .unwrap();
        assert_eq!(
            metadata["options"]["ffmpeg_mux_args"],
            serde_json::json!(["-metadata", "title=good"])
        );
        assert!(!panel.is_running());
    }

    #[cfg(windows)]
    fn export_queue_fixture(root: &Path) -> (AppPaths, ProfileConfig, i64, [u8; 32]) {
        use crate::{
            config::{profile_config::ProfileConfig, save::save_profile_config},
            storage::{
                import::import_chart_file,
                migration::{LIBRARY_MIGRATIONS, run_migrations},
            },
        };
        use std::fs;

        let resources =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data").canonicalize().unwrap();
        let paths = AppPaths::from_dirs(
            resources,
            root.join("data"),
            root.join("cache"),
            root.join("logs"),
        );
        let profile_path = paths.data_dir.join("profiles/default/profile.toml");
        fs::create_dir_all(profile_path.parent().unwrap()).unwrap();
        let mut profile = ProfileConfig::new_default("default", "Export queue test", 0);
        profile.skin = Default::default();
        save_profile_config(&profile_path, &profile).unwrap();
        let chart = root.join("chart.bms");
        fs::write(&chart, "#TITLE Queue fault test\n#BPM 240\n#00111:0100\n").unwrap();
        let mut db = LibraryDatabase::open(&paths.library_db).unwrap();
        run_migrations(db.conn_mut(), LIBRARY_MIGRATIONS).unwrap();
        let imported = import_chart_file(&mut db, &chart, None, Some(42), 0).unwrap();
        (paths, profile, imported.chart_id, imported.chart.identity.file_sha256)
    }

    #[cfg(windows)]
    fn run_nvenc_queue_faults(
        cases: &[(&'static str, &str)],
        require_nvenc: bool,
        stop: Option<QueueStop>,
    ) {
        use crate::config::save::save_profile_config;
        use std::fs;

        let executable = PathBuf::from(std::env::var_os("BMZ_TEST_NVENC_WORKER").unwrap());
        let ffmpeg = std::env::var("BMZ_TEST_FFMPEG").unwrap_or_else(|_| "ffmpeg".into());
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let (paths, profile, chart_id, sha256) = export_queue_fixture(root);
        let profile_path = paths.data_dir.join("profiles/default/profile.toml");
        for &(fault, expected_trace) in cases {
            let trace = root.join(format!("{fault}.log"));
            let (tx, rx) = std::sync::mpsc::channel();
            let mut panel = VideoExportPanel::new(move || {
                let _ = tx.send(());
            });
            let executable = executable.clone();
            let trace_path = trace.clone();
            let resume = root.join("never-resume");
            panel.test_worker = Some(Arc::new(move || {
                let mut worker = Process::new(&executable);
                worker
                    .env_remove("BMZ_VIDEO_EXPORT_DISABLE_DX12_NVENC")
                    .env("BMZ_TEST_NVENC_FAULT", fault)
                    .env("BMZ_TEST_NVENC_TRACE", &trace_path);
                if stop.is_some() {
                    worker.env("BMZ_TEST_NVENC_RESUME", &resume);
                }
                worker
            }));
            panel.metadata = true;
            panel.values.insert("--resolution", "320x180".into());
            panel.values.insert("--fps", "12".into());
            panel.values.insert("--seed", "42".into());
            panel.values.insert("--ffmpeg", ffmpeg.clone());
            let first = paths.data_dir.join("videos/nested").join(format!("{fault}-first.mp4"));
            let second = root.join(format!("{fault}-second.mp4"));
            let old_video = b"previous video";
            let old_metadata = b"previous metadata";
            if stop == Some(QueueStop::CancelActive) {
                panel.overwrite = true;
                fs::create_dir_all(first.parent().unwrap()).unwrap();
                fs::write(&first, old_video).unwrap();
                fs::write(first.with_extension("export.json"), old_metadata).unwrap();
            }
            let (first_encoder, second_encoder) =
                if require_nvenc { ("nvenc", "nvenc") } else { ("auto", "software") };
            for (title, output, encoder, use_default_directory) in
                [("first", &first, first_encoder, true), ("second", &second, second_encoder, false)]
            {
                panel.values.insert("--encoder", encoder.into());
                let mut snapshot = profile.clone();
                snapshot.play.random = crate::config::profile_config::RandomOptionConfig::Mirror;
                snapshot.play.gauge = crate::config::profile_config::GaugeTypeConfig::Hard;
                snapshot.play.assist.long_note_rate = 0.9602786670950857;
                snapshot.lane.hispeed = 2.5;
                panel.enqueue(ExportRequest {
                    chart_id,
                    chart_path: crate::chart_source::ChartLocator::parse(&root.join("chart.bms"))
                        .unwrap()
                        .to_path_buf(),
                    result: None,
                    chart: ActiveExport { sha256, title: title.into(), inspect: false },
                    paths: paths.clone(),
                    table: String::new(),
                    output: output.clone(),
                    use_default_directory,
                    args: panel.args("default", output, false, false),
                    profile: VideoExportPanel::snapshot(snapshot, sha256, None).unwrap(),
                });
            }
            assert_eq!(panel.pending.len(), 1);
            let mut changed = profile.clone();
            changed.play.random = crate::config::profile_config::RandomOptionConfig::Random;
            save_profile_config(&profile_path, &changed).unwrap();
            let text = Localizer::new(crate::i18n::AppLocale::En);
            if let Some(stop) = stop {
                let shutdown = stop == QueueStop::Shutdown;
                let deadline = std::time::Instant::now() + Duration::from_secs(15);
                while !fs::read_to_string(&trace).is_ok_and(|trace| trace.contains(expected_trace))
                {
                    assert!(std::time::Instant::now() < deadline, "export did not reach the pause");
                    std::thread::sleep(Duration::from_millis(20));
                }
                if shutdown {
                    panel.shutdown();
                } else {
                    panel.owner.as_ref().unwrap().cancel();
                }
                rx.recv_timeout(Duration::from_secs(5)).expect("cancelled export did not exit");
                assert!(matches!(*panel.status.lock().unwrap(), ExportStatus::Cancelled));
                panel.poll(text);
                if shutdown {
                    assert!(!first.exists());
                    assert!(!first.with_extension("export.json").exists());
                } else {
                    assert_eq!(fs::read(&first).unwrap(), old_video);
                    assert_eq!(
                        fs::read(first.with_extension("export.json")).unwrap(),
                        old_metadata
                    );
                }
                assert!(fs::read_dir(first.parent().unwrap()).unwrap().all(|entry| {
                    !entry.unwrap().file_name().to_string_lossy().starts_with(".bmz-export-")
                }));
                if shutdown {
                    assert!(!panel.is_running());
                    assert!(panel.pending.is_empty());
                    assert!(!second.exists());
                    continue;
                }
            }
            for output in [&first, &second] {
                if stop.is_some() && output == &first {
                    continue;
                }
                rx.recv_timeout(Duration::from_secs(35))
                    .unwrap_or_else(|_| panic!("{fault} queue timed out"));
                let message = panel.poll(text).unwrap();
                assert!(output.is_file(), "{fault}: {message}");
                let metadata_json =
                    fs::read_to_string(output.with_extension("export.json")).unwrap();
                assert!(metadata_json.contains(r#""long_note_rate": 0.9602786670950857"#));
                let metadata: serde_json::Value = serde_json::from_str(&metadata_json).unwrap();
                assert_eq!(metadata["video_transport"], "readback", "{fault}");
                assert_eq!(
                    metadata["applied_arrange"]["p1"],
                    crate::select_options::ArrangeOption::Mirror.as_str()
                );
                assert_eq!(metadata["play_settings"]["gauge"], "Hard");
                assert_eq!(metadata["lane_settings"]["classic_hispeed"], 2.5);
                assert_eq!(metadata["options"]["output"], output.to_str().unwrap(), "{fault}");
                if require_nvenc {
                    assert_eq!(metadata["video_encoder"], "h264_nvenc", "{fault}");
                }
                let frames = metadata["frames"].as_u64().unwrap();
                assert!(frames > 2);
                eprintln!("{fault}: {} exported via readback ({frames} frames)", output.display());
            }
            assert!(!panel.is_running());
            assert!(panel.pending.is_empty());

            let trace = fs::read_to_string(trace).unwrap();
            assert!(trace.contains(expected_trace), "{fault}: {trace}");
            if fault != "device" && stop.is_none() {
                let expected_locks = if fault == "lock" { 2 } else { 0 };
                assert_eq!(trace.matches("lock rejected").count(), expected_locks);
            }
            assert!(!trace.contains("unmap after failed lock"), "{fault}: {trace}");
            eprintln!("{fault} injection trace:\n{trace}");
        }
    }

    #[test]
    fn percent_is_taken_from_export_progress_lines() {
        assert_eq!(
            export_progress("23 frames | 1s | ETA 2s | 33%"),
            Some(("23 frames | 1s | ETA 2s", 33))
        );
        assert_eq!(export_progress("log message | 40%"), None);
    }
}
