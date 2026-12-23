use std::time::Instant;

use bmz_core::lane::Lane;

use super::*;
use crate::screens::result_ir::ResultIrState;
use crate::screens::result_model::{ResultLaneDetails, ResultLaneSource};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
enum ResultPanelTab {
    #[default]
    Details,
    Ranking,
}

#[derive(Default)]
pub(super) struct ResultPanelState {
    started_at: Option<Instant>,
    tab: ResultPanelTab,
}

#[derive(Clone, Copy)]
pub(super) enum ResultPanelDetails<'a> {
    Play(Option<&'a ResultLaneDetails>),
    Course(&'a CourseResultSummary),
}

impl ResultPanelState {
    pub(super) fn request_raise(&mut self) {
        self.started_at = None;
    }

    pub(super) fn show(
        &mut self,
        ctx: &egui::Context,
        details: ResultPanelDetails<'_>,
        ir: Option<&mut ResultIrState>,
        started_at: Instant,
        text: Localizer,
    ) {
        let raise_window = self.started_at.replace(started_at) != Some(started_at);

        let constrain = ctx.content_rect().shrink(PANEL_VIEWPORT_MARGIN);
        let chrome = panel_window_chrome(ctx);
        let width = (constrain.width() - chrome.x).clamp(32.0, 544.0);
        let height = (constrain.height() - chrome.y).max(32.0);
        let pos = egui::pos2(constrain.right() - width - chrome.x, constrain.top());
        let id = egui::Id::new("result_overlay");
        egui::Window::new(tr!(text, "result-panel-title"))
            .id(id)
            .resizable(false)
            .constrain_to(constrain)
            .default_pos(pos)
            .default_width(width)
            .min_width(width)
            .max_width(width)
            .max_height(height)
            .show(ctx, |ui| {
                let tabs = ui.horizontal(|ui| {
                    ui.selectable_value(
                        &mut self.tab,
                        ResultPanelTab::Details,
                        tr!(text, "result-panel-details"),
                    );
                    ui.selectable_value(
                        &mut self.tab,
                        ResultPanelTab::Ranking,
                        tr!(text, "result-ir-title"),
                    );
                });
                ui.separator();
                egui::ScrollArea::both()
                    .id_salt(self.tab)
                    .min_scrolled_width(0.0)
                    .min_scrolled_height(0.0)
                    .auto_shrink([false, true])
                    .max_height((height - tabs.response.rect.height() - 12.0).max(24.0))
                    .show(ui, |ui| match self.tab {
                        ResultPanelTab::Details => match details {
                            ResultPanelDetails::Play(play) => {
                                build_play_result_content(ui, play, text)
                            }
                            ResultPanelDetails::Course(course) => {
                                build_course_result_content(ui, course, text)
                            }
                        },
                        ResultPanelTab::Ranking => {
                            if let Some(ir) = ir {
                                build_result_ir_content(ui, ir, text);
                            } else {
                                ui.label(tr!(text, "result-panel-ranking-unavailable"));
                            }
                        }
                    });
            });
        if raise_window {
            // The right-hand window can overlap BMZ Menu on smaller screens.
            ctx.move_to_top(egui::LayerId::new(egui::Order::Middle, id));
        }
    }
}

fn build_play_result_content(
    ui: &mut egui::Ui,
    details: Option<&ResultLaneDetails>,
    text: Localizer,
) {
    let Some(details) = details else {
        ui.label(tr!(text, "result-panel-lanes-unavailable"));
        return;
    };
    let lanes = details.key_mode.active_lanes();
    let is_double = details.key_mode.is_double();
    if is_double {
        let (left, right) = lanes.split_at(lanes.len() / 2);
        show_lane_grid(ui, details, left, "1P", details.arrange[0].as_str(), text);
        ui.add_space(5.0);
        show_lane_grid(ui, details, right, "2P", details.arrange[1].as_str(), text);
    } else {
        show_lane_grid(ui, details, lanes, "", details.arrange[0].as_str(), text);
    }
}

fn show_lane_grid(
    ui: &mut egui::Ui,
    details: &ResultLaneDetails,
    lanes: &[Lane],
    side: &str,
    arrange: &str,
    text: Localizer,
) {
    let is_double = !side.is_empty();
    let stats = |lane: &Lane| details.lanes[lane.index()];
    ui.horizontal(|ui| {
        ui.strong(if is_double { side.to_owned() } else { tr!(text, "result-panel-lanes") });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.strong(arrange);
        });
    });
    ui.separator();
    let max_bp = lanes.iter().map(|lane| stats(lane).score.bp).max().unwrap_or(0);
    let cell = |ui: &mut egui::Ui, label: egui::RichText| {
        ui.allocate_ui_with_layout(
            egui::vec2(46.0, 19.0),
            egui::Layout::centered_and_justified(egui::Direction::LeftToRight),
            |ui| ui.label(label),
        );
    };
    let mode = details.key_mode.raw();
    // Keep each half-octave together within the 544 px panel. The last row
    // contains the two wheel lanes, which share a column on the play field.
    let columns = if mode.is_keyboard() { 6 } else { lanes.len() };
    for (row, lanes) in lanes.chunks(columns).enumerate() {
        if row > 0 {
            ui.separator();
        }
        egui::Grid::new(("result_lane_stats", side, row)).spacing([4.0, 3.0]).striped(true).show(
            ui,
            |ui| {
                ui.strong(tr!(text, "result-panel-lane"));
                for &lane in lanes {
                    cell(ui, egui::RichText::new(lane_label(lane, mode)).strong());
                }
                ui.end_row();
                ui.label(tr!(text, "result-panel-source-lane"));
                for lane in lanes {
                    let source = stats(lane).source;
                    ui.allocate_ui_with_layout(
                        egui::vec2(46.0, 20.0),
                        egui::Layout::centered_and_justified(egui::Direction::LeftToRight),
                        |ui| match source {
                            ResultLaneSource::Fixed(source) => {
                                let label = lane_label(source, mode);
                                let cross_side =
                                    mode.is_second_player(*lane) != mode.is_second_player(source);
                                let label = if cross_side {
                                    let side =
                                        if mode.is_second_player(source) { "2P" } else { "1P" };
                                    format!("{side} {label}")
                                } else {
                                    label
                                };
                                let dark = if mode.is_keyboard() {
                                    source.is_keyboard_black()
                                } else {
                                    mode.side_key(source).is_multiple_of(2)
                                };
                                let (fill, fg) = if source.is_scratch_or_wheel() {
                                    (egui::Color32::from_rgb(133, 48, 48), egui::Color32::WHITE)
                                } else if dark {
                                    (egui::Color32::from_rgb(69, 87, 109), egui::Color32::WHITE)
                                } else {
                                    (egui::Color32::from_gray(223), egui::Color32::from_gray(30))
                                };
                                egui::Frame::new()
                                    .fill(fill)
                                    .corner_radius(3)
                                    .inner_margin(egui::Margin::symmetric(5, 1))
                                    .show(ui, |ui| {
                                        ui.label(egui::RichText::new(label).color(fg).strong());
                                    });
                            }
                            ResultLaneSource::PerNote => {
                                ui.label("↔")
                                    .on_hover_text(tr!(text, "result-panel-source-per-note"));
                            }
                            ResultLaneSource::Unknown => {
                                ui.label("—");
                            }
                        },
                    );
                }
                ui.end_row();
                ui.label(tr!(text, "result-panel-lane-rank"));
                for lane in lanes {
                    let rank = stats(lane).score.rank_label().unwrap_or("—");
                    cell(ui, egui::RichText::new(rank).strong());
                }
                ui.end_row();
                ui.label(tr!(text, "result-panel-ex-rate"));
                for lane in lanes {
                    let label = stats(lane).score.ex_rate_label().unwrap_or_else(|| "—".into());
                    cell(ui, egui::RichText::new(label).monospace());
                }
                ui.end_row();
                ui.label("BP");
                for lane in lanes {
                    let score = stats(lane).score;
                    let label =
                        score.displayed_bp().map_or_else(|| "—".into(), |bp| bp.to_string());
                    let mut label = egui::RichText::new(label).monospace();
                    if score.bp > 0 && score.bp == max_bp {
                        label = label.color(ui.visuals().warn_fg_color).strong();
                    }
                    cell(ui, label);
                }
                ui.end_row();
                ui.label(tr!(text, "course-notes"));
                for lane in lanes {
                    cell(ui, egui::RichText::new(stats(lane).score.notes.to_string()).monospace());
                }
                ui.end_row();
            },
        );
    }
    if lanes.iter().any(|lane| stats(lane).source == ResultLaneSource::PerNote) {
        ui.small(format!("↔ {}", tr!(text, "result-panel-source-per-note")));
    }
}

fn lane_label(lane: Lane, mode: KeyMode) -> String {
    match lane {
        Lane::Scratch | Lane::Scratch2 => "SCR".into(),
        Lane::WheelUp | Lane::WheelUp2 => "W↑".into(),
        Lane::WheelDown | Lane::WheelDown2 => "W↓".into(),
        _ if mode.is_keyboard() => crate::config::key_config::lane_label_for_key_mode(mode, lane)
            .split_once(' ')
            .map_or("", |(_, pitch)| pitch)
            .into(),
        _ => mode.side_key(lane).to_string(),
    }
}
