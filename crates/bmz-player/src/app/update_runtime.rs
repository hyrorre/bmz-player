use super::*;

#[derive(Default)]
pub(super) struct AppUpdateRuntime {
    pub(super) pending_check: Option<PendingUpdateCheck>,
    /// Selectまで保留する要求。手動要求の通知意図を維持する。
    pub(super) queued_check: Option<(&'static str, bool)>,
    pub(super) pending_download: Option<Receiver<Result<DownloadedUpdate>>>,
    pub(super) progress: Option<Arc<crate::update::DownloadProgress>>,
    pub(super) downloaded: Option<DownloadedUpdate>,
    pub(super) pending_handoff: Option<Receiver<Result<bmz_updater::process::Handoff>>>,
    pub(super) prompt: Option<UpdatePrompt>,
    /// The version this launch was updated to, until the notice is closed. Update checks and
    /// Sparkle replace `prompt`, so the notice is kept apart and shown in front of it.
    pub(super) updated_notice: Option<String>,
    pub(super) dismissed_session_version: Option<String>,
}

pub(super) struct PendingUpdateCheck {
    pub(super) rx: Receiver<UpdateCheckWorkerResult>,
    pub(super) report_up_to_date: bool,
}

/// Where an update dialog action goes. See [`AppUpdateRuntime::route_dialog_action`].
#[derive(Debug, PartialEq, Eq)]
pub(super) enum RoutedUpdateAction {
    /// The action is for the update prompt.
    Prompt(UpdateDialogAction),
    OpenReleasePage(String),
    /// The notice took the action.
    Handled,
}

impl AppUpdateRuntime {
    /// The dialog to show: the post-update notice first, then the update prompt behind it.
    pub(super) fn dialog(&self) -> Option<UpdateDialog<'_>> {
        match &self.updated_notice {
            Some(version) => Some(UpdateDialog::Updated(version)),
            None => self.prompt.as_ref().map(UpdatePrompt::as_dialog),
        }
    }

    pub(super) fn has_dialog(&self) -> bool {
        self.updated_notice.is_some() || self.prompt.is_some()
    }

    /// While the post-update notice is open, its dialog is the one shown, so the action is its own
    /// and leaves the prompt behind it unchanged. Closing the notice uncovers that prompt.
    pub(super) fn route_dialog_action(&mut self, action: UpdateDialogAction) -> RoutedUpdateAction {
        let Some(version) = &self.updated_notice else {
            return RoutedUpdateAction::Prompt(action);
        };
        match action {
            UpdateDialogAction::OpenReleasePage => {
                RoutedUpdateAction::OpenReleasePage(crate::update::release_page_url(version))
            }
            UpdateDialogAction::NotNow => {
                self.updated_notice = None;
                RoutedUpdateAction::Handled
            }
            // The notice has no other buttons.
            _ => RoutedUpdateAction::Handled,
        }
    }

    pub(super) fn queue_check(&mut self, label: &'static str, report_up_to_date: bool) {
        match &mut self.queued_check {
            Some((queued_label, queued_report)) => {
                if report_up_to_date {
                    *queued_label = label;
                }
                *queued_report |= report_up_to_date;
            }
            None => self.queued_check = Some((label, report_up_to_date)),
        }
    }

    /// Emptyだけは受信口と通知意図を保持し、完了/切断では両方を消費する。
    pub(super) fn poll_check(
        &mut self,
    ) -> Option<(bool, Result<UpdateCheckWorkerResult, mpsc::TryRecvError>)> {
        let pending = self.pending_check.as_ref()?;
        let result = pending.rx.try_recv();
        if matches!(result, Err(mpsc::TryRecvError::Empty)) {
            return None;
        }
        let pending = self.pending_check.take()?;
        Some((pending.report_up_to_date, result))
    }
}

impl WinitApp {
    pub(super) fn update_restart_context(&self) -> bmz_updater::process::RestartContext {
        let paths = &self.boot.app_paths;
        let absolute = |path: &Path| {
            path.canonicalize()
                .unwrap_or_else(|_| std::env::current_dir().unwrap_or_default().join(path))
        };
        bmz_updater::process::RestartContext {
            data_dir: absolute(&paths.data_dir),
            cache_dir: absolute(&paths.cache_dir),
            logs_dir: absolute(&paths.logs_dir),
            resource_dir: absolute(&paths.resource_dir),
            profile: self
                .boot
                .profile_paths
                .root_dir
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
        }
    }

    /// Remembers this version as launched, and tells the player once that BMZ Player was updated.
    /// The update itself ran while no BMZ window was open, so this is the first place to say so.
    pub(super) fn record_launched_version(&mut self) {
        let current = crate::update::current_version();
        let updates = &mut self.boot.app_config.updates;
        if updates.last_run_version == current {
            return;
        }
        if crate::update::updated_since(&updates.last_run_version, current) {
            tracing::info!(previous = %updates.last_run_version, current, "first launch after update");
            self.jobs.updates.updated_notice = Some(current.to_owned());
        }
        updates.last_run_version = current.to_owned();
        self.queue_app_config_save("launched version");
    }

    pub(super) fn poll_update_handoff(&mut self) {
        let Some(rx) = &self.jobs.updates.pending_handoff else {
            return;
        };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err(anyhow::anyhow!("update helper disconnected"))
            }
        };
        self.jobs.updates.pending_handoff = None;
        match result.and_then(|handoff| handoff.commit()) {
            Ok(()) => {
                self.jobs.updates.prompt = None;
                self.shutdown_requested.store(true, Ordering::SeqCst);
            }
            Err(error) => {
                self.jobs.updates.prompt =
                    Some(UpdatePrompt::Error { message: format!("{error:#}"), candidate: None });
            }
        }
        self.request_redraw();
    }

    pub(super) fn poll_sparkle_update(&mut self) {
        use crate::update::sparkle::Event;
        while let Some(event) = crate::update::sparkle::poll() {
            match event {
                Event::Available(candidate) => {
                    let candidate = *candidate;
                    if self.update_candidate_is_suppressed(&candidate) {
                        crate::update::sparkle::cancel();
                    } else {
                        self.jobs.updates.prompt = Some(UpdatePrompt::Available(candidate));
                    }
                }
                Event::Progress { received, total, extracting } => {
                    let candidate =
                        self.jobs.updates.prompt.as_ref().and_then(|p| p.candidate().cloned());
                    if let Some(candidate) = candidate {
                        let progress = self.jobs.updates.progress.get_or_insert_with(|| {
                            Arc::new(crate::update::DownloadProgress::default())
                        });
                        progress.received.store(received, Ordering::Relaxed);
                        progress.total.store(total, Ordering::Relaxed);
                        progress.extracting.store(extracting, Ordering::Relaxed);
                        self.jobs.updates.prompt =
                            Some(UpdatePrompt::Downloading(candidate, Arc::clone(progress)));
                    }
                }
                Event::Ready => {
                    self.jobs.updates.progress = None;
                    if let Some(candidate) =
                        self.jobs.updates.prompt.as_ref().and_then(|p| p.candidate().cloned())
                    {
                        self.jobs.updates.prompt = Some(UpdatePrompt::Ready(candidate));
                    }
                }
                Event::Error(message) => {
                    tracing::error!(%message, "Sparkle update failed");
                    self.jobs.updates.progress = None;
                    let candidate =
                        self.jobs.updates.prompt.as_ref().and_then(|p| p.candidate().cloned());
                    self.jobs.updates.prompt = Some(UpdatePrompt::Error { message, candidate });
                }
                Event::UpToDate => {
                    self.jobs.updates.prompt = Some(UpdatePrompt::UpToDate);
                }
                Event::Shutdown => {
                    tracing::info!("Sparkle requested update relaunch handoff");
                    self.jobs.updates.prompt = None;
                    self.prepare_for_process_exit(false, "Sparkle update relaunch");
                    if crate::update::sparkle::resume_install() {
                        tracing::info!("instructed Sparkle to continue update relaunch");
                    } else {
                        tracing::warn!("Sparkle update relaunch handler was no longer available");
                    }
                }
                Event::Canceled => {
                    tracing::info!("Sparkle update canceled");
                    self.jobs.updates.progress = None;
                    self.jobs.updates.prompt = None;
                }
            }
            self.request_redraw();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(version: &str) -> UpdateCandidate {
        UpdateCandidate {
            version: version.to_owned(),
            tag: format!("v{version}"),
            title: String::new(),
            html_url: format!("https://example.invalid/releases/v{version}"),
            body: String::new(),
            published_at: None,
            prerelease: false,
            asset: None,
        }
    }

    #[test]
    fn an_update_found_before_the_notice_is_closed_waits_behind_it() {
        let mut state =
            AppUpdateRuntime { updated_notice: Some("0.5.5".to_owned()), ..Default::default() };
        // The startup check, or Sparkle, finds a newer release while the notice is open.
        state.prompt = Some(UpdatePrompt::Available(candidate("0.6.0")));
        assert!(matches!(state.dialog(), Some(UpdateDialog::Updated("0.5.5"))));

        assert_eq!(
            state.route_dialog_action(UpdateDialogAction::OpenReleasePage),
            RoutedUpdateAction::OpenReleasePage(crate::update::release_page_url("0.5.5"))
        );
        assert_eq!(
            state.route_dialog_action(UpdateDialogAction::NotNow),
            RoutedUpdateAction::Handled
        );
        // Closing the notice neither dismissed nor replaced the release found meanwhile.
        assert!(state.updated_notice.is_none());
        assert!(state.dismissed_session_version.is_none());
        assert!(matches!(
            state.dialog(),
            Some(UpdateDialog::Available(found)) if found.version == "0.6.0"
        ));
        assert_eq!(
            state.route_dialog_action(UpdateDialogAction::NotNow),
            RoutedUpdateAction::Prompt(UpdateDialogAction::NotNow)
        );
    }

    #[test]
    fn queued_manual_check_survives_automatic_requests() {
        let mut state = AppUpdateRuntime::default();
        state.queue_check("startup", false);
        state.queue_check("manual", true);
        state.queue_check("automatic", false);
        assert_eq!(state.queued_check, Some(("manual", true)));
    }

    #[test]
    fn check_notification_intent_stays_with_receiver_until_completion() {
        let mut state = AppUpdateRuntime::default();
        let (tx, rx) = mpsc::channel();
        state.pending_check = Some(PendingUpdateCheck { rx, report_up_to_date: true });
        assert!(state.poll_check().is_none());
        assert!(state.pending_check.is_some());
        tx.send(UpdateCheckWorkerResult::Paused).unwrap();
        let (report, result) = state.poll_check().unwrap();
        assert!(report);
        assert!(matches!(result, Ok(UpdateCheckWorkerResult::Paused)));
        assert!(state.pending_check.is_none());
        state.queue_check("resumed", report);
        assert_eq!(state.queued_check, Some(("resumed", true)));

        let (tx, rx) = mpsc::channel();
        state.pending_check = Some(PendingUpdateCheck { rx, report_up_to_date: false });
        drop(tx);
        let (report, result) = state.poll_check().unwrap();
        assert!(!report);
        assert!(matches!(result, Err(mpsc::TryRecvError::Disconnected)));
        assert!(state.pending_check.is_none());
    }
}
