use super::*;
use crate::storage::score_db::{ChartScoreDeletePreview, ChartScoreDeleteScope, ScoreKey};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeleteScoreScopeChoice {
    CurrentBucket,
    AllBuckets,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeleteScoreBucketSummary {
    pub best_bucket_count: u32,
    pub normal_history_count: u32,
    pub course_stage_history_count: u32,
    pub replay_slot_count: u32,
    pub unrecorded_play_count: u32,
    pub unsent_ir_job_count: u32,
    pub best_ex_score: Option<u32>,
    pub best_clear_label: Option<String>,
    pub total_play_count: u32,
}

impl DeleteScoreBucketSummary {
    pub fn from_preview(preview: &ChartScoreDeletePreview, unsent_ir_job_count: u32) -> Self {
        Self {
            best_bucket_count: preview.best_bucket_count,
            normal_history_count: preview.normal_history_count,
            course_stage_history_count: preview.course_stage_history_count,
            replay_slot_count: preview.replay_slot_count,
            unrecorded_play_count: preview.unrecorded_play_count,
            unsent_ir_job_count,
            best_ex_score: preview.best_ex_score,
            best_clear_label: preview.best_clear_type.map(|clear| clear.as_str().to_string()),
            total_play_count: preview.total_play_count,
        }
    }

    pub fn has_anything_to_delete(&self) -> bool {
        self.best_bucket_count > 0
            || self.normal_history_count > 0
            || self.replay_slot_count > 0
            || self.unrecorded_play_count > 0
    }
}

pub struct DeleteScoreDialogState {
    pub(crate) plan: crate::storage::score_db::ChartScoreDeletion,
    pub chart_sha256: [u8; 32],
    pub chart_title: String,
    pub current_bucket_key: ScoreKey,
    pub current_bucket_label: String,
    pub scope: DeleteScoreScopeChoice,
    pub current_preview: DeleteScoreBucketSummary,
    pub all_preview: DeleteScoreBucketSummary,
    pub error_message: Option<String>,
}

impl DeleteScoreDialogState {
    pub fn selected_preview(&self) -> &DeleteScoreBucketSummary {
        match self.scope {
            DeleteScoreScopeChoice::CurrentBucket => &self.current_preview,
            DeleteScoreScopeChoice::AllBuckets => &self.all_preview,
        }
    }

    pub fn selected_scope(&self) -> ChartScoreDeleteScope {
        match self.scope {
            DeleteScoreScopeChoice::CurrentBucket => {
                ChartScoreDeleteScope::CurrentBucket(self.current_bucket_key)
            }
            DeleteScoreScopeChoice::AllBuckets => {
                ChartScoreDeleteScope::AllBuckets { chart_sha256: self.chart_sha256 }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeleteScoreDialogAction {
    Cancel,
    Confirm(ChartScoreDeleteScope),
}

pub(super) fn build_delete_score_dialog(
    ctx: &egui::Context,
    dialog: &mut DeleteScoreDialogState,
    text: Localizer,
) -> Option<DeleteScoreDialogAction> {
    let mut action = None;
    let modal =
        egui::Modal::new(egui::Id::new("delete_local_chart_score_confirm")).show(ctx, |ui| {
            ui.set_min_width(420.0);
            ui.set_max_width(520.0);
            ui.heading(tr!(text, "delete-score-confirm-title"));
            ui.add_space(6.0);

            ui.horizontal_wrapped(|ui| {
                ui.strong(tr!(text, "delete-score-target-chart"));
                ui.label(&dialog.chart_title);
            });
            ui.add_space(6.0);

            ui.label(tr!(text, "delete-score-scope-label"));
            let mut current_args = FluentArgs::new();
            current_args.set("bucket", dialog.current_bucket_label.as_str());
            ui.radio_value(
                &mut dialog.scope,
                DeleteScoreScopeChoice::CurrentBucket,
                text.format("delete-score-scope-current", &current_args),
            );
            ui.radio_value(
                &mut dialog.scope,
                DeleteScoreScopeChoice::AllBuckets,
                tr!(text, "delete-score-scope-all"),
            );

            ui.add_space(8.0);
            let preview = dialog.selected_preview();
            egui::Frame::group(ui.style()).show(ui, |ui| {
                if !preview.has_anything_to_delete() {
                    ui.label(tr!(text, "delete-score-nothing-to-delete"));
                } else {
                    let mut summary_args = FluentArgs::new();
                    summary_args.set("buckets", preview.best_bucket_count as i64);
                    summary_args.set("plays", preview.total_play_count as i64);
                    summary_args.set("history", preview.normal_history_count as i64);
                    summary_args.set("replays", preview.replay_slot_count as i64);
                    summary_args.set("unsent_ir", preview.unsent_ir_job_count as i64);
                    ui.label(text.format("delete-score-preview-counts", &summary_args));
                    if let (Some(ex), Some(clear)) =
                        (preview.best_ex_score, preview.best_clear_label.as_deref())
                    {
                        let mut best_args = FluentArgs::new();
                        best_args.set("clear", clear);
                        best_args.set("ex", ex as i64);
                        ui.label(text.format("delete-score-preview-best", &best_args));
                    }
                }
                if preview.course_stage_history_count > 0 {
                    ui.add_space(4.0);
                    let mut course_args = FluentArgs::new();
                    course_args.set("count", preview.course_stage_history_count as i64);
                    ui.small(text.format("delete-score-course-stage-note", &course_args));
                }
            });

            ui.add_space(6.0);
            ui.small(tr!(text, "delete-score-preserved-note"));
            ui.small(tr!(text, "delete-score-irreversible-note"));

            if let Some(error) = &dialog.error_message {
                ui.add_space(6.0);
                ui.colored_label(ui.visuals().error_fg_color, error);
            }

            ui.add_space(10.0);
            let can_delete = dialog.selected_preview().has_anything_to_delete();
            let selected_scope = dialog.selected_scope();
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let delete_label = text.text("delete-score-confirm-delete");
                if ui.add_enabled(can_delete, widgets::danger_button(ui, &delete_label)).clicked() {
                    action = Some(DeleteScoreDialogAction::Confirm(selected_scope));
                }
                if ui.button(tr!(text, "common-cancel")).clicked() {
                    action = Some(DeleteScoreDialogAction::Cancel);
                }
            });
        });

    if action.is_none() && modal.should_close() {
        action = Some(DeleteScoreDialogAction::Cancel);
    }
    action
}
