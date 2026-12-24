use super::*;
use crate::storage::score_db::delete_imports::ImportDeletion;
use crate::ui::ImportDeleteRequest;

pub(in crate::app) struct PendingImportDeletion {
    finished: mpsc::Receiver<Result<DeletionResult>>,
}

enum DeletionResult {
    Preview(Box<ImportDeletion>),
    Deleted(Option<String>),
}

impl WinitApp {
    pub(in crate::app) fn can_delete_imports(&self) -> bool {
        self.select_maintenance_allowed()
            && !self.viewer_mode
            && self.select.ir_battle.pending.is_none()
            && self.jobs.pending_replay_import.is_none()
    }

    fn import_deletion_active(&self) -> bool {
        self.jobs.import_deletion.is_some()
            || self.ui.egui.as_ref().is_some_and(EguiLayer::import_deletion_blocks_input)
    }

    pub(in crate::app) fn start_import_deletion(&mut self, request: ImportDeleteRequest) {
        if !self.can_delete_imports() || self.import_deletion_active() {
            return;
        }
        if let Some(ui) = self.ui.egui.as_mut() {
            ui.begin_import_deletion(&request);
        }
        let paths = self.boot.profile_paths.clone();
        let (tx, finished) = mpsc::channel();
        let spawn = thread::Builder::new().name("delete-imported-scores".into()).spawn(move || {
            let result = (|| match request {
                ImportDeleteRequest::Preview(rule) => {
                    let db = ScoreDatabase::open(&paths.score_db)?;
                    Ok(DeletionResult::Preview(Box::new(ImportDeletion::preview(db, rule)?)))
                }
                ImportDeleteRequest::Confirm(plan) => {
                    let mut network =
                        crate::storage::network_db::NetworkDatabase::open(&paths.network_db)?;
                    Ok(DeletionResult::Deleted(plan.execute(&mut network)?))
                }
            })();
            let _ = tx.send(result);
        });
        if let Err(error) = spawn {
            tracing::error!(%error, "failed to start import cleanup");
        }
        self.jobs.import_deletion = Some(Box::new(PendingImportDeletion { finished }));
    }

    pub(in crate::app) fn poll_import_deletion(&mut self) {
        let Some(job) = &self.jobs.import_deletion else { return };
        let result = match job.finished.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return,
            Err(error) => Err(error.into()),
            Ok(result) => result,
        };
        self.jobs.import_deletion = None;
        let text = Localizer::new(self.boot.profile_config.ui.locale());
        let (preview, message, error) = match result {
            Ok(DeletionResult::Preview(plan)) if plan.is_empty() => {
                (None, text.text("import-delete-empty"), false)
            }
            Ok(DeletionResult::Preview(plan)) => (Some(plan), String::new(), false),
            Ok(DeletionResult::Deleted(warning)) => {
                self.refresh_imported_scores(true);
                if let Some(error) = warning {
                    tracing::warn!(%error, "deferred cancellation of deleted import jobs");
                    (None, text.text("toast-delete-score-ir-sync-warning"), true)
                } else {
                    (None, text.text("import-delete-done"), false)
                }
            }
            Err(error) => {
                tracing::error!(error=%format_error_chain(&error), "import cleanup failed");
                (None, text.text("import-delete-failed"), true)
            }
        };
        let preview = preview.filter(|_| self.can_delete_imports());
        if let Some(ui) = self.ui.egui.as_mut() {
            ui.finish_import_deletion(preview, message, error);
        }
    }

    fn refresh_imported_scores(&mut self, refresh_keys: bool) {
        if refresh_keys
            && let Some(profile) = &mut self.play.key_press_profile
            && let Err(error) = profile.refresh_imported(&self.boot.score_db)
        {
            tracing::warn!(%error, "failed to refresh imported key press totals");
        }
        self.refresh_player_stats_snapshot();
        self.invalidate_select_folder_summaries();
        self.select.details.get_mut().invalidate();
        self.select.replay_slot_cache.replace(None);
        *self.select.lr2_select_cache.get_mut() = Default::default();
        self.reload_select_items();
    }

    pub(in crate::app) fn import_external_scores(&mut self, request: ScoreImportRequest) {
        if self.import_deletion_active() {
            return;
        }
        let label = if request.kind.uses_lr2_schema() {
            format!("LR2 → {}", request.kind.rule_mode_enum().display_name())
        } else {
            request.kind.label().to_owned()
        };
        let path = request.path.display().to_string();
        match import_profile_data(
            &request,
            &mut self.boot.library_db,
            &mut self.boot.score_db,
            &self.boot.collection_db,
            now_unix_seconds(),
        ) {
            Ok(report) => {
                self.refresh_imported_scores(report.player_stats_imported);
                let summary = report.summary();
                tracing::info!(kind = label, path, summary, "external scores imported");
                if let Some(egui) = self.ui.egui.as_mut() {
                    let mut args = FluentArgs::new();
                    args.set("label", label);
                    args.set("path", request.path.display().to_string());
                    args.set(
                        "summary",
                        report.summary_for_locale(self.boot.profile_config.ui.locale()),
                    );
                    egui.set_score_import_status(
                        Localizer::new(self.boot.profile_config.ui.locale())
                            .format("score-import-success", &args),
                        report.has_errors(),
                    );
                }
            }
            Err(error) => {
                let mut args = FluentArgs::new();
                args.set("label", label.as_str());
                args.set("error", error.to_string());
                let text = Localizer::new(self.boot.profile_config.ui.locale());
                let message = if error.is::<crate::storage::score_import::RescanRequired>() {
                    text.text("score-import-rescan-required").to_string()
                } else {
                    text.format("score-import-failed", &args)
                };
                tracing::error!(kind = label, path, error = %format_error_chain(&error), "external score import failed");
                if let Some(egui) = self.ui.egui.as_mut() {
                    egui.set_score_import_status(message, true);
                }
            }
        }
    }

    pub(in crate::app) fn spawn_beatoraja_replay_import(
        &mut self,
        request: ImportBeatorajaReplaysRequest,
    ) {
        if self.import_deletion_active() {
            return;
        }
        if self.jobs.pending_replay_import.is_some() {
            if let Some(egui) = self.ui.egui.as_mut() {
                egui.set_replay_import_status("replay import is already running".to_string(), true);
            }
            return;
        }

        let path = request.source.display().to_string();
        let library_db_path = self.boot.app_paths.library_db.clone();
        let score_db_path = self.boot.profile_paths.score_db.clone();
        let profile_paths = self.boot.profile_paths.clone();
        let logs_dir = self.boot.app_paths.logs_dir.clone();
        let (tx, rx) = mpsc::channel();
        let done = Arc::new(AtomicU32::new(0));
        let total = Arc::new(AtomicU32::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_done = Arc::clone(&done);
        let worker_total = Arc::clone(&total);
        let worker_cancel = Arc::clone(&cancel);
        thread::Builder::new()
            .name("beatoraja-replay-import".to_string())
            .spawn(move || {
                let result = (|| -> Result<ReplayImportReport> {
                    migrate_library_db(&library_db_path)?;
                    migrate_score_db(&score_db_path)?;
                    let library_db = LibraryDatabase::open(&library_db_path)?;
                    let mut score_db = ScoreDatabase::open(&score_db_path)?;
                    let mut report = import_beatoraja_replays_with_progress(
                        &library_db,
                        &mut score_db,
                        &profile_paths,
                        &request,
                        |progress| {
                            worker_done.store(
                                u32::try_from(progress.done).unwrap_or(u32::MAX),
                                Ordering::Relaxed,
                            );
                            worker_total.store(
                                u32::try_from(progress.total).unwrap_or(u32::MAX),
                                Ordering::Relaxed,
                            );
                        },
                        || worker_cancel.load(Ordering::Relaxed),
                    )?;
                    if !report.issues.is_empty() {
                        match write_replay_import_details(&logs_dir, &request.source, &report) {
                            Ok(path) => report.details_path = Some(path),
                            Err(error) => {
                                tracing::warn!(%error, "failed to write replay import details")
                            }
                        }
                    }
                    Ok(report)
                })();
                let _ = tx.send(result);
            })
            .expect("failed to spawn beatoraja replay import thread");
        self.jobs.pending_replay_import =
            Some(PendingReplayImport { finished: rx, done, total, cancel });
        if let Some(egui) = self.ui.egui.as_mut() {
            egui.set_replay_import_progress(Some(ReplayImportProgress::default()));
            egui.set_replay_import_status(format!("importing {path}"), false);
        }
        tracing::info!(path, "started beatoraja replay import");
    }

    pub(in crate::app) fn cancel_beatoraja_replay_import(&mut self) {
        let Some(pending) = &self.jobs.pending_replay_import else {
            return;
        };
        pending.cancel.store(true, Ordering::Relaxed);
        if let Some(egui) = self.ui.egui.as_mut() {
            egui.set_replay_import_status("cancelling replay import...".to_string(), false);
        }
    }

    pub(in crate::app) fn poll_pending_replay_import(&mut self) {
        let Some(pending) = self.jobs.pending_replay_import.take() else {
            return;
        };
        let progress = ReplayImportProgress {
            done: pending.done.load(Ordering::Relaxed) as usize,
            total: pending.total.load(Ordering::Relaxed) as usize,
        };
        if let Some(egui) = self.ui.egui.as_mut() {
            egui.set_replay_import_progress(Some(progress));
        }

        let mut keep_pending = true;
        match pending.finished.try_recv() {
            Ok(Ok(report)) => {
                let summary = report.summary();
                tracing::info!(summary, "beatoraja replays imported");
                for issue in &report.issues {
                    tracing::warn!(
                        replay_path = %issue.path.display(),
                        issue_kind = ?issue.kind,
                        message = %issue.message,
                        "beatoraja replay was not imported"
                    );
                }
                self.reload_select_items();
                if let Some(egui) = self.ui.egui.as_mut() {
                    egui.set_replay_import_progress(None);
                    let status = match &report.threshold_warning {
                        Some(warning) => format!("{summary}\nwarning: {warning}"),
                        None => summary,
                    };
                    let status = match &report.details_path {
                        Some(path) => format!("{status}\ndetails: {}", path.display()),
                        None => status,
                    };
                    egui.set_replay_import_status(status, false);
                }
                keep_pending = false;
            }
            Ok(Err(error)) => {
                tracing::error!(error = %format_error_chain(&error), "beatoraja replay import failed");
                if let Some(egui) = self.ui.egui.as_mut() {
                    egui.set_replay_import_progress(None);
                    egui.set_replay_import_status(format!("import failed: {error:#}"), true);
                }
                keep_pending = false;
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => {
                tracing::warn!("beatoraja replay import worker disconnected");
                if let Some(egui) = self.ui.egui.as_mut() {
                    egui.set_replay_import_progress(None);
                    egui.set_replay_import_status(
                        "replay import worker disconnected".to_string(),
                        true,
                    );
                }
                keep_pending = false;
            }
        }
        if keep_pending {
            self.jobs.pending_replay_import = Some(pending);
        }
    }
}
