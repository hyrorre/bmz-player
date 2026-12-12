//! The window that shows how far the helper got while it replaces the Linux tar.gz package.
//!
//! The helper may load only glibc and `libgcc_s.so.1`, so it cannot open a window. Before the
//! player closes, it starts this binary again with [`ARG`]: a small window without the
//! instance lock, the libraries, audio or the skin renderer. It reads the helper's reports
//! (`bmz_updater::linux_tar::Report`) on stdin and closes when the restarted player says that
//! its window is up. It loads its fonts and paints its first frame before it answers
//! [`SHOWN`], so nothing is read from the package once the helper starts replacing it. A
//! window that does not answer in time is stopped, and the update goes on without it.
use anyhow::{Context, Result};
use bmz_updater::{
    linux_tar::{Outcome, READY_FD_ENV, Report},
    progress::{ApplyProgress, ApplyStage, ApplyTexts},
};
use serde::{Deserialize, Serialize};
use std::{
    io::{BufRead, BufReader, Write},
    os::unix::process::CommandExt,
    path::PathBuf,
    process::{ChildStdout, Command, ExitCode, Stdio},
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};
use winit::{
    application::ApplicationHandler,
    dpi::LogicalSize,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy},
    window::{Window, WindowAttributes, WindowId},
};

/// The only argument of the progress window process.
pub(crate) const ARG: &str = "--bmz-update-progress";
/// What the player passes to the window, as JSON.
const SETTINGS_ENV: &str = "BMZ_UPDATE_PROGRESS";
/// Written on stdout once the window is up.
const SHOWN: &str = "SHOWN";
/// How long the player waits for [`SHOWN`] before it closes all the same.
const SHOW_TIMEOUT: Duration = Duration::from_secs(10);
/// How long the window waits for the restarted player. A version that does not say when its
/// window is up keeps the pipe open until it exits.
const START_TIMEOUT: Duration = Duration::from_secs(90);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Settings {
    pub texts: ApplyTexts,
    pub locale: String,
    pub font_dirs: Vec<PathBuf>,
}

/// Starts the window with the helper's output as its input, and waits until it is up. The
/// window goes on after this process exits; nothing waits for it.
pub(crate) fn spawn(input: ChildStdout, settings: &Settings) -> Result<()> {
    let mut command = Command::new(std::env::current_exe().context("find the BMZ executable")?);
    command.arg(ARG).env(SETTINGS_ENV, serde_json::to_string(settings)?);
    start(command, Stdio::from(input), SHOW_TIMEOUT)
}

/// Starts `command` and waits up to `timeout` until it answers [`SHOWN`]. Only a window that
/// answered in time is left running. Any other is killed and reaped before this returns, so a
/// window that is still starting never reads from the package while the helper replaces it,
/// and the update goes on without a window.
fn start(mut command: Command, input: Stdio, timeout: Duration) -> Result<()> {
    command.env_remove(READY_FD_ENV).stdin(input).stdout(Stdio::piped()).stderr(Stdio::null());
    // SAFETY: setsid is async-signal-safe. Like the helper, the window keeps running when
    // the terminal that started BMZ Player is closed.
    unsafe {
        command.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let mut child = command.spawn().context("start the update progress window")?;
    let stdout = child.stdout.take().context("missing progress window output")?;
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = BufReader::new(stdout).read_line(&mut line);
        let _ = sender.send(line);
    });
    let result = match receiver.recv_timeout(timeout) {
        Ok(line) if line.trim() == SHOWN => return Ok(()),
        Ok(_) => anyhow::anyhow!("the update progress window could not open"),
        Err(_) => anyhow::anyhow!("the update progress window did not open in time"),
    };
    // The window may still be starting; a late answer is not read any more.
    let _ = child.kill();
    let _ = child.wait();
    Err(result)
}

/// Runs the window when `args` asks for it.
pub(crate) fn entry(args: &[String]) -> Option<ExitCode> {
    (args.len() == 1 && args[0] == ARG).then(run)
}

fn run() -> ExitCode {
    let settings = std::env::var(SETTINGS_ENV)
        .ok()
        .and_then(|json| serde_json::from_str::<Settings>(&json).ok())
        .unwrap_or_else(|| Settings {
            texts: ApplyTexts::default(),
            locale: String::new(),
            font_dirs: Vec::new(),
        });
    let Ok(event_loop) = EventLoop::<Option<Report>>::with_user_event().build() else {
        return ExitCode::FAILURE;
    };
    read_reports(event_loop.create_proxy());
    let mut app = ProgressApp { settings, tracker: Tracker::default(), view: None, shown: false };
    match event_loop.run_app(&mut app) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

/// Sends each report on stdin to the window, then `None` at the end of the input.
fn read_reports(proxy: EventLoopProxy<Option<Report>>) {
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if let Some(report) = Report::parse(&line)
                && proxy.send_event(Some(report)).is_err()
            {
                return;
            }
        }
        let _ = proxy.send_event(None);
    });
}

/// What the window shows.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum State {
    Working(ApplyProgress),
    /// Something the player must read, until the window is closed.
    Message(String),
    /// Nothing more to show: the window closes.
    Done,
}

#[derive(Debug)]
pub(crate) struct Tracker {
    state: State,
    outcome: Option<Outcome>,
    /// Whether the helper reported anything: it does once the player committed the update.
    reported: bool,
    starting_since: Option<Instant>,
}

impl Default for Tracker {
    fn default() -> Self {
        Self {
            state: State::Working(ApplyProgress::at(ApplyStage::Waiting, false)),
            outcome: None,
            reported: false,
            starting_since: None,
        }
    }
}

impl Tracker {
    pub(crate) fn state(&self) -> &State {
        &self.state
    }

    /// Takes the next report, or `None` at the end of the helper's output.
    pub(crate) fn update(&mut self, report: Option<Report>, texts: &ApplyTexts, now: Instant) {
        // A message stays until the window is closed.
        if !matches!(self.state, State::Working(_)) {
            return;
        }
        match report {
            Some(Report::Progress(progress)) => {
                self.reported = true;
                if progress.stage == ApplyStage::Starting {
                    self.starting_since.get_or_insert(now);
                }
                self.state = State::Working(progress);
            }
            Some(Report::Outcome(outcome)) => {
                self.reported = true;
                self.outcome = Some(outcome);
                if outcome == Outcome::Interrupted {
                    self.state = State::Message(texts.interrupted.clone());
                }
            }
            Some(Report::Ready) => self.state = State::Done,
            None => {
                self.state = match (self.reported, self.outcome) {
                    // The player did not commit the update; nothing happened.
                    (false, _) => State::Done,
                    (true, Some(Outcome::Updated)) => State::Message(texts.restart_failed.clone()),
                    (true, Some(Outcome::Failed)) => {
                        State::Message(format!("{}\n{}", texts.failed, texts.unchanged))
                    }
                    // The helper stopped half way; the launcher finishes or undoes it.
                    (true, Some(Outcome::Interrupted) | None) => {
                        State::Message(texts.interrupted.clone())
                    }
                };
            }
        }
    }

    /// The restarted player did not say that its window is up in time. It may be a version
    /// that does not tell; the window closes as if it had.
    pub(crate) fn expire(&mut self, now: Instant) {
        if matches!(self.state, State::Working(_))
            && self.starting_since.is_some_and(|since| now.duration_since(since) >= START_TIMEOUT)
        {
            self.state = State::Done;
        }
    }

    fn deadline(&self) -> Option<Instant> {
        self.starting_since.map(|since| since + START_TIMEOUT)
    }
}

/// The height of the progress bar, and of the spinner in its place.
const BAR_HEIGHT: f32 = 18.0;

/// How full the bar is, or `None` for a stage without a measure (the window shows a spinner).
/// The last stage shows a full bar, like the Windows progress dialog.
pub(crate) fn bar_fraction(progress: &ApplyProgress) -> Option<f32> {
    if progress.stage == ApplyStage::Starting {
        Some(1.0)
    } else if progress.total > 1 {
        Some((progress.done as f64 / progress.total as f64).clamp(0.0, 1.0) as f32)
    } else {
        None
    }
}

struct View {
    window: Arc<Window>,
    surface: bmz_render::renderer::EguiSurface,
    ctx: egui::Context,
    input: egui_winit::State,
}

struct ProgressApp {
    settings: Settings,
    tracker: Tracker,
    view: Option<View>,
    /// Whether [`SHOWN`] was written.
    shown: bool,
}

/// Whether a paint is the first one that reached the screen. The window says that it is up
/// only then: a window that was created may not be on screen yet (on Wayland, a surface is
/// mapped by its first frame).
fn first_paint(drawn: bool, shown: &mut bool) -> bool {
    let first = drawn && !*shown;
    *shown |= first;
    first
}

impl ProgressApp {
    fn open(&mut self, event_loop: &ActiveEventLoop) -> Result<View> {
        let attributes = WindowAttributes::default()
            .with_title(self.settings.texts.title.clone())
            .with_window_icon(crate::app::platform::app_window_icon())
            .with_inner_size(LogicalSize::new(480.0, 132.0))
            .with_resizable(false);
        let window = Arc::new(event_loop.create_window(attributes)?);
        let size = window.inner_size();
        let surface = bmz_render::renderer::EguiSurface::new(
            Arc::clone(&window),
            event_loop.owned_display_handle(),
            bmz_render::renderer::SurfaceSize { width: size.width, height: size.height },
        )?;
        let ctx = egui::Context::default();
        let coverage = crate::i18n::AppLocale::from_code(&self.settings.locale)
            .unwrap_or_default()
            .font_coverage();
        crate::ui::install_egui_cjk_fonts(&ctx, coverage, &self.settings.font_dirs);
        let input = egui_winit::State::new(
            ctx.clone(),
            egui::ViewportId::ROOT,
            &window,
            Some(window.scale_factor() as f32),
            None,
            None,
        );
        Ok(View { window, surface, ctx, input })
    }

    fn draw(&mut self, event_loop: &ActiveEventLoop) {
        let Some(view) = &mut self.view else { return };
        let texts = &self.settings.texts;
        let state = self.tracker.state().clone();
        let mut close = false;
        let raw_input = view.input.take_egui_input(&view.window);
        let output = view.ctx.run_ui(raw_input, |ui| {
            egui::Frame::new().inner_margin(16.0).show(ui, |ui| match &state {
                State::Working(progress) => {
                    ui.strong(texts.stage(progress.stage));
                    ui.add_space(8.0);
                    match bar_fraction(progress) {
                        Some(fraction) => ui.add(egui::ProgressBar::new(fraction)),
                        None => ui.add(egui::Spinner::new().size(BAR_HEIGHT)),
                    };
                    ui.add_space(8.0);
                    ui.label(&texts.notice);
                    ui.label(&texts.keep_closed);
                }
                State::Message(message) => {
                    ui.label(message);
                    ui.add_space(8.0);
                    close = ui.button(&texts.close).clicked();
                }
                State::Done => {}
            });
        });
        view.input.handle_platform_output(&view.window, output.platform_output);
        let frame = bmz_render::ui::EguiFrame {
            primitives: view.ctx.tessellate(output.shapes, output.pixels_per_point),
            textures_delta: output.textures_delta,
            pixels_per_point: output.pixels_per_point,
        };
        let background = view.ctx.global_style().visuals.panel_fill;
        let drawn = view.surface.paint(&frame, background);
        if first_paint(drawn, &mut self.shown) {
            let mut stdout = std::io::stdout();
            let _ = writeln!(stdout, "{SHOWN}").and_then(|()| stdout.flush());
        }
        if close {
            event_loop.exit();
        } else if !drawn || output.viewport_output.values().any(|v| v.repaint_delay.is_zero()) {
            view.window.request_redraw();
        }
    }

    fn after_update(&mut self, event_loop: &ActiveEventLoop) {
        if self.tracker.state() == &State::Done {
            event_loop.exit();
        } else if let Some(view) = &self.view {
            view.window.request_redraw();
        }
    }
}

impl ApplicationHandler<Option<Report>> for ProgressApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.view.is_some() {
            return;
        }
        match self.open(event_loop) {
            // It says that it is up after its first paint (`draw`).
            Ok(view) => {
                view.window.request_redraw();
                self.view = Some(view);
            }
            // Without a window the update goes on; the player stops waiting.
            Err(_) => event_loop.exit(),
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, report: Option<Report>) {
        self.tracker.update(report, &self.settings.texts, Instant::now());
        self.after_update(event_loop);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(view) = &mut self.view else { return };
        let response = view.input.on_window_event(&view.window, &event);
        match event {
            // Like the Windows progress dialog, it cannot be closed while the helper works.
            WindowEvent::CloseRequested => {
                if matches!(self.tracker.state(), State::Message(_)) {
                    event_loop.exit();
                }
            }
            WindowEvent::Resized(size) => {
                view.surface.resize(bmz_render::renderer::SurfaceSize {
                    width: size.width,
                    height: size.height,
                });
                view.window.request_redraw();
            }
            WindowEvent::RedrawRequested => self.draw(event_loop),
            _ if response.repaint => view.window.request_redraw(),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.tracker.expire(Instant::now());
        if self.tracker.state() == &State::Done {
            event_loop.exit();
            return;
        }
        event_loop.set_control_flow(match self.tracker.deadline() {
            Some(deadline) => ControlFlow::WaitUntil(deadline),
            None => ControlFlow::Wait,
        });
    }
}

#[cfg(test)]
mod tests;
