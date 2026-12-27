use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::{Arc, Mutex};

use super::*;
use crate::bootstrap::profile_tests::ProfileTestDir;
use crate::ln_policy::LnScorePolicy;

const NOW: i64 = 10_000;
const ACCOUNT: &str = "account";

// ---------------------------------------------------------------------------
// 送信単位の分割と応答の照合
// ---------------------------------------------------------------------------

fn body_len(lengths: &[usize], group: &[usize]) -> usize {
    BATCH_PREFIX.len()
        + BATCH_SUFFIX.len()
        + group.iter().map(|index| lengths[*index]).sum::<usize>()
        + group.len()
        - 1
}

fn indices(range: std::ops::Range<usize>) -> Vec<usize> {
    range.collect()
}

#[test]
fn plan_splits_by_score_count_in_order() {
    let lengths = vec![100; 120];
    let (groups, oversized) = plan_batch_requests(&lengths);
    assert_eq!(groups, vec![indices(0..50), indices(50..100), indices(100..120)]);
    assert!(oversized.is_empty());
}

#[test]
fn plan_counts_the_wrapper_and_separators_against_the_body_limit() {
    let empty = BATCH_PREFIX.len() + BATCH_SUFFIX.len();
    // 2件と区切りの `,` と `{"scores":[` `]}` でちょうど上限。
    let first = 100_000;
    let second = IR_BATCH_MAX_BODY_BYTES - empty - 1 - first;
    let (groups, _) = plan_batch_requests(&[first, second]);
    assert_eq!(groups, vec![vec![0, 1]]);
    assert_eq!(body_len(&[first, second], &groups[0]), IR_BATCH_MAX_BODY_BYTES);

    // 1 byte 超えると分ける。
    let (groups, _) = plan_batch_requests(&[first, second + 1]);
    assert_eq!(groups, vec![vec![0], vec![1]]);

    // 1件だけでも本文に入らない要素は単曲送信へ回し、残りは順に詰める。
    let alone = IR_BATCH_MAX_BODY_BYTES - empty;
    let (groups, oversized) = plan_batch_requests(&[10, alone, alone + 1, 10, 10]);
    assert_eq!(groups, vec![vec![0], vec![1], vec![3, 4]]);
    assert_eq!(oversized, vec![2]);
    let (groups, oversized) = plan_batch_requests(&[10, alone + 1, 10]);
    assert_eq!(groups, vec![vec![0, 2]]);
    assert_eq!(oversized, vec![1]);
}

#[test]
fn every_planned_request_fits_both_limits() {
    let lengths = (0..400).map(|index| 1_000 + (index * 7_919) % 40_000).collect::<Vec<usize>>();
    let (groups, oversized) = plan_batch_requests(&lengths);
    assert!(oversized.is_empty());
    let flattened = groups.iter().flatten().copied().collect::<Vec<_>>();
    assert_eq!(flattened, indices(0..lengths.len()), "groups keep the queue order");
    for group in &groups {
        assert!(group.len() <= IR_BATCH_MAX_SCORES as usize);
        assert!(body_len(&lengths, group) <= IR_BATCH_MAX_BODY_BYTES);
    }
}

fn saved_result(index: usize, key: &str, status: &str) -> serde_json::Value {
    serde_json::json!({
        "index": index,
        "idempotency_key": key,
        "status": status,
        "accepted": true,
        "score_id": format!("remote-{key}"),
        "best_updated": status == "created",
        "updated_fields": if status == "created" { serde_json::json!(["ex_score"]) } else { serde_json::Value::Null },
        "server_received_at": "2026-12-08T00:00:00.000Z",
    })
}

fn rejected_result(
    index: usize,
    key: &str,
    status: &str,
    http: u16,
    code: &str,
) -> serde_json::Value {
    serde_json::json!({
        "index": index,
        "idempotency_key": key,
        "status": status,
        "error": { "status": http, "message": format!("{code} reason"), "code": code },
    })
}

#[test]
fn match_results_confirms_only_unambiguous_entries() {
    let keys = ["k0", "k1", "k2", "k3", "k4", "k5", "k6", "k7", "k8"];
    let mut incomplete = saved_result(8, "k8", "created");
    incomplete.as_object_mut().unwrap().remove("score_id");
    let response = serde_json::json!({ "results": [
        saved_result(0, "k0", "created"),
        // 1: 欠落
        saved_result(2, "k2", "created"),
        saved_result(2, "k2", "existing"),
        saved_result(3, "other", "created"),
        { "index": 4, "idempotency_key": "k4", "status": "queued" },
        rejected_result(5, "k5", "rejected", 400, "INVALID_PAYLOAD"),
        rejected_result(6, "k6", "failed", 503, "TEMPORARY_FAILURE"),
        saved_result(7, "k7", "existing"),
        incomplete,
        // 範囲外・形の違う要素は無視する。
        saved_result(9, "k9", "created"),
        saved_result(usize::MAX, "k0", "created"),
        { "unexpected": true },
    ]});
    let outcomes = match_batch_results(&response.to_string(), &keys);
    assert_eq!(outcomes.len(), keys.len());
    let saved = |outcome: &BatchItemOutcome| match outcome {
        BatchItemOutcome::Saved(value) => Some(value.clone()),
        _ => None,
    };
    let first = saved(&outcomes[0]).expect("k0 is saved");
    assert_eq!(first["score_id"], "remote-k0");
    assert_eq!(first["accepted"], true);
    assert_eq!(first["best_updated"], true);
    assert_eq!(first["batch_status"], "created");
    assert!(matches!(
        outcomes[1],
        BatchItemOutcome::Unconfirmed("missing from the batch response")
    ));
    assert!(matches!(
        outcomes[2],
        BatchItemOutcome::Unconfirmed("duplicated in the batch response")
    ));
    assert!(matches!(outcomes[3], BatchItemOutcome::Unconfirmed("idempotency key did not match")));
    assert!(matches!(outcomes[4], BatchItemOutcome::Unconfirmed("unknown result status")));
    match &outcomes[5] {
        BatchItemOutcome::Rejected(error) => {
            assert_eq!(classify_submission_error(error), IrSyncFailureClass::Job);
            assert!(format!("{error:#}").contains("INVALID_PAYLOAD reason"));
        }
        other => panic!("expected rejection, got {other:?}"),
    }
    match &outcomes[6] {
        BatchItemOutcome::Failed(error) => {
            assert_eq!(classify_submission_error(error), IrSyncFailureClass::Transient);
        }
        other => panic!("expected temporary failure, got {other:?}"),
    }
    assert_eq!(saved(&outcomes[7]).unwrap()["batch_status"], "existing");
    assert!(matches!(outcomes[8], BatchItemOutcome::Unconfirmed("incomplete result")));

    for text in ["", "{}", "not json", "{\"results\":{}}"] {
        assert!(
            match_batch_results(text, &keys).iter().all(|outcome| matches!(
                outcome,
                BatchItemOutcome::Unconfirmed("unreadable response")
            )),
            "{text}"
        );
    }
}

#[test]
fn item_errors_keep_the_single_api_classification() {
    let classify = |status: u16, code: &str| {
        let error = IrBatchScoreError {
            status,
            message: "reason".into(),
            code: Some(code.into()),
            minimum_version: None,
        };
        classify_submission_error(&item_error(&error))
    };
    assert_eq!(
        classify(403, "CHART_BLOCKED"),
        IrSyncFailureClass::Moderated(crate::ir::IrModerationCode::ChartBlocked)
    );
    assert_eq!(classify(409, "IDEMPOTENCY_CONFLICT"), IrSyncFailureClass::Job);
    assert_eq!(classify(422, "CLIENT_VERSION_UNSUPPORTED"), IrSyncFailureClass::Job);
    assert_eq!(classify(503, "TEMPORARY_FAILURE"), IrSyncFailureClass::Transient);
    // サーバーが不正な status を返しても成功扱いにしない。
    assert_eq!(classify(200, "X"), IrSyncFailureClass::Transient);
}

// ---------------------------------------------------------------------------
// 連続失敗の判定
// ---------------------------------------------------------------------------

fn step_with(outcomes: Vec<Option<IrSyncFailureClass>>) -> IrBatchStep {
    let mut step = IrBatchStep { batch: true, ..IrBatchStep::default() };
    for (index, outcome) in outcomes.iter().enumerate() {
        match outcome {
            Some(class) => step.report.record_failure(index as i64, *class, "failed".into()),
            None => step.report.submitted += 1,
        }
    }
    step.jobs = outcomes.len() as u32;
    step.outcomes = outcomes;
    step
}

#[test]
fn breaker_counts_batch_failures_in_queue_order() {
    use crate::ir::manual::{IrFailureBreaker, IrManualStop};
    let job = Some(IrSyncFailureClass::Job);
    let chart = Some(IrSyncFailureClass::Moderated(crate::ir::IrModerationCode::ChartBlocked));

    let mut breaker = IrFailureBreaker::default();
    // 譜面単位の拒否は数えず、成功で数え直す。
    assert_eq!(breaker.record_batch(&step_with(vec![job; 9])), None);
    assert_eq!(breaker.record_batch(&step_with(vec![None, chart, job])), None);
    assert_eq!(breaker.record_batch(&step_with(vec![job; 8])), None);
    assert_eq!(
        breaker.record_batch(&step_with(vec![chart, job])),
        Some(IrManualStop::ConsecutiveFailures { consecutive: 10 })
    );

    // バッチの途中で上限に達したら、同じバッチの後続の成功があっても止める。
    let mut breaker = IrFailureBreaker::default();
    let mut mixed = vec![job; 30];
    mixed.push(None);
    assert_eq!(
        breaker.record_batch(&step_with(mixed)),
        Some(IrManualStop::ConsecutiveFailures { consecutive: 30 })
    );
    let mut breaker = IrFailureBreaker::default();
    let mut exact = vec![job; 10];
    exact.extend([None, None]);
    assert_eq!(
        breaker.record_batch(&step_with(exact)),
        Some(IrManualStop::ConsecutiveFailures { consecutive: 10 })
    );
    // バッチをまたいで上限に達した場合も、後続の成功で解除しない。
    let mut breaker = IrFailureBreaker::default();
    assert_eq!(breaker.record_batch(&step_with(vec![job; 6])), None);
    let mut crossing = vec![job; 4];
    crossing.extend([None, job]);
    assert_eq!(
        breaker.record_batch(&step_with(crossing)),
        Some(IrManualStop::ConsecutiveFailures { consecutive: 10 })
    );
    // 上限の手前で成功があれば数え直し、止めない。
    let mut breaker = IrFailureBreaker::default();
    let mut below = vec![job; 9];
    below.push(None);
    below.extend(vec![job; 9]);
    assert_eq!(breaker.record_batch(&step_with(below)), None);

    // サーバー障害の疑いは件数によらず止める。
    let mut breaker = IrFailureBreaker::default();
    let mut step = step_with(vec![None, Some(IrSyncFailureClass::Transient)]);
    step.server_failure = true;
    assert_eq!(
        breaker.record_batch(&step),
        Some(IrManualStop::ConsecutiveFailures { consecutive: 1 })
    );

    let limited = IrSyncFailureClass::RateLimited { retry_after_seconds: Some(42) };
    assert_eq!(
        IrFailureBreaker::default().record_batch(&step_with(vec![None, Some(limited)])),
        Some(IrManualStop::RateLimited { retry_after_seconds: Some(42) })
    );
    assert_eq!(
        IrFailureBreaker::default()
            .record_batch(&step_with(vec![Some(IrSyncFailureClass::Unauthorized)])),
        Some(IrManualStop::Unauthorized)
    );
    let suspended = IrSyncFailureClass::Moderated(crate::ir::IrModerationCode::AccountSuspended);
    assert_eq!(
        IrFailureBreaker::default().record_batch(&step_with(vec![Some(suspended)])),
        Some(IrManualStop::AccountRestricted { banned: false })
    );
}

#[test]
fn spacing_scales_with_the_scores_sent() {
    let mut step = IrBatchStep { sent_scores: 50, ..IrBatchStep::default() };
    let request = Duration::from_millis(200);
    assert_eq!(step.spacing(request, 160, Duration::ZERO), Duration::from_millis(8_000));
    // 送信にかかった時間は差し引く。
    assert_eq!(step.spacing(request, 160, Duration::from_secs(3)), Duration::from_millis(5_000));
    assert_eq!(step.spacing(request, 160, Duration::from_secs(60)), request);
    step.sent_scores = 0;
    assert_eq!(step.spacing(request, 160, Duration::ZERO), request);
}

// ---------------------------------------------------------------------------
// claim と release
// ---------------------------------------------------------------------------

fn new_job(
    provider: &str,
    account: &str,
    kind: IrJobKind,
    local_score_id: i64,
    now: i64,
) -> NewIrScoreJob {
    NewIrScoreJob {
        provider: provider.into(),
        account_id: account.into(),
        kind,
        local_score_id,
        chart_sha256: [local_score_id as u8; 32],
        ln_policy: LnScorePolicy::AutoLn,
        payload_json: "{}".into(),
        now,
    }
}

fn claim(
    db: &mut NetworkDatabase,
    providers: &[String],
    account: Option<(&str, &str)>,
    limit: u32,
    created_at_or_before: Option<i64>,
    job_ids: Option<&[i64]>,
    now: i64,
) -> Vec<IrScoreJobRecord> {
    db.claim_ir_score_batch(
        &IrScoreBatchClaim {
            providers,
            account,
            retry: IrJobRetryFilter::RespectBackoff,
            limit,
            created_at_or_before,
            job_ids,
        },
        now,
    )
    .unwrap()
}

#[test]
fn batch_claim_takes_one_account_of_score_jobs_and_release_restores_them() {
    let data = ProfileTestDir::new();
    let mut boot = data.boot();
    let db = &mut boot.network_db;
    let a1 = db.enqueue_ir_score_job(&new_job("bmz", "a", IrJobKind::Score, 1, 100)).unwrap();
    let b1 = db.enqueue_ir_score_job(&new_job("bmz", "b", IrJobKind::Score, 2, 101)).unwrap();
    let a2 = db.enqueue_ir_score_job(&new_job("bmz", "a", IrJobKind::Score, 3, 102)).unwrap();
    let course = db.enqueue_ir_score_job(&new_job("bmz", "a", IrJobKind::Course, 4, 90)).unwrap();
    let other = db.enqueue_ir_score_job(&new_job("rian", "a", IrJobKind::Score, 5, 80)).unwrap();
    let a3 = db.enqueue_ir_score_job(&new_job("bmz", "a", IrJobKind::Score, 6, 500)).unwrap();
    let providers = vec!["bmz".to_string()];
    let ids = |jobs: &[IrScoreJobRecord]| jobs.iter().map(|job| job.id).collect::<Vec<_>>();

    // 最初に送るべき job の provider/account だけを、その中の順で取る。他の kind・provider は取らない。
    let first = claim(db, &providers, None, 50, Some(200), None, 1_000);
    assert_eq!(ids(&first), vec![a1, a2]);
    assert!(first.iter().all(|job| job.status == "pending"));
    // claim 済みは他の送信から取られない。
    let second = claim(db, &providers, None, 50, None, None, 1_000);
    assert_eq!(ids(&second), vec![b1]);
    let third = claim(db, &providers, Some(("bmz", "a")), 50, None, None, 1_000);
    assert_eq!(ids(&third), vec![a3]);
    assert!(claim(db, &providers, None, 50, None, None, 1_000).is_empty());

    // 戻すと claim 前の状態（status・updated_at・試行回数）になる。
    db.release_claimed_ir_score_jobs(&first, 1_000).unwrap();
    let restored = db.ir_score_jobs_for_local_score(IrJobKind::Score, 1).unwrap().remove(0);
    assert_eq!(
        (restored.status.as_str(), restored.updated_at, restored.attempt_count),
        ("pending", 100, 0)
    );
    // job ID と件数で絞れる。
    let only = claim(db, &providers, Some(("bmz", "a")), 1, None, Some(&[a2, a1]), 1_000);
    assert_eq!(ids(&only), vec![a1]);
    // 別の送信が取り直した job（updated_at が違う）は戻さない。
    db.release_claimed_ir_score_jobs(&first, 999).unwrap();
    let kept = db.ir_score_jobs_for_local_score(IrJobKind::Score, 1).unwrap().remove(0);
    assert_eq!(kept.status, "sending");
    // lease が切れた送信中の job は取り直せる。
    let stale = claim(
        db,
        &providers,
        None,
        50,
        None,
        None,
        1_000 + crate::storage::network_db::IR_JOB_SENDING_STALE_AFTER_SECONDS,
    );
    assert_eq!(ids(&stale), vec![a1, a2, a3]);
    let untouched = [course, other]
        .iter()
        .zip([(IrJobKind::Course, 4), (IrJobKind::Score, 5)])
        .map(|(_, (kind, local))| db.ir_score_jobs_for_local_score(kind, local).unwrap().remove(0))
        .collect::<Vec<_>>();
    assert!(untouched.iter().all(|job| job.status == "pending"));
}

// ---------------------------------------------------------------------------
// HTTP を伴うバッチ送信
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct Request {
    method: String,
    path: String,
    body: String,
}

impl Request {
    fn is_batch(&self) -> bool {
        self.method == "POST" && self.path == "/api/v1/scores/batch"
    }

    fn keys(&self) -> Vec<String> {
        let value: serde_json::Value = serde_json::from_str(&self.body).unwrap();
        let items =
            if self.is_batch() { value["scores"].as_array().unwrap().clone() } else { vec![value] };
        items.iter().map(|item| item["idempotency_key"].as_str().unwrap().to_string()).collect()
    }
}

enum Reply {
    Json(u16, serde_json::Value),
    RateLimited(u64),
    /// 要求を読んで応答せずに切る（応答の消失）。
    Drop,
}

/// 要求ごとに `reply` の応答を返す BMZ IR の代役。受けた要求を記録する。
struct MockIr {
    base_url: String,
    requests: Arc<Mutex<Vec<Request>>>,
}

impl MockIr {
    fn spawn(mut reply: impl FnMut(&Request) -> Reply + Send + 'static) -> Self {
        Self::spawn_all(move |request| {
            // 端末の device key 登録は無いサーバーとして扱う（evidence 無しで送る）。
            if request.path.starts_with("/api/v1/device-keys") {
                Reply::Json(404, serde_json::json!({}))
            } else {
                reply(request)
            }
        })
    }

    fn spawn_all(mut reply: impl FnMut(&Request) -> Reply + Send + 'static) -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&requests);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let Some(request) = read_request(&mut stream) else { continue };
                recorded.lock().unwrap().push(request.clone());
                let reply = reply(&request);
                match reply {
                    Reply::Json(status, body) => write_response(&mut stream, status, &body, ""),
                    Reply::RateLimited(seconds) => write_response(
                        &mut stream,
                        429,
                        &serde_json::json!({ "statusMessage": "Too many requests" }),
                        &format!("Retry-After: {seconds}\r\n"),
                    ),
                    Reply::Drop => {}
                }
            }
        });
        Self { base_url: format!("http://{address}"), requests }
    }

    fn requests(&self) -> Vec<Request> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|request| !request.path.starts_with("/api/v1/device-keys"))
            .cloned()
            .collect()
    }
}

fn read_request(stream: &mut TcpStream) -> Option<Request> {
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    let mut buffer = Vec::new();
    let mut chunk = [0_u8; 16 * 1024];
    let header_end = loop {
        let read = stream.read(&mut chunk).ok()?;
        if read == 0 {
            return None;
        }
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(position) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            break position + 4;
        }
    };
    let head = String::from_utf8_lossy(&buffer[..header_end]).into_owned();
    let length = head
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length").then(|| value.trim().parse().ok())?
        })
        .unwrap_or(0_usize);
    while buffer.len() < header_end + length {
        let read = stream.read(&mut chunk).ok()?;
        if read == 0 {
            break;
        }
        buffer.extend_from_slice(&chunk[..read]);
    }
    let mut start = head.split_whitespace();
    Some(Request {
        method: start.next()?.to_string(),
        path: start.next()?.to_string(),
        body: String::from_utf8_lossy(&buffer[header_end..]).into_owned(),
    })
}

fn write_response(stream: &mut TcpStream, status: u16, body: &serde_json::Value, headers: &str) {
    let body = body.to_string();
    let reason = reqwest::StatusCode::from_u16(status)
        .ok()
        .and_then(|status| status.canonical_reason())
        .unwrap_or("Status");
    let _ = write!(
        stream,
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n{body}",
        body.len()
    );
}

/// 受けた順に全要素を新規登録として返す応答。
fn all_created(request: &Request) -> serde_json::Value {
    let results = request
        .keys()
        .iter()
        .enumerate()
        .map(|(index, key)| saved_result(index, key, "created"))
        .collect::<Vec<_>>();
    serde_json::json!({ "results": results })
}

fn sample_payload(key: &str, replay: bool) -> IrScoreSubmission {
    let mut payload: IrScoreSubmission = serde_json::from_value(serde_json::json!({
        "client": {"name": "BMZ", "version": "0.5.5", "platform": "windows"},
        "chart": {
            "sha256": "ab".repeat(32),
            "ln_profile": {
                "has_undefined_ln": false,
                "has_defined_ln": false,
                "has_defined_cn": false,
                "has_defined_hcn": false
            },
            "mode": "7K",
            "notes": {"total": 1, "ln": 0, "cn": 0, "hcn": 0, "mine": 0},
            "features": {
                "random": false, "stop": false, "ln": false,
                "cn": false, "hcn": false, "mine": false
            }
        },
        "rule": {
            "play_mode": "single",
            "key_mode": "7K",
            "gauge": "Normal",
            "ln_policy": "ForceLn",
            "effective_ln_mode": "ln",
            "judge_algorithm": "bmz_v1",
            "scoring": "bms_ex_score_v1"
        },
        "result": {
            "clear": "Normal",
            "played_at": 100,
            "judges": {
                "fast": {"pgreat": 1, "great": 0, "good": 0, "bad": 0, "poor": 0, "empty_poor": 0},
                "slow": {"pgreat": 0, "great": 0, "good": 0, "bad": 0, "poor": 0, "empty_poor": 0}
            },
            "ex_score": 2,
            "max_combo": 1,
            "notes": 1,
            "min_bp": 0,
            "min_cb": 0
        },
        "play_options": {"device_type": "keyboard"},
        "idempotency_key": key
    }))
    .unwrap();
    if replay {
        payload.replay = Some(crate::ir::types::IrReplayPayload {
            hash: "cd".repeat(32),
            format: "bmz-replay".into(),
            upload_intent: "upload".into(),
        });
    }
    payload
}

struct Harness {
    data: ProfileTestDir,
    boot: crate::bootstrap::BootstrappedApp,
    ir_config: IrConfig,
    provider: IrProviderConfig,
    provider_key: String,
}

impl Harness {
    fn new(base_url: &str) -> Self {
        let data = ProfileTestDir::new();
        let boot = data.boot();
        let mut provider = IrProviderConfig::bmz_ir();
        provider.provider_key = "bmz-batch-test".into();
        provider.base_url = base_url.into();
        provider.enabled = true;
        provider.account_id = ACCOUNT.into();
        let provider_key =
            crate::ir::provider_key::configured_provider_key(&provider).unwrap().to_string();
        save_credentials(
            &boot.profile_paths.root_dir,
            &IrStoredCredentials {
                provider: provider_key.clone(),
                origin: credential_origin(base_url).unwrap(),
                account_id: ACCOUNT.into(),
                display_name: String::new(),
                access_token: "token".into(),
                refresh_token: "refresh".into(),
                expires_at: Some(4_000_000_000),
            },
        )
        .unwrap();
        let ir_config = IrConfig {
            primary_provider: provider_key.clone(),
            providers: vec![provider.clone()],
            ..IrConfig::default()
        };
        Self { data, boot, ir_config, provider, provider_key }
    }

    fn enqueue(
        &mut self,
        local_score_id: i64,
        payload: &IrScoreSubmission,
        created_at: i64,
    ) -> i64 {
        self.boot
            .network_db
            .enqueue_ir_score_job(&NewIrScoreJob {
                provider: self.provider_key.clone(),
                account_id: ACCOUNT.into(),
                kind: IrJobKind::Score,
                local_score_id,
                chart_sha256: [local_score_id as u8; 32],
                ln_policy: LnScorePolicy::AutoLn,
                payload_json: serde_json::to_string(payload).unwrap(),
                now: created_at,
            })
            .unwrap()
    }

    /// `count` 件の score job を `key-1` … の key で積む。
    fn enqueue_many(&mut self, count: i64) {
        for local_score_id in 1..=count {
            let payload = sample_payload(&format!("key-{local_score_id}"), false);
            self.enqueue(local_score_id, &payload, 100);
        }
    }

    fn job(&self, local_score_id: i64) -> IrScoreJobRecord {
        self.boot
            .network_db
            .ir_score_jobs_for_local_score(IrJobKind::Score, local_score_id)
            .unwrap()
            .remove(0)
    }

    fn remote_for(&self, remote_score_id: &str) -> Option<i64> {
        self.boot
            .network_db
            .local_score_id_for_remote_score(&self.provider_key, ACCOUNT, remote_score_id)
            .unwrap()
    }

    /// 常駐同期・結果画面の backlog の1手。
    async fn next_step(&mut self) -> IrBatchStep {
        sync_next_ir_jobs(
            &mut self.boot.network_db,
            &self.boot.profile_paths.score_db,
            &self.boot.profile_paths.root_dir,
            &self.data.paths.logs_dir,
            &self.ir_config,
            NOW,
            IR_BATCH_MAX_SCORES,
        )
        .await
        .unwrap()
    }

    async fn batch(&mut self, retry: IrJobRetryFilter) -> IrBatchStep {
        sync_ir_score_batch(
            &mut self.boot.network_db,
            &self.boot.profile_paths.score_db,
            &self.boot.profile_paths.root_dir,
            &self.data.paths.logs_dir,
            &self.ir_config,
            NOW,
            IrBatchScope {
                account: None,
                retry,
                limit: IR_BATCH_MAX_SCORES,
                created_at_or_before: None,
                job_ids: None,
            },
        )
        .await
        .unwrap()
    }
}

#[tokio::test]
async fn folder_policy_holds_mixed_batch_and_rechecks_a_claimed_job() {
    let server = MockIr::spawn(|request| {
        assert!(request.is_batch(), "unexpected request {request:?}");
        Reply::Json(
            200,
            serde_json::json!({
                "results": request.keys().iter().enumerate()
                    .map(|(index, key)| saved_result(index, key, "created")).collect::<Vec<_>>()
            }),
        )
    });
    let mut harness = Harness::new(&server.base_url);
    let private = harness.data.paths.data_dir.join("Development");
    std::fs::create_dir_all(&private).unwrap();
    let chart = private.join("chart.bms");
    let chart_bytes = b"#TITLE Development\n#BPM 120\n#00011:01\n";
    std::fs::write(&chart, chart_bytes).unwrap();
    crate::storage::import::import_chart_file(&mut harness.boot.library_db, &chart, None, None, 1)
        .unwrap();
    let sha256 = bmz_chart::hash::compute_chart_identity(chart_bytes).file_sha256;
    let mut blocked = sample_payload("private", false);
    blocked.chart.sha256 = crate::storage::common::hash_to_hex(&sha256);
    let private_job = harness
        .boot
        .network_db
        .enqueue_ir_score_job(&NewIrScoreJob {
            provider: harness.provider_key.clone(),
            account_id: ACCOUNT.into(),
            kind: IrJobKind::Score,
            local_score_id: 1,
            chart_sha256: sha256,
            ln_policy: LnScorePolicy::AutoLn,
            payload_json: serde_json::to_string(&blocked).unwrap(),
            now: 100,
        })
        .unwrap();
    harness.enqueue(2, &sample_payload("public", false), 100);
    let saved_payload = harness.job(1).payload_json;
    let claimed = claim(
        &mut harness.boot.network_db,
        std::slice::from_ref(&harness.provider_key),
        None,
        1,
        None,
        Some(&[private_job]),
        NOW - 1,
    )
    .remove(0);
    let profile = &harness.boot.profile_paths;
    crate::ir::folder_privacy::check_job(&profile.root_dir, &profile.score_db, &claimed).unwrap();

    harness.boot.app_config.songs.roots.push(crate::config::app_config::PathEntry {
        path: private.to_string_lossy().into_owned(),
        enabled: false,
        recursive: false,
        disable_ir: true,
    });
    crate::config::save::save_app_config(&harness.data.paths.config_toml, &harness.boot.app_config)
        .unwrap();
    assert!(
        crate::ir::folder_privacy::check_job(&profile.root_dir, &profile.score_db, &claimed)
            .unwrap_err()
            .is::<crate::ir::folder_privacy::FolderIrDisabled>()
    );
    harness.boot.network_db.release_claimed_ir_score_jobs(&[claimed], NOW - 1).unwrap();

    let ctx = crate::ir::manual::IrSyncContext {
        score_db: &profile.score_db,
        profile_root: &profile.root_dir,
        logs_dir: &harness.data.paths.logs_dir,
        ir_config: &harness.ir_config,
    };
    let (_tx, cancel) = tokio::sync::watch::channel(false);
    let outcome = crate::ir::manual::sync_jobs(
        &ctx,
        &mut harness.boot.network_db,
        crate::ir::manual::IrManualSyncScope::Any,
        1,
        &mut |_| {},
        &cancel,
    )
    .await
    .unwrap();
    assert_eq!(
        (outcome.report.folder_held, outcome.report.submitted, outcome.report.failed),
        (1, 1, 0)
    );
    assert_eq!(server.requests()[0].keys(), ["public"]);
    assert_eq!(harness.job(1).payload_json, saved_payload);
    assert_eq!(harness.job(1).attempt_count, 0);

    let step = harness.batch(IrJobRetryFilter::ExplicitResend).await;
    assert_eq!(step.sent_scores, 0);
    assert_eq!(server.requests().len(), 1);
    harness.boot.network_db =
        NetworkDatabase::open(&harness.boot.profile_paths.network_db).unwrap();
    assert_eq!(harness.batch(IrJobRetryFilter::RespectBackoff).await.sent_scores, 0);
    assert_eq!(server.requests().len(), 1);

    harness.boot.app_config.songs.roots.clear();
    crate::config::save::save_app_config(&harness.data.paths.config_toml, &harness.boot.app_config)
        .unwrap();
    assert_eq!(harness.batch(IrJobRetryFilter::RespectBackoff).await.sent_scores, 1);
    assert_eq!(server.requests()[1].keys(), ["private"]);
}

#[tokio::test]
async fn manual_sync_counts_a_batch_job_held_after_its_first_http_attempt() {
    let paths = Arc::new(Mutex::new(None::<(std::path::PathBuf, std::path::PathBuf)>));
    let hook_paths = Arc::clone(&paths);
    let server = MockIr::spawn(move |request| {
        assert_eq!(request.keys(), ["first"]);
        let (config_path, private) = hook_paths.lock().unwrap().take().expect("one HTTP attempt");
        crate::config::save::update_app_config(&config_path, |config| {
            config.songs.roots.push(crate::config::app_config::PathEntry {
                path: private.to_string_lossy().into_owned(),
                enabled: true,
                recursive: true,
                disable_ir: true,
            });
            Ok(())
        })
        .unwrap();
        Reply::Json(503, serde_json::json!({ "statusMessage": "Service Unavailable" }))
    });
    let mut harness = Harness::new(&server.base_url);
    let private = harness.data.paths.data_dir.join("Private");
    std::fs::create_dir(&private).unwrap();
    let chart = private.join("chart.bms");
    let chart_bytes = b"#TITLE Private\n#BPM 120\n#00011:01\n";
    std::fs::write(&chart, chart_bytes).unwrap();
    crate::storage::import::import_chart_file(&mut harness.boot.library_db, &chart, None, None, 1)
        .unwrap();
    *paths.lock().unwrap() = Some((harness.data.paths.config_toml.clone(), private));
    let sha256 = bmz_chart::hash::compute_chart_identity(chart_bytes).file_sha256;
    let mut payload = sample_payload("first", false);
    payload.chart.sha256 = crate::storage::common::hash_to_hex(&sha256);
    let first_id = harness
        .boot
        .network_db
        .enqueue_ir_score_job(&NewIrScoreJob {
            provider: harness.provider_key.clone(),
            account_id: ACCOUNT.into(),
            kind: IrJobKind::Score,
            local_score_id: 1,
            chart_sha256: sha256,
            ln_policy: LnScorePolicy::AutoLn,
            payload_json: serde_json::to_string(&payload).unwrap(),
            now: 100,
        })
        .unwrap();
    harness.enqueue(2, &sample_payload("second", false), 100);

    let profile = &harness.boot.profile_paths;
    let (_tx, cancel) = tokio::sync::watch::channel(false);
    let outcome = crate::ir::manual::sync_jobs(
        &crate::ir::manual::IrSyncContext {
            score_db: &profile.score_db,
            profile_root: &profile.root_dir,
            logs_dir: &harness.data.paths.logs_dir,
            ir_config: &harness.ir_config,
        },
        &mut harness.boot.network_db,
        crate::ir::manual::IrManualSyncScope::Any,
        1,
        &mut |_| {},
        &cancel,
    )
    .await
    .unwrap();
    assert_eq!((outcome.report.folder_held, outcome.report.submitted), (1, 0));
    assert_eq!(server.requests().len(), 1);
    assert!(harness.boot.network_db.ir_folder_holds_job(first_id).unwrap());
    assert_eq!(harness.job(2).status, "pending");
}

#[tokio::test]
async fn folder_policy_blocks_chart_and_course_ranking_before_http_for_each_provider() {
    use crate::ir::ranking::{
        ChartRankingQuery, CourseRankingTarget, fetch_course_ranking, fetch_ranking,
    };
    let server = MockIr::spawn(|_| Reply::Json(500, serde_json::json!({})));
    let mut harness = Harness::new(&server.base_url);
    let folder = harness.data.paths.data_dir.join("Unpublished");
    std::fs::create_dir(&folder).unwrap();
    let chart = folder.join("chart.bms");
    let bytes = b"#TITLE Unpublished\n#BPM 120\n#00011:01\n";
    std::fs::write(&chart, bytes).unwrap();
    crate::storage::import::import_chart_file(&mut harness.boot.library_db, &chart, None, None, 1)
        .unwrap();
    harness.boot.app_config.songs.roots.push(crate::config::app_config::PathEntry {
        path: folder.to_string_lossy().into_owned(),
        enabled: true,
        recursive: true,
        disable_ir: true,
    });
    crate::config::save::save_app_config(&harness.data.paths.config_toml, &harness.boot.app_config)
        .unwrap();
    let identity = bmz_chart::hash::compute_chart_identity(bytes);
    let hash = crate::storage::common::hash_to_hex(&identity.file_sha256);
    harness
        .boot
        .score_db
        .conn()
        .execute(
            "INSERT INTO course_scores (
            course_hash, chart_sha256s_json, ex_score, max_ex_score, clear_type, gauge_type,
            gauge_value, max_combo, bp, course_failed, course_clear, trophies_json, played_at
         ) VALUES ('course', ?1, 0, 2, 'Failed', 'Normal', 0, 0, 1, 1, 0, '[]', 1)",
            [serde_json::to_string(&[hash.as_str()]).unwrap()],
        )
        .unwrap();
    let course_score_id = harness.boot.score_db.conn().last_insert_rowid();
    let root = &harness.boot.profile_paths.root_dir;
    for provider in [harness.provider_key.as_str(), "bms-ir", "rian-ir"] {
        let query = ChartRankingQuery {
            bms_ir_session: None,
            local_score_id: None,
            profile_root: root.clone(),
            provider: provider.into(),
            base_url: server.base_url.clone(),
            chart_sha256_hex: hash.clone(),
            chart_md5_hex: None,
            total_notes: None,
            ln_policy: LnScorePolicy::ForceLn,
            double_option: crate::select_options::DoubleOptionScoreBucket::Off,
            rule_mode: bmz_gameplay::rule::RuleMode::Beatoraja,
        };
        let error = fetch_ranking(&query, IrRankingScope::Global).await.unwrap_err();
        assert!(error.is::<crate::ir::folder_privacy::FolderIrDisabled>(), "{provider}: {error:#}");
        let target = CourseRankingTarget {
            double_option: Default::default(),
            library_course_id: None,
            local_course_score_id: Some(course_score_id),
            course_hash: "course".into(),
            rian_course_hash_v1: "rian-course".into(),
            bms_ir_course_key: None,
            gauge: "Normal".into(),
            ln_policy: "ForceLn".into(),
            rule_mode: bmz_gameplay::rule::RuleMode::Beatoraja,
        };
        let error = fetch_course_ranking(root, provider, &server.base_url, None, &target)
            .await
            .unwrap_err();
        assert!(error.is::<crate::ir::folder_privacy::FolderIrDisabled>(), "{provider}: {error:#}");
    }
    assert!(server.requests().is_empty());
}

#[tokio::test]
async fn batch_records_each_score_like_a_single_submission() {
    let server = MockIr::spawn(|request| {
        assert!(request.is_batch(), "unexpected request {request:?}");
        let keys = request.keys();
        Reply::Json(
            200,
            serde_json::json!({ "results": [
                saved_result(0, &keys[0], "created"),
                saved_result(1, &keys[1], "existing"),
                rejected_result(2, &keys[2], "rejected", 400, "INVALID_PAYLOAD"),
                rejected_result(3, &keys[3], "rejected", 403, "CHART_BLOCKED"),
                rejected_result(4, &keys[4], "failed", 503, "TEMPORARY_FAILURE"),
                rejected_result(5, &keys[5], "rejected", 422, "CLIENT_VERSION_UNSUPPORTED"),
                // 契約に反して一時的な status の拒否は、通常の失敗として送り直す。
                rejected_result(6, &keys[6], "rejected", 503, "TEMPORARY_FAILURE"),
            ]}),
        )
    });
    let mut harness = Harness::new(&server.base_url);
    harness.enqueue(1, &sample_payload("key-1", true), 100);
    for local_score_id in 2..=7 {
        harness.enqueue(
            local_score_id,
            &sample_payload(&format!("key-{local_score_id}"), false),
            100,
        );
    }

    let step = harness.batch(IrJobRetryFilter::RespectBackoff).await;

    let requests = server.requests();
    assert_eq!(requests.len(), 1, "one HTTP request for the whole claim");
    assert!(requests[0].body.starts_with("{\"scores\":["));
    assert_eq!(requests[0].keys(), ["key-1", "key-2", "key-3", "key-4", "key-5", "key-6", "key-7"]);
    assert!(!requests[0].path.contains("ranking"));
    assert!(step.batch);
    assert_eq!((step.jobs, step.sent_scores), (7, 7));
    assert_eq!((step.report.processed, step.report.submitted, step.report.failed), (7, 2, 5));
    assert!(step.server_failure, "a temporary item failure stops the bulk send");
    assert!(step.report.included_rankings.is_empty());
    assert_eq!(step.outcomes.len(), 7);
    assert_eq!(step.outcomes[..2], [None, None]);

    // 新規・既存とも成功として台帳と remote ID を記録し、replay job も単曲と同じく作る。
    for (local, remote) in [(1, "remote-key-1"), (2, "remote-key-2")] {
        assert_eq!(harness.job(local).status, "succeeded");
        assert_eq!(harness.remote_for(remote), Some(local));
    }
    let replay =
        harness.boot.network_db.ir_score_jobs_for_local_score(IrJobKind::Replay, 1).unwrap();
    assert_eq!(replay.len(), 1);
    assert!(replay[0].payload_json.contains("remote-key-1"));
    assert!(
        harness
            .boot
            .network_db
            .ir_score_jobs_for_local_score(IrJobKind::Replay, 2)
            .unwrap()
            .is_empty()
    );

    // 恒久的な拒否は、モデレーションと同じく自動では送り直さない（手動の再送は可能）。
    let rejected = harness.job(3);
    assert_eq!((rejected.status.as_str(), rejected.attempt_count), ("failed", 1));
    assert_eq!(rejected.next_attempt_at, crate::storage::network_db::IR_JOB_NO_AUTO_RETRY_AT);
    assert!(rejected.last_error.contains("INVALID_PAYLOAD reason"), "{}", rejected.last_error);
    assert_eq!(step.outcomes[2], Some(IrSyncFailureClass::Job));
    let outdated = harness.job(6);
    assert_eq!(outdated.next_attempt_at, crate::storage::network_db::IR_JOB_NO_AUTO_RETRY_AT);
    assert!(outdated.last_error.contains("CLIENT_VERSION_UNSUPPORTED"), "{}", outdated.last_error);
    let misreported = harness.job(7);
    assert_eq!((misreported.status.as_str(), misreported.next_attempt_at), ("failed", NOW + 60));
    assert_eq!(step.outcomes[6], Some(IrSyncFailureClass::Transient));
    let blocked = harness.job(4);
    assert_eq!(blocked.next_attempt_at, crate::storage::network_db::IR_JOB_NO_AUTO_RETRY_AT);
    assert!(blocked.last_error.ends_with("[CHART_BLOCKED]"), "{}", blocked.last_error);
    let temporary = harness.job(5);
    assert_eq!((temporary.status.as_str(), temporary.next_attempt_at), ("failed", NOW + 60));
    assert_eq!(step.outcomes[4], Some(IrSyncFailureClass::Transient));
    // 失敗した job は payload と key を保ったまま、後で同じ内容を送り直せる。
    assert!(temporary.payload_json.contains("\"idempotency_key\":\"key-5\""));
}

#[tokio::test]
async fn rate_limited_batch_stops_and_keeps_retry_after() {
    let server = MockIr::spawn(|_| Reply::RateLimited(120));
    let mut harness = Harness::new(&server.base_url);
    harness.enqueue_many(3);

    let step = harness.batch(IrJobRetryFilter::RespectBackoff).await;

    assert_eq!(server.requests().len(), 1);
    assert!(step.should_stop());
    assert!(!step.server_failure);
    assert_eq!(step.retry_after(), Some(Duration::from_secs(120)));
    assert_eq!(step.report.failed, 3);
    for local in 1..=3 {
        let job = harness.job(local);
        assert_eq!(job.status, "failed");
        assert!((NOW + 120..=NOW + 121).contains(&job.next_attempt_at), "{}", job.next_attempt_at);
    }
    assert_eq!(
        crate::ir::manual::IrFailureBreaker::default().record_batch(&step),
        Some(crate::ir::manual::IrManualStop::RateLimited { retry_after_seconds: Some(120) })
    );
}

#[tokio::test]
async fn unauthorized_and_restricted_accounts_stop_the_batch() {
    let server =
        MockIr::spawn(|_| Reply::Json(401, serde_json::json!({ "statusMessage": "Unauthorized" })));
    let mut harness = Harness::new(&server.base_url);
    harness.enqueue_many(2);
    let step = harness.batch(IrJobRetryFilter::RespectBackoff).await;
    assert!(step.should_stop());
    assert!(step.outcomes.iter().all(|outcome| *outcome == Some(IrSyncFailureClass::Unauthorized)));
    assert_eq!(server.requests().len(), 1);

    let server = MockIr::spawn(|_| {
        Reply::Json(
            403,
            serde_json::json!({
                "statusMessage": "This account is suspended from BMZ IR",
                "data": { "code": "ACCOUNT_SUSPENDED" }
            }),
        )
    });
    let mut harness = Harness::new(&server.base_url);
    harness.enqueue_many(2);
    let step = harness.batch(IrJobRetryFilter::RespectBackoff).await;
    assert!(step.should_stop());
    for local in 1..=2 {
        // アカウント制限は単曲と同じく自動再試行しない。
        let job = harness.job(local);
        assert_eq!(job.next_attempt_at, crate::storage::network_db::IR_JOB_NO_AUTO_RETRY_AT);
        assert!(job.last_error.ends_with("[ACCOUNT_SUSPENDED]"), "{}", job.last_error);
    }
}

#[tokio::test]
async fn server_errors_retry_the_same_request_then_stop_without_single_requests() {
    let server = MockIr::spawn(|_| {
        Reply::Json(503, serde_json::json!({ "statusMessage": "Service Unavailable" }))
    });
    let mut harness = Harness::new(&server.base_url);
    harness.enqueue_many(3);

    let step = harness.batch(IrJobRetryFilter::RespectBackoff).await;

    let requests = server.requests();
    assert_eq!(requests.len(), TRANSIENT_ATTEMPTS as usize);
    assert!(requests.iter().all(Request::is_batch), "no fallback to the single score API");
    assert!(requests.windows(2).all(|pair| pair[0].body == pair[1].body));
    assert!(step.server_failure && step.should_stop());
    assert_eq!(step.report.failed, 3);
    assert_eq!(step.sent_scores, 3 * TRANSIENT_ATTEMPTS);
    assert!(step.outcomes.iter().all(|outcome| *outcome == Some(IrSyncFailureClass::Transient)));
    assert!(supports_batch_submission(&harness.provider), "a 5xx is not an unsupported server");
}

#[tokio::test]
async fn lost_response_is_resent_with_the_same_keys_and_payloads() {
    let mut attempts = 0;
    let server = MockIr::spawn(move |request| {
        attempts += 1;
        if attempts == 1 {
            return Reply::Drop;
        }
        let results = request
            .keys()
            .iter()
            .enumerate()
            .map(|(index, key)| saved_result(index, key, "existing"))
            .collect::<Vec<_>>();
        Reply::Json(200, serde_json::json!({ "results": results }))
    });
    let mut harness = Harness::new(&server.base_url);
    harness.enqueue_many(2);

    let step = harness.batch(IrJobRetryFilter::RespectBackoff).await;

    let requests = server.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].body, requests[1].body);
    assert_eq!(step.report.submitted, 2);
    assert_eq!(step.sent_scores, 4);
    assert!(!step.server_failure);
    for local in 1..=2 {
        assert_eq!(harness.job(local).status, "succeeded");
    }
}

#[tokio::test]
async fn unconfirmed_items_are_never_marked_as_sent() {
    let server = MockIr::spawn(|request| {
        let keys = request.keys();
        Reply::Json(
            200,
            serde_json::json!({ "results": [
                saved_result(0, &keys[0], "created"),
                saved_result(2, "someone-else", "created"),
                saved_result(5, "unknown", "created"),
            ]}),
        )
    });
    let mut harness = Harness::new(&server.base_url);
    harness.enqueue_many(3);

    let step = harness.batch(IrJobRetryFilter::RespectBackoff).await;

    assert_eq!((step.report.submitted, step.report.failed), (1, 2));
    assert!(step.server_failure);
    assert_eq!(harness.job(1).status, "succeeded");
    for local in 2..=3 {
        let job = harness.job(local);
        assert_eq!(job.status, "failed");
        assert!(job.last_error.contains("was not confirmed by the server"), "{}", job.last_error);
        assert!(
            !harness
                .boot
                .network_db
                .has_successful_ir_score_submission(
                    &harness.provider_key,
                    ACCOUNT,
                    IrJobKind::Score,
                    local
                )
                .unwrap()
        );
    }
    assert_eq!(harness.remote_for("remote-someone-else"), None);
}

#[tokio::test]
async fn too_large_requests_are_split_before_sending_again() {
    let server = MockIr::spawn(|request| {
        if request.keys().len() > 2 {
            Reply::Json(413, serde_json::json!({ "statusMessage": "Payload Too Large" }))
        } else {
            Reply::Json(200, all_created(request))
        }
    });
    let mut harness = Harness::new(&server.base_url);
    harness.enqueue_many(4);

    let step = harness.batch(IrJobRetryFilter::RespectBackoff).await;

    let sizes = server.requests().iter().map(|request| request.keys().len()).collect::<Vec<_>>();
    assert_eq!(sizes, [4, 2, 2]);
    assert_eq!(step.report.submitted, 4);
    // 413 による分割前の 4 件と分割後の 2 + 2 件を合わせた延べ送信件数をレート制御へ反映する。
    assert_eq!(step.sent_scores, 8);
}

#[tokio::test]
async fn an_item_too_large_for_a_batch_uses_the_single_api() {
    let server = MockIr::spawn(|request| {
        if request.is_batch() {
            Reply::Json(200, all_created(request))
        } else {
            let key = &request.keys()[0];
            Reply::Json(
                200,
                serde_json::json!({ "accepted": true, "score_id": format!("single-{key}"), "best_updated": true }),
            )
        }
    });
    let mut harness = Harness::new(&server.base_url);
    harness.enqueue(1, &sample_payload("key-1", false), 100);
    // `{"scores":[` と `]}` を足すと上限を超えるが、単曲 API の上限には収まる要素。
    let mut large = sample_payload("key-2", false);
    large.play_options.insert("padding".into(), serde_json::Value::String(String::new()));
    let base = serde_json::to_string(&large).unwrap().len();
    let target = IR_BATCH_MAX_BODY_BYTES - BATCH_PREFIX.len() - BATCH_SUFFIX.len() + 1;
    large
        .play_options
        .insert("padding".into(), serde_json::Value::String("x".repeat(target - base)));
    assert_eq!(serde_json::to_string(&large).unwrap().len(), target);
    harness.enqueue(2, &large, 100);
    harness.enqueue(3, &sample_payload("key-3", false), 100);

    let step = harness.batch(IrJobRetryFilter::RespectBackoff).await;

    let requests = server.requests();
    assert_eq!(requests.len(), 2);
    assert!(requests[0].is_batch());
    assert_eq!(requests[0].keys(), ["key-1", "key-3"]);
    assert_eq!(requests[1].path, "/api/v1/scores");
    assert_eq!(requests[1].keys(), ["key-2"]);
    assert!(requests[1].body.len() <= IR_BATCH_MAX_BODY_BYTES);
    assert_eq!(step.report.submitted, 3);
    assert_eq!(step.sent_scores, 3);
    assert_eq!(harness.remote_for("single-key-2"), Some(2));
}

// Simulate a concurrent local deletion during key registration, followed by an
// older server that only handles single submissions.
fn fallback_after_deletion(count: i64) -> (Harness, MockIr) {
    let path = Arc::new(Mutex::new(None::<std::path::PathBuf>));
    let db_path = Arc::clone(&path);
    let server = MockIr::spawn_all(move |request| {
        if request.path.starts_with("/api/v1/device-keys") {
            if let Some(path) = db_path.lock().unwrap().take() {
                let mut other = NetworkDatabase::open(&path).unwrap();
                assert_eq!(other.cancel_unsent_ir_jobs_for_local_scores(&[1]).unwrap(), 1);
            }
            Reply::Json(404, serde_json::json!({}))
        } else if request.is_batch() {
            Reply::Json(404, serde_json::json!({ "statusMessage": "Page not found" }))
        } else {
            assert_ne!(request.keys(), ["key-1"]);
            Reply::Json(
                200,
                serde_json::json!({
                    "accepted": true, "score_id": format!("single-{}", request.keys()[0]), "best_updated": true
                }),
            )
        }
    });
    let mut harness = Harness::new(&server.base_url);
    *path.lock().unwrap() = Some(harness.boot.profile_paths.network_db.clone());
    harness.enqueue_many(count);
    (harness, server)
}

#[tokio::test]
async fn single_fallback_keeps_the_skip_message_and_attempted_batch_spacing() {
    let (mut harness, server) = fallback_after_deletion(3);
    let step = harness.next_step().await;
    assert!(step.report.messages.iter().any(|msg| msg.contains("local score deleted")));
    assert!(!step.batch && step.unsupported);
    assert_eq!((step.jobs, step.report.processed, step.report.submitted), (1, 1, 1));
    assert_eq!(step.outcomes, [None]);
    let requests = server.requests();
    assert_eq!(requests[0].keys(), ["key-2", "key-3"]);
    assert_eq!(requests[1].keys(), ["key-2"]);
    assert_eq!(step.sent_scores, 2);
    assert_eq!(
        step.spacing(Duration::ZERO, IR_BATCH_SCORE_SPACING_MS, Duration::ZERO),
        Duration::from_millis(2 * IR_BATCH_SCORE_SPACING_MS)
    );
}

#[tokio::test]
async fn single_fallback_keeps_the_last_skip_when_the_backlog_becomes_empty() {
    let (mut harness, server) = fallback_after_deletion(1);
    let report = sync_pending_ir_jobs_batched(
        &mut harness.boot.network_db,
        &harness.boot.profile_paths.score_db,
        &harness.boot.profile_paths.root_dir,
        &harness.data.paths.logs_dir,
        &harness.ir_config,
        10,
    )
    .await
    .unwrap();
    assert_eq!(report.processed, 0);
    assert!(report.messages.iter().any(|msg| msg.contains("local score deleted")));
    assert!(server.requests().is_empty());
}

#[tokio::test]
async fn single_fallback_preserves_deletion_messages_during_manual_sync() {
    use crate::ir::manual::{IrManualSyncScope, IrSyncContext, sync_jobs};

    let (mut harness, _server) = fallback_after_deletion(2);
    let ctx = IrSyncContext {
        score_db: &harness.boot.profile_paths.score_db,
        profile_root: &harness.boot.profile_paths.root_dir,
        logs_dir: &harness.data.paths.logs_dir,
        ir_config: &harness.ir_config,
    };
    let (_tx, cancel) = tokio::sync::watch::channel(false);
    let result = sync_jobs(
        &ctx,
        &mut harness.boot.network_db,
        IrManualSyncScope::Any,
        2,
        &mut |_| {},
        &cancel,
    )
    .await
    .unwrap();
    assert_eq!(result.report.submitted, 1);
    assert!(result.report.messages.iter().any(|msg| msg.contains("local score deleted")));
}

async fn resend_two_failed_jobs(harness: &mut Harness) -> crate::ir::manual::IrManualResendReport {
    use crate::ir::manual::{IrSyncContext, resend_failed_jobs};

    for local in 1..=2 {
        let id = harness.job(local).id;
        harness.boot.network_db.mark_ir_score_job_failed(id, 101, "retry", None).unwrap();
    }
    let ctx = IrSyncContext {
        score_db: &harness.boot.profile_paths.score_db,
        profile_root: &harness.boot.profile_paths.root_dir,
        logs_dir: &harness.data.paths.logs_dir,
        ir_config: &harness.ir_config,
    };
    let (_tx, cancel) = tokio::sync::watch::channel(false);
    resend_failed_jobs(
        &ctx,
        &mut harness.boot.network_db,
        &harness.provider_key,
        ACCOUNT,
        &mut |_| {},
        &cancel,
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn single_fallback_preserves_deletion_messages_during_manual_resend() {
    let (mut harness, _server) = fallback_after_deletion(2);
    let report = resend_two_failed_jobs(&mut harness).await;
    assert_eq!((report.submitted, report.skipped_busy), (1, 1));
    assert!(report.messages.iter().any(|msg| msg.contains("local score deleted")));
}

#[tokio::test]
async fn single_fallback_only_resends_unfinished_jobs_after_a_partial_batch() {
    let server = MockIr::spawn(|request| {
        if !request.is_batch() {
            Reply::Json(
                200,
                serde_json::json!({ "accepted": true, "score_id": "single-2", "best_updated": true }),
            )
        } else if request.keys().len() == 2 {
            Reply::Json(413, serde_json::json!({}))
        } else if request.keys() == ["key-1"] {
            Reply::Json(200, all_created(request))
        } else {
            Reply::Json(404, serde_json::json!({ "statusMessage": "Page not found" }))
        }
    });
    let mut harness = Harness::new(&server.base_url);
    harness.enqueue_many(2);
    let report = resend_two_failed_jobs(&mut harness).await;
    assert_eq!((report.submitted, report.skipped_busy, report.failed), (2, 0, 0));
    let requests = server.requests();
    assert_eq!(requests.len(), 4);
    assert!(requests[..3].iter().all(Request::is_batch));
    assert!(!requests[3].is_batch());
    assert_eq!(requests[3].keys(), ["key-2"]);
}

#[tokio::test]
async fn old_servers_release_jobs_and_fall_back_to_single_submissions() {
    let server = MockIr::spawn(|request| {
        if request.is_batch() {
            Reply::Json(404, serde_json::json!({ "statusMessage": "Page not found" }))
        } else {
            let key = &request.keys()[0];
            Reply::Json(
                200,
                serde_json::json!({ "accepted": true, "score_id": format!("single-{key}"), "best_updated": true }),
            )
        }
    });
    let mut harness = Harness::new(&server.base_url);
    harness.enqueue_many(3);

    let step = harness.batch(IrJobRetryFilter::RespectBackoff).await;

    assert!(step.unsupported);
    assert_eq!((step.jobs, step.report.processed, step.report.failed), (0, 0, 0));
    assert!(!supports_batch_submission(&harness.provider));
    for local in 1..=3 {
        // 試行回数・再試行時刻を進めずに claim 前へ戻す。
        let job = harness.job(local);
        assert_eq!((job.status.as_str(), job.attempt_count, job.updated_at), ("pending", 0, 100));
    }

    // 以降はバッチ API を確かめ直さず、単曲 API で送る。
    for _ in 0..3 {
        let step = harness.next_step().await;
        assert!(!step.batch);
        assert_eq!((step.jobs, step.report.submitted), (1, 1));
    }
    let requests = server.requests();
    assert_eq!(requests.iter().filter(|request| request.is_batch()).count(), 1);
    assert_eq!(
        requests
            .iter()
            .filter(|request| request.path.starts_with("/api/v1/scores?")
                || request.path == "/api/v1/scores")
            .count(),
        3
    );
    for local in 1..=3 {
        assert_eq!(harness.job(local).status, "succeeded");
    }
}

#[tokio::test]
async fn background_batches_leave_fresh_jobs_to_the_result_screen() {
    let server = MockIr::spawn(|request| {
        if request.is_batch() {
            Reply::Json(200, all_created(request))
        } else {
            let key = &request.keys()[0];
            Reply::Json(
                200,
                serde_json::json!({ "accepted": true, "score_id": format!("single-{key}"), "best_updated": true }),
            )
        }
    });
    let mut harness = Harness::new(&server.base_url);
    harness.enqueue(1, &sample_payload("key-1", false), NOW - 1_000);
    harness.enqueue(2, &sample_payload("key-2", false), NOW - 10);
    harness.enqueue(3, &sample_payload("key-3", false), NOW - 900);

    let first = harness.next_step().await;
    assert!(first.batch);
    assert_eq!(first.jobs, 2);
    assert_eq!(harness.job(2).status, "pending");
    // 作成直後の job は、まとめて送らずに単曲 API（ランキング付きで送る経路と同じ）で送る。
    let second = harness.next_step().await;
    assert!(!second.batch);
    assert_eq!(second.report.submitted, 1);
    let requests = server.requests();
    assert_eq!(requests[0].keys(), ["key-1", "key-3"]);
    assert_eq!(requests[1].keys(), ["key-2"]);
}

#[tokio::test]
async fn manual_bulk_send_reports_batch_progress_and_resumes_after_cancel() {
    let server = MockIr::spawn(|request| Reply::Json(200, all_created(request)));
    let mut harness = Harness::new(&server.base_url);
    harness.enqueue_many(70);
    let ctx = crate::ir::manual::IrSyncContext {
        score_db: &harness.boot.profile_paths.score_db,
        profile_root: &harness.boot.profile_paths.root_dir,
        logs_dir: &harness.data.paths.logs_dir,
        ir_config: &harness.ir_config,
    };
    let scope = crate::ir::manual::IrManualSyncScope::Kind {
        provider_key: &harness.provider_key,
        account_id: ACCOUNT,
        kind: IrJobKind::Score,
    };
    let (cancel_tx, cancel) = tokio::sync::watch::channel(false);
    let mut events = Vec::new();
    let outcome = crate::ir::manual::sync_jobs(
        &ctx,
        &mut harness.boot.network_db,
        scope,
        70,
        &mut |event| {
            if matches!(event, crate::ir::manual::IrManualProgress::JobFinished { .. }) {
                cancel_tx.send_replace(true);
            }
            events.push(format!("{event:?}"));
        },
        &cancel,
    )
    .await
    .unwrap();

    assert!(outcome.cancelled);
    assert_eq!(outcome.report.submitted, 50);
    assert!(
        events.iter().any(|event| event.contains("BatchSyncing { first: 1, last: 50, limit: 70 }")),
        "{events:?}"
    );
    assert_eq!(server.requests().len(), 1);
    let pending = (1..=70).filter(|local| harness.job(*local).status == "pending").count();
    assert_eq!(pending, 20);

    // 中断後に再開すると、送っていない分だけを送る。
    let (_tx, cancel) = tokio::sync::watch::channel(false);
    let outcome = crate::ir::manual::sync_jobs(
        &ctx,
        &mut harness.boot.network_db,
        scope,
        20,
        &mut |_| {},
        &cancel,
    )
    .await
    .unwrap();
    assert_eq!(outcome.report.submitted, 20);
    let requests = server.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1].keys().len(), 20);
    assert!((1..=70).all(|local| harness.job(local).status == "succeeded"));
}

#[tokio::test]
async fn bulk_resend_stops_and_releases_claims_when_completion_cannot_be_saved() {
    let server = MockIr::spawn(|request| Reply::Json(200, all_created(request)));
    let mut harness = Harness::new(&server.base_url);
    harness.enqueue_many(51);
    let db = &harness.boot.network_db;
    db.conn()
        .execute_batch(
            "UPDATE ir_score_jobs SET status = 'failed', attempt_count = 1, updated_at = 100;
             -- 送信の記録（claim の時刻以降への更新）だけを失敗させ、claim 前に戻す更新は通す。
             CREATE TRIGGER fail_completion BEFORE UPDATE ON ir_score_jobs
             WHEN OLD.status = 'sending' AND NEW.updated_at >= OLD.updated_at
             BEGIN SELECT RAISE(ABORT, 'simulated completion failure'); END;",
        )
        .unwrap();
    let ctx = crate::ir::manual::IrSyncContext {
        score_db: &harness.boot.profile_paths.score_db,
        profile_root: &harness.boot.profile_paths.root_dir,
        logs_dir: &harness.data.paths.logs_dir,
        ir_config: &harness.ir_config,
    };
    let (_tx, cancel) = tokio::sync::watch::channel(false);

    let error = crate::ir::manual::resend_failed_jobs(
        &ctx,
        &mut harness.boot.network_db,
        &harness.provider_key,
        ACCOUNT,
        &mut |_| {},
        &cancel,
    )
    .await
    .unwrap_err();

    // 送信状態を確定できなかったら、次のバッチ（51件目）へ進まずに止める。
    assert!(format!("{error:#}").contains("simulated completion failure"), "{error:#}");
    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].keys().len(), 50);
    // claim した job は送信中のまま残さず、試行回数を進めずに claim 前へ戻す。
    for local in 1..=51 {
        let job = harness.job(local);
        assert_eq!(
            (job.status.as_str(), job.attempt_count, job.updated_at),
            ("failed", 1, 100),
            "job {local}"
        );
    }

    // 再開すると同じ key と payload で送り直す（サーバーに保存済みなら existing になる）。
    harness.boot.network_db.conn().execute_batch("DROP TRIGGER fail_completion;").unwrap();
    let (_tx, cancel) = tokio::sync::watch::channel(false);
    let report = crate::ir::manual::resend_failed_jobs(
        &ctx,
        &mut harness.boot.network_db,
        &harness.provider_key,
        ACCOUNT,
        &mut |_| {},
        &cancel,
    )
    .await
    .unwrap();
    assert_eq!((report.submitted, report.failed), (51, 0));
    let requests = server.requests();
    assert_eq!(requests[1].body, requests[0].body);
    assert!((1..=51).all(|local| harness.job(local).status == "succeeded"));
}

#[tokio::test]
async fn deleted_scores_become_ineligible_and_are_not_resent() {
    let server = MockIr::spawn(|request| {
        let keys = request.keys();
        Reply::Json(
            200,
            serde_json::json!({ "results": [
                saved_result(0, &keys[0], "created"),
                rejected_result(1, &keys[1], "rejected", 410, "SCORE_DELETED"),
            ]}),
        )
    });
    let mut harness = Harness::new(&server.base_url);
    harness.enqueue_many(2);

    let step = harness.batch(IrJobRetryFilter::RespectBackoff).await;

    assert_eq!((step.report.submitted, step.report.failed), (1, 1));
    assert!(!step.server_failure && !step.should_stop());
    assert_eq!(harness.job(1).status, "succeeded");
    // 本人が Web から削除した投稿は、単曲送信と同じく送信の対象から外す。
    let deleted = harness.job(2);
    assert_eq!(deleted.status, "ineligible");
    assert_eq!(deleted.next_attempt_at, crate::storage::network_db::IR_JOB_NO_AUTO_RETRY_AT);
    assert!(deleted.last_error.contains("SCORE_DELETED"), "{}", deleted.last_error);

    // 自動の送信にも、失敗分の一括再送にも含めない。
    assert_eq!(harness.next_step().await.jobs, 0);
    let ctx = crate::ir::manual::IrSyncContext {
        score_db: &harness.boot.profile_paths.score_db,
        profile_root: &harness.boot.profile_paths.root_dir,
        logs_dir: &harness.data.paths.logs_dir,
        ir_config: &harness.ir_config,
    };
    let (_tx, cancel) = tokio::sync::watch::channel(false);
    let report = crate::ir::manual::resend_failed_jobs(
        &ctx,
        &mut harness.boot.network_db,
        &harness.provider_key,
        ACCOUNT,
        &mut |_| {},
        &cancel,
    )
    .await
    .unwrap();
    assert_eq!(report.targeted, 0);
    assert_eq!(server.requests().len(), 1);
}

// ---------------------------------------------------------------------------
// ローカルスコア削除（#215）との統合・混在バッチ競合
// ---------------------------------------------------------------------------

fn seed_score_history_row(
    score_db: &crate::storage::score_db::ScoreDatabase,
    sha: [u8; 32],
) -> i64 {
    let sha_hex = crate::storage::common::hash_to_hex(&sha);
    score_db
        .conn()
        .execute(
            "INSERT INTO score_history (
                chart_sha256, ln_policy, double_option, rule_mode, played_at, clear_type,
                gauge_type, total_notes, ex_score, bp, cb, max_combo,
                fast_pgreat, slow_pgreat, fast_great, slow_great, fast_good, slow_good,
                fast_bad, slow_bad, fast_poor, slow_poor, fast_empty_poor, slow_empty_poor,
                arrange, arrange_2p, gauge_option, assist_mask, autoplay, replay_path,
                course_score_id
             ) VALUES (
                ?1, 'AutoLn', 'None', 'Standard', 1000, 'Normal', 'Normal', 100, 150, 5, 3, 50,
                0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
                'Normal', 'Normal', 'Normal', 0, 0, '', NULL
             )",
            rusqlite::params![sha_hex],
        )
        .unwrap();
    score_db.conn().last_insert_rowid()
}

fn submission_count_for_local_score(db: &NetworkDatabase, local_score_id: i64) -> i64 {
    db.conn()
        .query_row(
            "SELECT COUNT(*) FROM ir_score_submissions WHERE local_score_id = ?1",
            [local_score_id],
            |row| row.get(0),
        )
        .unwrap()
}

#[tokio::test]
async fn batch_reconciles_outbox_and_respects_profile_delete_lock_before_claim() {
    use crate::storage::score_db::{
        ChartScoreDeleteScope, LOCAL_SCORE_DELETE_LOCK_FILE, ScoreDatabase,
    };

    let server = MockIr::spawn(|request| Reply::Json(200, all_created(request)));
    let mut harness = Harness::new(&server.base_url);

    let sha1 = [0x11; 32];
    let sha2 = [0x22; 32];
    let sha3 = [0x33; 32];
    let sha4 = [0x44; 32];
    let (h1, h2, h3, h4) = {
        let mut score_db = ScoreDatabase::open(&harness.boot.profile_paths.score_db).unwrap();
        let h1 = seed_score_history_row(&score_db, sha1);
        let h2 = seed_score_history_row(&score_db, sha2);
        let h3 = seed_score_history_row(&score_db, sha3);
        let h4 = seed_score_history_row(&score_db, sha4);
        // Phase 2 コミット直後のクラッシュを模擬: score.db の outbox だけ残り network.db は未反映。
        let deleted = score_db
            .delete_chart_scores(ChartScoreDeleteScope::AllBuckets { chart_sha256: sha1 })
            .unwrap();
        assert_eq!(deleted.deleted_history_ids, vec![h1]);
        assert_eq!(score_db.pending_deleted_score_history_ids().unwrap(), vec![h1]);
        (h1, h2, h3, h4)
    };

    // 1. バッチ claim 前の outbox 復旧: 削除済み h1 を物理削除して除外し、混在する h2 のみ送る。
    harness.enqueue(h1, &sample_payload(&format!("key-{h1}"), false), 100);
    harness.enqueue(h2, &sample_payload(&format!("key-{h2}"), false), 100);
    let step1 = harness.batch(IrJobRetryFilter::RespectBackoff).await;
    assert_eq!((step1.report.submitted, step1.report.failed), (1, 0));
    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].keys(), [format!("key-{h2}")]);
    assert!(harness.boot.network_db.is_local_score_deleted(h1).unwrap());
    assert!(
        harness
            .boot
            .network_db
            .ir_score_jobs_for_local_score(IrJobKind::Score, h1)
            .unwrap()
            .is_empty()
    );
    assert_eq!(harness.job(h2).status, "succeeded");
    let score_db = ScoreDatabase::open(&harness.boot.profile_paths.score_db).unwrap();
    assert!(score_db.pending_deleted_score_history_ids().unwrap().is_empty());
    drop(score_db);

    // 2. プロファイル単位の削除ロック保持中は Phase 1 の 'pending' マーカーを戻さず、
    //    h3 を claim 対象から外して混在する h4 のみバッチ送信する。
    let h3_job_id = harness.enqueue(h3, &sample_payload(&format!("key-{h3}"), false), 100);
    harness
        .boot
        .network_db
        .conn()
        .execute(
            "UPDATE ir_score_jobs
             SET status = 'failed', attempt_count = 2, updated_at = 250, next_attempt_at = 500
             WHERE id = ?1",
            [h3_job_id],
        )
        .unwrap();
    harness.enqueue(h4, &sample_payload(&format!("key-{h4}"), false), 100);

    let lock_path =
        harness.boot.profile_paths.score_db.with_file_name(LOCAL_SCORE_DELETE_LOCK_FILE);
    let external_lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .unwrap();
    external_lock.lock().unwrap();
    harness.boot.network_db.prepare_delete_local_scores(&[h3]).unwrap();

    let step2 = harness.batch(IrJobRetryFilter::RespectBackoff).await;
    assert_eq!((step2.report.submitted, step2.report.failed), (1, 0));
    let requests = server.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1].keys(), [format!("key-{h4}")]);
    assert!(harness.boot.network_db.is_local_score_delete_pending(h3).unwrap());
    let paused_h3 = harness.job(h3);
    assert_eq!(
        (paused_h3.status.as_str(), paused_h3.attempt_count, paused_h3.updated_at),
        ("failed", 2, 250)
    );
    assert_eq!(harness.job(h4).status, "succeeded");

    // 3. ロック解放後（score.db コミット前のクラッシュ復旧）は次のバッチ claim 前に 'pending' を
    //    取り消し、attempt_count 等を保持したまま h3 を再開して送信する。
    drop(external_lock);
    let step3 = harness.batch(IrJobRetryFilter::RespectBackoff).await;
    assert_eq!((step3.report.submitted, step3.report.failed), (1, 0));
    let requests = server.requests();
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[2].keys(), [format!("key-{h3}")]);
    assert!(!harness.boot.network_db.is_local_score_delete_pending(h3).unwrap());
    assert_eq!(harness.job(h3).status, "succeeded");
}

#[test]
fn paused_release_uses_the_batch_claim_time_instead_of_the_previous_snapshot() {
    let mut harness = Harness::new("http://127.0.0.1:1");
    harness.enqueue_many(1);
    let db = &mut harness.boot.network_db;
    db.claim_pending_ir_score_jobs(100, 1, false).unwrap();
    let stale = db.claim_pending_ir_score_jobs(401, 1, false).unwrap().remove(0);
    let current = db.claim_pending_ir_score_jobs(702, 1, false).unwrap().remove(0);
    assert_eq!((current.status.as_str(), current.updated_at), ("sending", 401));
    db.prepare_delete_local_scores(&[1]).unwrap();
    let mut report = IrSyncReport::default();
    assert!(!check_and_handle_batch_job_delete_state(db, &stale, 401, 710, &mut report).unwrap());
    let active = db.ir_score_jobs_for_local_score(IrJobKind::Score, 1).unwrap().remove(0);
    assert_eq!((active.status.as_str(), active.updated_at), ("sending", 702));
    assert!(!check_and_handle_batch_job_delete_state(db, &current, 702, 711, &mut report).unwrap());
    assert_eq!(harness.job(1).status, "pending");
}

#[tokio::test]
async fn mixed_batch_skips_deleted_and_paused_jobs_after_device_key_registration() {
    let network_db_path: Arc<Mutex<Option<std::path::PathBuf>>> = Arc::new(Mutex::new(None));
    let hook_db_path = Arc::clone(&network_db_path);
    let server = MockIr::spawn_all(move |request| {
        if request.path == "/api/v1/device-keys" {
            // device key 登録の非同期準備中に、混在バッチ内の 1 を確定削除、2・3 を一時停止する。
            let db_path = hook_db_path.lock().unwrap().clone().expect("db path set");
            let mut other_db = NetworkDatabase::open(&db_path).unwrap();
            for local_score_id in 1..=4 {
                let jobs = other_db
                    .ir_score_jobs_for_local_score(IrJobKind::Score, local_score_id)
                    .unwrap();
                assert_eq!(jobs[0].status, "sending", "job {local_score_id} should be claimed");
            }
            assert_eq!(other_db.cancel_unsent_ir_jobs_for_local_scores(&[1]).unwrap(), 1);
            other_db.prepare_delete_local_scores(&[2, 3]).unwrap();
            Reply::Json(200, serde_json::json!({ "id": "dev-key-1" }))
        } else if request.is_batch() {
            Reply::Json(200, all_created(request))
        } else {
            panic!("unexpected request: {request:?}");
        }
    });

    let mut harness = Harness::new(&server.base_url);
    *network_db_path.lock().unwrap() = Some(harness.boot.profile_paths.network_db.clone());
    harness.enqueue_many(4);
    let job2_id = harness.job(2).id;
    let job3_id = harness.job(3).id;
    harness
        .boot
        .network_db
        .conn()
        .execute(
            "UPDATE ir_score_jobs
             SET status = 'failed', attempt_count = 2, updated_at = 123, next_attempt_at = 500
             WHERE id = ?1",
            [job2_id],
        )
        .unwrap();
    // 期限切れの sending リースを reclaim したケースも混ぜる。
    harness
        .boot
        .network_db
        .conn()
        .execute(
            "UPDATE ir_score_jobs
             SET status = 'sending', attempt_count = 1, updated_at = 100, next_attempt_at = 500
             WHERE id = ?1",
            [job3_id],
        )
        .unwrap();

    let step = harness.batch(IrJobRetryFilter::RespectBackoff).await;

    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].keys(), ["key-4"]);
    // 署名（evidence）付与が実際に実行され、生存ジョブ 4 のみに載って送信されていることを確認する。
    let body: serde_json::Value = serde_json::from_str(&requests[0].body).unwrap();
    let evidence = &body["scores"][0]["evidence"];
    assert_eq!(evidence["public_key_id"], "dev-key-1");
    assert!(evidence["client_signature"].as_str().is_some_and(|sig| !sig.is_empty()));
    assert_eq!(
        (step.jobs, step.sent_scores, step.report.submitted, step.report.failed),
        (1, 1, 1, 0)
    );

    // 1: 確定削除されジョブは消滅。
    assert!(harness.boot.network_db.is_local_score_deleted(1).unwrap());
    assert!(
        harness
            .boot
            .network_db
            .ir_score_jobs_for_local_score(IrJobKind::Score, 1)
            .unwrap()
            .is_empty()
    );
    // 2: 一時停止中は claim 前の状態（failed / attempt_count=2 / updated_at=123）へリース解放。
    assert!(harness.boot.network_db.is_local_score_delete_pending(2).unwrap());
    let job2 = harness.job(2);
    assert_eq!((job2.status.as_str(), job2.attempt_count, job2.updated_at), ("failed", 2, 123));
    // 3: stale sending から reclaim された一時停止ジョブも sending に残さず failed へリース解放。
    assert!(harness.boot.network_db.is_local_score_delete_pending(3).unwrap());
    let job3 = harness.job(3);
    assert_eq!((job3.status.as_str(), job3.attempt_count), ("failed", 1));
    // 4: 正常に送信完了。
    assert_eq!(harness.job(4).status, "succeeded");
    assert_eq!(harness.remote_for("remote-key-4"), Some(4));
}

#[tokio::test]
async fn mixed_batch_rechecks_deletions_before_transient_retry_and_split_groups() {
    // Part A: 一時障害 (503) の再試行直前に確定削除・一時停止された要素を除外し、残りのみ再送する。
    let retry_db_path: Arc<Mutex<Option<std::path::PathBuf>>> = Arc::new(Mutex::new(None));
    let hook_retry_db = Arc::clone(&retry_db_path);
    let mut attempts = 0_u32;
    let server_retry = MockIr::spawn(move |request| {
        attempts += 1;
        if attempts == 1 {
            let db_path = hook_retry_db.lock().unwrap().clone().expect("db path set");
            let mut other_db = NetworkDatabase::open(&db_path).unwrap();
            assert_eq!(other_db.cancel_unsent_ir_jobs_for_local_scores(&[1]).unwrap(), 1);
            other_db.prepare_delete_local_scores(&[2]).unwrap();
            Reply::Json(503, serde_json::json!({ "statusMessage": "Service Unavailable" }))
        } else {
            Reply::Json(200, all_created(request))
        }
    });
    let mut harness = Harness::new(&server_retry.base_url);
    *retry_db_path.lock().unwrap() = Some(harness.boot.profile_paths.network_db.clone());
    harness.enqueue_many(3);
    let job2_id = harness.job(2).id;
    harness
        .boot
        .network_db
        .conn()
        .execute(
            "UPDATE ir_score_jobs
             SET status = 'failed', attempt_count = 1, updated_at = 200, next_attempt_at = 100
             WHERE id = ?1",
            [job2_id],
        )
        .unwrap();

    let step = harness.batch(IrJobRetryFilter::RespectBackoff).await;
    let requests = server_retry.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].keys(), ["key-1", "key-2", "key-3"]);
    assert_eq!(requests[1].keys(), ["key-3"]);
    assert_eq!((step.report.submitted, step.report.failed), (1, 0));
    // 初回 3 件 (503) + 再試行 1 件 (200) の延べ 4 件を計上する。
    assert_eq!(step.sent_scores, 4);
    assert!(
        harness
            .boot
            .network_db
            .ir_score_jobs_for_local_score(IrJobKind::Score, 1)
            .unwrap()
            .is_empty()
    );
    let job2 = harness.job(2);
    assert_eq!((job2.status.as_str(), job2.attempt_count, job2.updated_at), ("failed", 1, 200));
    assert_eq!(harness.job(3).status, "succeeded");

    // Part B: 413 分割後の後続グループ送信直前に全要素が削除・一時停止された場合は要求を送らない。
    let split_db_path: Arc<Mutex<Option<std::path::PathBuf>>> = Arc::new(Mutex::new(None));
    let hook_split_db = Arc::clone(&split_db_path);
    let server_split = MockIr::spawn(move |request| {
        let keys = request.keys();
        if keys.len() > 2 {
            Reply::Json(413, serde_json::json!({ "statusMessage": "Payload Too Large" }))
        } else {
            if keys == ["key-1", "key-2"] {
                let db_path = hook_split_db.lock().unwrap().clone().expect("db path set");
                let mut other_db = NetworkDatabase::open(&db_path).unwrap();
                assert_eq!(other_db.cancel_unsent_ir_jobs_for_local_scores(&[3]).unwrap(), 1);
                other_db.prepare_delete_local_scores(&[4]).unwrap();
            }
            Reply::Json(200, all_created(request))
        }
    });
    let mut harness = Harness::new(&server_split.base_url);
    *split_db_path.lock().unwrap() = Some(harness.boot.profile_paths.network_db.clone());
    harness.enqueue_many(4);

    let step = harness.batch(IrJobRetryFilter::RespectBackoff).await;
    let requests = server_split.requests();
    assert_eq!(requests.len(), 2, "second split group must not be sent after delete/pause");
    assert_eq!(requests[0].keys(), ["key-1", "key-2", "key-3", "key-4"]);
    assert_eq!(requests[1].keys(), ["key-1", "key-2"]);
    assert_eq!((step.report.submitted, step.report.failed), (2, 0));
    // 分割前 4 件 (413) + 前半グループ 2 件 (200) の延べ 6 件を計上する（後半グループは未送信）。
    assert_eq!(step.sent_scores, 6);
    assert_eq!(harness.job(1).status, "succeeded");
    assert_eq!(harness.job(2).status, "succeeded");
    assert!(
        harness
            .boot
            .network_db
            .ir_score_jobs_for_local_score(IrJobKind::Score, 3)
            .unwrap()
            .is_empty()
    );
    let job4 = harness.job(4);
    assert_eq!((job4.status.as_str(), job4.attempt_count, job4.updated_at), ("pending", 0, 100));
    assert!(harness.boot.network_db.is_local_score_delete_pending(4).unwrap());
}

#[tokio::test]
async fn oversized_single_fallback_skips_deleted_and_paused_items_before_send() {
    let network_db_path: Arc<Mutex<Option<std::path::PathBuf>>> = Arc::new(Mutex::new(None));
    let hook_db_path = Arc::clone(&network_db_path);
    let server = MockIr::spawn(move |request| {
        if request.is_batch() {
            // バッチ要求中に、後続の単曲フォールバック対象 2 を削除、3 を一時停止する。
            let db_path = hook_db_path.lock().unwrap().clone().expect("db path set");
            let mut other_db = NetworkDatabase::open(&db_path).unwrap();
            assert_eq!(other_db.cancel_unsent_ir_jobs_for_local_scores(&[2]).unwrap(), 1);
            other_db.prepare_delete_local_scores(&[3]).unwrap();
            Reply::Json(200, all_created(request))
        } else {
            panic!("oversized deleted/paused items must not be submitted: {request:?}");
        }
    });
    let mut harness = Harness::new(&server.base_url);
    *network_db_path.lock().unwrap() = Some(harness.boot.profile_paths.network_db.clone());
    harness.enqueue(1, &sample_payload("key-1", false), 100);
    for local_score_id in [2, 3] {
        let mut large = sample_payload(&format!("key-{local_score_id}"), false);
        large.play_options.insert("padding".into(), serde_json::Value::String(String::new()));
        let base = serde_json::to_string(&large).unwrap().len();
        let target = IR_BATCH_MAX_BODY_BYTES - BATCH_PREFIX.len() - BATCH_SUFFIX.len() + 1;
        large
            .play_options
            .insert("padding".into(), serde_json::Value::String("x".repeat(target - base)));
        harness.enqueue(local_score_id, &large, 100);
    }

    let step = harness.batch(IrJobRetryFilter::RespectBackoff).await;

    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].is_batch());
    assert_eq!(requests[0].keys(), ["key-1"]);
    assert_eq!((step.report.submitted, step.report.failed), (1, 0));
    assert_eq!(step.sent_scores, 1);
    assert_eq!(harness.job(1).status, "succeeded");
    assert!(
        harness
            .boot
            .network_db
            .ir_score_jobs_for_local_score(IrJobKind::Score, 2)
            .unwrap()
            .is_empty()
    );
    let job3 = harness.job(3);
    assert_eq!((job3.status.as_str(), job3.attempt_count, job3.updated_at), ("pending", 0, 100));
    assert!(harness.boot.network_db.is_local_score_delete_pending(3).unwrap());
}

#[tokio::test]
async fn in_flight_batch_completion_skips_submissions_replay_and_attestation_for_deleted_items() {
    let network_db_path: Arc<Mutex<Option<std::path::PathBuf>>> = Arc::new(Mutex::new(None));
    let hook_db_path = Arc::clone(&network_db_path);
    let server = MockIr::spawn(move |request| {
        assert!(request.is_batch());
        // バッチ HTTP 送信中（in-flight）に 1 を確定削除、2 を一時停止し、3 は生存のまま残す。
        let db_path = hook_db_path.lock().unwrap().clone().expect("db path set");
        let mut other_db = NetworkDatabase::open(&db_path).unwrap();
        assert_eq!(other_db.cancel_unsent_ir_jobs_for_local_scores(&[1]).unwrap(), 1);
        other_db.prepare_delete_local_scores(&[2]).unwrap();
        Reply::Json(200, all_created(request))
    });

    let mut harness = Harness::new(&server.base_url);
    *network_db_path.lock().unwrap() = Some(harness.boot.profile_paths.network_db.clone());
    for local_score_id in 1..=3 {
        harness.enqueue(
            local_score_id,
            &sample_payload(&format!("key-{local_score_id}"), true),
            100,
        );
    }

    let step = harness.batch(IrJobRetryFilter::RespectBackoff).await;
    assert_eq!(step.report.failed, 0);

    // 後付け署名（attestation）ジョブ投入を実行しても、削除・一時停止分は生成されない。
    let enqueued_attestations = harness
        .boot
        .network_db
        .enqueue_ir_score_attestation_jobs(&harness.provider_key, ACCOUNT, NOW + 1)
        .unwrap();
    assert_eq!(enqueued_attestations, 1);

    // 3（生存）: score 成功・submission・成功台帳・replay job・attestation job がすべて作成される。
    assert_eq!(harness.job(3).status, "succeeded");
    assert_eq!(submission_count_for_local_score(&harness.boot.network_db, 3), 1);
    assert!(
        harness
            .boot
            .network_db
            .has_successful_ir_score_submission(&harness.provider_key, ACCOUNT, IrJobKind::Score, 3)
            .unwrap()
    );
    assert_eq!(harness.remote_for("remote-key-3"), Some(3));
    assert_eq!(
        harness.boot.network_db.ir_score_jobs_for_local_score(IrJobKind::Replay, 3).unwrap().len(),
        1
    );
    assert_eq!(
        harness
            .boot
            .network_db
            .ir_score_jobs_for_local_score(IrJobKind::Attestation, 3)
            .unwrap()
            .len(),
        1
    );

    // 1（確定削除）: score / replay / attestation ジョブ・submission・成功台帳のいずれも作られない。
    for kind in [IrJobKind::Score, IrJobKind::Replay, IrJobKind::Attestation] {
        assert!(
            harness.boot.network_db.ir_score_jobs_for_local_score(kind, 1).unwrap().is_empty(),
            "deleted score 1 must have no {kind:?} job"
        );
    }
    assert_eq!(submission_count_for_local_score(&harness.boot.network_db, 1), 0);
    assert!(
        !harness
            .boot
            .network_db
            .has_successful_ir_score_submission(&harness.provider_key, ACCOUNT, IrJobKind::Score, 1)
            .unwrap()
    );
    assert_eq!(harness.remote_for("remote-key-1"), None);

    // 2（Phase 1 一時停止）: submission・台帳・replay・attestation は作られず、Phase 3 で綺麗に消せる。
    assert_eq!(submission_count_for_local_score(&harness.boot.network_db, 2), 0);
    assert!(
        !harness
            .boot
            .network_db
            .has_successful_ir_score_submission(&harness.provider_key, ACCOUNT, IrJobKind::Score, 2)
            .unwrap()
    );
    assert!(
        harness
            .boot
            .network_db
            .ir_score_jobs_for_local_score(IrJobKind::Replay, 2)
            .unwrap()
            .is_empty()
    );
    assert!(
        harness
            .boot
            .network_db
            .ir_score_jobs_for_local_score(IrJobKind::Attestation, 2)
            .unwrap()
            .is_empty()
    );
    assert_ne!(harness.job(2).status, "succeeded");
    assert_eq!(harness.boot.network_db.cancel_unsent_ir_jobs_for_local_scores(&[2]).unwrap(), 1);
    assert!(
        harness
            .boot
            .network_db
            .ir_score_jobs_for_local_score(IrJobKind::Score, 2)
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn transient_retry_all_skipped_preserves_initial_attempt_sent_scores() {
    let network_db_path: Arc<Mutex<Option<std::path::PathBuf>>> = Arc::new(Mutex::new(None));
    let hook_db_path = Arc::clone(&network_db_path);
    let mut attempts = 0_u32;
    let server = MockIr::spawn(move |request| {
        attempts += 1;
        assert_eq!(attempts, 1, "retry must not be sent after all items are deleted or paused");
        assert_eq!(request.keys(), ["key-1", "key-2"]);
        let db_path = hook_db_path.lock().unwrap().clone().expect("db path set");
        let mut other_db = NetworkDatabase::open(&db_path).unwrap();
        assert_eq!(other_db.cancel_unsent_ir_jobs_for_local_scores(&[1]).unwrap(), 1);
        other_db.prepare_delete_local_scores(&[2]).unwrap();
        Reply::Json(503, serde_json::json!({ "statusMessage": "Service Unavailable" }))
    });

    let mut harness = Harness::new(&server.base_url);
    *network_db_path.lock().unwrap() = Some(harness.boot.profile_paths.network_db.clone());
    harness.enqueue_many(2);
    let job2_id = harness.job(2).id;
    harness
        .boot
        .network_db
        .conn()
        .execute(
            "UPDATE ir_score_jobs
             SET status = 'failed', attempt_count = 1, updated_at = 200, next_attempt_at = 100
             WHERE id = ?1",
            [job2_id],
        )
        .unwrap();

    let step = harness.batch(IrJobRetryFilter::RespectBackoff).await;

    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].keys(), ["key-1", "key-2"]);
    assert_eq!((step.jobs, step.report.submitted, step.report.failed), (0, 0, 0));
    assert!(!step.server_failure);
    // 再試行前に全要素が削除・一時停止で AllSkipped になっても、初回 HTTP 送信分の 2 件は保持する。
    assert_eq!(step.sent_scores, 2);
    assert_eq!(
        step.spacing(Duration::from_millis(200), IR_BATCH_SCORE_SPACING_MS, Duration::ZERO),
        Duration::from_millis(2 * IR_BATCH_SCORE_SPACING_MS)
    );
    assert!(
        harness
            .boot
            .network_db
            .ir_score_jobs_for_local_score(IrJobKind::Score, 1)
            .unwrap()
            .is_empty()
    );
    let job2 = harness.job(2);
    assert_eq!((job2.status.as_str(), job2.attempt_count, job2.updated_at), ("failed", 1, 200));
    assert!(harness.boot.network_db.is_local_score_delete_pending(2).unwrap());
}
