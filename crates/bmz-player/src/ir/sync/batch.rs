//! BMZ IR への score job のバッチ送信 (`POST /api/v1/scores/batch`)。
//!
//! キュー上の処理単位（1回の claim）と HTTP の送信単位（本文 256 KiB 以下の要求）を分ける。
//! 各 job の成功・失敗は単曲 API と同じ `JobCompletion` で記録する。応答で保存を確認できなかった
//! job は成功にせず、同じ idempotency key と payload で後から送り直す。

use std::collections::{HashMap, VecDeque};
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use super::*;
use crate::ir::bmz_official::{IR_BATCH_REQUEST_TIMEOUT, IrBatchHttpResult};
use crate::ir::types::{IrBatchScoreError, IrBatchScoreResult};
use crate::storage::network_db::IrScoreBatchClaim;

/// 1要求のスコア数の上限。サーバーの `MAX_BATCH_SCORES` と合わせる。
pub const IR_BATCH_MAX_SCORES: u32 = 50;
/// 1要求の本文の上限。サーバーの `MAX_REQUEST_BODY_BYTES` と合わせ、`{"scores":[...]}` を含めて数える。
pub const IR_BATCH_MAX_BODY_BYTES: usize = 256 * 1024;
/// 手動の一括送信で、送ったスコア1件あたりに空ける時間（1分あたり最大 375 件）。
///
/// サーバーの上限（15分 6000 件）と短時間の上限（1分 1000 件）を下回る。
pub const IR_BATCH_SCORE_SPACING_MS: u64 = 160;
/// 常駐同期・結果画面の backlog で、送ったスコア1件あたりに空ける時間（1分あたり最大 250 件）。
/// 手動の一括送信より遅くし、今回のプレイを送る分の予算を残す。
pub const IR_BACKGROUND_BATCH_SCORE_SPACING_MS: u64 = 240;
/// 作成からこの秒数以内の job は、常駐同期・結果画面の backlog でまとめて送らない。
/// 結果画面がランキング付きの単曲 API で送る今回分を、ランキング無しで先に送らないため。
pub const IR_BATCH_FRESH_JOB_SECONDS: i64 = 120;
/// バッチ API の無いサーバーへ単曲 API で送り続ける時間。過ぎたら一度だけ確かめ直す。
const UNSUPPORTED_RECHECK_AFTER: Duration = Duration::from_secs(60 * 60);
/// 通信断・5xx で同じ要求を送る回数（最初の送信を含む）。同じ key なので二重登録にはならない。
const TRANSIENT_ATTEMPTS: u32 = 3;
const TRANSIENT_RETRY_DELAY: Duration =
    if cfg!(test) { Duration::from_millis(10) } else { Duration::from_secs(2) };
/// claim してから新しい要求を始めてよい時間。claim の期限（300 秒）までに、最後の要求
/// （`IR_BATCH_REQUEST_TIMEOUT`）を終える。過ぎたら残りは送らずに戻し、次の claim で送る。
const CLAIM_SEND_BUDGET: Duration = Duration::from_secs(180);
const _: () = assert!(
    CLAIM_SEND_BUDGET.as_secs() + IR_BATCH_REQUEST_TIMEOUT.as_secs()
        < crate::storage::network_db::IR_JOB_SENDING_STALE_AFTER_SECONDS as u64
);
const SCORE_LABEL: &str = "BMZ IR score submission";
const BATCH_PREFIX: &str = "{\"scores\":[";
const BATCH_SUFFIX: &str = "]}";

static UNSUPPORTED_ORIGINS: LazyLock<Mutex<HashMap<String, Instant>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// バッチ送信の1回分（claim 1回）の結果。
#[derive(Debug, Default)]
pub struct IrBatchStep {
    pub report: IrSyncReport,
    /// バッチで処理した結果かどうか。単曲APIに切り替えた後は `false`。
    pub batch: bool,
    /// 処理した job 数。0 ならまとめて送れる job が無かった（または送らずに戻した）。
    pub jobs: u32,
    /// HTTP で送った延べスコア数（再試行・413 分割での再送を含む）。次の要求までの間隔に使う。
    pub sent_scores: u32,
    /// サーバーがバッチ API に対応していなかった。
    pub unsupported: bool,
    /// バッチ送信の終了時に、未処理のままキューに戻した job の ID。
    pub released_job_ids: Vec<i64>,
    /// 通信断・5xx・応答の欠落などで、保存を確認できなかった job がある。
    /// サーバー障害の疑いがあるため、一括送信はここで止める。
    pub server_failure: bool,
    /// 送信順の job ごとの結果（`None` は成功）。連続失敗の判定に使う。
    pub outcomes: Vec<Option<IrSyncFailureClass>>,
}

impl IrBatchStep {
    /// 次の要求までに空ける時間。バッチは送ったスコア数に比例させ、単曲は `request_spacing`。
    pub fn spacing(
        &self,
        request_spacing: Duration,
        score_spacing_ms: u64,
        elapsed: Duration,
    ) -> Duration {
        let per_scores =
            Duration::from_millis(score_spacing_ms.saturating_mul(u64::from(self.sent_scores)));
        request_spacing.max(per_scores.saturating_sub(elapsed))
    }

    /// 429 の `Retry-After`（秒）。複数あれば最も長いもの。
    pub fn retry_after(&self) -> Option<Duration> {
        self.report
            .failures
            .iter()
            .filter_map(|failure| match failure.class {
                IrSyncFailureClass::RateLimited { retry_after_seconds } => retry_after_seconds,
                _ => None,
            })
            .max()
            .map(Duration::from_secs)
    }

    /// 認証・アカウント制限・429・サーバー障害で、以降の送信も同じ理由で失敗する。
    pub fn should_stop(&self) -> bool {
        self.server_failure
            || self.report.failures.iter().any(|failure| match failure.class {
                IrSyncFailureClass::Unauthorized | IrSyncFailureClass::RateLimited { .. } => true,
                IrSyncFailureClass::Moderated(code) => code.is_account_level(),
                IrSyncFailureClass::Job | IrSyncFailureClass::Transient => false,
            })
    }
}

/// バッチで claim する job の範囲。
#[derive(Debug, Clone, Copy)]
pub struct IrBatchScope<'a> {
    /// `Some` なら、この provider/account の job だけ。
    pub account: Option<(&'a str, &'a str)>,
    pub retry: IrJobRetryFilter,
    /// claim する最大件数（`IR_BATCH_MAX_SCORES` で頭打ち）。
    pub limit: u32,
    /// `Some` なら、この時刻より後に作られた job を含めない。
    pub created_at_or_before: Option<i64>,
    /// `Some` なら、この job ID だけ。
    pub job_ids: Option<&'a [i64]>,
}

/// BMZ IR の provider か。BMS-IR・rianIR にはバッチ送信を使わない。
/// バッチ API の無いサーバーと分かった origin は、しばらく対象から外す。
pub fn supports_batch_submission(provider: &IrProviderConfig) -> bool {
    !crate::ir::bms_ir::is_bms_ir_config(provider)
        && !crate::ir::rian_ir::is_rian_ir_config(provider)
        && credential_origin(&provider.base_url)
            .is_ok_and(|origin| !origin_marked_unsupported(&origin))
}

fn batch_provider_keys(ir_config: &IrConfig) -> Vec<String> {
    let mut keys = ir_config
        .providers
        .iter()
        .filter_map(crate::ir::provider_key::configured_provider_key)
        .filter(|key| provider_config(ir_config, key).is_some_and(supports_batch_submission))
        .map(str::to_string)
        .collect::<Vec<_>>();
    keys.sort();
    keys.dedup();
    keys
}

fn origin_marked_unsupported(origin: &str) -> bool {
    let mut origins = UNSUPPORTED_ORIGINS.lock().unwrap_or_else(PoisonError::into_inner);
    match origins.get(origin) {
        Some(marked_at) if marked_at.elapsed() < UNSUPPORTED_RECHECK_AFTER => true,
        Some(_) => {
            origins.remove(origin);
            false
        }
        None => false,
    }
}

fn mark_origin_unsupported(base_url: &str) {
    if let Ok(origin) = credential_origin(base_url) {
        tracing::info!(%origin, "BMZ IR has no batch score API; sending scores one at a time");
        UNSUPPORTED_ORIGINS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(origin, Instant::now());
    }
}

struct BatchItem {
    job: IrScoreJobRecord,
    payload: IrScoreSubmission,
    request_json: String,
    attempted: bool,
}

/// 対象の score job を1つの provider/account から最大 50 件 claim し、まとめて送る。
///
/// 各 job の記録（成功の台帳・remote ID・replay job・失敗と backoff）は単曲送信と同じ。
/// バッチ API の無いサーバーなら job を claim 前の状態に戻し、`unsupported` を返す
/// （呼び出し側は単曲送信を続ける）。
pub async fn sync_ir_score_batch(
    network_db: &mut NetworkDatabase,
    score_db_path: &Path,
    profile_root: &Path,
    logs_dir: &Path,
    ir_config: &IrConfig,
    now: i64,
    scope: IrBatchScope<'_>,
) -> Result<IrBatchStep> {
    let mut step = IrBatchStep::default();
    // Reconcile any locally deleted score history IDs persisted in score.db's outbox before
    // claiming a batch so crashes or active local deletions cannot auto-resend deleted plays.
    crate::storage::score_db::reconcile_deleted_local_scores_with_network_db(
        network_db,
        score_db_path,
    )?;
    let providers = batch_provider_keys(ir_config)
        .into_iter()
        .filter(|key| scope.account.is_none_or(|(provider, _)| provider == key))
        .collect::<Vec<_>>();
    let policy = crate::ir::folder_privacy::FolderPrivacy::load(profile_root)?;
    network_db.refresh_ir_folder_holds(policy.key())?;
    let jobs = network_db.claim_ir_score_batch(
        &IrScoreBatchClaim {
            providers: &providers,
            account: scope.account,
            retry: scope.retry,
            limit: scope.limit.min(IR_BATCH_MAX_SCORES),
            created_at_or_before: scope.created_at_or_before,
            job_ids: scope.job_ids,
        },
        now,
    )?;
    if jobs.is_empty() {
        return Ok(step);
    }
    step.batch = true;
    let claimed = jobs.clone();
    match send_claimed_batch(
        network_db,
        score_db_path,
        profile_root,
        logs_dir,
        ir_config,
        now,
        jobs,
        &mut step,
    )
    .await
    {
        Ok(()) => {
            step.report.processed = step.jobs;
            Ok(step)
        }
        Err(error) => {
            // DB の更新・成功台帳の記録などで、送信状態を確定できなかった。送信中のまま残った
            // job（記録を終えた job は状態が変わっているため対象外）を claim 前に戻し、次の実行で
            // すぐ送り直せるようにする。送信済みでも同じ idempotency key と payload で送るため、
            // サーバーに保存済みなら existing になる。戻せなかった job は lease の後に再び取得する。
            if let Err(release_error) = network_db.release_claimed_ir_score_jobs(&claimed, now) {
                tracing::warn!(error = %release_error, "failed to release claimed IR score jobs");
            }
            Err(error)
        }
    }
}

/// claim した job を送り、各 job の結果を `step` に記録する。
async fn send_claimed_batch(
    network_db: &mut NetworkDatabase,
    score_db_path: &Path,
    profile_root: &Path,
    logs_dir: &Path,
    ir_config: &IrConfig,
    now: i64,
    jobs: Vec<IrScoreJobRecord>,
    step: &mut IrBatchStep,
) -> Result<()> {
    let (provider_key, account_id) = (jobs[0].provider.clone(), jobs[0].account_id.clone());
    let started = Instant::now();
    let job_now = || now.saturating_add(started.elapsed().as_secs() as i64);
    let Some(provider) = provider_config(ir_config, &provider_key) else {
        // claim 対象は設定済みの provider に限るため、通常は起きない。
        network_db.release_claimed_ir_score_jobs(&jobs, now)?;
        return Ok(());
    };
    // 削除済みスコアの拒否を `ineligible` にするかは、単曲送信と同じ判定に従う。
    let is_bmz_official = crate::ir::bmz_official::is_bmz_rival_provider(provider);

    let active_jobs =
        filter_active_claimed_jobs(network_db, jobs, now, job_now(), &mut step.report)?;
    let privacy = crate::ir::folder_privacy::JobPrivacyCheck::load(profile_root, score_db_path)?;
    let mut prepared = Vec::with_capacity(active_jobs.len());
    for job in active_jobs {
        if privacy.hold_if_blocked(network_db, &job, now)? {
            step.jobs += 1;
            step.report.folder_held += 1;
            step.report.folder_held_before_send += 1;
            continue;
        }
        if mark_legacy_battle_as_ineligible(network_db, &job, job_now(), &mut step.report)? {
            step.jobs += 1;
        } else {
            prepared.push(job);
        }
    }
    if prepared.is_empty() {
        return Ok(());
    }

    // 認証情報と device key は、要求ごとではなくバッチごとに1回だけ確かめる。
    let credentials = match credentials_for_account(profile_root, provider, &account_id, job_now())
        .await
    {
        Ok(credentials) => credentials,
        Err(error) => {
            let mut prepared =
                filter_active_claimed_jobs(network_db, prepared, now, job_now(), &mut step.report)?;
            if prepared.is_empty() {
                return Ok(());
            }
            let message = format!("{error:#}");
            let class = match crate::ir::http_error::moderation_code_from_error(&error) {
                Some(code) => IrSyncFailureClass::Moderated(code),
                None => IrSyncFailureClass::Unauthorized,
            };
            // 単曲送信と同じく、アカウント制限なら同じアカウントの job をすべて拒否として
            // 記録する。未ログイン・認証切れは先頭の1件だけ失敗にし、残りは送らずに戻す。
            let failed = match class {
                IrSyncFailureClass::Moderated(_) => prepared.len(),
                _ => 1,
            };
            let unsent = prepared.split_off(failed);
            for job in &prepared {
                if matches!(class, IrSyncFailureClass::Moderated(_)) {
                    network_db.mark_ir_score_job_rejected(job.id, job_now(), &message)?;
                } else {
                    network_db.mark_ir_score_job_failed(job.id, job_now(), &message, None)?;
                }
                step.report.record_failure(job.id, class, format!("job {}: {message}", job.id));
                step.outcomes.push(Some(class));
                step.jobs += 1;
            }
            if !unsent.is_empty() {
                network_db.release_claimed_ir_score_jobs(&unsent, now)?;
            }
            return Ok(());
        }
    };
    let client = BmzOfficialIrClient::new(&provider.base_url, credentials.access_token)?;
    let device_key = match crate::ir::device_key::ensure_registered_device_key(
        profile_root,
        &provider_key,
        &client,
    )
    .await
    {
        Ok(key) => Some(key),
        Err(error) => {
            tracing::warn!(provider = provider.provider, %error, "failed to prepare IR evidence; sending unsigned");
            None
        }
    };

    // 認証 refresh や device key 登録の非同期準備中にローカル削除・一時停止された job を除外する。
    let prepared =
        filter_active_claimed_jobs(network_db, prepared, now, job_now(), &mut step.report)?;
    if prepared.is_empty() {
        return Ok(());
    }

    let mut items = Vec::with_capacity(prepared.len());
    for job in prepared {
        match batch_item_payload(provider, &job, device_key.as_ref()) {
            Ok((payload, request_json)) => {
                items.push(BatchItem { job, payload, request_json, attempted: false });
            }
            Err(error) => {
                let failures = step.report.failures.len();
                JobCompletion {
                    network_db,
                    report: &mut step.report,
                    logs_dir,
                    job: &job,
                    is_bmz_official,
                    now: job_now(),
                }
                .fail(error, FailureStage::Submission)?;
                step.record_outcome(failures);
            }
        }
    }

    let lengths = items.iter().map(|item| item.request_json.len()).collect::<Vec<_>>();
    let (groups, oversized) = plan_batch_requests(&lengths);
    let mut slots = items.into_iter().map(Some).collect::<Vec<_>>();
    let mut take = |index: usize| slots[index].take().expect("each item is planned once");
    let mut pending = groups
        .into_iter()
        .map(|group| group.into_iter().map(&mut take).collect::<Vec<_>>())
        .collect::<VecDeque<_>>();
    let mut singles = oversized.into_iter().map(&mut take).collect::<VecDeque<_>>();
    let mut stopped = false;
    let send_deadline = started + CLAIM_SEND_BUDGET;

    while let Some(group) = pending.pop_front() {
        if Instant::now() >= send_deadline {
            pending.push_front(group);
            stopped = true;
            break;
        }
        let group = filter_active_batch_items(network_db, group, now, job_now(), &mut step.report)?;
        if group.is_empty() {
            continue;
        }
        match send_batch_request(
            network_db,
            score_db_path,
            profile_root,
            now,
            started,
            step,
            &client,
            group,
            send_deadline,
        )
        .await?
        {
            BatchRequestOutcome::AllSkipped => {}
            BatchRequestOutcome::Deferred(group) => {
                pending.push_front(group);
                stopped = true;
                break;
            }
            BatchRequestOutcome::Results { group, text } => {
                apply_batch_results(
                    network_db,
                    logs_dir,
                    (profile_root, score_db_path),
                    is_bmz_official,
                    step,
                    group,
                    &text,
                    job_now(),
                )?;
                if step.server_failure {
                    stopped = true;
                    break;
                }
            }
            BatchRequestOutcome::Unsupported(group) => {
                mark_origin_unsupported(&provider.base_url);
                step.unsupported = true;
                pending.push_front(group);
                stopped = true;
                break;
            }
            BatchRequestOutcome::TooLarge(group) if group.len() > 1 => {
                let mut first = group;
                let second = first.split_off(first.len() / 2);
                pending.push_front(second);
                pending.push_front(first);
            }
            BatchRequestOutcome::TooLarge(group) => singles.extend(group),
            BatchRequestOutcome::Failed { group, error } => {
                let class = classify_submission_error(&error);
                let message = format!("{error:#}");
                let retry_after = retry_after_seconds_from_error(&error);
                for item in &group {
                    let failures = step.report.failures.len();
                    JobCompletion {
                        network_db,
                        report: &mut step.report,
                        logs_dir,
                        job: &item.job,
                        is_bmz_official,
                        now: job_now(),
                    }
                    .fail_as(&message, class, retry_after)?;
                    step.record_outcome(failures);
                }
                match class {
                    IrSyncFailureClass::Transient => {
                        step.server_failure = true;
                        stopped = true;
                    }
                    IrSyncFailureClass::Unauthorized | IrSyncFailureClass::RateLimited { .. } => {
                        stopped = true;
                    }
                    IrSyncFailureClass::Moderated(code) if code.is_account_level() => {
                        // 単曲送信と同じく、同じアカウントの残りの job は送らずに拒否として記録する。
                        let remaining = filter_active_batch_items(
                            network_db,
                            pending.drain(..).flatten().chain(singles.drain(..)).collect(),
                            now,
                            job_now(),
                            &mut step.report,
                        )?;
                        for item in remaining {
                            let failures = step.report.failures.len();
                            JobCompletion {
                                network_db,
                                report: &mut step.report,
                                logs_dir,
                                job: &item.job,
                                is_bmz_official,
                                now: job_now(),
                            }
                            .fail_as(&message, class, None)?;
                            step.record_outcome(failures);
                        }
                        stopped = true;
                    }
                    IrSyncFailureClass::Moderated(_) | IrSyncFailureClass::Job => {}
                }
                if stopped {
                    break;
                }
            }
        }
    }

    if !stopped {
        // バッチの本文に入らない1件は、単曲 API で送る（その上限も同じ 256 KiB）。
        let options = score_submit_options(false);
        while let Some(item) = singles.pop_front() {
            if Instant::now() >= send_deadline {
                singles.push_front(item);
                break;
            }
            let mut active = filter_active_batch_items(
                network_db,
                vec![item],
                now,
                job_now(),
                &mut step.report,
            )?;
            let Some(item) = active.pop() else {
                continue;
            };
            if crate::ir::folder_privacy::hold_job_if_blocked(
                network_db,
                profile_root,
                score_db_path,
                &item.job,
                now,
            )? {
                step.jobs += 1;
                step.report.folder_held += 1;
                step.report.folder_held_before_send += u32::from(!item.attempted);
                continue;
            }
            let submitted = client.submit_score(&item.payload, &options).await;
            step.sent_scores = step.sent_scores.saturating_add(1);
            let failures = step.report.failures.len();
            let mut completion = JobCompletion {
                network_db,
                report: &mut step.report,
                logs_dir,
                job: &item.job,
                is_bmz_official,
                now: job_now(),
            };
            match submitted.and_then(|response| Ok(serde_json::to_string(&response)?)) {
                Ok(response_json) => completion.complete(SubmittedIrJob::Score {
                    queue_replay: item.payload.replay.is_some()
                        && crate::ir::folder_privacy::may_queue_replay(
                            profile_root,
                            score_db_path,
                            &item.job,
                        ),
                    request_json: item.request_json,
                    response_json,
                    include_ranking: false,
                })?,
                Err(error) => completion.fail(error, FailureStage::Submission)?,
            }
            step.record_outcome(failures);
            if step.should_stop() {
                break;
            }
        }
    }

    // 送らずに終えた job は claim 前の状態に戻す（試行回数と再試行時刻を進めない）。
    let unsent =
        pending.into_iter().flatten().chain(singles).map(|item| item.job).collect::<Vec<_>>();
    if !unsent.is_empty() {
        network_db.release_claimed_ir_score_jobs(&unsent, now)?;
        step.released_job_ids = unsent.iter().map(|job| job.id).collect();
    }
    Ok(())
}

fn filter_active_claimed_jobs(
    network_db: &mut NetworkDatabase,
    jobs: Vec<IrScoreJobRecord>,
    claimed_at: i64,
    release_now: i64,
    report: &mut IrSyncReport,
) -> Result<Vec<IrScoreJobRecord>> {
    let mut active = Vec::with_capacity(jobs.len());
    for job in jobs {
        if check_and_handle_batch_job_delete_state(
            network_db,
            &job,
            claimed_at,
            release_now,
            report,
        )? {
            active.push(job);
        }
    }
    Ok(active)
}

fn filter_active_batch_items(
    network_db: &mut NetworkDatabase,
    items: Vec<BatchItem>,
    claimed_at: i64,
    release_now: i64,
    report: &mut IrSyncReport,
) -> Result<Vec<BatchItem>> {
    let mut active = Vec::with_capacity(items.len());
    for item in items {
        if check_and_handle_batch_job_delete_state(
            network_db,
            &item.job,
            claimed_at,
            release_now,
            report,
        )? {
            active.push(item);
        }
    }
    Ok(active)
}

fn check_and_handle_batch_job_delete_state(
    network_db: &mut NetworkDatabase,
    job: &IrScoreJobRecord,
    claimed_at: i64,
    release_now: i64,
    report: &mut IrSyncReport,
) -> Result<bool> {
    use crate::storage::network_db::ClaimedJobDeleteState;

    match network_db.check_claimed_ir_score_job_delete_state(
        job.id,
        job.kind,
        job.local_score_id,
    )? {
        ClaimedJobDeleteState::Active => Ok(true),
        ClaimedJobDeleteState::PausedPendingDelete => {
            if job.status == "sending" {
                if !network_db.release_paused_sending_ir_score_job(
                    job.id,
                    job.sending_lease(claimed_at),
                    release_now,
                )? {
                    report.messages.push(format!(
                        "job {}: skipped before batch submission (sending lease was lost)",
                        job.id
                    ));
                    return Ok(false);
                }
            } else {
                network_db.release_claimed_ir_score_jobs(std::slice::from_ref(job), claimed_at)?;
            }
            report.messages.push(format!(
                "job {}: skipped before batch submission (local score deletion pending)",
                job.id
            ));
            Ok(false)
        }
        ClaimedJobDeleteState::Deleted => {
            report.messages.push(format!(
                "job {}: skipped before batch submission (local score deleted)",
                job.id
            ));
            Ok(false)
        }
    }
}

impl IrBatchStep {
    /// 直前に処理した1件の結果を記録する。`failures` は処理前の失敗件数。
    fn record_outcome(&mut self, failures: usize) {
        self.jobs += 1;
        self.outcomes.push(self.report.failures.get(failures).map(|failure| failure.class));
    }
}

/// 保存済み payload を単曲送信と同じ手順で整え、署名を付ける。
fn batch_item_payload(
    provider: &IrProviderConfig,
    job: &IrScoreJobRecord,
    device_key: Option<&crate::ir::device_key::StoredDeviceKey>,
) -> Result<(IrScoreSubmission, String)> {
    let mut payload: IrScoreSubmission =
        serde_json::from_str(&job.payload_json).context("failed to parse stored IR payload")?;
    normalize_legacy_score_seed_options(&mut payload);
    ensure_score_payload_allowed(provider, &payload)?;
    if let Some(key) = device_key {
        match crate::ir::device_key::build_evidence(key, &payload) {
            Ok(evidence) => payload.evidence = evidence,
            Err(error) => {
                tracing::warn!(provider = provider.provider, %error, "failed to attach IR evidence; sending unsigned");
            }
        }
    }
    let request_json = serde_json::to_string(&payload)?;
    Ok((payload, request_json))
}

/// 要素の JSON の長さから、要求ごとの要素を先頭から順に決める。
///
/// 1要求は `IR_BATCH_MAX_SCORES` 件以下、`{"scores":[...]}` を含めた本文が
/// `IR_BATCH_MAX_BODY_BYTES` 以下。1件だけでも入らない要素は2つ目の戻り値で返し、
/// 残りの要素は順に詰める。
pub(super) fn plan_batch_requests(lengths: &[usize]) -> (Vec<Vec<usize>>, Vec<usize>) {
    let empty = BATCH_PREFIX.len() + BATCH_SUFFIX.len();
    let mut groups = Vec::new();
    let mut oversized = Vec::new();
    let mut group = Vec::new();
    let mut size = empty;
    for (index, &length) in lengths.iter().enumerate() {
        if empty + length > IR_BATCH_MAX_BODY_BYTES {
            oversized.push(index);
            continue;
        }
        let separator = usize::from(!group.is_empty());
        if group.len() >= IR_BATCH_MAX_SCORES as usize
            || size + separator + length > IR_BATCH_MAX_BODY_BYTES
        {
            groups.push(std::mem::take(&mut group));
            size = empty;
        }
        size += usize::from(!group.is_empty()) + length;
        group.push(index);
    }
    if !group.is_empty() {
        groups.push(group);
    }
    (groups, oversized)
}

fn batch_body(items: &[BatchItem]) -> Vec<u8> {
    let mut body = String::with_capacity(
        BATCH_PREFIX.len()
            + BATCH_SUFFIX.len()
            + items.iter().map(|item| item.request_json.len() + 1).sum::<usize>(),
    );
    body.push_str(BATCH_PREFIX);
    for (index, item) in items.iter().enumerate() {
        if index > 0 {
            body.push(',');
        }
        body.push_str(&item.request_json);
    }
    body.push_str(BATCH_SUFFIX);
    body.into_bytes()
}

enum BatchRequestOutcome {
    AllSkipped,
    Deferred(Vec<BatchItem>),
    Results { group: Vec<BatchItem>, text: String },
    Unsupported(Vec<BatchItem>),
    TooLarge(Vec<BatchItem>),
    Failed { group: Vec<BatchItem>, error: anyhow::Error },
}

async fn send_batch_request(
    network_db: &mut NetworkDatabase,
    score_db_path: &Path,
    profile_root: &Path,
    claimed_at: i64,
    started: Instant,
    step: &mut IrBatchStep,
    client: &BmzOfficialIrClient,
    mut items: Vec<BatchItem>,
    send_deadline: Instant,
) -> Result<BatchRequestOutcome> {
    let mut attempt = 1;
    loop {
        if attempt > 1 {
            let release_now = claimed_at.saturating_add(started.elapsed().as_secs() as i64);
            items = filter_active_batch_items(
                network_db,
                items,
                claimed_at,
                release_now,
                &mut step.report,
            )?;
            if items.is_empty() {
                return Ok(BatchRequestOutcome::AllSkipped);
            }
        }
        let privacy =
            crate::ir::folder_privacy::JobPrivacyCheck::load(profile_root, score_db_path)?;
        let mut allowed = Vec::with_capacity(items.len());
        for item in items {
            if privacy.hold_if_blocked(network_db, &item.job, claimed_at)? {
                step.jobs += 1;
                step.report.folder_held += 1;
                step.report.folder_held_before_send += u32::from(!item.attempted);
            } else {
                allowed.push(item);
            }
        }
        items = allowed;
        if items.is_empty() {
            return Ok(BatchRequestOutcome::AllSkipped);
        }
        let body = batch_body(&items);
        if !privacy.settings_current(profile_root)? {
            if Instant::now() >= send_deadline {
                return Ok(BatchRequestOutcome::Deferred(items));
            }
            continue;
        }
        debug_assert!(body.len() <= IR_BATCH_MAX_BODY_BYTES);
        step.sent_scores = step.sent_scores.saturating_add(items.len() as u32);
        for item in &mut items {
            item.attempted = true;
        }
        match client.submit_score_batch(body).await {
            Ok(IrBatchHttpResult::Results(text)) => {
                return Ok(BatchRequestOutcome::Results { group: items, text });
            }
            Ok(IrBatchHttpResult::Unsupported) => {
                return Ok(BatchRequestOutcome::Unsupported(items));
            }
            Ok(IrBatchHttpResult::TooLarge) => return Ok(BatchRequestOutcome::TooLarge(items)),
            Err(error) => {
                // 応答が失われても同じ key と payload なので、送り直すとサーバーは既存として返す。
                let delay = TRANSIENT_RETRY_DELAY * attempt;
                if attempt < TRANSIENT_ATTEMPTS
                    && classify_submission_error(&error) == IrSyncFailureClass::Transient
                    && Instant::now() + delay < send_deadline
                {
                    tracing::warn!(attempt, %error, "IR score batch request failed; retrying");
                    tokio::time::sleep(delay).await;
                    attempt += 1;
                    continue;
                }
                return Ok(BatchRequestOutcome::Failed { group: items, error });
            }
        }
    }
}

/// 要素ごとの結果を応答から照合した結果。
#[derive(Debug)]
pub(super) enum BatchItemOutcome {
    /// 保存済み（新規または既存）。値は単曲 API の応答と同じ形の JSON。
    Saved(serde_json::Value),
    /// 恒久的な拒否。単曲 API と同じ HTTP エラー。
    Rejected(anyhow::Error),
    /// 保存されなかった一時的な失敗。
    Failed(anyhow::Error),
    /// 応答から保存を確認できなかった（欠落・重複・key の不一致・不明な status）。
    Unconfirmed(&'static str),
}

/// 応答を送った順の要素に対応づける。`keys` は送った要素の idempotency key。
pub(super) fn match_batch_results(text: &str, keys: &[&str]) -> Vec<BatchItemOutcome> {
    #[derive(serde::Deserialize)]
    struct Response {
        results: Vec<serde_json::Value>,
    }
    let Ok(response) = serde_json::from_str::<Response>(text) else {
        return keys.iter().map(|_| BatchItemOutcome::Unconfirmed("unreadable response")).collect();
    };
    let mut slots: Vec<Option<IrBatchScoreResult>> = (0..keys.len()).map(|_| None).collect();
    let mut duplicated = vec![false; keys.len()];
    let mut ignored = 0_usize;
    for value in response.results {
        let Ok(result) = serde_json::from_value::<IrBatchScoreResult>(value) else {
            ignored += 1;
            continue;
        };
        let Some(index) = usize::try_from(result.index).ok().filter(|index| *index < keys.len())
        else {
            ignored += 1;
            continue;
        };
        if slots[index].is_some() {
            duplicated[index] = true;
        } else {
            slots[index] = Some(result);
        }
    }
    if ignored > 0 {
        tracing::warn!(ignored, "ignored unknown entries in an IR score batch response");
    }
    slots
        .into_iter()
        .zip(duplicated)
        .zip(keys)
        .map(|((slot, duplicated), key)| {
            let Some(result) = slot else {
                return BatchItemOutcome::Unconfirmed("missing from the batch response");
            };
            if duplicated {
                return BatchItemOutcome::Unconfirmed("duplicated in the batch response");
            }
            if result.idempotency_key.as_deref() != Some(key) {
                return BatchItemOutcome::Unconfirmed("idempotency key did not match");
            }
            match result.status.as_str() {
                "created" | "existing" => match (&result.score_id, result.accepted) {
                    (Some(score_id), Some(accepted)) if !score_id.is_empty() => {
                        BatchItemOutcome::Saved(serde_json::json!({
                            "accepted": accepted,
                            "score_id": score_id,
                            "best_updated": result.best_updated.unwrap_or(false),
                            "updated_fields": result.updated_fields,
                            "server_received_at": result.server_received_at,
                            "batch_status": result.status,
                        }))
                    }
                    _ => BatchItemOutcome::Unconfirmed("incomplete result"),
                },
                "rejected" => match &result.error {
                    Some(error) => BatchItemOutcome::Rejected(item_error(error)),
                    None => BatchItemOutcome::Unconfirmed("rejection without a reason"),
                },
                "failed" => BatchItemOutcome::Failed(item_error(result.error.as_ref().unwrap_or(
                    &IrBatchScoreError {
                        status: 503,
                        message: String::new(),
                        code: None,
                        minimum_version: None,
                    },
                ))),
                _ => BatchItemOutcome::Unconfirmed("unknown result status"),
            }
        })
        .collect()
}

/// 要素の失敗を、単曲 API が同じ理由で返す HTTP エラーと同じ形にする。
fn item_error(error: &IrBatchScoreError) -> anyhow::Error {
    let status = reqwest::StatusCode::from_u16(error.status)
        .ok()
        .filter(|status| status.is_client_error() || status.is_server_error())
        .unwrap_or(reqwest::StatusCode::INTERNAL_SERVER_ERROR);
    let body = serde_json::json!({
        "statusMessage": error.message,
        "data": { "code": error.code, "minimum_version": error.minimum_version },
    });
    crate::ir::http_error::http_response_error(SCORE_LABEL, status, &body.to_string(), None)
}

#[allow(clippy::too_many_arguments)]
fn apply_batch_results(
    network_db: &mut NetworkDatabase,
    logs_dir: &Path,
    (profile_root, score_db_path): (&Path, &Path),
    is_bmz_official: bool,
    step: &mut IrBatchStep,
    group: Vec<BatchItem>,
    text: &str,
    now: i64,
) -> Result<()> {
    let keys = group.iter().map(|item| item.payload.idempotency_key.as_str()).collect::<Vec<_>>();
    let outcomes = match_batch_results(text, &keys);
    for (item, outcome) in group.into_iter().zip(outcomes) {
        let failures = step.report.failures.len();
        let mut completion = JobCompletion {
            network_db,
            report: &mut step.report,
            logs_dir,
            job: &item.job,
            is_bmz_official,
            now,
        };
        match outcome {
            BatchItemOutcome::Saved(response) => completion.complete(SubmittedIrJob::Score {
                queue_replay: item.payload.replay.is_some()
                    && crate::ir::folder_privacy::may_queue_replay(
                        profile_root,
                        score_db_path,
                        &item.job,
                    ),
                request_json: item.request_json,
                response_json: response.to_string(),
                include_ranking: false,
            })?,
            BatchItemOutcome::Rejected(error) => completion.reject(error)?,
            BatchItemOutcome::Failed(error) => {
                completion.fail(error, FailureStage::Submission)?;
                step.server_failure = true;
            }
            BatchItemOutcome::Unconfirmed(reason) => {
                completion.fail_as(
                    &format!("{SCORE_LABEL} was not confirmed by the server: {reason}"),
                    IrSyncFailureClass::Transient,
                    None,
                )?;
                step.server_failure = true;
            }
        }
        step.record_outcome(failures);
    }
    Ok(())
}

/// 常駐同期・結果画面の backlog の1手。まとめて送れる score job があればバッチで送り、
/// 無ければ従来どおり1件を単曲で送る。作成直後の job は結果画面の送信に任せる。
pub async fn sync_next_ir_jobs(
    network_db: &mut NetworkDatabase,
    score_db_path: &Path,
    profile_root: &Path,
    logs_dir: &Path,
    ir_config: &IrConfig,
    now: i64,
    batch_limit: u32,
) -> Result<IrBatchStep> {
    let mut step = sync_ir_score_batch(
        network_db,
        score_db_path,
        profile_root,
        logs_dir,
        ir_config,
        now,
        IrBatchScope {
            account: None,
            retry: IrJobRetryFilter::RespectBackoff,
            limit: batch_limit,
            created_at_or_before: Some(now.saturating_sub(IR_BATCH_FRESH_JOB_SECONDS)),
            job_ids: None,
        },
    )
    .await?;
    if step.jobs > 0 {
        return Ok(step);
    }
    let report = sync_pending_ir_jobs(
        network_db,
        score_db_path,
        profile_root,
        logs_dir,
        ir_config,
        now,
        1,
        false,
        IrSyncThrottle::none(),
    )
    .await?;
    // The single job determines the outcome, but a previous batch attempt may
    // have sent scores or recorded skips during the pre-send checks.
    step.batch = false;
    step.jobs = report.processed;
    if report.submitted > 0 {
        step.outcomes.push(None);
    }
    step.outcomes.extend(report.failures.iter().map(|failure| Some(failure.class)));
    merge_sync_report(&mut step.report, report);
    Ok(step)
}

/// 結果画面の backlog 用。最大 `job_budget` 件を、まとめて送れるものはバッチで送る。
pub async fn sync_pending_ir_jobs_batched(
    network_db: &mut NetworkDatabase,
    score_db_path: &Path,
    profile_root: &Path,
    logs_dir: &Path,
    ir_config: &IrConfig,
    job_budget: u32,
) -> Result<IrSyncReport> {
    let mut total = IrSyncReport::default();
    let mut remaining = job_budget;
    while remaining > 0 {
        let started = Instant::now();
        let step = sync_next_ir_jobs(
            network_db,
            score_db_path,
            profile_root,
            logs_dir,
            ir_config,
            unix_now(),
            remaining.min(IR_BATCH_MAX_SCORES),
        )
        .await?;
        if step.jobs == 0 {
            merge_sync_report(&mut total, step.report);
            break;
        }
        remaining = remaining.saturating_sub(step.jobs);
        let stop = step.batch && step.should_stop();
        let delay = step.spacing(
            Duration::from_millis(IR_SYNC_JOB_SPACING_MS),
            IR_BACKGROUND_BATCH_SCORE_SPACING_MS,
            started.elapsed(),
        );
        merge_sync_report(&mut total, step.report);
        if stop || remaining == 0 {
            break;
        }
        tokio::time::sleep(delay).await;
    }
    Ok(total)
}

pub(crate) fn merge_sync_report(total: &mut IrSyncReport, report: IrSyncReport) {
    total.processed = total.processed.saturating_add(report.processed);
    total.folder_held = total.folder_held.saturating_add(report.folder_held);
    total.folder_held_before_send =
        total.folder_held_before_send.saturating_add(report.folder_held_before_send);
    total.submitted = total.submitted.saturating_add(report.submitted);
    total.failed = total.failed.saturating_add(report.failed);
    total.messages.extend(report.messages);
    total.included_rankings.extend(report.included_rankings);
    total.failures.extend(report.failures);
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests;
