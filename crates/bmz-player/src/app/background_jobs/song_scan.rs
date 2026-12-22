use super::*;
use crate::storage::scan::ScanSummary;

const SONG_SCAN_START_RETRY_DELAY: Duration = Duration::from_secs(5);
const SONG_SCAN_START_MAX_ATTEMPTS: u8 = 5;

enum SongScanStart {
    Started,
    Deferred { error: anyhow::Error, notify: bool },
    Failed { error: anyhow::Error },
}

/// The startup rescan usually finds nothing. Keep the playing preview, banner
/// caches and list position when it changed no registration Select reads.
fn startup_scan_left_library_unchanged(scope: SongScanScope, summary: &ScanSummary) -> bool {
    scope == SongScanScope::Startup
        && summary.imported == 0
        && summary.failed == 0
        && summary.removed_files == 0
        && summary.document_flags_updated == 0
}

fn same_song_scan_roots(left: &[PathEntry], right: &[PathEntry]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .all(|(a, b)| a.path == b.path && a.enabled == b.enabled && a.recursive == b.recursive)
}

fn song_scan_result_message(summary: &ScanSummary) -> &'static str {
    if summary.failed != 0 || summary.discovery_skipped != 0 || summary.deferred != 0 {
        "library-scan-incomplete"
    } else if summary.imported != 0
        || summary.removed_files != 0
        || summary.document_flags_updated != 0
    {
        "library-scan-complete"
    } else {
        "library-scan-unchanged"
    }
}

fn song_scan_error_message(error: &anyhow::Error, text: Localizer) -> String {
    tracing::error!(error = %format_error_chain(error), "song scan failed");
    let mut args = FluentArgs::new();
    args.set("error", format!("{error:#}"));
    text.format("toast-library-scan-failed", &args)
}

fn song_scan_completion_toast(
    report: &ScanReport,
    scope: SongScanScope,
    cleanup_error: Option<&anyhow::Error>,
    download_failed: bool,
    text: Localizer,
) -> Option<String> {
    let summary = &report.summary;
    let mut messages = Vec::new();
    if let Some(error) = cleanup_error {
        messages.push(song_scan_error_message(error, text));
    } else if !report.removals.is_empty()
        || matches!(scope, SongScanScope::Library | SongScanScope::Paths)
    {
        let mut encrypted = report.discovery_issues.iter().filter(|issue| issue.encrypted_zip);
        if let Some(first) = encrypted.next() {
            let count = 1 + encrypted.count();
            let mut args = FluentArgs::new();
            args.set("count", count as i64);
            args.set(
                "archive",
                first
                    .path
                    .file_name()
                    .unwrap_or(first.path.as_os_str())
                    .to_string_lossy()
                    .into_owned(),
            );
            messages.push(text.format("library-scan-encrypted-zip", &args));
            if summary.failed != 0 || summary.deferred != 0 || report.discovery_issues.len() > count
            {
                messages.push(text.text("library-scan-incomplete"));
            }
        } else if report.removals.is_empty()
            || summary.failed != 0
            || summary.deferred != 0
            || summary.discovery_skipped != 0
        {
            messages.push(text.text(song_scan_result_message(summary)));
        }
    }
    if download_failed {
        messages.push(text.text("toast-chart-download-failed"));
    }
    if let Some(reason) = &summary.everything_fallback_reason {
        let mut args = FluentArgs::new();
        args.set("count", i64::from(summary.everything_fallback_roots));
        args.set("reason", reason.as_str());
        messages.push(text.format("toast-everything-fallback", &args));
    }
    (!messages.is_empty()).then(|| messages.join("\n"))
}

impl SongScanRuntime {
    fn resolve_review(&mut self, action: crate::ui::RemovalAction) {
        use crate::ui::RemovalAction;
        let Some(mut request) = self.review.take() else { return };
        match action {
            RemovalAction::Keep => return,
            // A rescan alone never authorizes a smaller, nonempty set either.
            RemovalAction::Rescan => request.approved = Some(Arc::default()),
            RemovalAction::Remove => {}
        }
        // Both buttons initiate a manual scan, even when the prompt came from startup.
        request.scope = match request.scope {
            SongScanScope::Startup | SongScanScope::Library => SongScanScope::Library,
            SongScanScope::Downloads | SongScanScope::Paths => SongScanScope::Paths,
        };
        self.queued.push_front(request);
    }

    fn start_worker(
        &mut self,
        pending: PendingSongScan,
        mut request: QueuedSongScan,
        registrations: &mut Vec<(u64, crate::song_download::ChartDownloadResult)>,
        downloads: &mut crate::song_download::ChartDownloadManager,
        now: Instant,
        spawn: impl FnOnce() -> std::io::Result<thread::JoinHandle<()>>,
    ) -> SongScanStart {
        let ids: HashSet<_> = pending.download_ids.iter().copied().collect();
        if let Err(error) = spawn().context("failed to spawn song scan thread") {
            let notify = self.retry_at.is_none();
            // Even a terminal failure must not let the next request start on the next frame.
            self.retry_at = Some(now + SONG_SCAN_START_RETRY_DELAY);
            request.start_failures += 1;
            if request.start_failures >= SONG_SCAN_START_MAX_ATTEMPTS {
                let error = error.context(format!(
                    "failed to start song scan after {} attempts",
                    request.start_failures
                ));
                let message = format!("{error:#}");
                for id in &ids {
                    downloads.finish_scan(*id, &[], Some(&message));
                }
                registrations.retain(|(id, _)| !ids.contains(id));
                return SongScanStart::Failed { error };
            }
            self.queued.push_front(request);
            return SongScanStart::Deferred { error, notify };
        }
        // Keep registrations available for retry (and late arrivals) until a worker owns them.
        registrations.retain(|(id, _)| !ids.contains(id));
        self.retry_at = None;
        self.running = Some(request);
        self.pending = Some(pending);
        SongScanStart::Started
    }
}

impl WinitApp {
    pub(in crate::app) fn publish_song_scope(&self) -> Result<()> {
        self.boot.library_db.set_configured_song_roots(&crate::songs_cmd::configured_library_roots(
            &self.boot.app_config,
            &self.boot.app_paths,
        ))
    }

    fn song_scan_error(&mut self, error: &anyhow::Error) {
        let text = Localizer::new(self.boot.profile_config.ui.locale());
        self.show_left_overlay_toast(song_scan_error_message(error, text));
    }

    pub(in crate::app) fn reload_from_select_context(&mut self) {
        self.select.select_ir.refresh_local_rival();
        let selected = self.select.select_items.get(self.select.selected_index);
        if let Some(url) = table_source_url_from_context(&self.select.folder_stack, selected) {
            if is_rian_table_source(&url) {
                self.spawn_rian_table_fetch(true);
            } else {
                self.spawn_table_fetch(url);
            }
            return;
        }
        if let Some(path) = song_scan_path_from_context(&self.select.folder_stack, selected) {
            let roots = vec![PathEntry { path, enabled: true, recursive: true, disable_ir: false }];
            // Like beatoraja's folder update, unchanged charts are skipped.
            self.spawn_song_scan(roots, false, "select song reload".to_string());
            return;
        }
        tracing::debug!("select reload: no applicable target in current context");
    }

    pub(in crate::app) fn spawn_song_scan_request(&mut self, request: SongScanRequest) {
        self.spawn_song_scan(request.roots, request.force, request.label);
    }

    pub(in crate::app) fn spawn_song_scan(
        &mut self,
        roots: Vec<PathEntry>,
        force: bool,
        label: String,
    ) {
        self.spawn_song_scan_with_scope(roots, force, label, SongScanScope::Paths);
    }

    pub(in crate::app) fn spawn_song_scan_with_scope(
        &mut self,
        roots: Vec<PathEntry>,
        force: bool,
        label: String,
        scope: SongScanScope,
    ) {
        self.jobs.song_scan.queued.push_back(QueuedSongScan {
            roots,
            force,
            label,
            scope,
            start_failures: 0,
            approved: None,
        });
        self.start_queued_song_scan_if_idle();
    }

    pub(in crate::app) fn start_song_scan(&mut self, request: QueuedSongScan) {
        let QueuedSongScan { mut roots, force, label, scope, .. } = request.clone();
        let library_roots = match scope {
            SongScanScope::Paths | SongScanScope::Downloads => None,
            SongScanScope::Library => {
                if let Err(error) =
                    self.save_app_config_now().and_then(|()| self.publish_song_scope())
                {
                    self.song_scan_error(&error);
                    return;
                }
                roots = crate::songs_cmd::configured_library_roots(
                    &self.boot.app_config,
                    &self.boot.app_paths,
                );
                Some(roots.clone())
            }
            SongScanScope::Startup => {
                if !self.boot.app_config.scan.auto_rescan_on_startup {
                    return;
                }
                // Bootstrap added the bundled sample to the scan list only if it exists.
                roots = self.boot.app_config.songs.roots.clone();
                Some(crate::songs_cmd::configured_library_roots(
                    &self.boot.app_config,
                    &self.boot.app_paths,
                ))
            }
        };
        let library_db_path = self.boot.app_paths.library_db.clone();
        let scan_config = self.boot.app_config.scan.clone();
        // The startup rescan waits outside Select, so it never competes with Play.
        let pause = if scope == SongScanScope::Startup {
            crate::storage::scan::ScanPause::new()
        } else {
            crate::storage::scan::ScanPause::default()
        };
        pause.set_paused(!self.select_maintenance_allowed());
        self.jobs.song_scan.pause = pause.clone();
        let (tx, rx) = mpsc::channel();
        let worker_progress = Arc::new(Mutex::new(ScanProgress::default()));
        let downloads: Vec<_> = self
            .jobs
            .download_registrations
            .iter()
            .filter(|(_, result)| {
                roots.iter().any(|root| {
                    root.enabled && root.recursive && Path::new(&root.path) == result.scan_path
                })
            })
            .cloned()
            .collect();
        let download_ids = downloads.iter().map(|(id, _)| *id).collect();
        let download_dirs = downloads.iter().map(|(_, result)| result.scan_path.clone()).collect();
        // Publish roots only after the FIFO admits this scan, never while an
        // earlier scan owns the SQLite writer on its background thread.
        if !downloads.is_empty()
            && let Err(error) = self.publish_song_scope()
        {
            tracing::error!(%error, "failed to publish downloaded song roots");
        }
        let (check_tx, check_rx) = mpsc::channel::<mpsc::Sender<Result<()>>>();
        let pending = PendingSongScan {
            finished: rx,
            progress: Arc::downgrade(&worker_progress),
            library_roots: library_roots.clone().map(|roots| (roots, check_rx)),
            scope,
            download_ids,
            download_dirs,
        };
        let approved = request.approved.clone();
        let started = self.jobs.song_scan.start_worker(
            pending,
            request,
            &mut self.jobs.download_registrations,
            &mut self.jobs.chart_downloads,
            Instant::now(),
            || {
                thread::Builder::new().name("song-scan".to_string()).spawn(move || {
                    let result = (|| -> Result<SongScanResult> {
                        migrate_library_db(&library_db_path)?;
                        let mut library_db = LibraryDatabase::open(&library_db_path)?;
                        let mut report = scan_before_cleanup(
                            &mut library_db,
                            &roots,
                            &scan_config,
                            now_unix_seconds(),
                            force,
                            &pause,
                            |progress| {
                                *worker_progress.lock().unwrap() = progress;
                            },
                        )?;
                        // Never wait for Select while holding a SQLite transaction.
                        let cleanup_error = if let Some(configured) = library_roots {
                            let (reply, checked) = mpsc::channel();
                            check_tx.send(reply).map_err(|_| anyhow::anyhow!("scan cancelled"))?;
                            checked
                                .recv()?
                                .and_then(|()| {
                                    library_db.finish_song_scan(
                                        &mut report,
                                        Some(&configured),
                                        approved.as_deref(),
                                    )
                                })
                                .err()
                        } else {
                            library_db.finish_song_scan(&mut report, None, approved.as_deref())?;
                            library_db.register_partial_song_roots(&roots)?;
                            None
                        };
                        let downloaded = crate::song_download::verify_scan_downloads(
                            &library_db,
                            downloads,
                            &report.removals,
                        )?;
                        Ok(SongScanResult { report, downloaded, cleanup_error })
                    })();
                    drop(worker_progress);
                    let _ = tx.send(result);
                })
            },
        );
        match started {
            SongScanStart::Started => tracing::info!(%label, force, "started song scan"),
            SongScanStart::Deferred { error, notify: true } => {
                tracing::warn!(error = %format_error_chain(&error), "song scan startup deferred");
                let mut args = FluentArgs::new();
                args.set("seconds", SONG_SCAN_START_RETRY_DELAY.as_secs() as i64);
                args.set("error", format!("{error:#}"));
                self.show_left_overlay_toast(
                    Localizer::new(self.boot.profile_config.ui.locale())
                        .format("toast-library-scan-deferred", &args),
                );
            }
            SongScanStart::Deferred { notify: false, .. } => {}
            SongScanStart::Failed { error } => self.song_scan_error(&error),
        }
    }

    pub(in crate::app) fn review_song_removals(&mut self, action: crate::ui::RemovalAction) {
        self.jobs.song_scan.resolve_review(action);
        self.start_queued_song_scan_if_idle();
    }

    pub(in crate::app) fn check_scan_roots(&mut self, roots: &[PathEntry]) -> Result<()> {
        let current =
            crate::songs_cmd::configured_library_roots(&self.boot.app_config, &self.boot.app_paths);
        self.jobs.config_saver.flush();
        let saved = crate::config::load::load_app_config(&self.boot.app_paths.config_toml)?;
        let saved = crate::songs_cmd::configured_library_roots(&saved, &self.boot.app_paths);
        anyhow::ensure!(
            same_song_scan_roots(roots, &current) && same_song_scan_roots(roots, &saved),
            "song roots changed during scan; rescan again to remove obsolete registrations"
        );
        Ok(())
    }

    pub(in crate::app) fn poll_pending_song_scan(&mut self) {
        let Some(pending) = self.jobs.song_scan.pending.take() else {
            return;
        };
        if let Some((roots, check)) = &pending.library_roots
            && let Ok(reply) = check.try_recv()
        {
            let _ = reply.send(self.check_scan_roots(roots));
        }
        let mut keep_pending = true;
        match pending.finished.try_recv() {
            Ok(Ok(result)) => {
                let report = result.report;
                let cleanup_error = result.cleanup_error;
                let roots_reconciled = pending.library_roots.is_some()
                    && cleanup_error.is_none()
                    && report.removals.is_empty();
                tracing::info!(
                    removed_files = report.summary.removed_files,
                    "obsolete song registrations removed"
                );
                if report.discovery_issues.is_empty() {
                    tracing::info!(
                        imported = report.summary.imported,
                        skipped = report.summary.skipped,
                        failed = report.summary.failed,
                        discovery_skipped = report.summary.discovery_skipped,
                        roots_unreadable = report.summary.roots_unreadable,
                        everything_roots = report.summary.everything_discovery_roots,
                        native_roots = report.summary.native_discovery_roots,
                        everything_fallback_roots = report.summary.everything_fallback_roots,
                        total_ms = report.timing.total_ms,
                        discovery_ms = report.timing.discovery_ms,
                        fingerprint_ms = report.timing.fingerprint_ms,
                        skip_check_ms = report.timing.skip_check_ms,
                        parse_ms = report.timing.parse_ms,
                        write_ms = report.timing.write_ms,
                        analysis_worker_ms = report.timing.analysis_worker_ms,
                        encode_worker_ms = report.timing.encode_worker_ms,
                        commit_ms = report.timing.commit_ms,
                        batch_wait_ms = report.timing.batch_wait_ms,
                        reused = report.summary.reused,
                        archive_ms = report.timing.archive_ms,
                        folder_flags_ms = report.timing.folder_flags_ms,
                        prune_ms = report.timing.prune_ms,
                        "song scan complete"
                    );
                } else {
                    tracing::warn!(
                        imported = report.summary.imported,
                        skipped = report.summary.skipped,
                        failed = report.summary.failed,
                        discovery_skipped = report.summary.discovery_skipped,
                        roots_unreadable = report.summary.roots_unreadable,
                        everything_roots = report.summary.everything_discovery_roots,
                        native_roots = report.summary.native_discovery_roots,
                        everything_fallback_roots = report.summary.everything_fallback_roots,
                        total_ms = report.timing.total_ms,
                        discovery_ms = report.timing.discovery_ms,
                        fingerprint_ms = report.timing.fingerprint_ms,
                        skip_check_ms = report.timing.skip_check_ms,
                        parse_ms = report.timing.parse_ms,
                        write_ms = report.timing.write_ms,
                        analysis_worker_ms = report.timing.analysis_worker_ms,
                        encode_worker_ms = report.timing.encode_worker_ms,
                        commit_ms = report.timing.commit_ms,
                        batch_wait_ms = report.timing.batch_wait_ms,
                        reused = report.summary.reused,
                        archive_ms = report.timing.archive_ms,
                        folder_flags_ms = report.timing.folder_flags_ms,
                        prune_ms = report.timing.prune_ms,
                        "song scan complete with skipped paths"
                    );
                }
                if !roots_reconciled
                    || !startup_scan_left_library_unchanged(pending.scope, &report.summary)
                {
                    self.select.select_assets.invalidate_library();
                    self.invalidate_select_folder_summaries();
                    if pending.download_ids.is_empty() {
                        self.reload_select_items();
                    } else {
                        self.change_select_list(SelectListAction::RefreshDownloads);
                    }
                }
                let mut download_failed = false;
                for mut registration in result.downloaded {
                    registration.task_ids.extend(
                        crate::song_download::attach_download_registrations(
                            &mut self.jobs.download_registrations,
                            &registration.scan_path,
                        ),
                    );
                    for id in registration.task_ids {
                        self.jobs.chart_downloads.finish_scan(id, &registration.identities, None);
                        download_failed |= self.finish_download_selection(id);
                    }
                }
                let text = Localizer::new(self.boot.profile_config.ui.locale());
                if let Some(message) = song_scan_completion_toast(
                    &report,
                    pending.scope,
                    cleanup_error.as_ref(),
                    download_failed,
                    text,
                ) {
                    self.show_left_overlay_toast(message);
                }
                if !report.removals.is_empty()
                    && cleanup_error.is_none()
                    && let Some(mut request) = self.jobs.song_scan.running.take()
                {
                    request.approved = Some(Arc::new(report.removals));
                    request.start_failures = 0;
                    self.jobs.song_scan.review = Some(request);
                }
                keep_pending = false;
            }
            Ok(Err(error)) => {
                let mut ids = pending.download_ids.clone();
                for dir in &pending.download_dirs {
                    ids.extend(crate::song_download::attach_download_registrations(
                        &mut self.jobs.download_registrations,
                        dir,
                    ));
                }
                for id in &ids {
                    self.jobs.chart_downloads.finish_scan(*id, &[], Some(&format!("{error:#}")));
                }
                self.song_scan_error(&error);
                keep_pending = false;
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => {
                let mut ids = pending.download_ids.clone();
                for dir in &pending.download_dirs {
                    ids.extend(crate::song_download::attach_download_registrations(
                        &mut self.jobs.download_registrations,
                        dir,
                    ));
                }
                for id in &ids {
                    self.jobs.chart_downloads.finish_scan(
                        *id,
                        &[],
                        Some("scan worker disconnected"),
                    );
                }
                self.song_scan_error(&anyhow::anyhow!("song scan worker disconnected"));
                keep_pending = false;
            }
        }
        if keep_pending {
            self.jobs.song_scan.pending = Some(pending);
        } else {
            self.jobs.song_scan.running = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::song_download::{
        ChartDownloadIdentity, ChartDownloadManager, ChartDownloadRequest, ChartDownloadResult,
        ChartDownloadSource, DownloadState, MissingChartAction,
    };

    #[test]
    fn ir_only_edits_do_not_change_a_running_scan_scope() {
        let original =
            PathEntry { path: "Songs".into(), enabled: true, recursive: true, disable_ir: false };
        let mut edited = PathEntry { disable_ir: true, ..original.clone() };
        assert!(same_song_scan_roots(
            std::slice::from_ref(&original),
            std::slice::from_ref(&edited)
        ));
        edited.recursive = false;
        assert!(!same_song_scan_roots(&[original], &[edited]));
    }

    #[test]
    fn startup_review_requeues_manual_scans_and_preserves_the_approval_boundary() {
        use crate::ui::RemovalAction;
        let text = Localizer::new(crate::i18n::AppLocale::Ja);
        for (scope, expected) in [
            (SongScanScope::Startup, SongScanScope::Library),
            (SongScanScope::Library, SongScanScope::Library),
            (SongScanScope::Downloads, SongScanScope::Paths),
            (SongScanScope::Paths, SongScanScope::Paths),
        ] {
            for action in [RemovalAction::Keep, RemovalAction::Rescan, RemovalAction::Remove] {
                let mut scan = SongScanRuntime::default();
                let files = Arc::new(crate::storage::scan::RemovalCandidates::from([(
                    1,
                    "song.bms".into(),
                )]));
                scan.review = Some(QueuedSongScan {
                    scope,
                    approved: Some(files.clone()),
                    ..request("review", Path::new("songs"))
                });
                scan.resolve_review(action);
                assert!(scan.review.is_none());
                let next = scan.take_ready(Instant::now());
                if action == RemovalAction::Keep {
                    assert!(next.is_none());
                    continue;
                }
                let next = next.unwrap();
                assert_eq!(next.scope, expected);
                let approved = next.approved.unwrap();
                if action == RemovalAction::Rescan {
                    assert!(approved.is_empty());
                } else {
                    assert_eq!(approved, files);
                }
                assert_eq!(
                    song_scan_completion_toast(
                        &ScanReport::default(),
                        next.scope,
                        None,
                        false,
                        text
                    ),
                    Some(text.text("library-scan-unchanged"))
                );
            }
        }
    }

    #[test]
    fn song_scan_result_covers_changes_and_incomplete_scans() {
        let unchanged = "library-scan-unchanged";
        let complete = "library-scan-complete";
        let incomplete = "library-scan-incomplete";
        for (summary, expected) in [
            (ScanSummary::default(), unchanged),
            (ScanSummary { skipped: 1, warnings: 1, ..Default::default() }, unchanged),
            (ScanSummary { imported: 1, ..Default::default() }, complete),
            (ScanSummary { removed_files: 1, ..Default::default() }, complete),
            (ScanSummary { document_flags_updated: 1, ..Default::default() }, complete),
            (ScanSummary { failed: 1, ..Default::default() }, incomplete),
            (ScanSummary { discovery_skipped: 1, ..Default::default() }, incomplete),
            (ScanSummary { deferred: 1, ..Default::default() }, incomplete),
            (ScanSummary { imported: 1, failed: 1, ..Default::default() }, incomplete),
        ] {
            assert_eq!(song_scan_result_message(&summary), expected, "{summary:?}");
        }
    }

    #[test]
    fn song_scan_toast_names_the_password_protected_zip() {
        use crate::storage::scan::{ScanDiscoveryIssue, ScanDiscoveryOperation};

        let text = Localizer::new(crate::i18n::AppLocale::Ja);
        let issue = ScanDiscoveryIssue {
            root: "songs".into(),
            path: "songs/secret.zip".into(),
            operation: ScanDiscoveryOperation::ReadArchive,
            error_kind: std::io::ErrorKind::Other,
            raw_os_error: None,
            encrypted_zip: true,
            message: "password-protected ZIP archives are unsupported".into(),
        };
        let mut report = ScanReport {
            discovery_issues: vec![issue.clone()],
            summary: ScanSummary { discovery_skipped: 1, ..Default::default() },
            ..Default::default()
        };
        let toast = |report: &ScanReport| {
            song_scan_completion_toast(report, SongScanScope::Library, None, false, text).unwrap()
        };
        let warning = "暗号化された「secret.zip」の譜面を読み込めませんでした";
        assert_eq!(toast(&report), warning);
        let mut held = ScanReport::default();
        held.removals.insert(1, "song.bms".into());
        assert!(
            song_scan_completion_toast(&held, SongScanScope::Library, None, false, text).is_none()
        );
        held.discovery_issues.push(issue.clone());
        held.summary.everything_fallback_reason = Some("index unavailable".into());
        held.summary.everything_fallback_roots = 1;
        for scope in [SongScanScope::Startup, SongScanScope::Library, SongScanScope::Paths] {
            let message = song_scan_completion_toast(&held, scope, None, true, text).unwrap();
            assert!(message.contains(warning));
            assert!(message.contains("index unavailable"));
            assert!(message.contains(&text.text("toast-chart-download-failed")));
            assert!(!message.contains(&text.text("library-scan-unchanged")));
        }
        report.summary.discovery_skipped += 1;
        report
            .discovery_issues
            .push(ScanDiscoveryIssue { path: "songs/other.zip".into(), ..issue });
        assert_eq!(
            toast(&report),
            "暗号化された ZIP 2 件（「secret.zip」など）の譜面を読み込めませんでした"
        );
        report.discovery_issues[1].encrypted_zip = false;
        assert_eq!(toast(&report), format!("{warning}\n{}", text.text("library-scan-incomplete")));
    }

    #[test]
    fn song_scan_toast_keeps_everything_fallback_alongside_the_outcome() {
        let text = Localizer::new(crate::i18n::AppLocale::En);
        let reason = "index unavailable";
        let mut args = FluentArgs::new();
        args.set("count", 2_i64);
        args.set("reason", reason);
        let fallback = text.format("toast-everything-fallback", &args);
        let cleanup_error = anyhow::anyhow!("roots changed");

        for (mut summary, key) in [
            (ScanSummary::default(), "library-scan-unchanged"),
            (ScanSummary { imported: 1, ..Default::default() }, "library-scan-complete"),
            (ScanSummary { deferred: 1, ..Default::default() }, "library-scan-incomplete"),
        ] {
            for with_fallback in [false, true] {
                summary.everything_fallback_reason = with_fallback.then(|| reason.to_string());
                summary.everything_fallback_roots = if with_fallback { 2 } else { 0 };
                let report = ScanReport { summary: summary.clone(), ..Default::default() };
                let toast = |scope, cleanup_error, failed| {
                    song_scan_completion_toast(&report, scope, cleanup_error, failed, text)
                };
                let expected = |first: Option<String>| match (first, with_fallback) {
                    (Some(first), true) => Some(format!("{first}\n{fallback}")),
                    (None, true) => Some(fallback.clone()),
                    (first, false) => first,
                };
                for scope in [SongScanScope::Library, SongScanScope::Paths] {
                    assert_eq!(toast(scope, None, false), expected(Some(text.text(key))));
                }
                for scope in [SongScanScope::Startup, SongScanScope::Downloads] {
                    assert_eq!(toast(scope, None, false), expected(None));
                }
                assert_eq!(
                    toast(SongScanScope::Downloads, None, true),
                    expected(Some(text.text("toast-chart-download-failed")))
                );
                let mut args = FluentArgs::new();
                args.set("error", "roots changed");
                assert_eq!(
                    toast(SongScanScope::Library, Some(&cleanup_error), false),
                    expected(Some(text.format("toast-library-scan-failed", &args)))
                );
            }
        }
    }

    #[test]
    fn queued_manual_scan_reports_incomplete_result_when_download_joins() {
        let path = Path::new("downloads/song.zip");
        let mut downloads = ChartDownloadManager::default();
        let id = submit(&mut downloads, DownloadState::Scanning);
        let mut scan = SongScanRuntime::default();
        scan.queued.push_back(request("manual reload", path));
        assert!(scan.has_download_scan_for(path));
        let mut registrations = vec![registration(&downloads, id, path)];
        let now = Instant::now();
        let request = scan.take_ready(now).unwrap();
        let (tx, finished) = mpsc::channel();
        let pending = PendingSongScan { finished, scope: request.scope, ..pending(vec![id]) };
        let reason = "index unavailable";
        let summary = ScanSummary {
            deferred: 1,
            everything_fallback_roots: 1,
            everything_fallback_reason: Some(reason.into()),
            ..Default::default()
        };
        assert!(matches!(
            scan.start_worker(pending, request, &mut registrations, &mut downloads, now, || {
                thread::Builder::new().spawn(move || {
                    let report = ScanReport { summary, ..Default::default() };
                    tx.send(Ok(SongScanResult {
                        report,
                        cleanup_error: None,
                        downloaded: Vec::new(),
                    }))
                    .unwrap();
                })
            }),
            SongScanStart::Started
        ));
        assert!(registrations.is_empty());
        assert!(scan.queued.is_empty());
        let pending = scan.pending.take().unwrap();
        assert_eq!(pending.download_ids, [id]);
        let result = pending.finished.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
        let text = Localizer::new(crate::i18n::AppLocale::En);
        let mut args = FluentArgs::new();
        args.set("count", 1_i64);
        args.set("reason", reason);
        let expected = format!(
            "{}\n{}",
            text.text("library-scan-incomplete"),
            text.format("toast-everything-fallback", &args),
        );
        assert_eq!(
            song_scan_completion_toast(&result.report, pending.scope, None, false, text),
            Some(expected)
        );
    }

    fn submit(manager: &mut ChartDownloadManager, state: DownloadState) -> u64 {
        let request_id = manager.tasks().len() as u64;
        let (id, merged) = manager.submit(ChartDownloadRequest {
            request_id,
            identity: ChartDownloadIdentity { sha256: Some([request_id as u8; 32]), md5: None },
            title: format!("Chart {request_id}"),
            save_dir: PathBuf::new(),
            keep_archive: true,
            merge: Default::default(),
            action: MissingChartAction::Http {
                api_url: format!("https://download.test/{request_id}.zip"),
                md5: String::new(),
                sha256: String::new(),
            },
        });
        assert!(!merged);
        manager.task(id).unwrap().control.set_state(state);
        id
    }

    #[test]
    fn only_an_unchanged_startup_rescan_keeps_select_assets() {
        use crate::storage::scan::ScanSummary;
        let unchanged = ScanSummary { skipped: 3, ..Default::default() };
        assert!(startup_scan_left_library_unchanged(SongScanScope::Startup, &unchanged));
        for scope in [SongScanScope::Paths, SongScanScope::Library] {
            assert!(!startup_scan_left_library_unchanged(scope, &unchanged));
        }
        for changed in [
            ScanSummary { imported: 1, ..Default::default() },
            ScanSummary { failed: 1, ..Default::default() },
            ScanSummary { removed_files: 1, ..Default::default() },
            ScanSummary { document_flags_updated: 1, ..Default::default() },
        ] {
            assert!(!startup_scan_left_library_unchanged(SongScanScope::Startup, &changed));
        }
    }

    fn pending(download_ids: Vec<u64>) -> PendingSongScan {
        let (_, finished) = mpsc::channel();
        PendingSongScan {
            finished,
            progress: std::sync::Weak::new(),
            library_roots: None,
            scope: SongScanScope::Paths,
            download_ids,
            download_dirs: Vec::new(),
        }
    }

    fn fail_to_spawn() -> std::io::Result<thread::JoinHandle<()>> {
        Err(std::io::Error::new(std::io::ErrorKind::WouldBlock, "thread limit reached"))
    }

    fn request(label: &str, path: &Path) -> QueuedSongScan {
        QueuedSongScan {
            roots: vec![PathEntry {
                path: path.to_string_lossy().into_owned(),
                enabled: true,
                recursive: true,
                disable_ir: false,
            }],
            force: true,
            label: label.into(),
            scope: SongScanScope::Paths,
            start_failures: 0,
            approved: None,
        }
    }

    fn registration(
        manager: &ChartDownloadManager,
        id: u64,
        path: &Path,
    ) -> (u64, ChartDownloadResult) {
        (
            id,
            ChartDownloadResult {
                residual_path: None,
                archive_cache_key: None,
                archive_sha256: None,
                request_id: id,
                identity: manager.task(id).unwrap().requests[0].identity.clone(),
                source: ChartDownloadSource::Http,
                root_dir: path.parent().unwrap().into(),
                scan_path: path.into(),
            },
        )
    }

    fn assert_deferred(outcome: SongScanStart, should_notify: bool) {
        let SongScanStart::Deferred { error, notify } = outcome else {
            panic!("scan should be deferred");
        };
        assert_eq!(notify, should_notify);
        let message = format!("{error:#}");
        assert!(message.contains("failed to spawn song scan thread"));
        assert!(message.contains("thread limit reached"));
    }

    fn assert_start_failed(outcome: SongScanStart) -> String {
        let SongScanStart::Failed { error } = outcome else {
            panic!("scan should fail after five unsuccessful starts");
        };
        let message = format!("{error:#}");
        assert!(message.contains("after 5 attempts"));
        assert!(message.contains("failed to spawn song scan thread"));
        assert!(message.contains("thread limit reached"));
        message
    }

    fn start_successfully(
        scan: &mut SongScanRuntime,
        request: QueuedSongScan,
        ids: Vec<u64>,
        registrations: &mut Vec<(u64, ChartDownloadResult)>,
        downloads: &mut ChartDownloadManager,
        now: Instant,
    ) {
        let (tx, rx) = mpsc::channel();
        let pending = PendingSongScan { finished: rx, ..pending(ids) };
        assert!(matches!(
            scan.start_worker(pending, request, registrations, downloads, now, || {
                thread::Builder::new().spawn(move || {
                    tx.send(Ok(SongScanResult {
                        report: ScanReport::default(),
                        cleanup_error: None,
                        downloaded: vec![],
                    }))
                    .unwrap();
                })
            }),
            SongScanStart::Started
        ));
        scan.pending
            .as_ref()
            .unwrap()
            .finished
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap();
        assert!(scan.retry_at.is_none());
    }

    #[test]
    fn spawn_failure_preserves_downloads_until_scanning_can_resume() {
        let root = tempfile::tempdir().unwrap();
        let saved = root.path().join("saved.zip");
        let other_path = root.path().join("other.zip");
        std::fs::write(&saved, b"saved archive bytes").unwrap();
        let mut downloads = ChartDownloadManager::default();
        let mut ids = vec![
            submit(&mut downloads, DownloadState::Scanning),
            submit(&mut downloads, DownloadState::Scanning),
        ];
        let unrelated = submit(&mut downloads, DownloadState::Scanning);
        let mut registrations: Vec<_> =
            ids.iter().map(|id| registration(&downloads, *id, &saved)).collect();
        registrations.push(registration(&downloads, unrelated, &other_path));
        let mut scan = SongScanRuntime::default();
        scan.queued.push_back(request("first", &saved));
        scan.queued.push_back(request("second", &other_path));
        let now = Instant::now();
        let first = scan.take_ready(now).unwrap();

        assert_deferred(
            scan.start_worker(
                pending(ids.clone()),
                first,
                &mut registrations,
                &mut downloads,
                now,
                fail_to_spawn,
            ),
            true,
        );
        assert!(scan.pending.is_none());
        assert_eq!(registrations.len(), 3);
        assert!(scan.has_download_scan_for(&saved));
        assert!(scan.has_download_scan_for(&other_path));
        for id in ids.iter().chain([&unrelated]) {
            let task = downloads.task(*id).unwrap();
            assert_eq!(task.state(), DownloadState::Scanning);
            assert!(task.error.is_none());
            assert!(task.finished_at.is_none());
            assert!(!task.registration_missing);
        }

        // New requests join the same FIFO; another chart in the saved archive can join its scan.
        scan.queued.push_back(request("third", &root.path().join("third.zip")));
        let late = submit(&mut downloads, DownloadState::Scanning);
        ids.push(late);
        registrations.push(registration(&downloads, late, &saved));
        for millis in [0, 16, 100, 1_000, 4_999] {
            assert!(scan.take_ready(now + Duration::from_millis(millis)).is_none());
            assert_eq!(
                scan.queued.iter().map(|r| r.label.as_str()).collect::<Vec<_>>(),
                ["first", "second", "third"]
            );
            assert_eq!(registrations.len(), 4);
        }

        let ready_at = now + SONG_SCAN_START_RETRY_DELAY;
        let first = scan.take_ready(ready_at).unwrap();
        assert_eq!(first.label, "first");
        start_successfully(
            &mut scan,
            first,
            ids.clone(),
            &mut registrations,
            &mut downloads,
            ready_at,
        );
        assert_eq!(scan.pending.as_ref().unwrap().download_ids, ids);
        assert_eq!(registrations.iter().map(|(id, _)| *id).collect::<Vec<_>>(), [unrelated]);
        assert!(scan.take_ready(ready_at + Duration::from_secs(10)).is_none());
        for id in ids {
            let identity = downloads.task(id).unwrap().requests[0].identity.clone();
            downloads.finish_scan(id, &[identity], None);
            assert_eq!(downloads.task(id).unwrap().state(), DownloadState::Completed);
        }
        assert_eq!(downloads.task(unrelated).unwrap().state(), DownloadState::Scanning);
        assert_eq!(std::fs::read(&saved).unwrap(), b"saved archive bytes");
        // Applying a worker result releases the next queued scan, without another delay.
        scan.pending = None;
        assert_eq!(scan.take_ready(ready_at).unwrap().label, "second");
        assert_eq!(scan.take_ready(ready_at).unwrap().label, "third");
        assert!(scan.take_ready(ready_at).is_none());
    }

    #[test]
    fn spawn_failure_limit_fails_only_affected_downloads_including_late_arrivals() {
        let root = tempfile::tempdir().unwrap();
        let saved = root.path().join("saved.zip");
        std::fs::write(&saved, b"saved archive bytes").unwrap();
        let other_path = root.path().join("other.zip");
        let mut downloads = ChartDownloadManager::default();
        let mut ids = vec![
            submit(&mut downloads, DownloadState::Scanning),
            submit(&mut downloads, DownloadState::Scanning),
        ];
        let unrelated = submit(&mut downloads, DownloadState::Scanning);
        let mut registrations: Vec<_> =
            ids.iter().map(|id| registration(&downloads, *id, &saved)).collect();
        registrations.push(registration(&downloads, unrelated, &other_path));
        let mut scan = SongScanRuntime::default();
        scan.queued.push_back(request("first", &saved));
        scan.queued.push_back(request("next", &other_path));
        let now = Instant::now();

        for attempt in 0..5 {
            if attempt == 4 {
                // Joining an existing scan must not restart its attempt budget.
                let late = submit(&mut downloads, DownloadState::Scanning);
                ids.push(late);
                registrations.push(registration(&downloads, late, &saved));
            }
            let at = now + SONG_SCAN_START_RETRY_DELAY * attempt;
            let first = scan.take_ready(at).unwrap();
            assert_eq!(first.label, "first");
            let outcome = scan.start_worker(
                pending(ids.clone()),
                first,
                &mut registrations,
                &mut downloads,
                at,
                fail_to_spawn,
            );
            if attempt < 4 {
                assert_deferred(outcome, attempt == 0);
                assert_eq!(registrations.len(), ids.len() + 1);
                for id in &ids {
                    let task = downloads.task(*id).unwrap();
                    assert_eq!(task.state(), DownloadState::Scanning);
                    assert!(task.error.is_none());
                    assert!(task.finished_at.is_none());
                }
            } else {
                let message = assert_start_failed(outcome);
                for id in &ids {
                    let task = downloads.task(*id).unwrap();
                    assert_eq!(task.state(), DownloadState::Failed);
                    assert_eq!(task.error.as_deref(), Some(message.as_str()));
                    assert!(task.finished_at.is_some());
                    assert!(!task.registration_missing);
                }
            }
            assert!(
                scan.take_ready(at + SONG_SCAN_START_RETRY_DELAY - Duration::from_nanos(1))
                    .is_none()
            );
        }
        assert!(scan.pending.is_none());
        assert!(!scan.has_download_scan_for(&saved));
        assert!(scan.has_download_scan_for(&other_path));
        assert_eq!(registrations.iter().map(|(id, _)| *id).collect::<Vec<_>>(), [unrelated]);
        let task = downloads.task(unrelated).unwrap();
        assert_eq!(task.state(), DownloadState::Scanning);
        assert!(task.error.is_none());
        assert!(task.finished_at.is_none());
        assert_eq!(std::fs::read(&saved).unwrap(), b"saved archive bytes");

        // Recovery after a terminal failure releases the cooldown and lets the FIFO continue.
        let next_at = now + SONG_SCAN_START_RETRY_DELAY * 5;
        let next = scan.take_ready(next_at).unwrap();
        assert_eq!(next.label, "next");
        start_successfully(
            &mut scan,
            next,
            vec![unrelated],
            &mut registrations,
            &mut downloads,
            next_at,
        );
        assert!(registrations.is_empty());
    }

    #[test]
    fn spawn_failure_limit_releases_library_scan_but_keeps_cooldown() {
        let mut scan = SongScanRuntime::default();
        let mut registrations = Vec::new();
        let mut downloads = ChartDownloadManager::default();
        scan.queued.push_back(QueuedSongScan {
            scope: SongScanScope::Library,
            ..request("library", Path::new("library"))
        });
        scan.queued.push_back(request("next", Path::new("next")));
        let now = Instant::now();
        for attempt in 0..5 {
            let at = now + SONG_SCAN_START_RETRY_DELAY * attempt;
            let request = scan.take_ready(at).unwrap();
            assert_eq!(request.label, "library");
            let outcome = scan.start_worker(
                pending(vec![]),
                request,
                &mut registrations,
                &mut downloads,
                at,
                fail_to_spawn,
            );
            if attempt < 4 {
                assert_deferred(outcome, attempt == 0);
            } else {
                assert_start_failed(outcome);
            }
        }
        assert_eq!(
            scan.queued.iter().map(|request| request.label.as_str()).collect::<Vec<_>>(),
            ["next"],
            "a scan must stop blocking the queue after five failed starts"
        );
        assert!(scan.pending.is_none());
        let next_at = now + SONG_SCAN_START_RETRY_DELAY * 5;
        assert!(scan.take_ready(next_at - Duration::from_nanos(1)).is_none());
        // A new request has its own five attempts, even during a continuous outage.
        for attempt in 0..5 {
            let at = next_at + SONG_SCAN_START_RETRY_DELAY * attempt;
            let request = scan.take_ready(at).unwrap();
            assert_eq!(request.label, "next");
            let outcome = scan.start_worker(
                pending(vec![]),
                request,
                &mut registrations,
                &mut downloads,
                at,
                fail_to_spawn,
            );
            if attempt < 4 {
                assert_deferred(outcome, false);
            } else {
                assert_start_failed(outcome);
            }
        }
        assert!(scan.queued.is_empty());
    }

    #[test]
    fn repeated_spawn_failures_hold_library_scan_and_notify_once_until_recovery() {
        let mut scan = SongScanRuntime::default();
        let mut registrations = Vec::new();
        let mut downloads = ChartDownloadManager::default();
        scan.queued.push_back(QueuedSongScan {
            scope: SongScanScope::Library,
            ..request("library", Path::new("library"))
        });
        scan.queued.push_back(request("next", Path::new("next")));
        let now = Instant::now();
        for attempt in 0..4 {
            let at = now + SONG_SCAN_START_RETRY_DELAY * attempt;
            let request = scan.take_ready(at).unwrap();
            assert_eq!(request.label, "library");
            assert_eq!(request.scope, SongScanScope::Library);
            assert!(request.force);
            assert_eq!(request.roots[0].path, "library");
            let pending = PendingSongScan {
                library_roots: Some((Vec::new(), mpsc::channel().1)),
                ..pending(vec![])
            };
            assert_deferred(
                scan.start_worker(
                    pending,
                    request,
                    &mut registrations,
                    &mut downloads,
                    at,
                    fail_to_spawn,
                ),
                attempt == 0,
            );
            assert!(scan.pending.is_none());
            assert!(
                scan.take_ready(at + SONG_SCAN_START_RETRY_DELAY - Duration::from_nanos(1))
                    .is_none()
            );
            assert_eq!(scan.queued.len(), 2);
            assert!(registrations.is_empty());
        }
        let recovered_at = now + SONG_SCAN_START_RETRY_DELAY * 4;
        let request = scan.take_ready(recovered_at).unwrap();
        start_successfully(
            &mut scan,
            request,
            vec![],
            &mut registrations,
            &mut downloads,
            recovered_at,
        );
        scan.pending = None;
        let next = scan.take_ready(recovered_at).unwrap();
        assert_eq!(next.label, "next");
        // A new failure after recovery starts a new notification period.
        assert_deferred(
            scan.start_worker(
                pending(vec![]),
                next,
                &mut registrations,
                &mut downloads,
                recovered_at,
                fail_to_spawn,
            ),
            true,
        );
    }
}
