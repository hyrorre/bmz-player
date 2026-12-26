use super::*;
use crate::bootstrap::profile_tests::ProfileTestDir;
use crate::ir::manual::{IrSyncContext, resend_failed_jobs, resend_job};
use crate::ir::test_http::{MockReply, mock_posts as mock_rian};
use crate::ln_policy::LnScorePolicy;
use crate::storage::network_db::{IR_JOB_NO_AUTO_RETRY_AT, RIAN_UNKNOWN_OUTCOME_MARKER};
use serde_json::{Value, json};
use std::time::{Duration, SystemTime};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

const TOKEN: &str = "mock-rian-api-token";
const ACCEPTED: &str = "200 OK";

fn setup_provider(profile_root: &Path, base_url: String) -> (IrConfig, String) {
    setup_provider_with_key(profile_root, base_url, "rian-test")
}

fn setup_provider_with_key(profile_root: &Path, base_url: String, key: &str) -> (IrConfig, String) {
    let mut provider = IrProviderConfig::rian_ir();
    provider.provider_key = key.into();
    provider.enabled = true;
    provider.account_id = "account".into();
    provider.base_url = base_url;
    let provider_key =
        crate::ir::provider_key::configured_provider_key(&provider).unwrap().to_string();
    save_credentials(
        profile_root,
        &IrStoredCredentials {
            provider: provider_key.clone(),
            origin: credential_origin(&provider.base_url).unwrap(),
            account_id: provider.account_id.clone(),
            display_name: String::new(),
            access_token: TOKEN.into(),
            refresh_token: String::new(),
            expires_at: None,
        },
    )
    .unwrap();
    let config = IrConfig {
        primary_provider: provider_key.clone(),
        providers: vec![provider],
        ..Default::default()
    };
    (config, provider_key)
}

fn enqueue_job(
    db: &mut NetworkDatabase,
    provider_key: &str,
    kind: IrJobKind,
    local_score_id: i64,
) -> i64 {
    let sha = "2a".repeat(32);
    let payload_json = match kind {
        IrJobKind::Score => {
            let mut payload: Value = serde_json::from_str(&tests::sample_score_submission_json(
                &sha,
                &format!("rian-retry-{local_score_id}"),
            ))
            .unwrap();
            payload["rule"]["rule_mode"] = json!("Beatoraja");
            payload.to_string()
        }
        IrJobKind::Course => json!({
            "course": { "title": "Test course", "charts": [sha] },
            "rule": { "rule_mode": "Beatoraja", "gauge": "Class", "ln_policy": "AutoLn",
                "effective_ln_mode": 1 },
            "result": { "clear": "Normal", "played_at": 100, "ex_score": 2,
                "max_combo": 1, "bp": 0, "total_notes": 1 }
        })
        .to_string(),
        IrJobKind::Replay | IrJobKind::Attestation => {
            json!({"remote_score_id": "remote"}).to_string()
        }
    };
    db.enqueue_ir_score_job(&NewIrScoreJob {
        provider: provider_key.to_string(),
        account_id: "account".into(),
        kind,
        local_score_id,
        chart_sha256: [42; 32],
        ln_policy: LnScorePolicy::AutoLn,
        payload_json,
        now: 100,
    })
    .unwrap()
}

fn enqueue(
    db: &mut NetworkDatabase,
    profile_root: &Path,
    kind: IrJobKind,
    base_url: String,
) -> IrConfig {
    let (config, provider_key) = setup_provider(profile_root, base_url);
    enqueue_job(db, &provider_key, kind, 42);
    config
}

async fn sync(
    db: &mut NetworkDatabase,
    data: &ProfileTestDir,
    root: &Path,
    score_db_path: &Path,
    config: &IrConfig,
    now: i64,
) -> IrSyncReport {
    sync_with_backoff_policy(db, data, root, score_db_path, config, now, false).await
}

async fn sync_with_backoff_policy(
    db: &mut NetworkDatabase,
    data: &ProfileTestDir,
    root: &Path,
    score_db_path: &Path,
    config: &IrConfig,
    now: i64,
    ignore_retry_backoff: bool,
) -> IrSyncReport {
    sync_pending_ir_jobs(
        db,
        score_db_path,
        root,
        &data.paths.logs_dir,
        config,
        now,
        1,
        ignore_retry_backoff,
        IrSyncThrottle::none(),
    )
    .await
    .unwrap()
}

fn assert_submission_log_redacts_token(data: &ProfileTestDir) {
    let log_path = data.paths.logs_dir.join("ir-submissions.jsonl");
    if let Ok(contents) = std::fs::read_to_string(log_path) {
        assert!(!contents.contains(TOKEN), "submission log leaked token: {contents}");
    }
}

#[tokio::test]
async fn custom_rian_ir_rankings_use_rian_routes_without_bearer_credentials() {
    use crate::ir::ranking::{
        ChartRankingQuery, CourseRankingTarget, fetch_course_ranking, fetch_ranking,
    };
    use bmz_gameplay::rule::RuleMode;

    let data = ProfileTestDir::new();
    let boot = data.boot();
    let root = &boot.profile_paths.root_dir;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    let (_, provider) =
        setup_provider_with_key(root, base_url.clone(), &format!("rian-ir-{}", "ab".repeat(16)));
    let serve = async {
        for (route, hash) in [
            ("get_score.php?sha256=", "ab".repeat(32)),
            ("get_course_score.php?course_sha256=", "cd".repeat(32)),
        ] {
            let (stream, _) = listener.accept().await.unwrap();
            let mut reader = BufReader::new(stream);
            let mut request = String::new();
            reader.read_line(&mut request).await.unwrap();
            assert!(request.starts_with(&format!("GET /api/score/{route}{hash}&")), "{request}");
            while !request.ends_with("\r\n\r\n") {
                assert!(reader.read_line(&mut request).await.unwrap() > 0);
            }
            assert!(!request.to_ascii_lowercase().contains("authorization:"));
            assert!(!request.contains(TOKEN));
            reader
                .get_mut()
                .write_all(
                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await
                .unwrap();
        }
    };
    let query = ChartRankingQuery {
        bms_ir_session: None,
        profile_root: root.clone(),
        local_score_id: None,
        provider,
        base_url,
        chart_sha256_hex: "ab".repeat(32),
        chart_md5_hex: None,
        total_notes: None,
        ln_policy: LnScorePolicy::AutoLn,
        double_option: Default::default(),
        rule_mode: RuleMode::Beatoraja,
    };
    let target = CourseRankingTarget {
        library_course_id: None,
        local_course_score_id: None,
        course_hash: "01".repeat(32),
        rian_course_hash_v1: "cd".repeat(32),
        bms_ir_course_key: None,
        double_option: Default::default(),
        gauge: "Normal".into(),
        ln_policy: "AutoLn".into(),
        rule_mode: query.rule_mode,
    };
    let fetch = async {
        fetch_ranking(&query, IrRankingScope::Global).await.unwrap();
        fetch_course_ranking(root, &query.provider, &query.base_url, None, &target).await.unwrap();
    };
    tokio::time::timeout(Duration::from_secs(10), async { tokio::join!(serve, fetch) })
        .await
        .unwrap();
}

#[tokio::test]
async fn custom_rian_ir_skips_replays_and_stops_queued_bmz_only_jobs() {
    let data = ProfileTestDir::new();
    let mut boot = data.boot();
    let root = &boot.profile_paths.root_dir;
    let db = &mut boot.network_db;
    let (_socket, base_url) = refused_endpoint();
    let (config, key) =
        setup_provider_with_key(root, base_url, &format!("rian-ir-{}", "ab".repeat(16)));
    for kind in [IrJobKind::Replay, IrJobKind::Attestation] {
        enqueue_job(db, &key, kind, 42);
        let report = sync(db, &data, root, &boot.profile_paths.score_db, &config, 100).await;
        assert_eq!((report.failed, report.submitted), (1, 0), "{:?}", report.messages);
        let job = db.ir_score_jobs_for_local_score(kind, 42).unwrap().remove(0);
        assert_eq!(job.next_attempt_at, IR_JOB_NO_AUTO_RETRY_AT, "{}", job.last_error);
        assert!(job.last_error.contains("rianIR"), "{}", job.last_error);
    }
    enqueue_job(db, &key, IrJobKind::Score, 43);
    let mut score = db.ir_score_jobs_for_local_score(IrJobKind::Score, 43).unwrap().remove(0);
    score.payload_json = "not parsed for a submit-only provider".into();
    assert!(replay_job_for_score(&score, "remote", 101).unwrap().is_none());
}

#[tokio::test]
async fn rian_single_and_course_retry_only_after_the_queued_deadline() {
    for (kind, endpoint, status, headers, min_delay, max_delay) in [
        (
            IrJobKind::Score,
            "/api/score/score.php",
            "429 Too Many Requests",
            "Retry-After: 120\r\n",
            121,
            122,
        ),
        (
            IrJobKind::Course,
            "/api/score/course_score.php",
            "503 Service Unavailable",
            "Retry-After: 120\r\n",
            121,
            122,
        ),
        (
            IrJobKind::Course,
            "/api/score/course_score.php",
            "503 Service Unavailable",
            "Retry-After: 5\r\n",
            60,
            60,
        ),
        (IrJobKind::Course, "/api/score/course_score.php", "503 Service Unavailable", "", 60, 60),
    ] {
        let (base_url, server) = mock_rian(vec![
            MockReply::send(status, headers, TOKEN),
            MockReply::send(ACCEPTED, "", r#"{"status":"success"}"#),
        ])
        .await;
        let data = ProfileTestDir::new();
        let mut boot = data.boot();
        let root = &boot.profile_paths.root_dir;
        let score_db = &boot.profile_paths.score_db;
        let config = enqueue(&mut boot.network_db, root, kind, base_url);
        let db = &mut boot.network_db;
        let first = sync(db, &data, root, score_db, &config, 100).await;
        assert_eq!(first.failed, 1, "{:?}", first.messages);
        if kind == IrJobKind::Score {
            assert_eq!(
                first.failures[0].class,
                IrSyncFailureClass::RateLimited { retry_after_seconds: Some(120) }
            );
        }
        let job = db.ir_score_jobs_for_local_score(kind, 42).unwrap().remove(0);
        assert_eq!(job.attempt_count, 1);
        assert_eq!(job.updated_at, 100);
        let actual_delay = job.next_attempt_at - job.updated_at;
        assert!(
            (min_delay..=max_delay).contains(&actual_delay),
            "expected delay in {min_delay}..={max_delay}, got {actual_delay}: {:?}",
            first.messages
        );
        assert!(job.last_error.contains("(response body omitted)"), "{}", job.last_error);
        assert!(!job.last_error.contains("0 bytes"), "{}", job.last_error);
        assert!(!job.last_error.contains(TOKEN));
        assert_submission_log_redacts_token(&data);
        assert_eq!(
            sync(db, &data, root, score_db, &config, job.next_attempt_at - 1).await.processed,
            0
        );
        assert_eq!(
            sync(db, &data, root, score_db, &config, job.next_attempt_at).await.submitted,
            1
        );
        let sent = server.await.unwrap();
        assert_eq!(sent.len(), 2);
        assert!(sent[0].0.starts_with(&format!("POST {endpoint}")), "{}", sent[0].0);
        assert_eq!(sent[0], sent[1]);
    }
}

#[tokio::test]
async fn rian_retry_after_counts_from_response_arrival_and_respects_growing_backoff() {
    let (base_url, server) = mock_rian(vec![
        MockReply::delayed(
            Duration::from_millis(1_100),
            "429 Too Many Requests",
            "Retry-After: 120\r\n",
            TOKEN,
        ),
        MockReply::send("429 Too Many Requests", "Retry-After: 120\r\n", TOKEN),
        MockReply::send(ACCEPTED, "", r#"{"status":"success"}"#),
    ])
    .await;
    let data = ProfileTestDir::new();
    let mut boot = data.boot();
    let root = &boot.profile_paths.root_dir;
    let score_db = &boot.profile_paths.score_db;
    let config = enqueue(&mut boot.network_db, root, IrJobKind::Score, base_url);
    let db = &mut boot.network_db;

    let first = sync(db, &data, root, score_db, &config, 100).await;
    assert_eq!(first.failed, 1, "{:?}", first.messages);
    let job = db.ir_score_jobs_for_local_score(IrJobKind::Score, 42).unwrap().remove(0);
    assert_eq!(job.attempt_count, 1);
    assert!(
        job.updated_at >= 101,
        "expected response arrival timestamp >= 101, got {}",
        job.updated_at
    );
    assert!(
        job.next_attempt_at >= job.updated_at + 121,
        "expected next_attempt_at >= {} + 121, got {}",
        job.updated_at,
        job.next_attempt_at
    );

    // Second rejection: attempt_count = 1 uses 300s backoff, which exceeds Retry-After: 120.
    let second_now = job.next_attempt_at;
    let second = sync(db, &data, root, score_db, &config, second_now).await;
    assert_eq!(second.failed, 1, "{:?}", second.messages);
    let job = db.ir_score_jobs_for_local_score(IrJobKind::Score, 42).unwrap().remove(0);
    assert_eq!(job.attempt_count, 2);
    assert_eq!(job.next_attempt_at - job.updated_at, 300, "{:?}", second.messages);
    assert_eq!(
        sync(db, &data, root, score_db, &config, job.next_attempt_at - 1).await.processed,
        0
    );
    assert_eq!(sync(db, &data, root, score_db, &config, job.next_attempt_at).await.submitted, 1);
    assert_eq!(server.await.unwrap().len(), 3);
}

#[tokio::test]
async fn rian_http_date_retry_after_schedules_queue_retry() {
    let resume_at = SystemTime::now() + Duration::from_secs(120);
    let header = format!("Retry-After: {}\r\n", httpdate::fmt_http_date(resume_at));
    let (base_url, server) = mock_rian(vec![
        MockReply::send("503 Service Unavailable", &header, TOKEN),
        MockReply::send(ACCEPTED, "", r#"{"status":"success"}"#),
    ])
    .await;
    let data = ProfileTestDir::new();
    let mut boot = data.boot();
    let root = &boot.profile_paths.root_dir;
    let score_db = &boot.profile_paths.score_db;
    let config = enqueue(&mut boot.network_db, root, IrJobKind::Score, base_url);
    let db = &mut boot.network_db;

    let first = sync(db, &data, root, score_db, &config, 100).await;
    assert_eq!(first.failed, 1, "{:?}", first.messages);
    let job = db.ir_score_jobs_for_local_score(IrJobKind::Score, 42).unwrap().remove(0);
    let delay = job.next_attempt_at - job.updated_at;
    assert!(
        (110..=125).contains(&delay),
        "unexpected HTTP-date delay {delay}: {:?}",
        first.messages
    );
    assert_eq!(sync(db, &data, root, score_db, &config, job.next_attempt_at).await.submitted, 1);
    assert_eq!(server.await.unwrap().len(), 2);
}

fn refused_endpoint() -> (tokio::net::TcpSocket, String) {
    // Bind without listening so parallel mock servers cannot reuse the refused port.
    let socket = tokio::net::TcpSocket::new_v4().unwrap();
    socket.bind(([127, 0, 0, 1], 0).into()).unwrap();
    let url = format!("http://{}", socket.local_addr().unwrap());
    (socket, url)
}

#[tokio::test]
async fn rian_connect_failure_stays_retryable_with_normal_backoff() {
    let (_port, closed_url) = refused_endpoint();

    for kind in [IrJobKind::Score, IrJobKind::Course] {
        let data = ProfileTestDir::new();
        let mut boot = data.boot();
        let root = &boot.profile_paths.root_dir;
        let score_db = &boot.profile_paths.score_db;
        let config = enqueue(&mut boot.network_db, root, kind, closed_url.clone());
        let db = &mut boot.network_db;

        let first = sync(db, &data, root, score_db, &config, 100).await;
        assert_eq!((first.failed, first.submitted), (1, 0), "{:?}", first.messages);
        assert_eq!(first.failures[0].class, IrSyncFailureClass::Transient);
        let job = db.ir_score_jobs_for_local_score(kind, 42).unwrap().remove(0);
        assert_eq!(job.status, "failed");
        assert_eq!(job.attempt_count, 1);
        assert_eq!(job.next_attempt_at, job.updated_at + 60, "{:?}", first.messages);
        assert!(!job.last_error.contains("automatic retry stopped"), "{}", job.last_error);
        assert!(!job.last_error.contains(TOKEN));
        assert_submission_log_redacts_token(&data);
    }
}

#[tokio::test]
async fn rian_unconfirmed_or_permanent_failures_are_not_automatically_retried() {
    for (kind, reply, expect_omitted_body) in [
        (IrJobKind::Score, MockReply::drop_connection(), false),
        (
            IrJobKind::Course,
            MockReply::send("502 Bad Gateway", "Retry-After: 120\r\n", TOKEN),
            true,
        ),
        (IrJobKind::Score, MockReply::send("408 Request Timeout", "", TOKEN), true),
        (IrJobKind::Course, MockReply::send(ACCEPTED, "", "truncated response"), false),
        (
            IrJobKind::Score,
            MockReply::send(ACCEPTED, "", r#"{"status":"error","message":"mock-rian-api-token"}"#),
            false,
        ),
        (IrJobKind::Score, MockReply::send("401 Unauthorized", "", TOKEN), true),
    ] {
        let (base_url, server) = mock_rian(vec![reply]).await;
        let data = ProfileTestDir::new();
        let mut boot = data.boot();
        let root = &boot.profile_paths.root_dir;
        let score_db = &boot.profile_paths.score_db;
        let config = enqueue(&mut boot.network_db, root, kind, base_url);
        let db = &mut boot.network_db;
        let first = sync(db, &data, root, score_db, &config, 100).await;
        assert_eq!((first.failed, first.submitted), (1, 0), "{:?}", first.messages);
        let job = db.ir_score_jobs_for_local_score(kind, 42).unwrap().remove(0);
        assert_eq!(job.next_attempt_at, IR_JOB_NO_AUTO_RETRY_AT, "{:?}", first.messages);
        assert!(job.last_error.contains("automatic retry stopped"), "{}", job.last_error);
        if expect_omitted_body {
            assert!(job.last_error.contains("(response body omitted)"), "{}", job.last_error);
            assert!(!job.last_error.contains("0 bytes"), "{}", job.last_error);
        }
        assert!(!job.last_error.contains(TOKEN));
        assert_submission_log_redacts_token(&data);
        assert_eq!(sync(db, &data, root, score_db, &config, 10000).await.processed, 0);
        assert_eq!(server.await.unwrap().len(), 1);
    }
}

#[tokio::test]
async fn rian_unknown_outcome_blocks_bulk_resend_until_explicit_single_resend() {
    let (base_url, server) = mock_rian(vec![
        MockReply::drop_connection(),
        MockReply::send(ACCEPTED, "", r#"{"status":"success"}"#),
    ])
    .await;
    let data = ProfileTestDir::new();
    let mut boot = data.boot();
    let root = &boot.profile_paths.root_dir;
    let score_db = &boot.profile_paths.score_db;
    let (config, provider_key) = setup_provider(root, base_url);
    enqueue_job(&mut boot.network_db, &provider_key, IrJobKind::Score, 42);
    let db = &mut boot.network_db;

    let first = sync(db, &data, root, score_db, &config, 100).await;
    assert_eq!(first.failed, 1);

    // Automatic retry skips it.
    assert_eq!(sync(db, &data, root, score_db, &config, 10000).await.processed, 0);

    // Bulk ignore-backoff sync (e.g. `bmz ir sync`) must not even claim an unknown-outcome job.
    let bulk_sync = sync_with_backoff_policy(db, &data, root, score_db, &config, 200, true).await;
    assert_eq!((bulk_sync.processed, bulk_sync.submitted, bulk_sync.failed), (0, 0, 0));

    // UI bulk "resend all failed" must also refuse to claim or resend an unknown-outcome job.
    let ctx = IrSyncContext {
        score_db,
        profile_root: root,
        logs_dir: &data.paths.logs_dir,
        ir_config: &config,
    };
    let (_tx, cancel) = tokio::sync::watch::channel(false);
    let bulk_resend =
        resend_failed_jobs(&ctx, db, &provider_key, "account", &mut |_| {}, &cancel).await.unwrap();
    assert_eq!((bulk_resend.submitted, bulk_resend.failed, bulk_resend.skipped_busy), (0, 1, 0));
    let held = db.ir_score_jobs_for_local_score(IrJobKind::Score, 42).unwrap().remove(0);
    assert_eq!(held.status, "failed");
    assert_eq!(held.next_attempt_at, IR_JOB_NO_AUTO_RETRY_AT);

    // Explicit individual resend after user verification sends the second request.
    let single_resend =
        resend_job(&ctx, db, &provider_key, "account", IrJobKind::Score, 42).await.unwrap();
    assert_eq!((single_resend.submitted, single_resend.failed), (1, 0));

    let sent = server.await.unwrap();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0], sent[1]);
}

#[tokio::test]
async fn rian_unknown_outcome_survives_provider_disable_sync_and_reenable() {
    let (base_url, server) = mock_rian(vec![MockReply::drop_connection()]).await;
    let data = ProfileTestDir::new();
    let mut boot = data.boot();
    let root = &boot.profile_paths.root_dir;
    let score_db = &boot.profile_paths.score_db;
    let (mut config, provider_key) = setup_provider(root, base_url);
    enqueue_job(&mut boot.network_db, &provider_key, IrJobKind::Score, 42);
    let db = &mut boot.network_db;

    assert_eq!(sync(db, &data, root, score_db, &config, 100).await.failed, 1);

    // Disable rianIR, run ignore-backoff sync and bulk resend, then re-enable.
    config.providers[0].enabled = false;
    let disabled_sync =
        sync_with_backoff_policy(db, &data, root, score_db, &config, 200, true).await;
    assert_eq!(disabled_sync.processed, 0);
    let ctx = IrSyncContext {
        score_db,
        profile_root: root,
        logs_dir: &data.paths.logs_dir,
        ir_config: &config,
    };
    let (_tx, cancel) = tokio::sync::watch::channel(false);
    let disabled_bulk =
        resend_failed_jobs(&ctx, db, &provider_key, "account", &mut |_| {}, &cancel).await.unwrap();
    assert_eq!((disabled_bulk.submitted, disabled_bulk.failed), (0, 1));

    config.providers[0].enabled = true;
    let job = db.ir_score_jobs_for_local_score(IrJobKind::Score, 42).unwrap().remove(0);
    assert_eq!(job.status, "failed");
    assert_eq!(job.next_attempt_at, IR_JOB_NO_AUTO_RETRY_AT);
    assert!(job.last_error.contains(RIAN_UNKNOWN_OUTCOME_MARKER), "{}", job.last_error);

    assert_eq!(sync(db, &data, root, score_db, &config, 10000).await.processed, 0);
    assert_eq!(
        sync_with_backoff_policy(db, &data, root, score_db, &config, 10000, true).await.processed,
        0
    );
    assert_eq!(server.await.unwrap().len(), 1);
}

#[tokio::test]
async fn rian_unknown_outcome_explicit_resend_preserves_hold_on_pre_send_errors() {
    let (base_url, server) = mock_rian(vec![
        MockReply::drop_connection(),
        MockReply::send(ACCEPTED, "", r#"{"status":"success"}"#),
    ])
    .await;
    let data = ProfileTestDir::new();
    let mut boot = data.boot();
    let root = &boot.profile_paths.root_dir;
    let score_db = &boot.profile_paths.score_db;
    let (mut config, provider_key) = setup_provider(root, base_url.clone());
    enqueue_job(&mut boot.network_db, &provider_key, IrJobKind::Score, 42);
    let db = &mut boot.network_db;

    assert_eq!(sync(db, &data, root, score_db, &config, 100).await.failed, 1);

    // 1. Explicit resend while logged out (credentials failure) must keep the unknown-outcome hold.
    crate::ir::credentials::delete_credentials(root, &provider_key, &base_url).unwrap();
    let ctx = IrSyncContext {
        score_db,
        profile_root: root,
        logs_dir: &data.paths.logs_dir,
        ir_config: &config,
    };
    let auth_fail =
        resend_job(&ctx, db, &provider_key, "account", IrJobKind::Score, 42).await.unwrap();
    assert_eq!((auth_fail.submitted, auth_fail.failed), (0, 1));
    let job = db.ir_score_jobs_for_local_score(IrJobKind::Score, 42).unwrap().remove(0);
    assert_eq!(job.next_attempt_at, IR_JOB_NO_AUTO_RETRY_AT);
    assert!(job.last_error.contains(RIAN_UNKNOWN_OUTCOME_MARKER), "{}", job.last_error);

    // Restore credentials, then verify automatic sync still does not resend it.
    let _ = setup_provider(root, base_url.clone());
    assert_eq!(sync(db, &data, root, score_db, &config, 10000).await.processed, 0);

    // 2. Explicit resend while provider is disabled must keep the unknown-outcome hold.
    config.providers[0].enabled = false;
    let disabled_ctx = IrSyncContext {
        score_db,
        profile_root: root,
        logs_dir: &data.paths.logs_dir,
        ir_config: &config,
    };
    let disabled_fail =
        resend_job(&disabled_ctx, db, &provider_key, "account", IrJobKind::Score, 42)
            .await
            .unwrap();
    assert_eq!((disabled_fail.submitted, disabled_fail.failed), (0, 1));
    let job = db.ir_score_jobs_for_local_score(IrJobKind::Score, 42).unwrap().remove(0);
    assert_eq!(job.next_attempt_at, IR_JOB_NO_AUTO_RETRY_AT);
    assert!(job.last_error.contains(RIAN_UNKNOWN_OUTCOME_MARKER), "{}", job.last_error);

    // 3. Explicit resend hitting a connect failure must also keep the unknown-outcome hold.
    let (_port, closed_url) = refused_endpoint();
    let (closed_config, _) = setup_provider(root, closed_url);
    let closed_ctx = IrSyncContext {
        score_db,
        profile_root: root,
        logs_dir: &data.paths.logs_dir,
        ir_config: &closed_config,
    };
    let connect_fail =
        resend_job(&closed_ctx, db, &provider_key, "account", IrJobKind::Score, 42).await.unwrap();
    assert_eq!((connect_fail.submitted, connect_fail.failed), (0, 1));
    let job = db.ir_score_jobs_for_local_score(IrJobKind::Score, 42).unwrap().remove(0);
    assert_eq!(job.next_attempt_at, IR_JOB_NO_AUTO_RETRY_AT);
    assert!(job.last_error.contains(RIAN_UNKNOWN_OUTCOME_MARKER), "{}", job.last_error);

    // Restore original provider and verify automatic sync still skips, while explicit resend works.
    let (config, _) = setup_provider(root, base_url);
    assert_eq!(sync(db, &data, root, score_db, &config, 20000).await.processed, 0);
    let restored_ctx = IrSyncContext {
        score_db,
        profile_root: root,
        logs_dir: &data.paths.logs_dir,
        ir_config: &config,
    };
    let ok = resend_job(&restored_ctx, db, &provider_key, "account", IrJobKind::Score, 42)
        .await
        .unwrap();
    assert_eq!((ok.submitted, ok.failed), (1, 0));
    assert_eq!(server.await.unwrap().len(), 2);
}

#[tokio::test]
async fn rian_unknown_outcome_stale_sending_after_crash_is_not_auto_retried() {
    let (base_url, server) = mock_rian(vec![
        MockReply::drop_connection(),
        MockReply::send(ACCEPTED, "", r#"{"status":"success"}"#),
    ])
    .await;
    let data = ProfileTestDir::new();
    let mut boot = data.boot();
    let root = &boot.profile_paths.root_dir;
    let score_db = &boot.profile_paths.score_db;
    let (config, provider_key) = setup_provider(root, base_url);
    enqueue_job(&mut boot.network_db, &provider_key, IrJobKind::Score, 42);
    let db = &mut boot.network_db;

    assert_eq!(sync(db, &data, root, score_db, &config, 100).await.failed, 1);

    // Simulate claiming the unknown-outcome job and crashing before writing a terminal status.
    let claimed = db
        .claim_pending_ir_score_job_for_local_score_with_retry(
            &provider_key,
            "account",
            IrJobKind::Score,
            42,
            200,
            IrJobRetryFilter::ExplicitResend,
        )
        .unwrap();
    assert_eq!(claimed.len(), 1);
    let sending = db.ir_score_jobs_for_local_score(IrJobKind::Score, 42).unwrap().remove(0);
    assert_eq!(sending.status, "sending");

    // After the 300s sending lease expires, neither automatic sync nor ignore-backoff bulk sync
    // may reclaim or resend the stale sending job; instead it settles to `failed` with the hold
    // intact so the user can inspect and explicitly resend it from the queue UI.
    assert_eq!(sync(db, &data, root, score_db, &config, 600).await.processed, 0);
    let settled = db.ir_score_jobs_for_local_score(IrJobKind::Score, 42).unwrap().remove(0);
    assert_eq!(settled.status, "failed");
    assert_eq!(settled.next_attempt_at, IR_JOB_NO_AUTO_RETRY_AT);
    assert!(settled.last_error.contains(RIAN_UNKNOWN_OUTCOME_MARKER), "{}", settled.last_error);
    assert_eq!(
        sync_with_backoff_policy(db, &data, root, score_db, &config, 600, true).await.processed,
        0
    );
    assert!(
        db.claim_pending_ir_score_jobs_for_kind(
            &provider_key,
            "account",
            IrJobKind::Score,
            600,
            10,
            IrJobRetryFilter::IgnoreBackoff,
        )
        .unwrap()
        .is_empty()
    );

    // Explicit individual resend after lease expiry can still recover and submit it.
    let explicit = sync_pending_ir_jobs_filtered(
        db,
        score_db,
        root,
        &data.paths.logs_dir,
        &config,
        IrSyncJobFilter {
            provider_key: &provider_key,
            account_id: "account",
            kind: IrJobKind::Score,
            local_score_id: Some(42),
        },
        600,
        1,
        IrJobRetryFilter::ExplicitResend,
        IrSyncThrottle::none(),
    )
    .await
    .unwrap();
    assert_eq!((explicit.submitted, explicit.failed), (1, 0));
    assert_eq!(server.await.unwrap().len(), 2);
}

#[tokio::test]
async fn rian_mid_post_abort_persists_unknown_hold_and_settles_for_explicit_resend() {
    use crate::storage::network_db::{IrScoreJobListFilter, IrScoreJobStatus};

    for kind in [IrJobKind::Score, IrJobKind::Course] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_url = format!("http://{}", listener.local_addr().unwrap());
        let (first_received_tx, first_received_rx) = tokio::sync::oneshot::channel();
        let (release_first_tx, release_first_rx) = tokio::sync::oneshot::channel::<()>();

        let server = tokio::spawn(async move {
            let mut requests = Vec::new();
            // 1st request: read full POST, signal the test to abort mid-flight, then hang.
            let (stream, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
                .await
                .expect("first rianIR submission never arrived")
                .unwrap();
            let mut reader = BufReader::new(stream);
            let mut request_line = String::new();
            reader.read_line(&mut request_line).await.unwrap();
            let mut body_len = 0;
            loop {
                let mut header = String::new();
                assert!(reader.read_line(&mut header).await.unwrap() > 0);
                if header == "\r\n" {
                    break;
                }
                if let Some((name, value)) = header.split_once(':')
                    && name.eq_ignore_ascii_case("Content-Length")
                {
                    body_len = value.trim().parse().unwrap();
                }
            }
            let mut body = vec![0; body_len];
            reader.read_exact(&mut body).await.unwrap();
            requests.push((request_line, serde_json::from_slice::<Value>(&body).unwrap()));
            let _ = first_received_tx.send(());
            let _ = release_first_rx.await;
            drop(reader);

            // 2nd request: must arrive only from explicit individual resend.
            let (stream, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
                .await
                .expect("explicit resend never arrived")
                .unwrap();
            let mut reader = BufReader::new(stream);
            let mut request_line = String::new();
            reader.read_line(&mut request_line).await.unwrap();
            let mut body_len = 0;
            loop {
                let mut header = String::new();
                assert!(reader.read_line(&mut header).await.unwrap() > 0);
                if header == "\r\n" {
                    break;
                }
                if let Some((name, value)) = header.split_once(':')
                    && name.eq_ignore_ascii_case("Content-Length")
                {
                    body_len = value.trim().parse().unwrap();
                }
            }
            let mut body = vec![0; body_len];
            reader.read_exact(&mut body).await.unwrap();
            requests.push((request_line, serde_json::from_slice::<Value>(&body).unwrap()));
            let reply_body = r#"{"status":"success"}"#;
            let response = format!(
                "HTTP/1.1 {ACCEPTED}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply_body}",
                reply_body.len()
            );
            reader.get_mut().write_all(response.as_bytes()).await.unwrap();
            requests
        });

        let data = ProfileTestDir::new();
        let mut boot = data.boot();
        let root = boot.profile_paths.root_dir.clone();
        let score_db = boot.profile_paths.score_db.clone();
        let network_db_path = boot.profile_paths.network_db.clone();
        let logs_dir = data.paths.logs_dir.clone();
        let (config, provider_key) = setup_provider(&root, base_url);
        enqueue_job(&mut boot.network_db, &provider_key, kind, 42);
        drop(boot);

        // Run sync in a separate task and abort it as soon as the server has received the POST.
        let aborted_network_path = network_db_path.clone();
        let aborted_score_db = score_db.clone();
        let aborted_root = root.clone();
        let aborted_logs = logs_dir.clone();
        let aborted_config = config.clone();
        let sync_task = tokio::spawn(async move {
            let mut db = NetworkDatabase::open(&aborted_network_path).unwrap();
            sync_pending_ir_jobs(
                &mut db,
                &aborted_score_db,
                &aborted_root,
                &aborted_logs,
                &aborted_config,
                100,
                1,
                false,
                IrSyncThrottle::none(),
            )
            .await
        });
        first_received_rx.await.unwrap();
        sync_task.abort();
        let join_err = sync_task.await.unwrap_err();
        assert!(join_err.is_cancelled());
        let _ = release_first_tx.send(());

        // Reopen DB after the simulated crash: the durable in-flight guard must already be present.
        let mut db = NetworkDatabase::open(&network_db_path).unwrap();
        let in_flight = db.ir_score_jobs_for_local_score(kind, 42).unwrap().remove(0);
        assert_eq!(in_flight.status, "sending");
        assert_eq!(in_flight.next_attempt_at, IR_JOB_NO_AUTO_RETRY_AT);
        assert!(
            in_flight.last_error.contains(RIAN_UNKNOWN_OUTCOME_MARKER),
            "{}",
            in_flight.last_error
        );

        // Before the 300s lease expires, it stays leased (neither settled nor claimed).
        assert_eq!(db.settle_stale_rian_unknown_sending_jobs(399).unwrap(), 0);
        assert_eq!(sync(&mut db, &data, &root, &score_db, &config, 399).await.processed, 0);
        let premature_explicit = sync_pending_ir_jobs_filtered(
            &mut db,
            &score_db,
            &root,
            &logs_dir,
            &config,
            IrSyncJobFilter {
                provider_key: &provider_key,
                account_id: "account",
                kind,
                local_score_id: Some(42),
            },
            399,
            1,
            IrJobRetryFilter::ExplicitResend,
            IrSyncThrottle::none(),
        )
        .await
        .unwrap();
        assert_eq!(premature_explicit.processed, 0);

        // Once the lease expires, settling (as queue UI load does) surfaces it under `failed`
        // with the unknown-outcome hold preserved, while automatic and bulk syncs never resend it.
        if kind == IrJobKind::Score {
            assert_eq!(db.settle_stale_rian_unknown_sending_jobs(600).unwrap(), 1);
        } else {
            // For course, verify claim path itself settles expired unknown-outcome `sending` rows.
            assert_eq!(sync(&mut db, &data, &root, &score_db, &config, 600).await.processed, 0);
        }
        let settled = db.ir_score_jobs_for_local_score(kind, 42).unwrap().remove(0);
        assert_eq!(settled.status, "failed");
        assert_eq!(settled.attempt_count, 1);
        assert_eq!(settled.next_attempt_at, IR_JOB_NO_AUTO_RETRY_AT);
        assert!(settled.last_error.contains(RIAN_UNKNOWN_OUTCOME_MARKER), "{}", settled.last_error);

        let failed_list = db
            .list_ir_score_jobs(&IrScoreJobListFilter {
                provider: Some(&provider_key),
                account_id: Some("account"),
                kinds: &[kind],
                statuses: &[IrScoreJobStatus::Failed],
                limit: 10,
                offset: 0,
            })
            .unwrap();
        assert_eq!(failed_list.len(), 1);
        assert_eq!(failed_list[0].id, settled.id);

        assert_eq!(sync(&mut db, &data, &root, &score_db, &config, 600).await.processed, 0);
        assert_eq!(
            sync_with_backoff_policy(&mut db, &data, &root, &score_db, &config, 600, true)
                .await
                .processed,
            0
        );
        let ctx = IrSyncContext {
            score_db: &score_db,
            profile_root: &root,
            logs_dir: &logs_dir,
            ir_config: &config,
        };
        let (_tx, cancel) = tokio::sync::watch::channel(false);
        let bulk =
            resend_failed_jobs(&ctx, &mut db, &provider_key, "account", &mut |_| {}, &cancel)
                .await
                .unwrap();
        assert_eq!((bulk.submitted, bulk.failed), (0, 1));

        // Explicit individual resend recovers and submits the second request.
        let explicit = sync_pending_ir_jobs_filtered(
            &mut db,
            &score_db,
            &root,
            &logs_dir,
            &config,
            IrSyncJobFilter {
                provider_key: &provider_key,
                account_id: "account",
                kind,
                local_score_id: Some(42),
            },
            600,
            1,
            IrJobRetryFilter::ExplicitResend,
            IrSyncThrottle::none(),
        )
        .await
        .unwrap();
        assert_eq!((explicit.submitted, explicit.failed), (1, 0));

        let sent = server.await.unwrap();
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0], sent[1]);
    }
}

#[tokio::test]
async fn rian_pre_send_guard_persistence_failure_aborts_before_http_post() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    let received = Arc::new(AtomicUsize::new(0));
    let received_bg = Arc::clone(&received);
    let server = tokio::spawn(async move {
        let (stream, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
            .await
            .expect("retry submission after guard recovery never arrived")
            .unwrap();
        received_bg.fetch_add(1, Ordering::SeqCst);
        let mut reader = BufReader::new(stream);
        let mut request_line = String::new();
        reader.read_line(&mut request_line).await.unwrap();
        let mut body_len = 0;
        loop {
            let mut header = String::new();
            assert!(reader.read_line(&mut header).await.unwrap() > 0);
            if header == "\r\n" {
                break;
            }
            if let Some((name, value)) = header.split_once(':')
                && name.eq_ignore_ascii_case("Content-Length")
            {
                body_len = value.trim().parse().unwrap();
            }
        }
        let mut body = vec![0; body_len];
        reader.read_exact(&mut body).await.unwrap();
        let reply_body = r#"{"status":"success"}"#;
        let response = format!(
            "HTTP/1.1 {ACCEPTED}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply_body}",
            reply_body.len()
        );
        reader.get_mut().write_all(response.as_bytes()).await.unwrap();
    });

    let data = ProfileTestDir::new();
    let mut boot = data.boot();
    let root = &boot.profile_paths.root_dir;
    let score_db = &boot.profile_paths.score_db;
    let config = enqueue(&mut boot.network_db, root, IrJobKind::Score, base_url);
    let db = &mut boot.network_db;

    db.conn()
        .execute_batch(&format!(
            "CREATE TEMP TRIGGER fail_rian_in_flight_guard
             BEFORE UPDATE ON ir_score_jobs
             WHEN NEW.status = 'sending' AND instr(NEW.last_error, '{RIAN_UNKNOWN_OUTCOME_MARKER}') > 0
             BEGIN
                 SELECT RAISE(ABORT, 'simulated in-flight guard persistence failure');
             END;"
        ))
        .unwrap();

    let first = sync(db, &data, root, score_db, &config, 100).await;
    assert_eq!((first.submitted, first.failed), (0, 1), "{:?}", first.messages);
    assert_eq!(received.load(Ordering::SeqCst), 0, "no HTTP POST may be sent if guard write fails");

    let job = db.ir_score_jobs_for_local_score(IrJobKind::Score, 42).unwrap().remove(0);
    assert_eq!(job.status, "failed");
    assert_eq!(job.attempt_count, 1);
    assert_eq!(job.next_attempt_at, job.updated_at + 60);
    assert!(!job.last_error.contains(RIAN_UNKNOWN_OUTCOME_MARKER), "{}", job.last_error);

    db.conn().execute_batch("DROP TRIGGER fail_rian_in_flight_guard;").unwrap();

    let second = sync(db, &data, root, score_db, &config, job.next_attempt_at).await;
    assert_eq!((second.submitted, second.failed), (1, 0), "{:?}", second.messages);
    server.await.unwrap();
    assert_eq!(received.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn rian_pre_send_crash_without_in_flight_marker_still_auto_recovers() {
    let (base_url, server) =
        mock_rian(vec![MockReply::send(ACCEPTED, "", r#"{"status":"success"}"#)]).await;
    let data = ProfileTestDir::new();
    let mut boot = data.boot();
    let root = &boot.profile_paths.root_dir;
    let score_db = &boot.profile_paths.score_db;
    let config = enqueue(&mut boot.network_db, root, IrJobKind::Score, base_url);
    let db = &mut boot.network_db;

    // Simulate crashing right after claiming the job, before reaching the HTTP send guard.
    let claimed = db.claim_pending_ir_score_jobs(100, 1, false).unwrap();
    assert_eq!(claimed.len(), 1);
    let sending = db.ir_score_jobs_for_local_score(IrJobKind::Score, 42).unwrap().remove(0);
    assert_eq!(sending.status, "sending");
    assert!(!sending.last_error.contains(RIAN_UNKNOWN_OUTCOME_MARKER));

    // After the 300s lease expires, normal sync must still reclaim and submit the unsent job.
    let recovered = sync(db, &data, root, score_db, &config, 500).await;
    assert_eq!((recovered.submitted, recovered.failed), (1, 0), "{:?}", recovered.messages);
    assert_eq!(server.await.unwrap().len(), 1);
}

#[tokio::test]
async fn rian_unknown_outcome_explicit_resend_resumes_auto_retry_on_429() {
    let (base_url, server) = mock_rian(vec![
        MockReply::drop_connection(),
        MockReply::send("429 Too Many Requests", "Retry-After: 120\r\n", TOKEN),
        MockReply::send(ACCEPTED, "", r#"{"status":"success"}"#),
    ])
    .await;
    let data = ProfileTestDir::new();
    let mut boot = data.boot();
    let root = &boot.profile_paths.root_dir;
    let score_db = &boot.profile_paths.score_db;
    let (config, provider_key) = setup_provider(root, base_url);
    enqueue_job(&mut boot.network_db, &provider_key, IrJobKind::Score, 42);
    let db = &mut boot.network_db;

    assert_eq!(sync(db, &data, root, score_db, &config, 100).await.failed, 1);

    // After user verification, an explicit single resend hitting 429 opts back into Retry-After
    // automatic retries.
    let explicit = sync_pending_ir_jobs_filtered(
        db,
        score_db,
        root,
        &data.paths.logs_dir,
        &config,
        IrSyncJobFilter {
            provider_key: &provider_key,
            account_id: "account",
            kind: IrJobKind::Score,
            local_score_id: Some(42),
        },
        200,
        1,
        IrJobRetryFilter::ExplicitResend,
        IrSyncThrottle::none(),
    )
    .await
    .unwrap();
    assert_eq!((explicit.submitted, explicit.failed), (0, 1));
    let job = db.ir_score_jobs_for_local_score(IrJobKind::Score, 42).unwrap().remove(0);
    assert_eq!(job.status, "failed");
    assert_eq!(job.attempt_count, 2);
    assert!(job.next_attempt_at < IR_JOB_NO_AUTO_RETRY_AT);
    // attempt_count before this failure was 1 -> 300s queue backoff exceeds Retry-After: 120.
    assert_eq!(job.next_attempt_at - job.updated_at, 300);
    assert!(!job.last_error.contains(RIAN_UNKNOWN_OUTCOME_MARKER), "{}", job.last_error);

    assert_eq!(
        sync(db, &data, root, score_db, &config, job.next_attempt_at - 1).await.processed,
        0
    );
    assert_eq!(sync(db, &data, root, score_db, &config, job.next_attempt_at).await.submitted, 1);
    assert_eq!(server.await.unwrap().len(), 3);
}

#[tokio::test]
async fn rian_429_missing_or_invalid_retry_after_defaults_to_300s_while_zero_and_503_use_backoff() {
    for (kind, status, headers, expected_class, min_delay, max_delay) in [
        (
            IrJobKind::Score,
            "429 Too Many Requests",
            "",
            IrSyncFailureClass::RateLimited { retry_after_seconds: Some(300) },
            301,
            302,
        ),
        (
            IrJobKind::Course,
            "429 Too Many Requests",
            "Retry-After: invalid\r\n",
            IrSyncFailureClass::RateLimited { retry_after_seconds: Some(300) },
            301,
            302,
        ),
        (
            IrJobKind::Score,
            "429 Too Many Requests",
            "Retry-After: 0\r\n",
            IrSyncFailureClass::RateLimited { retry_after_seconds: Some(0) },
            60,
            60,
        ),
        (
            IrJobKind::Score,
            "429 Too Many Requests",
            "Retry-After: Thu, 01 Jan 1970 00:00:00 GMT\r\n",
            IrSyncFailureClass::RateLimited { retry_after_seconds: Some(0) },
            60,
            60,
        ),
        (
            IrJobKind::Score,
            "503 Service Unavailable",
            "Retry-After: invalid\r\n",
            IrSyncFailureClass::Transient,
            60,
            60,
        ),
    ] {
        let (base_url, server) = mock_rian(vec![
            MockReply::send(status, headers, TOKEN),
            MockReply::send(ACCEPTED, "", r#"{"status":"success"}"#),
        ])
        .await;
        let data = ProfileTestDir::new();
        let mut boot = data.boot();
        let root = &boot.profile_paths.root_dir;
        let score_db = &boot.profile_paths.score_db;
        let config = enqueue(&mut boot.network_db, root, kind, base_url);
        let db = &mut boot.network_db;

        let first = sync(db, &data, root, score_db, &config, 100).await;
        assert_eq!((first.submitted, first.failed), (0, 1), "{:?}", first.messages);
        assert_eq!(first.failures[0].class, expected_class);

        let job = db.ir_score_jobs_for_local_score(kind, 42).unwrap().remove(0);
        let delay = job.next_attempt_at - job.updated_at;
        assert!(
            (min_delay..=max_delay).contains(&delay),
            "status={status} headers={headers:?}: expected delay in {min_delay}..={max_delay}, got {delay}"
        );
        assert_eq!(
            sync(db, &data, root, score_db, &config, job.next_attempt_at - 1).await.processed,
            0
        );
        assert_eq!(
            sync(db, &data, root, score_db, &config, job.next_attempt_at).await.submitted,
            1
        );
        assert_eq!(server.await.unwrap().len(), 2);
    }
}

#[tokio::test]
async fn rian_load_queue_settles_expired_unknown_sending_into_failed_tab() {
    use crate::ir::manual::now_unix_seconds;
    use crate::ir::manual_job::{
        IrManualEnv, IrQueueQuery, IrQueueStatusFilter, load_queue_for_test,
    };

    let data = ProfileTestDir::new();
    let mut boot = data.boot();
    let root = boot.profile_paths.root_dir.clone();
    let (config, provider_key) = setup_provider(&root, "http://127.0.0.1:9".into());
    let job_id = enqueue_job(&mut boot.network_db, &provider_key, IrJobKind::Score, 42);
    let stale_at = now_unix_seconds().saturating_sub(400);
    let claimed = boot.network_db.claim_pending_ir_score_jobs(stale_at, 1, false).unwrap();
    assert_eq!(claimed.len(), 1);
    assert!(
        boot.network_db
            .mark_ir_score_job_rian_in_flight(
                job_id,
                crate::storage::network_db::IrSendingLease {
                    updated_at: stale_at,
                    attempt_count: claimed[0].attempt_count,
                },
                stale_at,
            )
            .unwrap()
    );

    let env = IrManualEnv {
        library_db: data.paths.library_db.clone(),
        score_db: boot.profile_paths.score_db.clone(),
        network_db: boot.profile_paths.network_db.clone(),
        profile_root: root,
        logs_dir: data.paths.logs_dir.clone(),
        ir_config: config,
    };
    let view = load_queue_for_test(
        &env,
        &IrQueueQuery {
            provider_key: provider_key.clone(),
            account_id: "account".into(),
            status: IrQueueStatusFilter::Failed,
            page: 0,
        },
    )
    .unwrap();
    assert_eq!((view.counts.failed, view.counts.sending, view.total), (1, 0, 1));
    assert_eq!(view.rows.len(), 1);
    assert_eq!(view.rows[0].job.status, "failed");
    assert_eq!(view.rows[0].job.attempt_count, 1);
    assert_eq!(view.rows[0].job.next_attempt_at, IR_JOB_NO_AUTO_RETRY_AT);
    assert!(view.rows[0].job.last_error.contains(RIAN_UNKNOWN_OUTCOME_MARKER));
}

#[test]
fn paused_release_preserves_a_new_rian_in_flight_hold() {
    use crate::storage::network_db::{ClaimedJobDeleteState, IrSendingLease};

    let data = ProfileTestDir::new();
    let mut boot = data.boot();
    let db = &mut boot.network_db;
    let id = enqueue_job(db, "rian-ir", IrJobKind::Score, 42);
    let first = db.claim_pending_ir_score_jobs(100, 1, false).unwrap().remove(0);
    db.prepare_delete_local_scores(&[42]).unwrap();
    assert_eq!(
        db.check_claimed_ir_score_job_delete_state(first.id, first.kind, 42).unwrap(),
        ClaimedJobDeleteState::PausedPendingDelete
    );
    // The first worker is suspended after observing the pause. Deletion is rolled back.
    db.abort_pending_delete_local_scores(&[42]).unwrap();
    let second = db.claim_pending_ir_score_jobs(401, 1, false).unwrap().remove(0);
    let lease = IrSendingLease { updated_at: 401, attempt_count: second.attempt_count };
    assert!(db.mark_ir_score_job_rian_in_flight(id, lease, 405).unwrap());
    assert!(
        !db.release_paused_sending_ir_score_job(first.id, first.sending_lease(100), 410).unwrap()
    );
    let job = db.ir_score_jobs_for_local_score(IrJobKind::Score, 42).unwrap().remove(0);
    assert_eq!((job.status.as_str(), job.updated_at), ("sending", 405));
    assert_eq!(job.next_attempt_at, IR_JOB_NO_AUTO_RETRY_AT);
    assert!(job.last_error.contains(RIAN_UNKNOWN_OUTCOME_MARKER));
    assert!(db.claim_pending_ir_score_jobs(706, 1, false).unwrap().is_empty());
    let settled = db.ir_score_jobs_for_local_score(IrJobKind::Score, 42).unwrap().remove(0);
    assert_eq!(settled.status, "failed");
    assert!(crate::ir::rian_ir::requires_explicit_resend(&settled));
}

#[tokio::test]
async fn rian_stale_worker_after_lease_reclaim_does_not_post_or_overwrite_new_worker() {
    use crate::storage::network_db::IrSendingLease;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    for kind in [IrJobKind::Score, IrJobKind::Course] {
        // Case 1: Worker A claims at t=100, stalls past 300s, Worker B reclaims at t=500 and is
        // actively in-flight; when A resumes, A must neither POST nor overwrite B's state.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_url = format!("http://{}", listener.local_addr().unwrap());
        let received = Arc::new(AtomicUsize::new(0));
        let received_bg = Arc::clone(&received);
        let (b_received_tx, b_received_rx) = tokio::sync::oneshot::channel();
        let (release_b_tx, release_b_rx) = tokio::sync::oneshot::channel::<()>();

        let server = tokio::spawn(async move {
            let (stream, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
                .await
                .expect("worker B submission never arrived")
                .unwrap();
            received_bg.fetch_add(1, Ordering::SeqCst);
            let mut reader = BufReader::new(stream);
            let mut request_line = String::new();
            reader.read_line(&mut request_line).await.unwrap();
            let mut body_len = 0;
            loop {
                let mut header = String::new();
                assert!(reader.read_line(&mut header).await.unwrap() > 0);
                if header == "\r\n" {
                    break;
                }
                if let Some((name, value)) = header.split_once(':')
                    && name.eq_ignore_ascii_case("Content-Length")
                {
                    body_len = value.trim().parse().unwrap();
                }
            }
            let mut body = vec![0; body_len];
            reader.read_exact(&mut body).await.unwrap();
            let _ = b_received_tx.send(());
            let _ = release_b_rx.await;
            let reply_body = r#"{"status":"success"}"#;
            let response = format!(
                "HTTP/1.1 {ACCEPTED}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply_body}",
                reply_body.len()
            );
            reader.get_mut().write_all(response.as_bytes()).await.unwrap();
        });

        let data = ProfileTestDir::new();
        let mut boot = data.boot();
        let root = boot.profile_paths.root_dir.clone();
        let score_db = boot.profile_paths.score_db.clone();
        let network_db_path = boot.profile_paths.network_db.clone();
        let logs_dir = data.paths.logs_dir.clone();
        let (config, provider_key) = setup_provider(&root, base_url);
        enqueue_job(&mut boot.network_db, &provider_key, kind, 42);
        drop(boot);

        // Two independent SQLite connections modeling Worker A and Worker B.
        let mut db_a = NetworkDatabase::open(&network_db_path).unwrap();
        let job_a = db_a.claim_pending_ir_score_jobs(100, 1, false).unwrap().remove(0);
        let mut lease_a = IrSendingLease { updated_at: 100, attempt_count: job_a.attempt_count };

        // Worker B reclaims the expired sending job at t=500 and pauses mid-POST.
        let b_db_path = network_db_path.clone();
        let b_score_db = score_db.clone();
        let b_root = root.clone();
        let b_logs = logs_dir.clone();
        let b_config = config.clone();
        let worker_b = tokio::spawn(async move {
            let mut db_b = NetworkDatabase::open(&b_db_path).unwrap();
            sync_pending_ir_jobs(
                &mut db_b,
                &b_score_db,
                &b_root,
                &b_logs,
                &b_config,
                500,
                1,
                false,
                IrSyncThrottle::none(),
            )
            .await
            .unwrap()
        });
        b_received_rx.await.unwrap();

        // Worker A now resumes with its stale lease and attempts to submit.
        let creds_a =
            load_credentials(&root, &provider_key, &config.providers[0].base_url).unwrap().unwrap();
        let stale_outcome = submit_ir_job(
            &root,
            &config.providers[0],
            &job_a,
            None,
            creds_a,
            false,
            PreSendDeleteCheck::for_test(
                &mut db_a,
                &job_a,
                100,
                std::time::Instant::now(),
                &mut lease_a,
            ),
        )
        .await
        .unwrap();
        assert!(matches!(stale_outcome, SubmittedIrJob::SkippedLostLease));
        assert_eq!(received.load(Ordering::SeqCst), 1, "stale worker A must not POST");

        // Worker B's in-flight row and guard must remain untouched.
        let during_b = db_a.ir_score_jobs_for_local_score(kind, 42).unwrap().remove(0);
        assert_eq!(during_b.status, "sending");
        assert_eq!(during_b.updated_at, 500);
        assert_eq!(during_b.next_attempt_at, IR_JOB_NO_AUTO_RETRY_AT);
        assert!(during_b.last_error.contains(RIAN_UNKNOWN_OUTCOME_MARKER));

        // Let Worker B finish and confirm a single POST succeeded cleanly.
        let _ = release_b_tx.send(());
        let b_report = worker_b.await.unwrap();
        assert_eq!((b_report.submitted, b_report.failed), (1, 0), "{:?}", b_report.messages);
        server.await.unwrap();
        assert_eq!(received.load(Ordering::SeqCst), 1);

        // Case 2: Worker B reclaims and ends in unknown-outcome hold; Worker A's guard write
        // fails with a DB error and falls through to normal failure handling -> A must neither
        // POST nor overwrite B's unknown-outcome hold.
        let (base_url_2, server_2) = mock_rian(vec![MockReply::drop_connection()]).await;
        let data_2 = ProfileTestDir::new();
        let mut boot_2 = data_2.boot();
        let root_2 = boot_2.profile_paths.root_dir.clone();
        let score_db_2 = boot_2.profile_paths.score_db.clone();
        let network_db_path_2 = boot_2.profile_paths.network_db.clone();
        let logs_dir_2 = data_2.paths.logs_dir.clone();
        let (config_2, provider_key_2) = setup_provider(&root_2, base_url_2);
        enqueue_job(&mut boot_2.network_db, &provider_key_2, kind, 42);
        drop(boot_2);

        let mut db_a2 = NetworkDatabase::open(&network_db_path_2).unwrap();
        let job_a2 = db_a2.claim_pending_ir_score_jobs(100, 1, false).unwrap().remove(0);
        let mut lease_a2 = IrSendingLease { updated_at: 100, attempt_count: job_a2.attempt_count };

        let mut db_b2 = NetworkDatabase::open(&network_db_path_2).unwrap();
        let b2_report = sync(&mut db_b2, &data_2, &root_2, &score_db_2, &config_2, 500).await;
        assert_eq!((b2_report.submitted, b2_report.failed), (0, 1));
        let b2_saved = db_b2.ir_score_jobs_for_local_score(kind, 42).unwrap().remove(0);
        assert_eq!(b2_saved.status, "failed");
        assert_eq!(b2_saved.attempt_count, 1);
        assert_eq!(b2_saved.next_attempt_at, IR_JOB_NO_AUTO_RETRY_AT);
        assert!(b2_saved.last_error.contains(RIAN_UNKNOWN_OUTCOME_MARKER));

        // Force A's guard update to fail with an error, then run A's normal failure completion.
        db_a2
            .conn()
            .execute_batch(&format!(
                "CREATE TEMP TRIGGER fail_stale_worker_guard
                 BEFORE UPDATE ON ir_score_jobs
                 WHEN NEW.last_error = '{RIAN_UNKNOWN_OUTCOME_MARKER}'
                 BEGIN
                     SELECT RAISE(ABORT, 'simulated stale guard failure');
                 END;"
            ))
            .unwrap();
        let creds_a2 = load_credentials(&root_2, &provider_key_2, &config_2.providers[0].base_url)
            .unwrap()
            .unwrap();
        let a2_res = submit_ir_job(
            &root_2,
            &config_2.providers[0],
            &job_a2,
            None,
            creds_a2,
            false,
            PreSendDeleteCheck::for_test(
                &mut db_a2,
                &job_a2,
                100,
                std::time::Instant::now(),
                &mut lease_a2,
            ),
        )
        .await;
        db_a2.conn().execute_batch("DROP TRIGGER fail_stale_worker_guard;").unwrap();

        // Whether A saw SkippedLostLease (0 matched rows -> trigger did not fire) or an error
        // routed through leased failure handling, B's unknown-outcome hold must stay intact.
        let simulated_error = match a2_res {
            Ok(SubmittedIrJob::SkippedLostLease) => {
                anyhow::anyhow!("simulated pre-send failure on stale worker")
            }
            Err(error) => error,
            Ok(_) => panic!("stale worker A unexpectedly succeeded"),
        };
        let mut stale_report = IrSyncReport { processed: 1, ..Default::default() };
        let mut completion = JobCompletion {
            network_db: &mut db_a2,
            report: &mut stale_report,
            logs_dir: &logs_dir_2,
            job: &job_a2,
            is_bmz_official: false,
            now: 510,
        };
        completion
            .fail_with_retry_after_margin_and_lease(
                simulated_error,
                FailureStage::Submission,
                0,
                Some(lease_a2),
            )
            .unwrap();
        assert_eq!((stale_report.processed, stale_report.failed), (0, 0));

        let after_a2 = db_b2.ir_score_jobs_for_local_score(kind, 42).unwrap().remove(0);
        assert_eq!(after_a2.status, "failed");
        assert_eq!(after_a2.attempt_count, b2_saved.attempt_count);
        assert_eq!(after_a2.updated_at, b2_saved.updated_at);
        assert_eq!(after_a2.next_attempt_at, IR_JOB_NO_AUTO_RETRY_AT);
        assert_eq!(after_a2.last_error, b2_saved.last_error);

        // Automatic sync must still not resend.
        assert_eq!(
            sync(&mut db_b2, &data_2, &root_2, &score_db_2, &config_2, 10000).await.processed,
            0
        );
        assert_eq!(server_2.await.unwrap().len(), 1);
    }
}

#[tokio::test]
async fn rian_in_flight_guard_records_pre_post_timestamp_after_wait() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    let (second_received_tx, second_received_rx) = tokio::sync::oneshot::channel();
    let (release_second_tx, release_second_rx) = tokio::sync::oneshot::channel::<()>();

    let server = tokio::spawn(async move {
        // 1st job: immediate 200 OK.
        let (stream, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
            .await
            .expect("first job never arrived")
            .unwrap();
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        let mut body_len = 0;
        loop {
            let mut header = String::new();
            assert!(reader.read_line(&mut header).await.unwrap() > 0);
            if header == "\r\n" {
                break;
            }
            if let Some((name, value)) = header.split_once(':')
                && name.eq_ignore_ascii_case("Content-Length")
            {
                body_len = value.trim().parse().unwrap();
            }
        }
        let mut body = vec![0; body_len];
        reader.read_exact(&mut body).await.unwrap();
        let ok_body = r#"{"status":"success"}"#;
        let response = format!(
            "HTTP/1.1 {ACCEPTED}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{ok_body}",
            ok_body.len()
        );
        reader.get_mut().write_all(response.as_bytes()).await.unwrap();

        // 2nd job arrives after the 1.1s throttle wait: hold it mid-POST.
        let (stream, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
            .await
            .expect("second job never arrived")
            .unwrap();
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        let mut body_len = 0;
        loop {
            let mut header = String::new();
            assert!(reader.read_line(&mut header).await.unwrap() > 0);
            if header == "\r\n" {
                break;
            }
            if let Some((name, value)) = header.split_once(':')
                && name.eq_ignore_ascii_case("Content-Length")
            {
                body_len = value.trim().parse().unwrap();
            }
        }
        let mut body = vec![0; body_len];
        reader.read_exact(&mut body).await.unwrap();
        let _ = second_received_tx.send(());
        let _ = release_second_rx.await;
    });

    let data = ProfileTestDir::new();
    let mut boot = data.boot();
    let root = boot.profile_paths.root_dir.clone();
    let score_db = boot.profile_paths.score_db.clone();
    let network_db_path = boot.profile_paths.network_db.clone();
    let logs_dir = data.paths.logs_dir.clone();
    let (config, provider_key) = setup_provider(&root, base_url);
    enqueue_job(&mut boot.network_db, &provider_key, IrJobKind::Score, 42);
    enqueue_job(&mut boot.network_db, &provider_key, IrJobKind::Score, 43);
    drop(boot);

    let sync_task = tokio::spawn({
        let network_db_path = network_db_path.clone();
        let score_db = score_db.clone();
        let root = root.clone();
        let logs_dir = logs_dir.clone();
        let config = config.clone();
        async move {
            let mut db = NetworkDatabase::open(&network_db_path).unwrap();
            sync_pending_ir_jobs(
                &mut db,
                &score_db,
                &root,
                &logs_dir,
                &config,
                100,
                2,
                false,
                IrSyncThrottle { job_spacing_ms: 1_100 },
            )
            .await
        }
    });

    second_received_rx.await.unwrap();
    sync_task.abort();
    assert!(sync_task.await.unwrap_err().is_cancelled());
    let _ = release_second_tx.send(());
    server.await.unwrap();

    let db = NetworkDatabase::open(&network_db_path).unwrap();
    let second = db.ir_score_jobs_for_local_score(IrJobKind::Score, 43).unwrap().remove(0);
    assert_eq!(second.status, "sending");
    assert_eq!(second.next_attempt_at, IR_JOB_NO_AUTO_RETRY_AT);
    assert!(second.last_error.contains(RIAN_UNKNOWN_OUTCOME_MARKER));
    assert!(
        second.updated_at >= 101,
        "expected pre-POST lease timestamp >= 101 after 1.1s wait, got {}",
        second.updated_at
    );
}

#[tokio::test]
async fn rian_local_completion_failure_after_http_success_stops_auto_retry() {
    let (base_url, server) =
        mock_rian(vec![MockReply::send(ACCEPTED, "", r#"{"status":"success"}"#)]).await;
    let data = ProfileTestDir::new();
    let mut boot = data.boot();
    let root = &boot.profile_paths.root_dir;
    let score_db = &boot.profile_paths.score_db;
    let config = enqueue(&mut boot.network_db, root, IrJobKind::Score, base_url);
    let db = &mut boot.network_db;

    db.conn()
        .execute_batch(
            "CREATE TEMP TRIGGER fail_rian_submission_completion
             BEFORE INSERT ON ir_score_submissions
             BEGIN
                 SELECT RAISE(ABORT, 'simulated completion failure');
             END;",
        )
        .unwrap();

    let first = sync(db, &data, root, score_db, &config, 100).await;
    assert_eq!((first.submitted, first.failed), (0, 1), "{:?}", first.messages);
    let job = db.ir_score_jobs_for_local_score(IrJobKind::Score, 42).unwrap().remove(0);
    assert_eq!(job.status, "failed");
    assert_eq!(job.next_attempt_at, IR_JOB_NO_AUTO_RETRY_AT);
    assert!(job.last_error.contains(RIAN_UNKNOWN_OUTCOME_MARKER), "{}", job.last_error);
    assert!(job.last_error.contains("simulated completion failure"), "{}", job.last_error);

    db.conn().execute_batch("DROP TRIGGER fail_rian_submission_completion;").unwrap();

    // The server already accepted the score, so automatic and bulk sync must not send again.
    assert_eq!(sync(db, &data, root, score_db, &config, 10000).await.processed, 0);
    assert_eq!(
        sync_with_backoff_policy(db, &data, root, score_db, &config, 10000, true).await.processed,
        0
    );
    assert_eq!(server.await.unwrap().len(), 1);
}

#[tokio::test]
async fn rian_bulk_resend_stops_remaining_jobs_after_rate_limit() {
    let (base_url, server) =
        mock_rian(vec![MockReply::send("429 Too Many Requests", "Retry-After: 120\r\n", TOKEN)])
            .await;
    let data = ProfileTestDir::new();
    let mut boot = data.boot();
    let root = &boot.profile_paths.root_dir;
    let score_db = &boot.profile_paths.score_db;
    let (config, provider_key) = setup_provider(root, base_url);
    let db = &mut boot.network_db;
    let first_id = enqueue_job(db, &provider_key, IrJobKind::Score, 42);
    let second_id = enqueue_job(db, &provider_key, IrJobKind::Score, 43);
    db.mark_ir_score_job_failed(first_id, 100, "temporary failure", None).unwrap();
    db.mark_ir_score_job_failed(second_id, 100, "temporary failure", None).unwrap();

    let ctx = IrSyncContext {
        score_db,
        profile_root: root,
        logs_dir: &data.paths.logs_dir,
        ir_config: &config,
    };
    let (_tx, cancel) = tokio::sync::watch::channel(false);
    let report =
        resend_failed_jobs(&ctx, db, &provider_key, "account", &mut |_| {}, &cancel).await.unwrap();
    assert_eq!(report.targeted, 2);
    assert_eq!((report.submitted, report.failed, report.cancelled), (0, 1, false));
    assert_eq!(server.await.unwrap().len(), 1);
}
