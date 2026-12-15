use std::path::PathBuf;
use std::time::{Duration, Instant};

use super::*;
use crate::i18n::{AppLocale, Localizer};
use crate::ln_policy::LnScorePolicy;
use crate::storage::network_db::NewIrScoreJob;

struct Fixture {
    dir: PathBuf,
    env: IrManualEnv,
}

impl Fixture {
    fn new(name: &str) -> Self {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap();
        let dir = std::env::temp_dir().join(format!(
            "bmz-ir-manual-job-{name}-{}-{}",
            std::process::id(),
            stamp.as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let env = IrManualEnv {
            library_db: dir.join("library.db"),
            score_db: dir.join("score.db"),
            network_db: dir.join("network.db"),
            profile_root: dir.clone(),
            logs_dir: dir.clone(),
            ir_config: IrConfig::default(),
        };
        crate::storage::migration::migrate_library_db(&env.library_db).unwrap();
        crate::storage::migration::migrate_score_db(&env.score_db).unwrap();
        crate::storage::migration::migrate_network_db(&env.network_db).unwrap();
        Self { dir, env }
    }

    /// 未設定providerのfailed job。再送しても通信せずローカルで失敗する。
    fn add_failed_jobs(&self, count: i64) {
        let mut db = NetworkDatabase::open(&self.env.network_db).unwrap();
        for id in 1..=count {
            let job = db
                .enqueue_ir_score_job(&NewIrScoreJob {
                    provider: "unconfigured".into(),
                    account_id: "account".into(),
                    kind: IrJobKind::Score,
                    local_score_id: id,
                    chart_sha256: [id as u8; 32],
                    ln_policy: LnScorePolicy::ForceLn,
                    payload_json: "{}".into(),
                    now: 1,
                })
                .unwrap();
            db.mark_ir_score_job_failed(job, now_unix_seconds(), "boom", None).unwrap();
        }
    }

    fn resend_all() -> IrManualOp {
        IrManualOp::ResendFailed {
            provider_key: "unconfigured".into(),
            account_id: "account".into(),
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn run_all() -> IrManualQueued {
    IrManualQueued { generation: 0, request: IrManualRequest::Run(Fixture::resend_all()) }
}

fn wait_until(what: &str, mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !condition() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn downloaded_imports_refresh_select_for_completed_cancelled_and_error_notices() {
    for status in [
        IrManualOutcomeStatus::Completed,
        IrManualOutcomeStatus::DownloadFailed { failed: 2 },
        IrManualOutcomeStatus::Cancelled,
        IrManualOutcomeStatus::Error("later page failed".into()),
    ] {
        let handle = IrManualHandle::new();
        {
            let mut state = handle.lock();
            state.running = Some((
                1,
                IrManualRunning {
                    op: IrManualOp::DownloadScores,
                    progress: IrManualProgressView::default(),
                },
            ));
        }
        apply_progress(
            &handle,
            1,
            IrManualProgress::DownloadPage(crate::ir::download::IrScoreDownloadReport {
                pages: 1,
                scanned: 3,
                imported: 2,
                linked_existing: 1,
                ..Default::default()
            }),
        );
        let progress = handle.snapshot().running.unwrap().progress;
        RunGuard { handle: handle.clone(), generation: 1 }.finish(IrManualOutcome {
            op: IrManualOp::DownloadScores,
            status,
            progress,
            messages: Vec::new(),
        });

        let notice = handle.take_notice().unwrap();
        assert!(notice.imported_scores_need_refresh());
        assert!(handle.take_notice().is_none(), "a notice must be consumed only once");
    }

    let handle = IrManualHandle::new();
    {
        let mut state = handle.lock();
        state.running = Some((
            1,
            IrManualRunning {
                op: IrManualOp::DownloadScores,
                progress: IrManualProgressView::default(),
            },
        ));
    }
    apply_progress(
        &handle,
        1,
        IrManualProgress::DownloadPage(crate::ir::download::IrScoreDownloadReport {
            pages: 1,
            scanned: 2,
            linked_existing: 2,
            ..Default::default()
        }),
    );
    let progress = handle.snapshot().running.unwrap().progress;
    RunGuard { handle: handle.clone(), generation: 1 }.finish(IrManualOutcome {
        op: IrManualOp::DownloadScores,
        status: IrManualOutcomeStatus::Completed,
        progress,
        messages: Vec::new(),
    });
    assert!(!handle.take_notice().unwrap().imported_scores_need_refresh());

    let handle = IrManualHandle::new();
    {
        let mut state = handle.lock();
        state.running = Some((
            1,
            IrManualRunning {
                op: IrManualOp::DownloadScores,
                progress: IrManualProgressView::default(),
            },
        ));
    }
    apply_progress(
        &handle,
        1,
        IrManualProgress::DownloadPage(crate::ir::download::IrScoreDownloadReport {
            imported: 2,
            ..Default::default()
        }),
    );
    let stale_outcome = IrManualOutcome {
        op: IrManualOp::DownloadScores,
        status: IrManualOutcomeStatus::Completed,
        progress: handle.snapshot().running.unwrap().progress,
        messages: Vec::new(),
    };
    handle.reset_for_profile();
    RunGuard { handle: handle.clone(), generation: 1 }.finish(stale_outcome);
    assert!(handle.take_notice().is_none(), "a superseded profile must discard its notice");
}

#[test]
fn download_row_failures_have_a_distinct_status_and_localized_counts() {
    assert_eq!(
        download_status(&IrScoreDownloadReport::default()),
        IrManualOutcomeStatus::Completed
    );
    let report =
        IrScoreDownloadReport { imported: 4, linked_existing: 3, failed: 2, ..Default::default() };
    assert_eq!(download_status(&report), IrManualOutcomeStatus::DownloadFailed { failed: 2 });
    let cancelled = IrScoreDownloadReport { cancelled: true, ..report.clone() };
    assert_eq!(download_status(&cancelled), IrManualOutcomeStatus::Cancelled);

    for status in [
        IrManualOutcomeStatus::DownloadFailed { failed: report.failed },
        IrManualOutcomeStatus::Cancelled,
        IrManualOutcomeStatus::Error("page request failed".into()),
    ] {
        let outcome = IrManualOutcome {
            op: IrManualOp::DownloadScores,
            status,
            progress: IrManualProgressView {
                download_imported: report.imported,
                download_linked: report.linked_existing,
                download_failed: report.failed,
                ..Default::default()
            },
            messages: Vec::new(),
        };
        for locale in AppLocale::SUPPORTED {
            let message = outcome_message(Localizer::new(locale), &outcome);
            assert!(
                !message.starts_with("toast-ir-download-"),
                "{} catalog did not resolve {message}",
                locale.code()
            );
            assert!(message.contains('4') && message.contains('3') && message.contains('2'));
        }
    }
}

#[test]
fn run_pauses_the_resident_worker_and_publishes_the_outcome() {
    let fixture = Fixture::new("run");
    fixture.add_failed_jobs(3);
    let handle = IrManualHandle::new();
    let pause = handle.pause_receiver();
    assert!(!*pause.borrow());

    handle.dispatch(fixture.env.clone(), run_all());
    assert!(handle.is_busy());
    assert!(*pause.borrow(), "worker must be paused while the manual operation runs");
    // 実行中の2つ目の書き込みは受け付けない。
    handle.request(IrManualRequest::Run(IrManualOp::DownloadScores));
    assert!(handle.drain_requests().is_empty());

    wait_until("the operation to finish", || !handle.is_busy());
    assert!(!*pause.borrow(), "worker must resume after the operation");
    let outcome = handle.snapshot().last_outcome.unwrap();
    assert_eq!(outcome.status, IrManualOutcomeStatus::Completed);
    assert_eq!(outcome.progress.failed, 3);
    assert!(handle.take_notice().is_some());
    assert!(handle.take_notice().is_none());
}

#[test]
fn upload_estimate_reads_current_privacy_without_releasing_an_existing_hold() {
    let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
    let mut boot = data.boot();
    let folder = data.paths.data_dir.join("Private");
    std::fs::create_dir(&folder).unwrap();
    let chart = folder.join("song.bms");
    let chart_bytes = b"#TITLE Private\n#BPM 120\n#00011:01\n";
    std::fs::write(&chart, chart_bytes).unwrap();
    crate::storage::import::import_chart_file(&mut boot.library_db, &chart, None, None, 1).unwrap();
    let mut provider = crate::config::profile_config::IrProviderConfig::bmz_ir();
    provider.provider_key = "estimate-test".into();
    provider.enabled = true;
    provider.account_id = "account".into();
    provider.base_url = "http://127.0.0.1:9".into();
    let env = IrManualEnv {
        library_db: data.paths.library_db.clone(),
        score_db: boot.profile_paths.score_db.clone(),
        network_db: boot.profile_paths.network_db.clone(),
        profile_root: boot.profile_paths.root_dir.clone(),
        logs_dir: data.paths.logs_dir.clone(),
        ir_config: IrConfig {
            primary_provider: provider.provider_key.clone(),
            providers: vec![provider],
            ..Default::default()
        },
    };
    let job = boot
        .network_db
        .enqueue_ir_score_job(&NewIrScoreJob {
            provider: "estimate-test".into(),
            account_id: "account".into(),
            kind: IrJobKind::Score,
            local_score_id: 1,
            chart_sha256: bmz_chart::hash::compute_chart_identity(chart_bytes).file_sha256,
            ln_policy: LnScorePolicy::ForceLn,
            payload_json: "{}".into(),
            now: 1,
        })
        .unwrap();
    boot.app_config.songs.roots.push(crate::config::app_config::PathEntry {
        path: folder.to_string_lossy().into_owned(),
        enabled: true,
        recursive: true,
        disable_ir: true,
    });
    crate::config::save::save_app_config(&data.paths.config_toml, &boot.app_config).unwrap();
    assert_eq!(estimate_upload(&env).unwrap().total_jobs(), 0);
    assert!(!boot.network_db.ir_folder_holds_job(job).unwrap());

    boot.network_db.mark_ir_score_job_failed(job, 2, "test failure", None).unwrap();
    let handle = IrManualHandle::new();
    for op in [
        IrManualOp::ResendJob {
            provider_key: "estimate-test".into(),
            account_id: "account".into(),
            kind: IrJobKind::Score,
            local_score_id: 1,
        },
        IrManualOp::ResendFailed {
            provider_key: "estimate-test".into(),
            account_id: "account".into(),
        },
    ] {
        handle.dispatch(
            env.clone(),
            IrManualQueued { generation: 0, request: IrManualRequest::Run(op) },
        );
        wait_until("the protected resend to finish", || !handle.is_busy());
        let outcome = handle.snapshot().last_outcome.unwrap();
        assert_eq!(outcome.status, IrManualOutcomeStatus::FolderIrDisabled);
        for locale in AppLocale::SUPPORTED {
            let text = Localizer::new(locale);
            assert_eq!(outcome_message(text, &outcome), text.text("toast-ir-folder-disabled"));
        }
        assert!(boot.network_db.ir_folder_holds_job(job).unwrap());
    }

    boot.app_config.songs.roots.clear();
    crate::config::save::save_app_config(&data.paths.config_toml, &boot.app_config).unwrap();
    assert_eq!(estimate_upload(&env).unwrap().already_queued, 1);
    assert!(boot.network_db.ir_folder_holds_job(job).unwrap());
}

#[test]
fn cancel_stops_after_the_job_in_flight() {
    let fixture = Fixture::new("cancel");
    fixture.add_failed_jobs(20);
    let handle = IrManualHandle::new();
    handle.dispatch(fixture.env.clone(), run_all());
    wait_until("the first job", || {
        handle.snapshot().running.is_some_and(|running| running.progress.failed >= 1)
    });
    handle.cancel();
    assert!(handle.snapshot().running.is_none_or(|running| running.progress.cancel_requested));
    wait_until("the operation to stop", || !handle.is_busy());

    let outcome = handle.snapshot().last_outcome.unwrap();
    assert_eq!(outcome.status, IrManualOutcomeStatus::Cancelled);
    assert!(outcome.progress.failed >= 1 && outcome.progress.failed < 20);
    assert!(!*handle.pause_receiver().borrow());
}

#[test]
fn results_of_a_superseded_generation_are_discarded() {
    let fixture = Fixture::new("generation");
    fixture.add_failed_jobs(20);
    let handle = IrManualHandle::new();
    handle.dispatch(fixture.env.clone(), run_all());
    wait_until("the first job", || {
        handle.snapshot().running.is_some_and(|running| running.progress.failed >= 1)
    });
    // profile切替相当。旧世代の進捗・結果・通知は反映されない。
    handle.reset_for_profile();
    let snapshot = handle.snapshot();
    assert!(snapshot.running.is_none() && snapshot.last_outcome.is_none());

    // 旧スレッドが終わるまで待ってから、何も反映されていないことを確認する。
    handle.shutdown(Duration::from_secs(10));
    let snapshot = handle.snapshot();
    assert!(snapshot.running.is_none());
    assert!(snapshot.last_outcome.is_none());
    assert!(handle.take_notice().is_none());
    assert!(!*handle.pause_receiver().borrow());
}

#[test]
fn queue_loads_are_ordered_and_stale_loads_are_dropped() {
    let fixture = Fixture::new("queue");
    fixture.add_failed_jobs(2);
    let handle = IrManualHandle::new();
    let query = IrQueueQuery {
        provider_key: "unconfigured".into(),
        account_id: "account".into(),
        status: IrQueueStatusFilter::Failed,
        page: 0,
    };
    // 1回目の要求は、2回目の要求で世代が進むため反映されない。
    handle.request(IrManualRequest::LoadQueue(query.clone()));
    handle.request(IrManualRequest::LoadQueue(IrQueueQuery { page: 1, ..query.clone() }));
    for request in handle.drain_requests() {
        handle.dispatch(fixture.env.clone(), request);
    }
    wait_until("the queue view", || matches!(handle.snapshot().queue, IrQueueState::Ready(_)));
    std::thread::sleep(Duration::from_millis(100));
    let IrQueueState::Ready(view) = handle.snapshot().queue else { unreachable!() };
    assert_eq!(view.query.page, 1, "only the latest request may be applied");
    assert_eq!(view.counts.failed, 2);
    assert_eq!(view.total, 2);
    assert!(view.rows.is_empty(), "page 1 is past the end");

    handle.request(IrManualRequest::LoadQueue(query));
    for request in handle.drain_requests() {
        handle.dispatch(fixture.env.clone(), request);
    }
    wait_until(
        "page 0",
        || matches!(&handle.snapshot().queue, IrQueueState::Ready(view) if view.query.page == 0),
    );
    let IrQueueState::Ready(view) = handle.snapshot().queue else { unreachable!() };
    assert_eq!(view.rows.len(), 2);
    assert!(view.rows[0].title.is_none());
}

#[test]
fn finishing_an_operation_refreshes_the_open_queue_view() {
    let fixture = Fixture::new("refresh");
    fixture.add_failed_jobs(1);
    let handle = IrManualHandle::new();
    handle.request(IrManualRequest::LoadQueue(IrQueueQuery {
        provider_key: "unconfigured".into(),
        account_id: "account".into(),
        status: IrQueueStatusFilter::Failed,
        page: 0,
    }));
    let _ = handle.drain_requests();
    handle.dispatch(fixture.env.clone(), run_all());
    wait_until("the operation to finish", || !handle.is_busy());
    assert!(
        handle
            .drain_requests()
            .iter()
            .any(|request| matches!(request.request, IrManualRequest::LoadQueue(_)))
    );
}
