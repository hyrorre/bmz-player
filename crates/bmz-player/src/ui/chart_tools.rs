use crate::{
    cli::{self, Command},
    i18n::Localizer,
    paths::AppPaths,
    screens::select_model::SelectChartRow,
    storage::library_db::LibraryDatabase,
};
use anyhow::{Context, Result, ensure};
use bmz_render::scene::SelectRowTaskProgress;
use fluent_bundle::FluentArgs;
use std::{
    collections::{HashMap, VecDeque},
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Command as Process, ExitStatus, Stdio},
    sync::{Arc, Mutex},
    time::Duration,
};

const ARRANGE: &[&str] = &[
    "off",
    "mirror",
    "random",
    "r-random",
    "s-random",
    "spiral",
    "h-random",
    "all-scratch",
    "random-ex",
    "s-random-ex",
    "f-random",
    "mf-random",
];
const ON_OFF: &[&str] = &["on", "off"];
type Field = (&'static str, &'static str, &'static [&'static str]);

const EXPORT_FIELDS: &[Field] = &[
    ("--resolution", "chart-tools-resolution", &[]),
    ("--fps", "chart-tools-fps", &[]),
    ("--codec", "chart-tools-codec", &["h264", "h265", "av1"]),
    (
        "--encoder",
        "chart-tools-encoder",
        &["software", "nvenc", "qsv", "amf", "videotoolbox", "vaapi"],
    ),
    ("--bitrate", "chart-tools-bitrate", &[]),
    ("--replay-slot", "chart-tools-replay", &["1", "2", "3", "4"]),
    ("--ffmpeg", "chart-tools-ffmpeg", &[]),
];
const PLAY_FIELDS: &[Field] = &[
    ("--arrange", "chart-tools-arrange", ARRANGE),
    ("--arrange-2p", "chart-tools-arrange-2p", ARRANGE),
    ("--double-option", "chart-tools-double", &["off", "flip", "battle", "battle-auto-scratch"]),
    (
        "--gauge",
        "chart-tools-gauge",
        &["assist-easy", "easy", "normal", "hard", "ex-hard", "hazard"],
    ),
    (
        "--gas",
        "chart-tools-gas",
        &["off", "continue", "hard-to-groove", "best-clear", "select-to-under"],
    ),
    ("--gas-bottom", "chart-tools-gas-bottom", &["assist-easy", "easy", "normal"]),
    ("--hispeed", "chart-tools-hispeed", &[]),
    ("--green-number", "chart-tools-green-number", &[]),
    ("--hs-fix", "chart-tools-hs-fix", &["off", "start-bpm", "min-bpm", "max-bpm", "main-bpm"]),
    ("--auto-scratch", "chart-tools-auto-scratch", ON_OFF),
    ("--bga", "chart-tools-bga", &["on", "auto", "off"]),
    ("--guide-se", "chart-tools-guide-se", ON_OFF),
    ("--show-invisible-notes", "chart-tools-invisible", ON_OFF),
    ("--mark-note", "chart-tools-mark-note", ON_OFF),
    ("--judge-area", "chart-tools-judge-area", ON_OFF),
    ("--show-ln-tail-cap", "chart-tools-ln-tail", ON_OFF),
    ("--seed", "chart-tools-seed", &[]),
];

#[derive(Default)]
pub(crate) struct VideoExportPanel {
    values: HashMap<&'static str, String>,
    profile: Option<String>,
    overwrite: bool,
    metadata: bool,
    battle: bool,
    output: String,
    active: Option<ActiveExport>,
    pending: VecDeque<ExportRequest>,
    status: Arc<Mutex<ExportStatus>>,
    on_finished: Option<Arc<dyn Fn() + Send + Sync>>,
    #[cfg(all(test, windows))]
    test_worker: Option<Arc<dyn Fn() -> Process + Send + Sync>>,
}

struct ActiveExport {
    sha256: [u8; 32],
    title: String,
    inspect: bool,
}

struct ExportRequest {
    chart: ActiveExport,
    paths: AppPaths,
    table: String,
    output: PathBuf,
    use_default_directory: bool,
    args: Vec<String>,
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
}

impl VideoExportPanel {
    pub(crate) fn new(on_finished: impl Fn() + Send + Sync + 'static) -> Self {
        Self { on_finished: Some(Arc::new(on_finished)), ..Self::default() }
    }

    pub(crate) fn is_running(&self) -> bool {
        self.active.is_some()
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
            _ => None,
        };
        self.active = None;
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
                egui::Frame::popup(ui.style()).show(ui, |ui| self.show_status(ui, text));
            });
    }

    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        chart: Option<&SelectChartRow>,
        paths: &AppPaths,
        profile_id: &str,
        text: Localizer,
    ) {
        if let Some(row) = chart {
            ui.label(tr!(text, "chart-tools-chart", "title" => row.display_title()));
        } else {
            ui.label(tr!(text, "chart-tools-select-chart"));
        }
        ui.label(tr!(text, "chart-tools-export-help"));
        self.show_fields(ui, paths, chart, profile_id, text);
        ui.separator();
        ui.add_enabled_ui(chart.is_some(), |ui| {
            ui.horizontal_wrapped(|ui| {
                let busy = self.is_running();
                let action =
                    if busy { "chart-tools-queue-export" } else { "chart-tools-start-export" };
                let run = ui.button(text.text(action)).clicked();
                let inspect = ui
                    .add_enabled(!busy, egui::Button::new(tr!(text, "chart-tools-inspect")))
                    .clicked();
                if (run || inspect)
                    && let Some(row) = chart
                {
                    self.start(row, paths, profile_id, inspect);
                }
            });
            ui.small(tr!(text, "chart-tools-inspect-help"));
        });
        self.show_status(ui, text);
    }

    fn show_status(&self, ui: &mut egui::Ui, text: Localizer) {
        match &*self.status.lock().unwrap() {
            ExportStatus::Idle => {}
            ExportStatus::Running { percent, detail } => {
                if let Some(chart) = &self.active {
                    ui.label(format!("{} · {}", tr!(text, "chart-tools-export"), chart.title));
                }
                ui.add(
                    egui::ProgressBar::new(f32::from(*percent) / 100.0)
                        .desired_width(255.0)
                        .show_percentage(),
                );
                if detail.is_empty() {
                    ui.small(tr!(text, "chart-tools-running"));
                } else {
                    ui.small(detail);
                }
                if !self.pending.is_empty() {
                    ui.small(self.pending_text(text));
                }
                ui.ctx().request_repaint_after(Duration::from_millis(250));
            }
            ExportStatus::Exported(path) => {
                ui.label(tr!(text, "chart-tools-exported", "path" => path.as_str()));
            }
            ExportStatus::Inspected(json) => {
                ui.add(
                    egui::Label::new(egui::RichText::new(json).monospace()).wrap().selectable(true),
                );
            }
            ExportStatus::Error(error) => {
                ui.colored_label(egui::Color32::LIGHT_RED, error);
            }
        }
    }

    fn show_fields(
        &mut self,
        ui: &mut egui::Ui,
        paths: &AppPaths,
        chart: Option<&SelectChartRow>,
        profile_id: &str,
        text: Localizer,
    ) {
        ui.label("--output");
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.output).hint_text(cli::DEFAULT_VIDEO_OUTPUT),
            );
            if ui.button(tr!(text, "chart-tools-browse")).clicked() {
                let raw = output_path(paths, &self.output);
                let suggested = chart
                    .and_then(|row| {
                        cli::resolve_video_output(
                            &raw,
                            &row.table_text.table_level,
                            row.display_title(),
                            row.chart.as_ref()?.subtitle.as_str(),
                        )
                        .ok()
                    })
                    .unwrap_or(raw);
                let mut dialog = rfd::FileDialog::new().add_filter("MP4", &["mp4"]);
                if let Some(parent) = suggested.parent().filter(|parent| parent.is_dir()) {
                    dialog = dialog.set_directory(parent);
                }
                if let Some(name) = suggested.file_name().and_then(|n| n.to_str()) {
                    dialog = dialog.set_file_name(name);
                }
                if let Some(mut path) = dialog.save_file() {
                    if path.extension().is_none() {
                        path.set_extension("mp4");
                    }
                    self.output = path.to_string_lossy().into_owned();
                }
            }
        });
        ui.small(tr!(text, "chart-tools-output"));
        if let Some(row) = chart
            && let Some(chart) = row.chart.as_ref()
            && let Ok(path) = cli::resolve_video_output(
                &output_path(paths, &self.output),
                &row.table_text.table_level,
                &chart.title,
                &chart.subtitle,
            )
        {
            ui.small(path.display().to_string());
        }
        ui.checkbox(&mut self.overwrite, "--overwrite");
        ui.small(tr!(text, "chart-tools-overwrite"));
        ui.checkbox(&mut self.metadata, "--metadata");
        ui.small(tr!(text, "chart-tools-metadata"));
        ui.checkbox(&mut self.battle, "--battle");
        ui.small(tr!(text, "chart-tools-battle"));

        let current = tr!(text, "chart-tools-profile", "id" => profile_id);
        egui::ComboBox::new("video_export_profile", "--profile")
            .selected_text(self.profile.as_deref().unwrap_or(&current))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut self.profile, None, current);
                match crate::profile_cmd::profile_summaries(paths) {
                    Ok(profiles) => {
                        for profile in profiles {
                            let label = format!("{} ({})", profile.display_name, profile.id);
                            ui.selectable_value(&mut self.profile, Some(profile.id), label);
                        }
                    }
                    Err(error) => {
                        ui.colored_label(egui::Color32::LIGHT_RED, error.to_string());
                    }
                }
            });
        for field in EXPORT_FIELDS {
            self.show_field(ui, *field, text);
        }
        ui.collapsing(tr!(text, "chart-tools-play-options"), |ui| {
            for field in PLAY_FIELDS {
                self.show_field(ui, *field, text);
            }
        });
    }

    fn show_field(
        &mut self,
        ui: &mut egui::Ui,
        (flag, description, choices): Field,
        text: Localizer,
    ) {
        let value = self.values.entry(flag).or_default();
        ui.horizontal_wrapped(|ui| {
            ui.label(flag);
            if choices.is_empty() {
                ui.add(egui::TextEdit::singleline(value).id_salt(flag).desired_width(180.0));
            } else {
                let default = if flag == "--encoder" {
                    "auto".to_owned()
                } else {
                    tr!(text, "chart-tools-default")
                };
                egui::ComboBox::from_id_salt(flag)
                    .selected_text(if value.is_empty() { default.as_str() } else { value.as_str() })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(value, String::new(), default);
                        for choice in choices {
                            ui.selectable_value(value, (*choice).to_owned(), *choice);
                        }
                    });
            }
        });
        ui.small(text.text(description));
    }

    fn args(&self, profile_id: &str, output: &Path, inspect: bool) -> Vec<String> {
        let mut args = vec!["export".into(), "video".into()];
        args.push(format!("--profile={}", self.profile.as_deref().unwrap_or(profile_id)));
        for &(flag, _, _) in EXPORT_FIELDS.iter().chain(PLAY_FIELDS) {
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
        if self.battle {
            args.push(cli::VIEWER_BATTLE_ARG.into());
        }
        if inspect {
            args.push("--print-effective-options".into());
        }
        args
    }

    pub(crate) fn start(
        &mut self,
        row: &SelectChartRow,
        paths: &AppPaths,
        profile_id: &str,
        inspect: bool,
    ) {
        let Some(chart) = &row.chart else { return };
        let output = output_path(paths, &self.output);
        let args = self.args(profile_id, &output, inspect);
        let request = ExportRequest {
            chart: ActiveExport { sha256: chart.sha256, title: chart.title.clone(), inspect },
            paths: paths.clone(),
            table: row.table_text.table_level.clone(),
            output,
            use_default_directory: !Path::new(self.output.trim()).is_absolute(),
            args,
        };
        self.enqueue(request);
    }

    fn enqueue(&mut self, request: ExportRequest) {
        if self.is_running() {
            self.pending.push_back(request);
        } else {
            self.launch(request);
        }
    }

    fn launch(&mut self, request: ExportRequest) {
        let ExportRequest { chart, paths, table, output, use_default_directory, args } = request;
        let ActiveExport { sha256, inspect, .. } = chart;
        self.active = Some(chart);
        let status = Arc::clone(&self.status);
        let on_finished = self.on_finished.clone();
        #[cfg(all(test, windows))]
        let test_worker = self.test_worker.clone();
        *status.lock().unwrap() = ExportStatus::Running { percent: 0, detail: String::new() };
        let result = std::thread::Builder::new().name("video-export".into()).spawn(move || {
            let result = (|| {
                let db = LibraryDatabase::open_read_only(&paths.library_db)?;
                let chart_id =
                    db.chart_id_by_sha256(sha256)?.context("chart is no longer in the library")?;
                let source = db.verified_chart_source(chart_id)?;
                ensure!(source.chart.sha256 == sha256, "chart changed in the library");
                let path = crate::chart_asset::canonical_chart_path(&source.path)?;
                let output = cli::resolve_video_output(
                    &output,
                    &table,
                    &source.chart.title,
                    &source.chart.subtitle,
                )?;
                let mut args = args;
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
                let command = cli::parse_command(&args)?;
                let Command::Export(options) = command else { unreachable!("export args") };
                if use_default_directory && !inspect {
                    std::fs::create_dir_all(paths.data_dir.join("videos"))?;
                }
                let worker = Process::new(std::env::current_exe()?);
                #[cfg(all(test, windows))]
                let worker = test_worker.as_ref().map(|command| command()).unwrap_or(worker);
                run_export(worker, args, &paths, inspect, &options.output, &status)
            })();
            *status.lock().unwrap() =
                result.unwrap_or_else(|error| ExportStatus::Error(format!("{error:#}")));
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

fn output_path(paths: &AppPaths, output: &str) -> PathBuf {
    let output = output.trim();
    let output = if output.is_empty() { cli::DEFAULT_VIDEO_OUTPUT } else { output };
    paths.data_dir.join("videos").join(output)
}

fn run_export(
    mut child: Process,
    args: Vec<String>,
    paths: &AppPaths,
    inspect: bool,
    output_path: &Path,
    status: &Mutex<ExportStatus>,
) -> Result<ExportStatus> {
    child.args(args).stdin(Stdio::null());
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

    if inspect {
        let output = child.output().context("could not launch BMZ Player")?;
        check_exit(output.status, &String::from_utf8_lossy(&output.stderr))?;
        return Ok(ExportStatus::Inspected(String::from_utf8_lossy(&output.stdout).into_owned()));
    }

    let mut child = child
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .context("could not launch BMZ Player")?;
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
    check_exit(child.wait()?, &diagnostic)?;
    read_result.context("could not read BMZ Player output")?;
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
    fn export_form_preserves_values_and_uses_cli_validation() {
        let mut form = VideoExportPanel {
            profile: Some("other".into()),
            metadata: true,
            ..Default::default()
        };
        form.values.insert("--fps", "60000/1001".into());
        form.values.insert("--replay-slot", "4".into());
        let parse = |form: &VideoExportPanel| {
            let mut args = form.args("current", Path::new("out file.mp4"), false);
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
        assert!(options.metadata);
        assert!(!options.overwrite);
        form.values.insert("--seed", "42".into());
        assert!(parse(&form).is_err());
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
            form.enqueue(ExportRequest {
                chart: ActiveExport { sha256: [index; 32], title: profile.into(), inspect: false },
                paths: data.paths.clone(),
                table: String::new(),
                args: form.args(profile, &output, false),
                output,
                use_default_directory: true,
            });
        }
        assert_eq!(
            form.chart_progress(),
            Some(([1; 32], SelectRowTaskProgress { fraction: 0.42, lamp: 4 }))
        );
        assert!(form.poll(text).is_none());
        assert_eq!(form.pending.len(), 2);
        assert!(rx.try_recv().is_err());

        *form.status.lock().unwrap() = ExportStatus::Exported("one.mp4".into());
        assert!(form.poll(text).unwrap().contains("one.mp4"));
        assert_eq!(form.active.as_ref().unwrap().sha256, [2; 32]);
        assert_eq!(form.pending[0].args, form.args("third", Path::new("three.mp4"), false));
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
        run_nvenc_queue_faults(&[("eos", "EOS rejected")], true);
        assert_occupied();
    }

    #[cfg(windows)]
    fn run_nvenc_queue_faults(cases: &[(&'static str, &str)], require_nvenc: bool) {
        use crate::{
            config::{profile_config::ProfileConfig, save::save_profile_config},
            storage::{
                import::import_chart_file,
                migration::{LIBRARY_MIGRATIONS, run_migrations},
            },
        };
        use std::fs;

        let executable = PathBuf::from(std::env::var_os("BMZ_TEST_NVENC_WORKER").unwrap());
        let ffmpeg = std::env::var("BMZ_TEST_FFMPEG").unwrap_or_else(|_| "ffmpeg".into());
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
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
        let mut profile = ProfileConfig::new_default("default", "NVENC fault test", 0);
        profile.skin = Default::default();
        save_profile_config(&profile_path, &profile).unwrap();
        let chart = root.join("chart.bms");
        fs::write(&chart, "#TITLE Queue fault test\n#BPM 240\n#00111:0100\n").unwrap();
        let mut db = LibraryDatabase::open(&paths.library_db).unwrap();
        run_migrations(db.conn_mut(), LIBRARY_MIGRATIONS).unwrap();
        let imported = import_chart_file(&mut db, &chart, None, Some(42), 0).unwrap();
        let sha256 = imported.chart.identity.file_sha256;
        drop(db);

        for &(fault, expected_trace) in cases {
            let trace = root.join(format!("{fault}.log"));
            let (tx, rx) = std::sync::mpsc::channel();
            let mut panel = VideoExportPanel::new(move || {
                let _ = tx.send(());
            });
            let executable = executable.clone();
            let trace_path = trace.clone();
            panel.test_worker = Some(Arc::new(move || {
                let mut worker = Process::new(&executable);
                worker
                    .env_remove("BMZ_VIDEO_EXPORT_DISABLE_DX12_NVENC")
                    .env("BMZ_TEST_NVENC_FAULT", fault)
                    .env("BMZ_TEST_NVENC_TRACE", &trace_path);
                worker
            }));
            panel.metadata = true;
            panel.values.insert("--resolution", "320x180".into());
            panel.values.insert("--fps", "12".into());
            panel.values.insert("--seed", "42".into());
            panel.values.insert("--ffmpeg", ffmpeg.clone());
            let first = root.join(format!("{fault}-first.mp4"));
            let second = root.join(format!("{fault}-second.mp4"));
            let (first_encoder, second_encoder) =
                if require_nvenc { ("nvenc", "nvenc") } else { ("auto", "software") };
            for (title, output, encoder) in
                [("first", &first, first_encoder), ("second", &second, second_encoder)]
            {
                panel.values.insert("--encoder", encoder.into());
                panel.enqueue(ExportRequest {
                    chart: ActiveExport { sha256, title: title.into(), inspect: false },
                    paths: paths.clone(),
                    table: String::new(),
                    output: output.clone(),
                    use_default_directory: false,
                    args: panel.args("default", output, false),
                });
            }
            assert_eq!(panel.pending.len(), 1);
            let text = Localizer::new(crate::i18n::AppLocale::En);
            for output in [&first, &second] {
                rx.recv_timeout(Duration::from_secs(35))
                    .unwrap_or_else(|_| panic!("{fault} queue timed out"));
                let message = panel.poll(text).unwrap();
                assert!(output.is_file(), "{fault}: {message}");
                let metadata: serde_json::Value = serde_json::from_slice(
                    &fs::read(output.with_extension("export.json")).unwrap(),
                )
                .unwrap();
                assert_eq!(metadata["video_transport"], "readback", "{fault}");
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
            if fault != "device" {
                let expected_locks = if fault == "lock" || require_nvenc { 2 } else { 1 };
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
