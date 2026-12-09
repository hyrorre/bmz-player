use super::*;
use crate::bootstrap::profile_tests::ProfileTestDir;
use crate::ir::manual::{IrSyncContext, resend_failed_jobs, resend_job};
use crate::ln_policy::LnScorePolicy;
use crate::storage::network_db::IR_JOB_NO_AUTO_RETRY_AT;
use serde_json::{Value, json};
use std::time::{Duration, SystemTime};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

const TOKEN: &str = "mock-rian-api-token";
const ACCEPTED: &str = "200 OK";
type RecordedPosts = Vec<(String, Value)>;

struct MockReply {
    delay: Duration,
    response: Option<(String, String, String)>,
}

impl MockReply {
    fn drop_connection() -> Self {
        Self { delay: Duration::ZERO, response: None }
    }

    fn send(status: &str, headers: &str, body: &str) -> Self {
        Self {
            delay: Duration::ZERO,
            response: Some((status.to_string(), headers.to_string(), body.to_string())),
        }
    }

    fn delayed(delay: Duration, status: &str, headers: &str, body: &str) -> Self {
        Self { delay, response: Some((status.to_string(), headers.to_string(), body.to_string())) }
    }
}

/// A mock reads the actual POST, so a missing response models a request whose
/// acceptance is unknown, not a failure before the server received it.
async fn mock_rian(replies: Vec<MockReply>) -> (String, tokio::task::JoinHandle<RecordedPosts>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let mut requests = Vec::new();
        for reply in replies {
            let (stream, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
                .await
                .expect("no rianIR submission reached the mock")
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
            requests.push((request_line, serde_json::from_slice(&body).unwrap()));
            if !reply.delay.is_zero() {
                tokio::time::sleep(reply.delay).await;
            }
            if let Some((status, headers, body)) = reply.response {
                let response = format!(
                    "HTTP/1.1 {status}\r\n{headers}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                reader.get_mut().write_all(response.as_bytes()).await.unwrap();
            }
        }
        requests
    });
    (base_url, task)
}

fn setup_provider(profile_root: &Path, base_url: String) -> (IrConfig, String) {
    let mut provider = IrProviderConfig::rian_ir();
    provider.provider_key = "rian-test".into();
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
        _ => unreachable!(),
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

#[tokio::test]
async fn rian_connect_failure_stays_retryable_with_normal_backoff() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let closed_url = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);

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

    // Bulk ignore-backoff sync (e.g. `bmz ir sync`) must not resend an unknown-outcome job.
    let bulk_sync = sync_with_backoff_policy(db, &data, root, score_db, &config, 200, true).await;
    assert_eq!((bulk_sync.submitted, bulk_sync.failed), (0, 1));

    // UI bulk "resend all failed" must also refuse to resend an unknown-outcome job.
    let ctx = IrSyncContext {
        score_db,
        profile_root: root,
        logs_dir: &data.paths.logs_dir,
        ir_config: &config,
    };
    let (_tx, cancel) = tokio::sync::watch::channel(false);
    let bulk_resend =
        resend_failed_jobs(&ctx, db, &provider_key, "account", &mut |_| {}, &cancel).await.unwrap();
    assert_eq!((bulk_resend.submitted, bulk_resend.failed), (0, 1));

    // Explicit individual resend after user verification sends the second request.
    let single_resend =
        resend_job(&ctx, db, &provider_key, "account", IrJobKind::Score, 42).await.unwrap();
    assert_eq!((single_resend.submitted, single_resend.failed), (1, 0));

    let sent = server.await.unwrap();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0], sent[1]);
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
