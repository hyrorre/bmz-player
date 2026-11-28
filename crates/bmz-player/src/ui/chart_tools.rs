use super::SettingsPage;
use crate::{
    cli::{self, Command},
    i18n::Localizer,
    paths::AppPaths,
    storage::library_db::{ChartListItem, LibraryDatabase},
};
use anyhow::{Context, Result, ensure};
use fluent_bundle::FluentArgs;
use std::{
    collections::HashMap,
    io::{BufRead, BufReader},
    path::Path,
    process::{Command as Process, ExitStatus, Stdio},
    sync::{Arc, Mutex},
    time::Duration,
};
use winit::keyboard::{KeyCode, PhysicalKey};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChartTool {
    Viewer,
    Export,
}

impl ChartTool {
    pub(crate) fn from_shortcut(key: PhysicalKey) -> Option<Self> {
        match key {
            PhysicalKey::Code(KeyCode::F6) => Some(Self::Viewer),
            PhysicalKey::Code(KeyCode::F7) => Some(Self::Export),
            _ => None,
        }
    }

    pub(super) fn settings_page(self) -> SettingsPage {
        match self {
            Self::Viewer => SettingsPage::ChartViewer,
            Self::Export => SettingsPage::VideoExport,
        }
    }

    fn fields(self) -> &'static [Field] {
        match self {
            Self::Viewer => VIEWER_FIELDS,
            Self::Export => EXPORT_FIELDS,
        }
    }
}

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

// The flags stay in CLI spelling. The descriptions and default hints are localized.
const VIEWER_FIELDS: &[Field] = &[
    ("--start-measure", "chart-tools-measure", &[]),
    ("--renderer", "chart-tools-renderer", &["auto", "vulkan", "metal", "dx12", "gl"]),
    ("--window-mode", "chart-tools-window-mode", &["windowed", "borderless", "exclusive"]),
    ("--window-size", "chart-tools-window-size", &[]),
    ("--monitor", "chart-tools-monitor", &[]),
    ("--lua-skin-runtime", "chart-tools-lua-mode", &["auto", "compat"]),
];
const EXPORT_FIELDS: &[Field] = &[
    ("--resolution", "chart-tools-resolution", &[]),
    ("--fps", "chart-tools-fps", &[]),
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
pub(super) struct ChartTools {
    viewer: ChartToolForm,
    export: ChartToolForm,
}

#[derive(Default)]
struct ChartToolForm {
    values: HashMap<&'static str, String>,
    battle: bool,
    skip_result: bool,
    overwrite: bool,
    output: String,
    job_title: String,
    status: Arc<Mutex<ToolStatus>>,
}

#[derive(Clone, Default)]
enum ToolStatus {
    #[default]
    Idle,
    Running(String),
    ViewerClosed,
    Exported(String),
    Inspected(String),
    Error(String),
}

impl ChartTools {
    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        tool: ChartTool,
        chart: Option<&ChartListItem>,
        app_paths: &AppPaths,
        profile_id: &str,
        text: Localizer,
    ) {
        let form = match tool {
            ChartTool::Viewer => &mut self.viewer,
            ChartTool::Export => &mut self.export,
        };
        let status = form.status.lock().unwrap().clone();
        let busy = matches!(status, ToolStatus::Running(_));
        if let Some(chart) = chart {
            ui.label(tr!(text, "chart-tools-chart", "title" => chart.title.as_str()));
        } else {
            ui.label(tr!(text, "chart-tools-select-chart"));
        }
        let (description, run_label) = match tool {
            ChartTool::Viewer => ("chart-tools-viewer-help", "chart-tools-open-viewer"),
            ChartTool::Export => ("chart-tools-export-help", "chart-tools-start-export"),
        };
        ui.label(text.text(description));

        ui.add_enabled_ui(!busy, |ui| {
            form.show_fields(ui, tool, chart, profile_id, text);
            ui.separator();
            ui.add_enabled_ui(chart.is_some(), |ui| {
                ui.horizontal_wrapped(|ui| {
                    let run = ui.button(text.text(run_label)).clicked();
                    let inspect = ui.button(tr!(text, "chart-tools-inspect")).clicked();
                    if (run || inspect)
                        && let Some(chart) = chart
                    {
                        form.start(tool, chart, app_paths, profile_id, inspect);
                    }
                });
                ui.small(tr!(text, "chart-tools-inspect-help"));
            });
        });

        match status {
            ToolStatus::Idle => {}
            ToolStatus::Running(progress) => {
                ui.horizontal_wrapped(|ui| {
                    ui.spinner();
                    ui.label(tr!(text, "chart-tools-running"));
                    ui.label(&form.job_title);
                    if !progress.is_empty() {
                        ui.label(progress);
                    }
                });
                ui.ctx().request_repaint_after(Duration::from_millis(250));
            }
            ToolStatus::ViewerClosed => {
                ui.label(tr!(text, "chart-tools-viewer-closed"));
            }
            ToolStatus::Exported(path) => {
                ui.label(tr!(text, "chart-tools-exported", "path" => path));
            }
            ToolStatus::Inspected(json) => {
                ui.add(
                    egui::Label::new(egui::RichText::new(json).monospace()).wrap().selectable(true),
                );
            }
            ToolStatus::Error(error) => {
                ui.colored_label(egui::Color32::LIGHT_RED, error);
            }
        }
    }
}

impl ChartToolForm {
    fn show_fields(
        &mut self,
        ui: &mut egui::Ui,
        tool: ChartTool,
        chart: Option<&ChartListItem>,
        profile_id: &str,
        text: Localizer,
    ) {
        if tool == ChartTool::Viewer {
            ui.checkbox(&mut self.battle, "--battle");
            ui.small(tr!(text, "chart-tools-battle"));
            ui.checkbox(&mut self.skip_result, "--skip-result");
            ui.small(tr!(text, "chart-tools-skip-result"));
        } else {
            ui.label("--output");
            ui.horizontal_wrapped(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.output).hint_text("output.mp4"));
                if ui.button(tr!(text, "chart-tools-browse")).clicked() {
                    let mut dialog = rfd::FileDialog::new().add_filter("MP4", &["mp4"]);
                    if let Some(name) =
                        Path::new(self.output.trim()).file_name().and_then(|n| n.to_str())
                    {
                        dialog = dialog.set_file_name(name);
                    } else if let Some(chart) = chart {
                        dialog = dialog.set_file_name(suggested_file_name(&chart.title));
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
            ui.checkbox(&mut self.overwrite, "--overwrite");
            ui.small(tr!(text, "chart-tools-overwrite"));
        }

        ui.label("--profile");
        ui.add(
            egui::TextEdit::singleline(self.values.entry("--profile").or_default())
                .id_salt("--profile")
                .hint_text(profile_id),
        );
        ui.small(tr!(text, "chart-tools-profile", "id" => profile_id));
        for field in tool.fields() {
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
                let default = tr!(text, "chart-tools-default");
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

    fn args(&self, tool: ChartTool, profile_id: &str, inspect: bool) -> Vec<String> {
        let mut args = match tool {
            ChartTool::Viewer => vec![cli::VIEWER_PLAY_ARG.into()],
            ChartTool::Export => vec!["export".into(), "video".into()],
        };
        let profile = self.values.get("--profile").map(|s| s.trim()).filter(|s| !s.is_empty());
        args.push(format!("--profile={}", profile.unwrap_or(profile_id)));
        for &(flag, _, _) in tool.fields().iter().chain(PLAY_FIELDS) {
            if let Some(value) = self.values.get(flag).map(|s| s.trim()).filter(|s| !s.is_empty()) {
                args.push(format!("{flag}={value}"));
            }
        }
        match tool {
            ChartTool::Viewer => {
                if self.battle {
                    args.push(cli::VIEWER_BATTLE_ARG.into());
                }
                if self.skip_result {
                    args.push(cli::SKIP_RESULT_ARG.into());
                }
            }
            ChartTool::Export => {
                let output = self.output.trim();
                let output = if inspect && output.is_empty() { "output.mp4" } else { output };
                args.push(format!("--output={output}"));
                if self.overwrite {
                    args.push("--overwrite".into());
                }
            }
        }
        if inspect {
            args.push("--print-effective-options".into());
        }
        args
    }

    fn start(
        &mut self,
        tool: ChartTool,
        chart: &ChartListItem,
        app_paths: &AppPaths,
        profile_id: &str,
        inspect: bool,
    ) {
        let args = self.args(tool, profile_id, inspect);
        let paths = app_paths.clone();
        let status = Arc::clone(&self.status);
        let chart_id = chart.chart_id;
        self.job_title.clone_from(&chart.title);
        *status.lock().unwrap() = ToolStatus::Running(String::new());
        let result = std::thread::Builder::new().name("chart-tool".into()).spawn(move || {
            let result = run_tool(tool, chart_id, args, &paths, inspect, &status)
                .unwrap_or_else(|error| ToolStatus::Error(format!("{error:#}")));
            *status.lock().unwrap() = result;
        });
        if let Err(error) = result {
            *self.status.lock().unwrap() = ToolStatus::Error(error.to_string());
        }
    }
}

fn suggested_file_name(title: &str) -> String {
    let name: String = title
        .chars()
        .map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '_' } else { c })
        .take(80)
        .collect();
    let name = name.trim_matches([' ', '.']);
    format!("{}.mp4", if name.is_empty() { "bmz-export" } else { name })
}

fn run_tool(
    tool: ChartTool,
    chart_id: i64,
    mut args: Vec<String>,
    paths: &AppPaths,
    inspect: bool,
    status: &Mutex<ToolStatus>,
) -> Result<ToolStatus> {
    let db = LibraryDatabase::open_read_only(&paths.library_db)?;
    let chart = db.verified_chart_source(chart_id)?;
    drop(db);
    let path = crate::chart_asset::canonical_chart_path(&chart.path)?;
    args.push(path.to_str().context("chart path is not valid Unicode")?.to_owned());
    let invocation = cli::parse_cli_command(&args)?;
    let output_path = match &invocation.command {
        Command::Export(options) => Some(options.output.display().to_string()),
        _ => None,
    };

    let mut child = Process::new(std::env::current_exe()?);
    child.args(args).stdin(Stdio::null());
    child
        .env("BMZ_RESOURCE_DIR", &paths.resource_dir)
        .env("BMZ_DATA_DIR", &paths.data_dir)
        .env("BMZ_CACHE_DIR", &paths.cache_dir)
        .env("BMZ_LOGS_DIR", &paths.logs_dir);
    if tool == ChartTool::Viewer {
        child.env(cli::STANDALONE_VIEWER_ENV, "1");
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
        child.creation_flags(CREATE_NO_WINDOW);
    }

    if inspect {
        let output = child.output().context("could not launch BMZ Player")?;
        check_exit(output.status, &String::from_utf8_lossy(&output.stderr))?;
        return Ok(ToolStatus::Inspected(String::from_utf8_lossy(&output.stdout).into_owned()));
    }

    let mut child = child
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .context("could not launch BMZ Player")?;
    let mut diagnostic = String::new();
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
                } else if line.contains(" frames | ") {
                    *status.lock().unwrap() = ToolStatus::Running(line.to_owned());
                }
            }
            Err(error) => break Err(error),
        }
    };
    drop(stderr);
    check_exit(child.wait()?, &diagnostic)?;
    read_result.context("could not read BMZ Player output")?;

    Ok(match output_path {
        Some(path) => ToolStatus::Exported(path),
        None => ToolStatus::ViewerClosed,
    })
}

fn check_exit(status: ExitStatus, diagnostic: &str) -> Result<()> {
    ensure!(status.success(), "BMZ Player ({status})\n{}", diagnostic.trim());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viewer_arguments_keep_profile_overrides_and_the_chart_path() {
        let mut form = ChartToolForm { battle: true, skip_result: true, ..Default::default() };
        form.values.insert("--renderer", "dx12".into());
        form.values.insert("--start-measure", "12".into());
        form.values.insert("--green-number", "400".into());
        let path = "D:/songs/日本語 pack.zip!/song/example.bms";
        let mut args = form.args(ChartTool::Viewer, "current", false);
        args.push(path.into());
        let invocation = cli::parse_cli_command(args).unwrap();
        let Command::Run(options) = invocation.command else { panic!("expected Viewer") };
        assert!(options.viewer_play && options.battle_on_start && options.skip_result);
        assert!(options.uses_viewer_ipc());
        assert!(!cli::AppOptions { viewer_standalone: true, ..options.clone() }.uses_viewer_ipc());
        assert_eq!(options.boot_play_path.as_deref(), Some(path));
        assert_eq!(options.start_measure, Some(12));
        assert_eq!(options.play_overrides.values["green-number"], serde_json::json!(400));
        assert_eq!(invocation.profile_id.as_deref(), Some("current"));
    }

    #[test]
    fn export_form_preserves_values_and_uses_cli_validation() {
        let mut form = ChartToolForm { output: "out file.mp4".into(), ..Default::default() };
        form.values.insert("--profile", "other".into());
        form.values.insert("--fps", "60000/1001".into());
        form.values.insert("--replay-slot", "4".into());
        let parse = |form: &ChartToolForm| {
            let mut args = form.args(ChartTool::Export, "current", false);
            args.push("sample chart.bms".into());
            cli::parse_cli_command(args)
        };
        let invocation = parse(&form).unwrap();
        let Command::Export(options) = invocation.command else { panic!("expected export") };
        assert_eq!(invocation.profile_id.as_deref(), Some("other"));
        assert_eq!(options.output, Path::new("out file.mp4"));
        assert_eq!(options.replay_slot, Some(4));
        assert_eq!(options.fps, cli::FrameRate { numerator: 60_000, denominator: 1_001 });
        assert!(!options.overwrite);
        form.values.insert("--seed", "42".into());
        assert!(parse(&form).is_err());
    }
}
