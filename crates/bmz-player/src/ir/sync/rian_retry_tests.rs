use super::*;
use crate::bootstrap::profile_tests::ProfileTestDir;
use crate::ln_policy::LnScorePolicy;
use crate::storage::network_db::IR_JOB_NO_AUTO_RETRY_AT;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

const TOKEN: &str = "mock-rian-api-token";
const ACCEPTED: &str = "200 OK";
type MockResponse = (&'static str, &'static str, &'static str);
type RecordedPosts = Vec<(String, Value)>;

/// A mock reads the actual POST, so a missing response models a request whose
/// acceptance is unknown, not a failure before the server received it.
async fn mock_rian(
    replies: Vec<Option<MockResponse>>,
) -> (String, tokio::task::JoinHandle<RecordedPosts>) {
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
            if let Some((status, headers, body)) = reply {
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

fn enqueue(
    db: &mut NetworkDatabase,
    profile_root: &Path,
    kind: IrJobKind,
    base_url: String,
) -> IrConfig {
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
    let sha = "2a".repeat(32);
    let payload_json = match kind {
        IrJobKind::Score => {
            let mut payload: Value =
                serde_json::from_str(&tests::sample_score_submission_json(&sha, "rian-retry"))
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
        provider: provider_key.clone(),
        account_id: provider.account_id.clone(),
        kind,
        local_score_id: 42,
        chart_sha256: [42; 32],
        ln_policy: LnScorePolicy::AutoLn,
        payload_json,
        now: 100,
    })
    .unwrap();
    IrConfig { primary_provider: provider_key, providers: vec![provider], ..Default::default() }
}

async fn sync(
    db: &mut NetworkDatabase,
    data: &ProfileTestDir,
    root: &Path,
    score_db_path: &Path,
    config: &IrConfig,
    now: i64,
) -> IrSyncReport {
    sync_pending_ir_jobs(
        db,
        score_db_path,
        root,
        &data.paths.logs_dir,
        config,
        now,
        1,
        false,
        IrSyncThrottle::none(),
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn rian_single_and_course_retry_only_after_the_queued_deadline() {
    for (kind, endpoint, status, headers, delay) in [
        (
            IrJobKind::Score,
            "/api/score/score.php",
            "429 Too Many Requests",
            "Retry-After: 120\r\n",
            120,
        ),
        (
            IrJobKind::Course,
            "/api/score/course_score.php",
            "503 Service Unavailable",
            "Retry-After: 120\r\n",
            120,
        ),
        (
            IrJobKind::Course,
            "/api/score/course_score.php",
            "503 Service Unavailable",
            "Retry-After: 5\r\n",
            60,
        ),
        (IrJobKind::Course, "/api/score/course_score.php", "503 Service Unavailable", "", 60),
    ] {
        let (base_url, server) = mock_rian(vec![
            Some((status, headers, TOKEN)),
            Some((ACCEPTED, "", r#"{"status":"success"}"#)),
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
        assert_eq!(job.next_attempt_at - job.updated_at, delay, "{:?}", first.messages);
        assert!(!job.last_error.contains(TOKEN));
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
async fn rian_unconfirmed_or_permanent_failures_are_not_automatically_retried() {
    for (kind, reply) in [
        (IrJobKind::Score, None),
        (IrJobKind::Course, Some(("502 Bad Gateway", "Retry-After: 120\r\n", TOKEN))),
        (IrJobKind::Course, Some((ACCEPTED, "", "truncated response"))),
        (IrJobKind::Score, Some(("401 Unauthorized", "", TOKEN))),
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
        assert!(job.last_error.contains("automatic retry stopped"));
        assert!(!job.last_error.contains(TOKEN));
        assert_eq!(sync(db, &data, root, score_db, &config, 10000).await.processed, 0);
        assert_eq!(server.await.unwrap().len(), 1);
    }
}
