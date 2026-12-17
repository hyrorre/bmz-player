use std::collections::BTreeMap;

use bmz_render::scene::SelectRowKind;

use super::*;
use crate::config::app_config::ScreenshotScene;
use crate::screenshot_filename::{
    CaptureTime, ScreenshotFields, ScreenshotResult, ScreenshotStem, filename_stem,
};

#[derive(Default)]
pub(super) struct ScreenshotRuntime {
    pub(super) pending: Option<ManualScreenshotRequest>,
    /// Names handed to the asynchronous renderer but not yet present on disk.
    reserved_paths: HashSet<PathBuf>,
}

pub(super) struct ManualScreenshotRequest {
    dir: PathBuf,
    time: CaptureTime,
    templates: BTreeMap<ScreenshotScene, String>,
    copy_to_clipboard: bool,
}

impl ScreenshotRuntime {
    fn next_path(&mut self, dir: &Path, stem: &ScreenshotStem) -> PathBuf {
        // Completed files are covered by the existence check below. Keep names
        // reserved while GPU readback / PNG encoding has not created them yet.
        self.reserved_paths.retain(|path| !path.exists());
        for index in 0_u64.. {
            let path = dir.join(stem.with_png_suffix(index));
            if !path.exists() && self.reserved_paths.insert(path.clone()) {
                return path;
            }
        }
        unreachable!("screenshot filename sequence exhausted")
    }
}

impl WinitApp {
    pub(super) fn request_manual_screenshot(&mut self) {
        let config = &self.boot.app_config.screenshot;
        let copy_to_clipboard = config.copy_to_clipboard;
        self.screenshots.pending = Some(ManualScreenshotRequest {
            dir: screenshot_dir(&config.dir, &self.boot.app_paths.data_dir),
            time: CaptureTime::from_millis(now_unix_millis()),
            templates: config.filename_templates.clone(),
            copy_to_clipboard,
        });
        let text = Localizer::new(self.boot.profile_config.ui.locale());
        let message = text.text(if copy_to_clipboard {
            "screenshot-saved-clipboard"
        } else {
            "screenshot-saved"
        });
        // Both the app-side request and renderer request suppress this toast
        // while the frame to be captured is being built.
        self.show_play_toast(message);
        self.notify_obs_save_recording(crate::obs::ObsRecordingSaveReason::OnScreenshot);
    }

    pub(super) fn submit_manual_screenshot(&mut self, scene: &AppSceneSnapshot) {
        let Some(request) = self.screenshots.pending.take() else {
            return;
        };
        // Course Decide replaces the displayed title with the course name;
        // filenames still identify the actual stage's chart.
        let decide_chart = self.play.pending_decide.as_ref().map(|decide| &decide.snapshot);
        let (scene, fields) = screenshot_fields(scene, decide_chart);
        let template = request.templates.get(&scene).map_or("", String::as_str);
        let stem = filename_stem(template, scene, &request.time, &fields).unwrap_or_else(|error| {
            tracing::warn!(?scene, %error, "invalid screenshot filename template; using default");
            filename_stem("", scene, &request.time, &fields)
                .expect("valid default screenshot template")
        });
        let path = self.screenshots.next_path(&request.dir, &stem);
        if request.copy_to_clipboard {
            self.renderer.request_screenshot_with_clipboard(path.clone());
            #[cfg(target_os = "linux")]
            if let Some(clipboard) = &self.ui.wayland_clipboard {
                self.renderer
                    .request_screenshot_with_clipboard_handler(path.clone(), clipboard.clone());
            }
        } else {
            self.renderer.request_screenshot(path.clone());
        }
        tracing::info!(
            path = %path.display(),
            copy_to_clipboard = request.copy_to_clipboard,
            "manual screenshot requested"
        );
    }
}

fn screenshot_fields<'a>(
    scene: &'a AppSceneSnapshot,
    decide_chart: Option<&'a RenderSnapshot>,
) -> (ScreenshotScene, ScreenshotFields<'a>) {
    match scene {
        AppSceneSnapshot::Select(snapshot) => {
            let mut fields =
                ScreenshotFields { folder: &snapshot.current_folder, ..Default::default() };
            if let Some(row) = snapshot
                .rows
                .iter()
                .find(|row| row.index == snapshot.selected_index && row.kind == SelectRowKind::Song)
            {
                fields = ScreenshotFields {
                    title: &row.title,
                    subtitle: &row.subtitle,
                    artist: &row.artist,
                    subartist: &row.subartist,
                    genre: &row.genre,
                    table: &row.table_text_secondary,
                    play_level: &row.play_level,
                    freq_semitones: snapshot.skin_input.freq_semitones,
                    ..fields
                };
            }
            (ScreenshotScene::Select, fields)
        }
        AppSceneSnapshot::Decide(snapshot) => (
            ScreenshotScene::Decide,
            chart_fields(decide_chart.unwrap_or(snapshot), snapshot.skin_input.freq_semitones),
        ),
        AppSceneSnapshot::Play(snapshot) => {
            (ScreenshotScene::Play, chart_fields(snapshot, snapshot.skin_input.freq_semitones))
        }
        AppSceneSnapshot::Result(snapshot) => {
            let mut fields = ScreenshotFields {
                title: &snapshot.title,
                freq_semitones: snapshot.skin_input.freq_semitones,
                result: Some(ScreenshotResult {
                    clear: snapshot.clear_type,
                    ex_score: snapshot.ex_score,
                    notes: snapshot.total_notes,
                    rate: snapshot.ex_score_rate,
                }),
                ..Default::default()
            };
            if snapshot.course_result.stage_count > 0 {
                (ScreenshotScene::CourseResult, fields)
            } else {
                fields = ScreenshotFields {
                    subtitle: &snapshot.subtitle,
                    artist: &snapshot.artist,
                    subartist: &snapshot.subartist,
                    genre: &snapshot.genre,
                    table: &snapshot.table_text_secondary,
                    play_level: &snapshot.play_level,
                    ..fields
                };
                (ScreenshotScene::Result, fields)
            }
        }
    }
}

fn chart_fields(snapshot: &RenderSnapshot, freq_semitones: i8) -> ScreenshotFields<'_> {
    ScreenshotFields {
        title: &snapshot.title,
        subtitle: &snapshot.subtitle,
        artist: &snapshot.artist,
        subartist: &snapshot.subartist,
        genre: &snapshot.genre,
        table: &snapshot.table_text_secondary,
        play_level: &snapshot.play_level,
        freq_semitones,
        ..Default::default()
    }
}

#[cfg(test)]
#[path = "screenshot/tests.rs"]
mod tests;
