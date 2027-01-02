//! Judge timing checker: the dialog on the Play settings page and the panel
//! shown over the play screen. The profile changes only on apply.

use std::collections::HashSet;

use bmz_core::key_mode::PlayKeyModes;
use bmz_render::snapshot::HitErrorRingSnapshot;
use winit::keyboard::KeyCode;

use super::*;
use crate::config::profile_config::PLAY_MODE_CONFIG_MODES;
use crate::offset_check as check;

/// A skin without lane rectangles is measured only this many times.
const LANE_TRIES: u8 = 10;

const PANEL_WIDTH: f32 = 340.0;
const PANEL_MARGIN: f32 = 16.0;

/// The change of the visual offset each button makes.
const ADJUST_BUTTONS: [(&str, i64); 4] =
    [("−5 ms", -5_000), ("−1 ms", -1_000), ("+1 ms", 1_000), ("+5 ms", 5_000)];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StartError {
    Audio,
    Open,
}

/// The line under the introduction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Notice {
    Failed(StartError),
    Ended,
}

/// What the panel over the play screen asks the app to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PanelRequest {
    Decide,
    Cancel,
}

#[derive(Default)]
pub(crate) struct OffsetCheckUi {
    dialog: Option<Dialog>,
}

struct Dialog {
    /// The key mode that is played and adjusted.
    mode: KeyMode,
    targets: HashSet<KeyMode>,
    phase: Phase,
}

enum Phase {
    Intro(Option<Notice>),
    Starting(InPlay),
    InPlay(InPlay),
    /// Holds the decided visual offset.
    Confirm(i64),
    /// Holds the visual offsets that were replaced.
    Applied(Vec<(KeyMode, i64)>),
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct InPlay {
    /// The saved visual offset the check was started with.
    visual_us: i64,
    presses: check::PressStats,
    /// The edited visual offset, once the chart plays.
    draft: Option<i64>,
    request: Option<PanelRequest>,
    /// The horizontal span of the lanes, 0..1 of the window.
    lanes: Option<(f32, f32)>,
    lane_tries: u8,
    /// Whether the player wants to hear the clicks.
    click: bool,
}

impl InPlay {
    fn new(visual_us: i64) -> Self {
        Self {
            visual_us,
            draft: None,
            presses: Default::default(),
            request: None,
            lanes: None,
            lane_tries: 0,
            click: false,
        }
    }

    /// Positive moves the notes earlier. Presses made with another offset say
    /// nothing about this one, so the reading starts over.
    fn nudge(&mut self, delta_us: i64) {
        let Some(draft) = self.draft else { return };
        let next = check::clamp_offset_us(draft + delta_us);
        if next != draft {
            self.draft = Some(next);
            self.presses.reset();
        }
    }
}

fn mode_config(
    profile: &ProfileConfig,
    mode: KeyMode,
) -> crate::config::profile_config::PlayModeConfig {
    profile.play_mode_config(PlayKeyModes::from_import(mode).input())
}

fn visual_offset_us(profile: &ProfileConfig, mode: KeyMode) -> i64 {
    mode_config(profile, mode).visual_offset_us
}

fn input_offset_us(profile: &ProfileConfig, mode: KeyMode) -> i64 {
    mode_config(profile, mode).judge_settings(&profile.judge).input_offset_us
}

fn available_id() -> egui::Id {
    egui::Id::new("offset_check_available")
}

fn request_id() -> egui::Id {
    egui::Id::new("offset_check_request")
}

pub(super) fn set_available(ctx: &egui::Context, available: bool) {
    ctx.data_mut(|data| data.insert_temp(available_id(), available));
}

fn available(ctx: &egui::Context) -> bool {
    ctx.data(|data| data.get_temp(available_id()).unwrap_or(false))
}

/// Entry point at the end of a key mode's timing settings. `mode` is the key
/// mode that is played and the initial target.
pub(super) fn offset_check_button(ui: &mut egui::Ui, mode: KeyMode, text: Localizer) {
    let available = available(ui.ctx());
    ui.horizontal_wrapped(|ui| {
        let button = egui::Button::new(tr!(text, "offset-check-open"));
        if ui.add_enabled(available, button).clicked() {
            ui.data_mut(|data| data.insert_temp(request_id(), mode));
        }
    });
    ui.small(if available {
        tr!(text, "offset-check-hint")
    } else {
        tr!(text, "offset-check-unavailable")
    });
}

impl OffsetCheckUi {
    fn open(&mut self, mode: KeyMode) {
        self.dialog =
            Some(Dialog { mode, targets: HashSet::from([mode]), phase: Phase::Intro(None) });
    }

    pub(crate) fn is_open(&self) -> bool {
        self.dialog.is_some()
    }

    fn phase(&self) -> Option<&Phase> {
        self.dialog.as_ref().map(|dialog| &dialog.phase)
    }

    fn set_phase(&mut self, phase: Phase) {
        if let Some(dialog) = &mut self.dialog {
            dialog.phase = phase;
        }
    }

    fn playing(&mut self) -> Option<&mut InPlay> {
        match &mut self.dialog {
            Some(Dialog { phase: Phase::InPlay(playing), .. }) => Some(playing),
            _ => None,
        }
    }

    /// The running check while it can still be edited: a request fades the
    /// play screen out, and nothing changes after that.
    fn editing(&mut self) -> Option<&mut InPlay> {
        self.playing().filter(|playing| playing.request.is_none())
    }

    #[cfg(test)]
    pub(crate) fn presses_for_test(&mut self) -> Option<check::PressStats> {
        self.playing().map(|playing| playing.presses)
    }

    /// The judge's errors so far. Nothing is counted after a request.
    pub(crate) fn presses(&mut self, ring: &HitErrorRingSnapshot) {
        if let Some(playing) = self.editing() {
            playing.presses.update(ring);
        }
    }

    /// Whether the running check is to play its clicks.
    pub(crate) fn click_sound(&self) -> bool {
        matches!(self.phase(), Some(Phase::InPlay(InPlay { click: true, .. })))
    }

    /// The panel replaces the menu.
    pub(crate) fn in_play(&self) -> bool {
        matches!(self.phase(), Some(Phase::InPlay(_)))
    }

    /// The key mode the app still has to start the play screen for.
    pub(crate) fn starting(&self) -> Option<KeyMode> {
        match &self.dialog {
            Some(Dialog { mode, phase: Phase::Starting(_), .. }) => Some(*mode),
            _ => None,
        }
    }

    pub(crate) fn started(&mut self) {
        if let Some(&Phase::Starting(playing)) = self.phase() {
            self.set_phase(Phase::InPlay(playing));
        }
    }

    pub(crate) fn start_failed(&mut self, error: StartError) {
        if self.starting().is_some() {
            self.set_phase(Phase::Intro(Some(Notice::Failed(error))));
        }
    }

    /// Takes the lane span of the playing screen and returns the visual offset
    /// to play with.
    pub(crate) fn play_update(&mut self, lanes: Option<(f32, f32)>) -> Option<i64> {
        let playing = self.editing()?;
        if playing.lanes.is_none() && lanes.is_none() {
            playing.lane_tries = playing.lane_tries.saturating_add(1);
        }
        playing.lanes = lanes.or(playing.lanes);
        Some(*playing.draft.get_or_insert(playing.visual_us))
    }

    pub(crate) fn needs_lanes(&self) -> bool {
        matches!(
            self.phase(),
            Some(Phase::InPlay(InPlay { lanes: None, lane_tries: ..LANE_TRIES, .. }))
        )
    }

    /// Positive moves the notes earlier.
    pub(crate) fn nudge(&mut self, delta_us: i64) {
        if let Some(playing) = self.editing() {
            playing.nudge(delta_us);
        }
    }

    /// The offset keys of the panel.
    pub(crate) fn key(&mut self, code: KeyCode) {
        match code {
            KeyCode::ArrowLeft => self.nudge(-1_000),
            KeyCode::ArrowRight => self.nudge(1_000),
            KeyCode::ArrowDown => self.nudge(-5_000),
            KeyCode::ArrowUp => self.nudge(5_000),
            _ => {}
        }
    }

    pub(crate) fn request(&self) -> Option<PanelRequest> {
        match self.phase() {
            Some(Phase::InPlay(playing)) => playing.request,
            _ => None,
        }
    }

    /// The play screen is gone.
    pub(crate) fn play_ended(&mut self) {
        let next = match self.phase() {
            Some(&Phase::InPlay(InPlay {
                request: Some(PanelRequest::Decide),
                draft: Some(draft),
                ..
            })) => Phase::Confirm(draft),
            Some(Phase::InPlay(_) | Phase::Starting(_)) => Phase::Intro(Some(Notice::Ended)),
            _ => return,
        };
        self.set_phase(next);
    }

    /// The menu cannot take a running check with it.
    pub(crate) fn close(&mut self) {
        if !matches!(self.phase(), Some(Phase::Starting(_) | Phase::InPlay(_))) {
            self.dialog = None;
        }
    }

    pub(super) fn show(
        &mut self,
        ctx: &egui::Context,
        profile: &mut ProfileConfig,
        text: Localizer,
    ) {
        if let Some(mode) = ctx.data_mut(|data| data.remove_temp::<KeyMode>(request_id()))
            && self.dialog.is_none()
        {
            self.open(mode);
        }
        let Some(dialog) = &mut self.dialog else { return };
        if matches!(dialog.phase, Phase::Starting(_) | Phase::InPlay(_)) {
            return;
        }
        let can_start = available(ctx);
        let mut close = false;
        let response = egui::Modal::new(egui::Id::new("offset_check")).show(ctx, |ui| {
            let screen = ctx.content_rect().size();
            ui.set_width((screen.x - 48.0).clamp(200.0, 480.0));
            ui.heading(tr!(text, "offset-check-title", "mode" => dialog.mode.as_str()));
            ui.add_space(6.0);
            // Without the minimum the area keeps the height of the previous
            // state and clips the buttons of a taller one.
            let height = (screen.y - 120.0).max(120.0);
            egui::ScrollArea::vertical()
                .id_salt("offset_check")
                .max_height(height)
                .min_scrolled_height(height.min(360.0))
                .show(ui, |ui| close = dialog.body(ui, profile, text, can_start));
        });
        // A stray click beside the dialog must not throw the result away.
        if close || (response.should_close() && !matches!(self.phase(), Some(Phase::Confirm(_)))) {
            self.close();
        }
    }

    /// The panel over the play screen.
    pub(super) fn show_play_panel(&mut self, ctx: &egui::Context, text: Localizer) {
        let Some(mode) = self.dialog.as_ref().map(|dialog| dialog.mode) else { return };
        let Some(playing) = self.playing() else { return };
        let screen = ctx.content_rect();
        let (placement, width, position, pivot) = panel_placement(screen, playing.lanes);
        // A title bar like the BMZ menu's. Closing is left to Cancel.
        egui::Window::new(tr!(text, "offset-check-title", "mode" => mode.as_str()))
            // A panel dragged aside stays there until the free side changes.
            .id(egui::Id::new(("offset_check_play", placement)))
            .resizable(false)
            .collapsible(true)
            .pivot(pivot)
            .default_pos(position)
            .show(ctx, |ui| {
                ui.set_width(width);
                let editable = playing.request.is_none();
                ui.add_enabled_ui(editable, |ui| play_panel(ui, text, playing));
            });
        // The keys of the check and of the play screen must not go to a widget.
        if let Some(id) = ctx.memory(|memory| memory.focused()) {
            ctx.memory_mut(|memory| memory.surrender_focus(id));
        }
        ctx.request_repaint();
    }
}

/// Where the panel starts: on the side the lanes leave more room, or in the
/// middle when the lanes are on both sides.
fn panel_placement(
    screen: egui::Rect,
    lanes: Option<(f32, f32)>,
) -> (&'static str, f32, egui::Pos2, egui::Align2) {
    let (left, right) = lanes.unwrap_or((0.0, 0.5));
    let free_left = (left * screen.width() - 2.0 * PANEL_MARGIN).max(0.0);
    let free_right = ((1.0 - right) * screen.width() - 2.0 * PANEL_MARGIN).max(0.0);
    // Leave room for the window frame.
    let fit = |free: f32| (free - 16.0).clamp(220.0, PANEL_WIDTH);
    let top = screen.top() + PANEL_MARGIN;
    if free_left.max(free_right) < 220.0 {
        let position = egui::pos2(screen.center().x, top);
        (
            "center",
            PANEL_WIDTH.min(screen.width() * 0.3).max(220.0),
            position,
            egui::Align2::CENTER_TOP,
        )
    } else if free_right >= free_left {
        let position = egui::pos2(screen.right() - PANEL_MARGIN, top);
        ("right", fit(free_right), position, egui::Align2::RIGHT_TOP)
    } else {
        let position = egui::pos2(screen.left() + PANEL_MARGIN, top);
        ("left", fit(free_left), position, egui::Align2::LEFT_TOP)
    }
}

fn play_panel(ui: &mut egui::Ui, text: Localizer, playing: &mut InPlay) {
    ui.label(tr!(text, "offset-check-play-guide"));
    if let Some(draft) = playing.draft {
        ui.strong(tr!(
            text,
            "offset-check-value",
            "now" => (draft / 1000).to_string(),
            "before" => (playing.visual_us / 1000).to_string()
        ));
        ui.horizontal_wrapped(|ui| {
            for (label, delta_us) in ADJUST_BUTTONS {
                if ui.button(label).clicked() {
                    playing.nudge(delta_us);
                }
            }
        });
        if playing.draft.is_some_and(check::at_offset_limit) {
            warning(ui, tr!(text, "offset-check-limit"));
        }
    }
    ui.small(tr!(text, "offset-check-keys"));
    press_lines(ui, text, &playing.presses);
    ui.checkbox(&mut playing.click, tr!(text, "offset-check-click"));
    ui.small(tr!(text, "offset-check-not-saved-note"));
    ui.horizontal_wrapped(|ui| {
        let decide = egui::Button::new(tr!(text, "offset-check-decide"));
        if ui.add_enabled(playing.draft.is_some(), decide).clicked() {
            playing.request = Some(PanelRequest::Decide);
        }
        if ui.button(tr!(text, "offset-check-cancel")).clicked() {
            playing.request = Some(PanelRequest::Cancel);
        }
    });
}

/// The reference reading of the judged presses.
fn press_lines(ui: &mut egui::Ui, text: Localizer, presses: &check::PressStats) {
    let reading = |ms: i64| {
        let size = ms.unsigned_abs().to_string();
        match ms {
            0 => tr!(text, "offset-check-press-exact"),
            ..0 => tr!(text, "offset-check-press-early", "ms" => size),
            _ => tr!(text, "offset-check-press-late", "ms" => size),
        }
    };
    ui.separator();
    if let (Some(last), Some(average)) = (presses.last_ms(), presses.average_ms()) {
        ui.label(tr!(text, "offset-check-press-last", "result" => reading(last)));
        ui.label(tr!(
            text,
            "offset-check-press-average",
            "result" => reading(average),
            "count" => presses.samples().to_string()
        ));
    } else {
        ui.label(tr!(text, "offset-check-press-none"));
    }
    ui.small(tr!(text, "offset-check-press-note"));
    ui.separator();
}

impl Dialog {
    /// Returns true when the dialog should close.
    fn body(
        &mut self,
        ui: &mut egui::Ui,
        profile: &mut ProfileConfig,
        text: Localizer,
        can_start: bool,
    ) -> bool {
        let mut close = false;
        let mut next = None;
        match &mut self.phase {
            Phase::Intro(notice) => {
                ui.label(tr!(text, "offset-check-intro"));
                ui.label(tr!(text, "offset-check-intro-note"));
                let input_us = input_offset_us(profile, self.mode);
                if input_us != 0 {
                    let ms = (input_us / 1000).to_string();
                    warning(ui, tr!(text, "offset-check-input-offset", "ms" => ms));
                }
                match notice {
                    Some(Notice::Failed(StartError::Audio)) => {
                        warning(ui, tr!(text, "offset-check-error-audio"));
                    }
                    Some(Notice::Failed(StartError::Open)) => {
                        warning(ui, tr!(text, "offset-check-error-open"));
                    }
                    Some(Notice::Ended) => {
                        warning(ui, tr!(text, "offset-check-ended"));
                    }
                    None => {}
                }
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    let start = egui::Button::new(tr!(text, "offset-check-start"));
                    if ui.add_enabled(can_start, start).clicked() {
                        let visual_us = visual_offset_us(profile, self.mode);
                        next = Some(Phase::Starting(InPlay::new(visual_us)));
                    }
                    close = ui.button(tr!(text, "common-close")).clicked();
                });
            }
            // The panel over the play screen takes over.
            Phase::Starting(_) | Phase::InPlay(_) => {}
            Phase::Confirm(draft) => {
                targets(ui, profile, text, &mut self.targets, *draft);
                ui.add_space(8.0);
                let mut apply = false;
                ui.horizontal_wrapped(|ui| {
                    let button = egui::Button::new(tr!(text, "offset-check-apply"));
                    apply = ui.add_enabled(!self.targets.is_empty(), button).clicked();
                    close = ui.button(tr!(text, "offset-check-discard")).clicked();
                });
                if apply {
                    let before = apply_draft(profile, &self.targets, *draft);
                    next = Some(Phase::Applied(before));
                }
            }
            Phase::Applied(before) => {
                ui.label(tr!(text, "offset-check-applied"));
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    if ui.button(tr!(text, "offset-check-undo")).clicked() {
                        restore(profile, before);
                        next = Some(Phase::Intro(None));
                    }
                    close = ui.button(tr!(text, "common-close")).clicked();
                });
            }
        }
        if let Some(next) = next {
            self.phase = next;
            ui.ctx().request_repaint();
        }
        close
    }
}

fn targets(
    ui: &mut egui::Ui,
    profile: &ProfileConfig,
    text: Localizer,
    targets: &mut HashSet<KeyMode>,
    visual_us: i64,
) {
    ui.horizontal_wrapped(|ui| {
        ui.strong(tr!(text, "offset-check-targets"));
        select_group(
            ui,
            tr!(text, "profile-mode-all"),
            targets,
            PLAY_MODE_CONFIG_MODES.into_iter(),
        );
    });
    ui.horizontal_wrapped(|ui| {
        for mode in PLAY_MODE_CONFIG_MODES {
            select_group(ui, mode.as_str(), targets, [mode].into_iter());
        }
    });
    for mode in selected(targets) {
        ui.label(tr!(
            text,
            "offset-check-row",
            "mode" => mode.as_str(),
            "before" => (visual_offset_us(profile, mode) / 1000).to_string(),
            "after" => (visual_us / 1000).to_string()
        ));
    }
}

fn warning(ui: &mut egui::Ui, message: String) {
    let color = ui.visuals().warn_fg_color;
    ui.colored_label(color, message);
}

fn selected(targets: &HashSet<KeyMode>) -> impl Iterator<Item = KeyMode> {
    PLAY_MODE_CONFIG_MODES.into_iter().filter(|mode| targets.contains(mode))
}

/// Gives every selected key mode the offset and returns the values it replaced.
fn apply_draft(
    profile: &mut ProfileConfig,
    targets: &HashSet<KeyMode>,
    visual_us: i64,
) -> Vec<(KeyMode, i64)> {
    let before: Vec<_> =
        selected(targets).map(|mode| (mode, visual_offset_us(profile, mode))).collect();
    profile.edit_mode_settings(selected(targets), |_, profile| {
        profile.judge.visual_offset_us = visual_us;
    });
    before
}

fn restore(profile: &mut ProfileConfig, before: &[(KeyMode, i64)]) {
    profile.edit_mode_settings(before.iter().map(|&(mode, _)| mode), |mode, profile| {
        if let Some(&(_, visual_us)) = before.iter().find(|(target, _)| *target == mode) {
            profile.judge.visual_offset_us = visual_us;
        }
    });
}

#[cfg(test)]
impl OffsetCheckUi {
    /// Opens the check and leaves it waiting for the app to start the play.
    pub(crate) fn begin_for_test(&mut self, mode: KeyMode, visual_us: i64) {
        self.open(mode);
        self.set_phase(Phase::Starting(InPlay::new(visual_us)));
    }

    /// Ticks or clears the click checkbox of the running check.
    pub(crate) fn set_click_sound_for_test(&mut self, click: bool) {
        if let Some(playing) = self.editing() {
            playing.click = click;
        }
    }

    /// The edited visual offset.
    pub(crate) fn draft_for_test(&self) -> Option<i64> {
        match self.phase() {
            Some(Phase::InPlay(InPlay { draft: Some(draft), .. }) | Phase::Confirm(draft)) => {
                Some(*draft)
            }
            _ => None,
        }
    }

    pub(crate) fn request_for_test(&mut self, request: PanelRequest) {
        if let Some(playing) = self.editing() {
            playing.request = Some(request);
        }
    }

    pub(crate) fn confirming_for_test(&self) -> bool {
        matches!(self.phase(), Some(Phase::Confirm(_)))
    }

    pub(crate) fn in_intro_for_test(&self) -> bool {
        matches!(self.phase(), Some(Phase::Intro(_)))
    }

    /// Writes the confirmed result to the given key modes, like the apply button.
    pub(crate) fn apply_for_test(&mut self, profile: &mut ProfileConfig, modes: &[KeyMode]) {
        if let Some(&Phase::Confirm(draft)) = self.phase() {
            let targets = modes.iter().copied().collect();
            let before = apply_draft(profile, &targets, draft);
            self.set_phase(Phase::Applied(before));
        }
    }
}

#[cfg(test)]
mod tests;
