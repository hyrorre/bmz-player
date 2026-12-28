//! The video export page of the BMZ menu: the chart to export, cards for the
//! output, video and play options, and an action bar that stays below them.

use super::{ExportStatus, RESULT_OUTPUT, VideoExportPanel, VideoExportTarget, output_path};
use crate::ui::{settings_navigation::setting_help_with, widgets};
use crate::{
    cli, config::profile_config::ProfileConfig, i18n::Localizer, paths::AppPaths,
    screens::select_model::SelectChartRow,
};
use fluent_bundle::FluentArgs;
use std::path::PathBuf;

/// Text shown on the page: a catalog key, or words that every language writes the same way,
/// such as option names from the game screens.
#[derive(Clone, Copy)]
pub(super) enum Words {
    Key(&'static str),
    Plain(&'static str),
    Replay(u32),
}
use Words::{Key, Plain, Replay};

impl Words {
    fn get(self, text: Localizer) -> String {
        match self {
            Key(key) => text.text(key),
            Plain(words) => words.to_owned(),
            Replay(slot) => tr!(text, "chart-tools-replay-slot", "slot" => slot),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Input {
    /// Free text. The hint tells what an empty field uses.
    Text { hint: Words, unit: &'static str },
    /// One of the CLI values. An empty value leaves the option out.
    Choice { unset: Words, choices: &'static [(&'static str, Words)] },
}

/// One `export video` option on the page.
#[derive(Clone, Copy)]
pub(super) struct Field {
    pub(super) flag: &'static str,
    label: Words,
    help: &'static str,
    input: Input,
}

const fn text_field(flag: &'static str, label: Words, help: &'static str, hint: Words) -> Field {
    Field { flag, label, help, input: Input::Text { hint, unit: "" } }
}

const fn choice_field(
    flag: &'static str,
    label: Words,
    help: &'static str,
    unset: Words,
    choices: &'static [(&'static str, Words)],
) -> Field {
    Field { flag, label, help, input: Input::Choice { unset, choices } }
}

const USE_PROFILE: Words = Key("chart-tools-use-profile");
const ON_OFF: &[(&str, Words)] = &[("on", Plain("ON")), ("off", Plain("OFF"))];
const ARRANGE: &[(&str, Words)] = &[
    ("off", Plain("OFF")),
    ("mirror", Plain("MIRROR")),
    ("random", Plain("RANDOM")),
    ("r-random", Plain("R-RANDOM")),
    ("s-random", Plain("S-RANDOM")),
    ("spiral", Plain("SPIRAL")),
    ("h-random", Plain("H-RANDOM")),
    ("all-scratch", Plain("ALL-SCR")),
    ("random-ex", Plain("RANDOM-EX")),
    ("s-random-ex", Plain("S-RANDOM-EX")),
    ("f-random", Plain("F-RANDOM")),
    ("mf-random", Plain("MF-RANDOM")),
];

pub(super) static VIDEO_FIELDS: [Field; 6] = [
    text_field(
        "--resolution",
        Key("chart-tools-field-resolution"),
        "chart-tools-resolution",
        Plain("1920x1080"),
    ),
    text_field("--fps", Key("chart-tools-field-fps"), "chart-tools-fps", Plain("60")),
    choice_field(
        "--codec",
        Key("chart-tools-field-codec"),
        "chart-tools-codec",
        Key("chart-tools-codec-default"),
        &[("h264", Plain("H.264")), ("h265", Plain("H.265 (HEVC)")), ("av1", Plain("AV1"))],
    ),
    choice_field(
        "--encoder",
        Key("chart-tools-field-encoder"),
        "chart-tools-encoder",
        Key("chart-tools-encoder-auto"),
        &[
            ("software", Key("chart-tools-encoder-software")),
            ("nvenc", Plain("NVENC")),
            ("qsv", Plain("Quick Sync (QSV)")),
            ("amf", Plain("AMF")),
            ("videotoolbox", Plain("VideoToolbox")),
            ("vaapi", Plain("VA-API")),
        ],
    ),
    Field {
        flag: "--bitrate",
        label: Key("chart-tools-field-bitrate"),
        help: "chart-tools-bitrate",
        input: Input::Text { hint: Key("chart-tools-bitrate-hint"), unit: "kbps" },
    },
    text_field("--ffmpeg", Plain("FFmpeg"), "chart-tools-ffmpeg", Key("chart-tools-ffmpeg-hint")),
];

pub(super) static REPLAY_FIELD: Field = choice_field(
    "--replay-slot",
    Key("chart-tools-field-replay"),
    "chart-tools-replay",
    Key("chart-tools-replay-auto"),
    &[("1", Replay(1)), ("2", Replay(2)), ("3", Replay(3)), ("4", Replay(4))],
);

pub(super) static FFMPEG_FIELDS: [Field; 3] = [
    text_field(
        "--ffmpeg-video-args",
        Key("chart-tools-field-video-args"),
        "chart-tools-ffmpeg-video-args",
        Plain(""),
    ),
    text_field(
        "--ffmpeg-audio-args",
        Key("chart-tools-field-audio-args"),
        "chart-tools-ffmpeg-audio-args",
        Plain(""),
    ),
    text_field(
        "--ffmpeg-mux-args",
        Key("chart-tools-field-mux-args"),
        "chart-tools-ffmpeg-mux-args",
        Plain(""),
    ),
];

pub(super) static PLAY_FIELDS: [Field; 17] = [
    choice_field(
        "--arrange",
        Key("chart-tools-field-arrange"),
        "chart-tools-arrange",
        USE_PROFILE,
        ARRANGE,
    ),
    choice_field(
        "--arrange-2p",
        Key("chart-tools-field-arrange-2p"),
        "chart-tools-arrange-2p",
        USE_PROFILE,
        ARRANGE,
    ),
    choice_field(
        "--double-option",
        Key("chart-tools-field-double"),
        "chart-tools-double",
        USE_PROFILE,
        &[
            ("off", Plain("OFF")),
            ("flip", Plain("FLIP")),
            ("battle", Plain("BATTLE")),
            ("battle-auto-scratch", Plain("BATTLE AUTO SCRATCH")),
        ],
    ),
    choice_field(
        "--gauge",
        Key("chart-tools-field-gauge"),
        "chart-tools-gauge",
        USE_PROFILE,
        &[
            ("assist-easy", Plain("ASSIST EASY")),
            ("easy", Plain("EASY")),
            ("normal", Plain("NORMAL")),
            ("hard", Plain("HARD")),
            ("ex-hard", Plain("EX-HARD")),
            ("hazard", Plain("HAZARD")),
        ],
    ),
    choice_field(
        "--gas",
        Plain("GAS"),
        "chart-tools-gas",
        USE_PROFILE,
        &[
            ("off", Plain("OFF")),
            ("continue", Plain("CONTINUE")),
            ("hard-to-groove", Plain("HARD TO GROOVE")),
            ("best-clear", Plain("BEST CLEAR")),
            ("select-to-under", Plain("SELECT TO UNDER")),
        ],
    ),
    choice_field(
        "--gas-bottom",
        Key("chart-tools-field-gas-bottom"),
        "chart-tools-gas-bottom",
        USE_PROFILE,
        &[
            ("assist-easy", Plain("ASSIST EASY")),
            ("easy", Plain("EASY")),
            ("normal", Plain("NORMAL")),
        ],
    ),
    text_field("--hispeed", Key("chart-tools-field-hispeed"), "chart-tools-hispeed", USE_PROFILE),
    text_field(
        "--green-number",
        Key("chart-tools-field-green-number"),
        "chart-tools-green-number",
        USE_PROFILE,
    ),
    choice_field(
        "--hs-fix",
        Plain("HS-FIX"),
        "chart-tools-hs-fix",
        USE_PROFILE,
        &[
            ("off", Plain("OFF")),
            ("start-bpm", Plain("START BPM")),
            ("min-bpm", Plain("MIN BPM")),
            ("max-bpm", Plain("MAX BPM")),
            ("main-bpm", Plain("MAIN BPM")),
        ],
    ),
    choice_field(
        "--auto-scratch",
        Plain("AUTO SCRATCH"),
        "chart-tools-auto-scratch",
        USE_PROFILE,
        ON_OFF,
    ),
    choice_field(
        "--bga",
        Plain("BGA"),
        "chart-tools-bga",
        USE_PROFILE,
        &[("on", Plain("ON")), ("auto", Plain("AUTO")), ("off", Plain("OFF"))],
    ),
    choice_field(
        "--guide-se",
        Key("chart-tools-field-guide-se"),
        "chart-tools-guide-se",
        USE_PROFILE,
        ON_OFF,
    ),
    choice_field(
        "--show-invisible-notes",
        Key("chart-tools-field-invisible"),
        "chart-tools-invisible",
        USE_PROFILE,
        ON_OFF,
    ),
    choice_field("--mark-note", Plain("MARK NOTE"), "chart-tools-mark-note", USE_PROFILE, ON_OFF),
    choice_field(
        "--judge-area",
        Plain("JUDGE AREA"),
        "chart-tools-judge-area",
        USE_PROFILE,
        ON_OFF,
    ),
    choice_field(
        "--show-ln-tail-cap",
        Key("chart-tools-field-ln-tail"),
        "chart-tools-ln-tail",
        USE_PROFILE,
        ON_OFF,
    ),
    text_field(
        "--seed",
        Key("chart-tools-field-seed"),
        "chart-tools-seed",
        Key("chart-tools-seed-hint"),
    ),
];

/// Every option the page passes to `export video`.
pub(super) fn export_fields(result: bool) -> impl Iterator<Item = &'static Field> {
    VIDEO_FIELDS
        .iter()
        .chain(FFMPEG_FIELDS.iter())
        .chain((!result).then_some(&REPLAY_FIELD))
        .chain(PLAY_FIELDS.iter().filter(move |_| !result))
}

const GAP: f32 = 6.0;
const GRID_SPACING: [f32; 2] = [12.0, 6.0];
const FIELD_WIDTH: f32 = 170.0;
/// Below this width the option grids keep one label and input per row.
const TWO_PAIRS_WIDTH: f32 = 640.0;

/// What the action bar asks the page to do after it is drawn.
#[derive(Default)]
struct BarActions {
    start: bool,
    inspect: bool,
    reveal: Option<PathBuf>,
    cancel: bool,
    remove_pending: Option<usize>,
}

impl VideoExportPanel {
    pub(in crate::ui) fn show(
        &mut self,
        ui: &mut egui::Ui,
        target: Option<VideoExportTarget<'_>>,
        paths: &AppPaths,
        profile: &ProfileConfig,
        snapshot: &dyn Fn(&ProfileConfig) -> ProfileConfig,
        profile_summaries: &mut crate::ui::ProfileSummariesCache,
        text: Localizer,
    ) {
        let result = matches!(target, Some(VideoExportTarget::Result { .. }));
        match target {
            Some(VideoExportTarget::Select(row)) => target_card(ui, row, text),
            Some(VideoExportTarget::Result { play, table, .. }) => {
                let summary = &play.summary;
                widgets::card(ui, |ui| {
                    ui.weak(text.text("chart-tools-result-replay"));
                    ui.strong(format!("{table} {} {}", summary.title, summary.subtitle));
                    ui.label(format!(
                        "{}   EX SCORE {}   BP {}   {}   {}   {}",
                        summary.clear_type.as_str(),
                        summary.ex_score,
                        summary.bp,
                        summary.arrange,
                        summary.gauge_type.as_str(),
                        play.rule_mode.display_name()
                    ));
                    ui.weak(tr!(text, "chart-tools-profile", "id" => profile.id.as_str()));
                });
            }
            None => {
                widgets::notice(ui, &text.text("chart-tools-no-chart"), ui.visuals().warn_fg_color)
            }
        }
        ui.add_space(GAP);

        let body_height = (ui.available_height() - self.action_bar_height(ui)).max(80.0);
        egui::ScrollArea::vertical()
            .id_salt("video_export_body")
            .max_height(body_height)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if let Some((_, error)) = &self.action_error {
                    widgets::notice(ui, error, ui.visuals().error_fg_color);
                    ui.add_space(GAP);
                }
                if let ExportStatus::Error(error) = &*self.status.lock().unwrap() {
                    widgets::notice(ui, error, ui.visuals().error_fg_color);
                    ui.add_space(GAP);
                }
                self.output_card(ui, paths, target, text);
                ui.add_space(GAP);
                self.video_card(ui, text);
                ui.add_space(GAP);
                if !result {
                    self.play_card(ui, paths, &profile.id, profile_summaries, text);
                } else {
                    ui.small(text.text("chart-tools-result-output"));
                }
                ui.add_space(GAP);
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(text.text("chart-tools-session-note")).small().weak(),
                    )
                    .wrap(),
                );
            });

        ui.separator();
        let unavailable = match target {
            Some(t) if t.ready() => None,
            Some(t) if result && !t.available() => Some("chart-tools-result-unavailable"),
            Some(_) if result => Some("chart-tools-result-wait"),
            _ => Some("chart-tools-need-chart"),
        };
        let actions = self.action_bar(ui, unavailable, text);
        if (actions.start || actions.inspect)
            && let Some(target) = target
        {
            let select_profile = (!result).then(|| snapshot(profile));
            self.action_error = self
                .start(target, paths, select_profile.as_ref().unwrap_or(profile), actions.inspect)
                .err()
                .map(|error| ("chart-tools-start-failed", format!("{error:#}")));
        }
        if let Some(path) = actions.reveal {
            self.action_error = crate::app::platform::reveal_file_in_browser(&path)
                .err()
                .map(|error| ("chart-tools-reveal-failed", format!("{error:#}")));
        }
        if actions.cancel
            && let Some(owner) = &self.owner
        {
            owner.cancel();
        }
        if let Some(index) = actions.remove_pending {
            self.pending.remove(index);
        }
        self.inspect_dialog(ui.ctx(), text);
    }

    /// The running export's percent and detail line.
    pub(super) fn running(&self) -> Option<(u8, String)> {
        match &*self.status.lock().unwrap() {
            ExportStatus::Running { percent, detail } if self.active.is_some() => {
                Some((*percent, detail.clone()))
            }
            _ => None,
        }
    }

    fn action_bar_height(&self, ui: &egui::Ui) -> f32 {
        let rows = if self.running().is_some() { 2.0 } else { 1.0 };
        let spacing = ui.spacing();
        rows * spacing.interact_size.y + (rows - 1.0) * spacing.item_spacing.y + 14.0
    }

    fn output_card(
        &mut self,
        ui: &mut egui::Ui,
        paths: &AppPaths,
        target: Option<VideoExportTarget<'_>>,
        text: Localizer,
    ) {
        widgets::card(ui, |ui| {
            widgets::section_title(ui, &text.text("chart-tools-section-output"), "");
            egui::Grid::new("video_export_output").num_columns(2).spacing(GRID_SPACING).show(
                ui,
                |ui| {
                    let label = text.text("chart-tools-field-output");
                    field_label(ui, &label, "chart-tools-output", "--output", false, text);
                    ui.horizontal(|ui| {
                        let browse = text.text("chart-tools-browse");
                        let browse_width =
                            widgets::text_width(ui, &browse, egui::TextStyle::Button)
                                + ui.spacing().button_padding.x * 2.0
                                + ui.spacing().item_spacing.x;
                        ui.add(
                            egui::TextEdit::singleline(&mut self.output)
                                .hint_text(
                                    if matches!(target, Some(VideoExportTarget::Result { .. })) {
                                        RESULT_OUTPUT
                                    } else {
                                        cli::DEFAULT_VIDEO_OUTPUT
                                    },
                                )
                                .desired_width((ui.available_width() - browse_width).max(160.0)),
                        );
                        if ui.button(browse).clicked() {
                            self.browse_output(paths, target);
                        }
                    });
                    ui.end_row();

                    ui.label("");
                    let path = resolved_output(paths, &self.output, target);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(format!("→ {}", path.display())).small().weak(),
                        )
                        .truncate(),
                    );
                    ui.end_row();

                    ui.label("");
                    ui.horizontal_wrapped(|ui| {
                        checkbox(
                            ui,
                            &mut self.overwrite,
                            "chart-tools-field-overwrite",
                            "chart-tools-overwrite",
                            "--overwrite",
                            text,
                        );
                        ui.add_space(12.0);
                        checkbox(
                            ui,
                            &mut self.metadata,
                            "chart-tools-field-metadata",
                            "chart-tools-metadata",
                            "--metadata",
                            text,
                        );
                    });
                    ui.end_row();
                },
            );
        });
    }

    fn browse_output(&mut self, paths: &AppPaths, target: Option<VideoExportTarget<'_>>) {
        let suggested = resolved_output(paths, &self.output, target);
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

    fn video_card(&mut self, ui: &mut egui::Ui, text: Localizer) {
        widgets::card(ui, |ui| {
            widgets::section_title(ui, &text.text("chart-tools-section-video"), "");
            ui.horizontal_wrapped(|ui| {
                for (skip, label, help, flag) in [
                    (
                        &mut self.skip_decide,
                        "chart-tools-field-decide",
                        "chart-tools-decide",
                        cli::SKIP_DECIDE_ARG,
                    ),
                    (
                        &mut self.skip_result,
                        "chart-tools-field-result",
                        "chart-tools-result",
                        cli::SKIP_RESULT_ARG,
                    ),
                ] {
                    let mut include = !*skip;
                    checkbox(ui, &mut include, label, help, flag, text);
                    *skip = !include;
                }
            });
            let pairs = pairs_per_row(ui);
            egui::Grid::new("video_export_video")
                .num_columns(pairs * 2)
                .spacing(GRID_SPACING)
                .show(ui, |ui| {
                    for (index, field) in VIDEO_FIELDS.iter().enumerate() {
                        self.field(ui, field, FIELD_WIDTH, text);
                        if (index + 1) % pairs == 0 {
                            ui.end_row();
                        }
                    }
                });
            let count = self.count_set(&FFMPEG_FIELDS);
            let title = if count == 0 {
                text.text("chart-tools-ffmpeg-options")
            } else {
                tr!(text, "chart-tools-ffmpeg-options-count", "count" => count as u32)
            };
            egui::CollapsingHeader::new(title).id_salt("video_export_ffmpeg_args").show(ui, |ui| {
                egui::Grid::new("video_export_ffmpeg_grid")
                    .num_columns(2)
                    .spacing(GRID_SPACING)
                    .show(ui, |ui| {
                        for field in &FFMPEG_FIELDS {
                            self.field(ui, field, f32::INFINITY, text);
                            ui.end_row();
                        }
                    });
            });
        });
    }

    fn play_card(
        &mut self,
        ui: &mut egui::Ui,
        paths: &AppPaths,
        profile_id: &str,
        profile_summaries: &mut crate::ui::ProfileSummariesCache,
        text: Localizer,
    ) {
        widgets::card(ui, |ui| {
            widgets::section_title(ui, &text.text("chart-tools-section-play"), "");
            let pairs = pairs_per_row(ui);
            egui::Grid::new("video_export_play").num_columns(pairs * 2).spacing(GRID_SPACING).show(
                ui,
                |ui| {
                    let label = text.text("chart-tools-field-profile");
                    field_label(ui, &label, "chart-tools-profile-help", "--profile", false, text);
                    self.profile_combo(ui, paths, profile_id, profile_summaries, text);
                    if pairs == 1 {
                        ui.end_row();
                    }
                    self.field(ui, &REPLAY_FIELD, FIELD_WIDTH, text);
                    ui.end_row();
                },
            );
            ui.horizontal(|ui| {
                checkbox(
                    ui,
                    &mut self.battle,
                    "chart-tools-field-battle",
                    "chart-tools-battle",
                    cli::VIEWER_BATTLE_ARG,
                    text,
                );
            });
            let count = self.count_set(&PLAY_FIELDS);
            let title = if count == 0 {
                text.text("chart-tools-play-options")
            } else {
                tr!(text, "chart-tools-play-options-count", "count" => count as u32)
            };
            egui::CollapsingHeader::new(title).id_salt("video_export_play_overrides").show(
                ui,
                |ui| {
                    let pairs = pairs_per_row(ui);
                    egui::Grid::new("video_export_play_grid")
                        .num_columns(pairs * 2)
                        .spacing(GRID_SPACING)
                        .show(ui, |ui| {
                            for (index, field) in PLAY_FIELDS.iter().enumerate() {
                                self.field(ui, field, FIELD_WIDTH, text);
                                if (index + 1) % pairs == 0 {
                                    ui.end_row();
                                }
                            }
                        });
                },
            );
        });
    }

    fn profile_combo(
        &mut self,
        ui: &mut egui::Ui,
        paths: &AppPaths,
        profile_id: &str,
        profile_summaries: &mut crate::ui::ProfileSummariesCache,
        text: Localizer,
    ) {
        let current = tr!(text, "chart-tools-profile", "id" => profile_id);
        egui::ComboBox::from_id_salt("video_export_profile")
            .width(FIELD_WIDTH)
            .selected_text(self.profile.as_deref().unwrap_or(&current))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut self.profile, None, current);
                match profile_summaries.get_or_load(paths) {
                    Ok(profiles) => {
                        for profile in profiles {
                            let label = format!("{} ({})", profile.display_name, profile.id);
                            ui.selectable_value(&mut self.profile, Some(profile.id.clone()), label);
                        }
                    }
                    Err(error) => {
                        ui.colored_label(ui.visuals().error_fg_color, error);
                    }
                }
            });
    }

    /// The label cell and the input cell of one option in a grid.
    fn field(&mut self, ui: &mut egui::Ui, field: &Field, width: f32, text: Localizer) {
        let value = self.values.entry(field.flag).or_default();
        let label = field.label.get(text);
        field_label(ui, &label, field.help, field.flag, !value.trim().is_empty(), text);
        match field.input {
            Input::Text { hint, unit } => {
                ui.horizontal(|ui| {
                    let unit_width = if unit.is_empty() {
                        0.0
                    } else {
                        widgets::text_width(ui, unit, egui::TextStyle::Body)
                            + ui.spacing().item_spacing.x
                    };
                    ui.add(
                        egui::TextEdit::singleline(value)
                            .id_salt(field.flag)
                            .hint_text(hint.get(text))
                            .desired_width(width - unit_width),
                    );
                    if !unit.is_empty() {
                        ui.weak(unit);
                    }
                });
            }
            Input::Choice { unset, choices } => {
                let unset = unset.get(text);
                let selected = if value.is_empty() {
                    unset.clone()
                } else {
                    choices
                        .iter()
                        .find(|(choice, _)| choice == value)
                        .map_or_else(|| value.clone(), |(_, label)| label.get(text))
                };
                egui::ComboBox::from_id_salt(field.flag)
                    .width(width)
                    .selected_text(selected)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(value, String::new(), unset);
                        for (choice, label) in choices {
                            ui.selectable_value(value, (*choice).to_owned(), label.get(text));
                        }
                    });
            }
        }
    }

    /// How many of the fields have a value.
    fn count_set(&self, fields: &[Field]) -> usize {
        fields
            .iter()
            .filter(|field| self.values.get(field.flag).is_some_and(|v| !v.trim().is_empty()))
            .count()
    }

    fn action_bar(
        &self,
        ui: &mut egui::Ui,
        unavailable: Option<&'static str>,
        text: Localizer,
    ) -> BarActions {
        let has_target = unavailable.is_none();
        let mut actions = BarActions::default();
        if let Some((percent, detail)) = self.running() {
            let (stopping, publishing) = self.owner.as_ref().map_or((false, false), |owner| {
                let control = owner.0.lock().unwrap();
                (control.cancelled, control.publishing)
            });
            egui::Sides::new().shrink_left().truncate().show(
                ui,
                |ui| {
                    ui.add(
                        egui::ProgressBar::new(f32::from(percent) / 100.0)
                            .desired_width(200.0)
                            .show_percentage(),
                    );
                    let title = self.active.as_ref().map_or("", |chart| chart.title.as_str());
                    let detail =
                        if detail.is_empty() { text.text("chart-tools-running") } else { detail };
                    ui.label(title);
                    ui.weak(detail);
                },
                |ui| {
                    let label = if stopping {
                        "chart-tools-cancelling"
                    } else {
                        "chart-tools-cancel-export"
                    };
                    actions.cancel = ui
                        .add_enabled(!stopping && !publishing, egui::Button::new(text.text(label)))
                        .clicked();
                },
            );
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
        }
        let (reveal, ()) = egui::Sides::new().shrink_left().truncate().show(
            ui,
            |ui| self.status_line(ui, unavailable, text),
            |ui| {
                let busy = self.is_running();
                let label =
                    if busy { "chart-tools-queue-export" } else { "chart-tools-start-export" };
                actions.start = ui
                    .add_enabled(has_target, widgets::primary_button(ui, &text.text(label)))
                    .on_disabled_hover_text(
                        text.text(unavailable.unwrap_or("chart-tools-need-chart")),
                    )
                    .clicked();
                actions.inspect = ui
                    .add_enabled(
                        has_target && !busy,
                        egui::Button::new(text.text("chart-tools-inspect")),
                    )
                    .on_hover_text(text.text("chart-tools-inspect-help"))
                    .clicked();
                if !self.pending.is_empty() {
                    ui.menu_button(self.pending_text(text), |ui| {
                        for (index, request) in self.pending.iter().enumerate() {
                            ui.horizontal(|ui| {
                                ui.label(&request.chart.title);
                                if ui
                                    .small_button(text.text("chart-tools-cancel-pending"))
                                    .clicked()
                                {
                                    actions.remove_pending = Some(index);
                                }
                            });
                        }
                    });
                }
            },
        );
        actions.reveal = reveal;
        actions
    }

    /// The left side of the action bar: the result of the last action, or what the page needs.
    /// Returns the video to show in the file browser when its button is pressed.
    fn status_line(
        &self,
        ui: &mut egui::Ui,
        unavailable: Option<&'static str>,
        text: Localizer,
    ) -> Option<PathBuf> {
        let error = ui.visuals().error_fg_color;
        match &*self.status.lock().unwrap() {
            ExportStatus::Error(detail) => {
                ui.colored_label(error, format!("⚠ {}", text.text("chart-tools-export-failed")))
                    .on_hover_text(detail);
                return None;
            }
            ExportStatus::Exported(path) => {
                ui.colored_label(
                    widgets::success_color(ui),
                    format!("✓ {}", text.text("chart-tools-exported-short")),
                )
                .on_hover_text(path);
                let reveal = ui.small_button(text.text("chart-tools-reveal")).on_hover_text(path);
                return reveal.clicked().then(|| PathBuf::from(path));
            }
            ExportStatus::Cancelled => {
                ui.weak(text.text("chart-tools-cancelled"));
                return None;
            }
            ExportStatus::Running { .. } if self.action_error.is_none() => return None,
            ExportStatus::Running { .. } | ExportStatus::Idle | ExportStatus::Inspected(_) => {}
        }
        if let Some((summary, detail)) = &self.action_error {
            ui.colored_label(error, format!("⚠ {}", text.text(summary))).on_hover_text(detail);
        } else if let Some(reason) = unavailable {
            ui.colored_label(ui.visuals().warn_fg_color, format!("⚠ {}", text.text(reason)));
        } else {
            ui.weak(text.text("chart-tools-requires-ffmpeg"));
        }
        None
    }

    /// The JSON from “Show effective settings”, until the dialog is closed.
    fn inspect_dialog(&self, ctx: &egui::Context, text: Localizer) {
        let json = match &*self.status.lock().unwrap() {
            ExportStatus::Inspected(json) => json.clone(),
            _ => return,
        };
        let mut close = false;
        let max_height = (ctx.content_rect().height() * 0.6).max(160.0);
        let response = egui::Modal::new(egui::Id::new("video_export_inspect")).show(ctx, |ui| {
            ui.set_width(560.0);
            ui.heading(text.text("chart-tools-inspect-title"));
            ui.add(
                egui::Label::new(egui::RichText::new(text.text("chart-tools-inspect-help")).weak())
                    .wrap(),
            );
            ui.add_space(4.0);
            egui::Frame::new()
                .fill(ui.visuals().extreme_bg_color)
                .corner_radius(4.0)
                .inner_margin(egui::Margin::same(6))
                .show(ui, |ui| {
                    egui::ScrollArea::vertical().max_height(max_height).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(
                            egui::Label::new(egui::RichText::new(&json).monospace())
                                .wrap()
                                .selectable(true),
                        );
                    });
                });
            ui.add_space(6.0);
            egui::Sides::new().show(
                ui,
                |_| {},
                |ui| {
                    close = ui.button(text.text("common-close")).clicked();
                    if ui.button(text.text("common-copy")).clicked() {
                        ui.ctx().copy_text(json.clone());
                    }
                },
            );
        });
        if close || response.should_close() {
            let mut status = self.status.lock().unwrap();
            // A queued export may have started since this frame read the status.
            if matches!(*status, ExportStatus::Inspected(_)) {
                *status = ExportStatus::Idle;
            }
        }
    }
}

fn pairs_per_row(ui: &egui::Ui) -> usize {
    if ui.available_width() >= TWO_PAIRS_WIDTH { 2 } else { 1 }
}

/// The destination with the chart's names filled in, or the raw pattern without a chart.
fn resolved_output(
    paths: &AppPaths,
    output: &str,
    target: Option<VideoExportTarget<'_>>,
) -> PathBuf {
    let raw = output_path(paths, output, target);
    target
        .and_then(|target| {
            let (table, title, subtitle) = match target {
                VideoExportTarget::Select(row) => {
                    let chart = row.chart.as_ref()?;
                    (row.table_text.table_level.as_str(), &chart.title, &chart.subtitle)
                }
                VideoExportTarget::Result { play, table, .. } => {
                    (table, &play.summary.title, &play.summary.subtitle)
                }
            };
            let stamp = super::play_stamp(match target {
                VideoExportTarget::Select(_) => None,
                VideoExportTarget::Result { play, .. } => Some(play.stored.played_at),
            });
            cli::resolve_video_output_with_stamp(&raw, table, title, subtitle, Some(&stamp)).ok()
        })
        .unwrap_or(raw)
}

fn target_card(ui: &mut egui::Ui, row: &SelectChartRow, text: Localizer) {
    let Some(chart) = row.chart.as_ref() else { return };
    let mut title = row.display_title().to_owned();
    if !chart.subtitle.is_empty() {
        title.push(' ');
        title.push_str(&chart.subtitle);
    }
    let level = if chart.play_level.is_empty() {
        String::new()
    } else {
        format!("☆{}", chart.play_level)
    };
    let details = [row.table_text.table_level.as_str(), level.as_str(), chart.mode.as_str()]
        .into_iter()
        .filter(|detail| !detail.is_empty())
        .collect::<Vec<_>>()
        .join("  ");
    widgets::card(ui, |ui| {
        egui::Sides::new().shrink_left().truncate().show(
            ui,
            |ui| {
                ui.weak(text.text("chart-tools-target"));
                ui.label(egui::RichText::new(&title).strong().size(15.0)).on_hover_text(&title);
            },
            |ui| {
                ui.weak(details);
            },
        );
    });
}

/// A label with the ⓘ button that explains the option and names its CLI flag.
fn field_label(ui: &mut egui::Ui, label: &str, help: &str, flag: &str, set: bool, text: Localizer) {
    ui.horizontal(|ui| {
        let words = egui::RichText::new(label);
        ui.label(if set { words.strong() } else { words });
        setting_help_with(ui, text, label, |ui| help_body(ui, help, flag, text));
    });
}

fn checkbox(
    ui: &mut egui::Ui,
    value: &mut bool,
    label: &str,
    help: &str,
    flag: &str,
    text: Localizer,
) {
    let label = text.text(label);
    ui.checkbox(value, &label);
    setting_help_with(ui, text, &label, |ui| help_body(ui, help, flag, text));
}

fn help_body(ui: &mut egui::Ui, help: &str, flag: &str, text: Localizer) {
    ui.add(egui::Label::new(text.text(help)).wrap());
    if let Some(options) = cli::ffmpeg_option_names(flag) {
        ui.add(
            egui::Label::new(
                tr!(text, "chart-tools-ffmpeg-allowed", "options" => options.join(" ")),
            )
            .wrap(),
        );
    }
    ui.label(egui::RichText::new(flag).monospace().weak());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_result_video_names_keep_the_play_timestamp() {
        let paths = AppPaths::from_dirs("res".into(), "data".into(), "cache".into(), "logs".into());
        let mut play = crate::app::video_export_test_play();
        play.summary.title = "曲".repeat(70);
        let mut output = |seconds| {
            play.stored.played_at = seconds;
            let target = VideoExportTarget::Result {
                play: &play,
                chart_id: Some(1),
                table: "★1",
                ready: true,
                course_stage: None,
            };
            resolved_output(&paths, "", Some(target))
        };
        let first = output(86400);
        assert_ne!(first, output(86401));
        let stem = first.file_stem().unwrap().to_str().unwrap();
        assert!(stem.len() <= 180 && stem.ends_with(&super::super::play_stamp(Some(86400))));
    }

    #[test]
    fn failed_queue_submission_keeps_its_error_and_the_completed_jobs_reveal_button() {
        let mut panel = VideoExportPanel {
            action_error: Some(("chart-tools-start-failed", "Invalid FFmpeg argument".into())),
            ..Default::default()
        };
        *panel.status.lock().unwrap() = ExportStatus::Exported("first.mp4".into());
        let paths = AppPaths::from_dirs("res".into(), "data".into(), "cache".into(), "logs".into());
        let profile = ProfileConfig::new_default("default", "Default", 0);
        let text = Localizer::new(crate::i18n::AppLocale::En);
        let ctx = egui::Context::default();
        let mut frame = || {
            ctx.run_ui(Default::default(), |ui| {
                panel.show(
                    ui,
                    None,
                    &paths,
                    &profile,
                    &Clone::clone,
                    &mut crate::ui::ProfileSummariesCache::default(),
                    text,
                );
            })
        };
        frame();
        let output = frame();
        for expected in ["Invalid FFmpeg argument".into(), text.text("chart-tools-reveal")] {
            assert!(output.shapes.iter().any(|shape| {
                matches!(&shape.shape, egui::Shape::Text(label) if label.galley.text() == expected)
            }), "missing {expected}");
        }
    }

    #[test]
    fn every_option_is_listed_once_and_choices_are_cli_values() {
        let flags: Vec<_> = export_fields(false).map(|field| field.flag).collect();
        let mut unique = flags.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), flags.len(), "duplicate flag in {flags:?}");
        for field in export_fields(false) {
            assert!(field.flag.starts_with("--"), "{}", field.flag);
            if let Input::Choice { choices, .. } = field.input {
                assert!(!choices.is_empty(), "{}", field.flag);
                for (choice, _) in choices {
                    let args =
                        ["export", "video", "chart.bms", &format!("{}={choice}", field.flag)];
                    assert!(cli::parse_command(args).is_ok(), "{}={choice}", field.flag);
                }
            }
        }
    }

    #[test]
    fn video_export_profile_combo_loads_profiles_only_when_open_and_caches_them() {
        let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
        let boot = data.boot();
        crate::profile_cmd::create_profile(&data.paths, "other", Some("Other"), false).unwrap();

        let mut panel = VideoExportPanel::default();
        let mut summaries = crate::ui::ProfileSummariesCache::default();
        let text = Localizer::new(crate::i18n::AppLocale::En);
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 1200.0));
        let mut frame = |summaries: &mut crate::ui::ProfileSummariesCache, events| {
            ctx.run_ui(
                egui::RawInput { screen_rect: Some(screen), events, ..Default::default() },
                |ui| {
                    panel.show(
                        ui,
                        None,
                        &data.paths,
                        &boot.profile_config,
                        &Clone::clone,
                        summaries,
                        text,
                    );
                },
            )
        };

        let _ = frame(&mut summaries, Vec::new());
        let output = frame(&mut summaries, Vec::new());
        assert_eq!(summaries.load_count(), 0);

        let expected = tr!(text, "chart-tools-profile", "id" => boot.profile_config.id.as_str());
        let combo_pos = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(label) if label.galley.text() == expected => {
                    Some(label.galley.rect.translate(label.pos.to_vec2()).center())
                }
                _ => None,
            })
            .expect("profile combo button is visible");
        for pressed in [true, false] {
            let _ = frame(
                &mut summaries,
                vec![
                    egui::Event::PointerMoved(combo_pos),
                    egui::Event::PointerButton {
                        pos: combo_pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
        for _ in 0..4 {
            let _ = frame(&mut summaries, Vec::new());
        }
        assert_eq!(summaries.load_count(), 1);
    }
}
