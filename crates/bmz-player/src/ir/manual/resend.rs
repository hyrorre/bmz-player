//! 送信キューからの再送信。
//!
//! 状態をSQLで直接書き換えず、通常の送信と同じclaim経由（`sync_pending_ir_jobs_filtered`）で
//! 送る。claimは `Immediate` トランザクション内で `sending` へ更新するため、
//! 常駐workerや別プロセスが同じjobを送信中なら二重に送らない（その場合は skipped_busy）。

use anyhow::Result;

use std::time::Duration;

use crate::ir::sync::{
    IR_BATCH_MAX_SCORES, IR_BATCH_SCORE_SPACING_MS, IR_CLI_SYNC_JOB_SPACING_MS, IrBatchScope,
    IrSyncFailureClass, IrSyncJobFilter, IrSyncReport, IrSyncThrottle, supports_batch_submission,
    sync_ir_score_batch, sync_pending_ir_jobs_filtered,
};
use crate::storage::network_db::{
    IrJobKind, IrJobRetryFilter, IrScoreJobListFilter, IrScoreJobStatus, NetworkDatabase,
};

use super::{
    IrManualCancel, IrManualProgress, IrManualProgressSink, IrSyncContext, estimated_sync_seconds,
    is_cancelled, now_unix_seconds, sleep_or_cancel,
};

#[derive(Debug, Clone, Default)]
pub struct IrManualResendReport {
    /// 再送対象にしたjob数。
    pub targeted: u32,
    pub submitted: u32,
    pub failed: u32,
    /// claimできなかったjob数（別の主体が送信中、または既に成功済み・他のjobに置き換わった）。
    pub skipped_busy: u32,
    pub folder_held: u32,
    pub messages: Vec<String>,
    pub cancelled: bool,
}

/// job 1件を、再試行待ち時刻を無視して再送する。
pub async fn resend_job(
    ctx: &IrSyncContext<'_>,
    network_db: &mut NetworkDatabase,
    provider_key: &str,
    account_id: &str,
    kind: IrJobKind,
    local_score_id: i64,
) -> Result<IrManualResendReport> {
    resend_job_with_retry(
        ctx,
        network_db,
        provider_key,
        account_id,
        kind,
        local_score_id,
        IrJobRetryFilter::ExplicitResend,
    )
    .await
}

async fn sync_single_resend(
    ctx: &IrSyncContext<'_>,
    network_db: &mut NetworkDatabase,
    provider_key: &str,
    account_id: &str,
    kind: IrJobKind,
    local_score_id: i64,
    retry: IrJobRetryFilter,
) -> Result<IrSyncReport> {
    sync_pending_ir_jobs_filtered(
        network_db,
        ctx.score_db,
        ctx.profile_root,
        ctx.logs_dir,
        ctx.ir_config,
        IrSyncJobFilter { provider_key, account_id, kind, local_score_id: Some(local_score_id) },
        now_unix_seconds(),
        1,
        retry,
        IrSyncThrottle::none(),
    )
    .await
}

fn resend_report_from_sync(report: IrSyncReport) -> IrManualResendReport {
    let claimed = report.processed > 0;
    IrManualResendReport {
        targeted: 1,
        submitted: report.submitted,
        failed: report.failed,
        skipped_busy: u32::from(!claimed),
        folder_held: report.folder_held,
        messages: report.messages,
        cancelled: false,
    }
}

async fn resend_job_with_retry(
    ctx: &IrSyncContext<'_>,
    network_db: &mut NetworkDatabase,
    provider_key: &str,
    account_id: &str,
    kind: IrJobKind,
    local_score_id: i64,
    retry: IrJobRetryFilter,
) -> Result<IrManualResendReport> {
    let report =
        sync_single_resend(ctx, network_db, provider_key, account_id, kind, local_score_id, retry)
            .await?;
    Ok(resend_report_from_sync(report))
}

/// 指定provider/accountの `failed` job全件を再送する。
///
/// 開始時点のfailed一覧を対象に固定する（再送中に新しく失敗したjobは含めない）。
/// BMZ IR の score job は最大 50 件ずつまとめて送り（送ったスコア1件あたり
/// `IR_BATCH_SCORE_SPACING_MS`）、それ以外は `IR_CLI_SYNC_JOB_SPACING_MS` 間隔で1件ずつ送る。
pub async fn resend_failed_jobs(
    ctx: &IrSyncContext<'_>,
    network_db: &mut NetworkDatabase,
    provider_key: &str,
    account_id: &str,
    progress: IrManualProgressSink<'_>,
    cancel: &IrManualCancel,
) -> Result<IrManualResendReport> {
    crate::storage::score_db::reconcile_deleted_local_scores_with_network_db(
        network_db,
        ctx.score_db,
    )?;
    crate::ir::folder_privacy::JobPrivacyCheck::reconsider_holds(
        ctx.profile_root,
        ctx.score_db,
        network_db,
    )?;
    let failed_count =
        network_db.ir_score_job_status_counts(Some(provider_key), Some(account_id))?.failed;
    let failed = network_db.list_ir_score_jobs(&IrScoreJobListFilter {
        provider: Some(provider_key),
        account_id: Some(account_id),
        kinds: &[],
        statuses: &[IrScoreJobStatus::Failed],
        limit: failed_count,
        offset: 0,
    })?;
    let targeted = u32::try_from(failed.len()).unwrap_or(u32::MAX);
    let mut targets = Vec::with_capacity(failed.len());
    for job in failed {
        if !network_db.ir_folder_holds_job(job.id)? {
            targets.push(job);
        }
    }
    let limit = u32::try_from(targets.len()).unwrap_or(u32::MAX);
    // BMZ IR の score job はまとめて送り、それ以外（replay・コース・他の IR）は1件ずつ送る。
    let batch_capable =
        crate::ir::provider_key::provider_config_for_key(ctx.ir_config, provider_key)
            .is_some_and(supports_batch_submission);
    let (batch_targets, mut single_targets): (Vec<_>, Vec<_>) =
        targets.iter().partition(|job| batch_capable && job.kind == IrJobKind::Score);
    let batch_count = u32::try_from(batch_targets.len()).unwrap_or(u32::MAX);
    let estimated_seconds = estimated_sync_seconds(batch_count, true)
        .saturating_add(estimated_sync_seconds(limit.saturating_sub(batch_count), false));
    progress(IrManualProgress::SyncStarted { limit, estimated_seconds });

    let mut total = IrManualResendReport {
        targeted,
        folder_held: targeted.saturating_sub(limit),
        ..IrManualResendReport::default()
    };
    let mut processed = 0_u32;
    let mut next_delay = Duration::from_millis(IR_CLI_SYNC_JOB_SPACING_MS);
    let chunks = batch_targets.chunks(IR_BATCH_MAX_SCORES as usize).collect::<Vec<_>>();
    for (chunk_index, chunk) in chunks.iter().enumerate() {
        if is_cancelled(cancel) {
            total.cancelled = true;
            return Ok(total);
        }
        if processed > 0 && sleep_or_cancel(next_delay, cancel).await {
            total.cancelled = true;
            return Ok(total);
        }
        let started = std::time::Instant::now();
        let job_ids = chunk.iter().map(|job| job.id).collect::<Vec<_>>();
        let mut count = u32::try_from(chunk.len()).unwrap_or(u32::MAX);
        let step = match sync_ir_score_batch(
            network_db,
            ctx.score_db,
            ctx.profile_root,
            ctx.logs_dir,
            ctx.ir_config,
            now_unix_seconds(),
            IrBatchScope {
                account: Some((provider_key, account_id)),
                retry: IrJobRetryFilter::IgnoreBackoff,
                limit: count,
                created_at_or_before: None,
                job_ids: Some(&job_ids),
            },
        )
        .await
        {
            Ok(step) => step,
            Err(error) => {
                // DB の更新・成功台帳の記録など、送信状態を確定できなかった。通常の一括送信と
                // 同じく、次のバッチへ進まずに止める。送信中のままの job は
                // `sync_ir_score_batch` が claim 前に戻し、戻せなくても lease の後に同じ
                // idempotency key で送り直す（サーバーに保存済みなら existing になる）。
                progress(IrManualProgress::JobError);
                return Err(error);
            }
        };
        if step.unsupported {
            // 分割した要求の一部が完了済みのことがある。戻した job と未着手の
            // チャンクだけを単曲で処理し、完了分の結果はこのバッチに計上する。
            let released =
                chunk.iter().copied().filter(|job| step.released_job_ids.contains(&job.id));
            let later = chunks[chunk_index + 1..].iter().flat_map(|chunk| chunk.iter().copied());
            single_targets.splice(0..0, released.chain(later));
            count = count.saturating_sub(step.released_job_ids.len() as u32);
            if count == 0 {
                total.messages.extend(step.report.messages);
                break;
            }
        }
        progress(IrManualProgress::BatchSyncing {
            first: processed + 1,
            last: processed.saturating_add(count),
            limit,
        });
        progress(IrManualProgress::JobFinished {
            submitted: step.report.submitted,
            failed: step.report.failed,
        });
        processed = processed.saturating_add(count);
        total.submitted = total.submitted.saturating_add(step.report.submitted);
        total.failed = total.failed.saturating_add(step.report.failed);
        total.skipped_busy = total.skipped_busy.saturating_add(count.saturating_sub(step.jobs));
        total.folder_held = total.folder_held.saturating_add(step.report.folder_held);
        total.messages.extend(step.report.messages.iter().cloned());
        next_delay = step.spacing(
            Duration::from_millis(IR_CLI_SYNC_JOB_SPACING_MS),
            IR_BATCH_SCORE_SPACING_MS,
            started.elapsed(),
        );
        if step.should_stop() {
            // 認証・アカウント制限・429・サーバー障害。残りも同じ理由で失敗するため送らない。
            return Ok(total);
        }
        if step.unsupported {
            break;
        }
    }

    let stop_on_rate_limit =
        crate::ir::provider_key::provider_config_for_key(ctx.ir_config, provider_key)
            .is_some_and(crate::ir::rian_ir::is_rian_ir_config);
    for job in single_targets {
        if is_cancelled(cancel) {
            total.cancelled = true;
            break;
        }
        if crate::ir::rian_ir::requires_explicit_resend_summary(job) {
            // Never claim unknown-outcome rianIR jobs into `sending` during bulk resend.
            processed = processed.saturating_add(1);
            progress(IrManualProgress::JobSyncing { index: processed, limit });
            progress(IrManualProgress::JobFinished { submitted: 0, failed: 1 });
            total.failed = total.failed.saturating_add(1);
            total.messages.push(format!("job {}: {}", job.id, job.last_error));
            continue;
        }
        if processed > 0 && sleep_or_cancel(next_delay, cancel).await {
            total.cancelled = true;
            break;
        }
        next_delay = Duration::from_millis(IR_CLI_SYNC_JOB_SPACING_MS);
        processed = processed.saturating_add(1);
        progress(IrManualProgress::JobSyncing { index: processed, limit });
        match sync_single_resend(
            ctx,
            network_db,
            &job.provider,
            &job.account_id,
            job.kind,
            job.local_score_id,
            IrJobRetryFilter::IgnoreBackoff,
        )
        .await
        {
            Ok(sync_report) => {
                let rate_limited = stop_on_rate_limit
                    && sync_report.failures.iter().any(|failure| {
                        matches!(failure.class, IrSyncFailureClass::RateLimited { .. })
                    });
                let report = resend_report_from_sync(sync_report);
                progress(IrManualProgress::JobFinished {
                    submitted: report.submitted,
                    failed: report.failed,
                });
                total.submitted = total.submitted.saturating_add(report.submitted);
                total.failed = total.failed.saturating_add(report.failed);
                total.skipped_busy = total.skipped_busy.saturating_add(report.skipped_busy);
                total.folder_held = total.folder_held.saturating_add(report.folder_held);
                total.messages.extend(report.messages);
                if rate_limited {
                    break;
                }
            }
            Err(error) => {
                // 個別jobの準備段階の失敗（リプレイ解決など）は、残りの再送を止めない。
                progress(IrManualProgress::JobError);
                total.failed = total.failed.saturating_add(1);
                total.messages.push(format!("job {}: {error:#}", job.id));
            }
        }
    }
    Ok(total)
}
