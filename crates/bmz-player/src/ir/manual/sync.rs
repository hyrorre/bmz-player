use std::time::{Duration, Instant};

use anyhow::{Result, bail};

use crate::ir::sync::{
    IR_BATCH_MAX_SCORES, IR_BATCH_SCORE_SPACING_MS, IR_CLI_SYNC_JOB_SPACING_MS, IrBatchScope,
    IrBatchStep, IrSyncFailureClass, IrSyncJobFilter, IrSyncReport, IrSyncThrottle,
    merge_sync_report, supports_batch_submission, sync_ir_score_batch, sync_pending_ir_jobs,
    sync_pending_ir_jobs_filtered,
};
use crate::storage::network_db::{IrJobKind, IrJobRetryFilter, NetworkDatabase};

use super::{
    IrManualCancel, IrManualProgress, IrManualProgressSink, IrManualStop, IrSyncContext,
    is_cancelled, now_unix_seconds, sleep_or_cancel,
};

/// 一括送信で、この件数だけ続けて失敗したら止める。
///
/// サーバー障害や通信断の最中に送り続けると、全jobの試行回数が増えて長いbackoffに入る。
/// 止めるまでに巻き込むjobをこの件数に抑える。
pub const IR_MANUAL_CONSECUTIVE_FAILURE_LIMIT: u32 = 10;

#[derive(Debug, Clone, Copy)]
pub enum IrManualSyncScope<'a> {
    /// 全provider・全kindのjob。
    Any,
    Kind {
        provider_key: &'a str,
        account_id: &'a str,
        kind: IrJobKind,
    },
}

/// `sync_jobs_with` の再試行方針。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IrManualSyncRetry {
    /// 失敗が出るまでは再試行待ち時刻を無視し、失敗後は尊重する（同じ失敗jobを連打しない）。
    UntilFirstFailure,
    /// 1回の実行で各jobを最大1回だけ送る。再試行待ち時刻は無視するが、
    /// `started_at` 以降に失敗したjobは取り直さない。`IrManualSyncScope::Kind` 専用。
    OncePerRun { started_at: i64 },
}

/// 送信失敗の続き方から、一括送信を打ち切るか判定する。
///
/// 認証エラー・アカウント停止/BAN・429は以降のjobも同じ理由で失敗するため即座に止める。
/// それ以外の失敗は次のjobへ進み、`IR_MANUAL_CONSECUTIVE_FAILURE_LIMIT` 件続いたら止める。
#[derive(Debug, Clone, Default)]
pub struct IrFailureBreaker {
    consecutive: u32,
}

impl IrFailureBreaker {
    /// 1件分の送信結果を記録し、止めるべきなら理由を返す。
    pub fn record(&mut self, report: &IrSyncReport) -> Option<IrManualStop> {
        if report.submitted > 0 {
            self.consecutive = 0;
        }
        for failure in &report.failures {
            match failure.class {
                IrSyncFailureClass::Unauthorized => return Some(IrManualStop::Unauthorized),
                IrSyncFailureClass::Moderated(code) if code.is_account_level() => {
                    return Some(IrManualStop::AccountRestricted {
                        banned: code == crate::ir::IrModerationCode::AccountBanned,
                    });
                }
                // 譜面単位の拒否はサーバー障害ではないため、連続失敗には数えない。
                IrSyncFailureClass::Moderated(_) => {}
                IrSyncFailureClass::RateLimited { retry_after_seconds } => {
                    return Some(IrManualStop::RateLimited { retry_after_seconds });
                }
                IrSyncFailureClass::Job | IrSyncFailureClass::Transient => {
                    self.consecutive = self.consecutive.saturating_add(1);
                }
            }
        }
        (self.consecutive >= IR_MANUAL_CONSECUTIVE_FAILURE_LIMIT)
            .then_some(IrManualStop::ConsecutiveFailures { consecutive: self.consecutive })
    }

    /// バッチ1回分の結果を記録し、止めるべきなら理由を返す。
    ///
    /// 認証・アカウント制限・429 は単曲と同じく即座に止める。通信断・5xx・応答の欠落など
    /// サーバー障害の疑いがあれば、そのバッチで確認できなかった件数を連続失敗として止める
    /// （単曲へ切り替えて送り続けない）。それ以外の失敗は送信順に数え、成功で数え直す。
    /// 連続失敗がバッチの途中で上限に達したら、同じバッチの後続の成功があっても止める
    /// （単曲なら上限に達した時点で止まり、後続のjobは送られないため）。
    pub fn record_batch(&mut self, step: &IrBatchStep) -> Option<IrManualStop> {
        for failure in &step.report.failures {
            match failure.class {
                IrSyncFailureClass::Unauthorized => return Some(IrManualStop::Unauthorized),
                IrSyncFailureClass::Moderated(code) if code.is_account_level() => {
                    return Some(IrManualStop::AccountRestricted {
                        banned: code == crate::ir::IrModerationCode::AccountBanned,
                    });
                }
                IrSyncFailureClass::RateLimited { retry_after_seconds } => {
                    return Some(IrManualStop::RateLimited { retry_after_seconds });
                }
                _ => {}
            }
        }
        // 上限に達した連続失敗の最大の長さ。後続の成功で数え直しても解除しない。
        let mut tripped: Option<u32> = None;
        for outcome in &step.outcomes {
            match outcome {
                None => self.consecutive = 0,
                // 譜面単位の拒否はサーバー障害ではないため、連続失敗には数えない。
                Some(IrSyncFailureClass::Moderated(_)) => {}
                Some(_) => {
                    self.consecutive = self.consecutive.saturating_add(1);
                    if self.consecutive >= IR_MANUAL_CONSECUTIVE_FAILURE_LIMIT {
                        tripped = tripped.max(Some(self.consecutive));
                    }
                }
            }
        }
        if step.server_failure {
            return Some(IrManualStop::ConsecutiveFailures {
                consecutive: tripped.unwrap_or(self.consecutive).max(1),
            });
        }
        tripped.map(|consecutive| IrManualStop::ConsecutiveFailures { consecutive })
    }
}

#[derive(Debug, Default)]
pub struct IrManualSyncOutcome {
    pub report: IrSyncReport,
    pub cancelled: bool,
    /// `IrFailureBreaker` が送信を打ち切った理由。
    pub stop: Option<IrManualStop>,
    /// Keep pacing across the 100-job boundary, including time spent enqueueing.
    pub(super) next_send_at: Option<Instant>,
}

/// 未送信jobを1件ずつclaimして最大 `limit` 件送る。
///
/// 送信間隔は `IR_CLI_SYNC_JOB_SPACING_MS`。失敗が出たら以降は再試行待ち時刻を尊重する
/// （同じ失敗jobを連打しない）。
pub async fn sync_jobs(
    ctx: &IrSyncContext<'_>,
    network_db: &mut NetworkDatabase,
    scope: IrManualSyncScope<'_>,
    limit: u32,
    progress: IrManualProgressSink<'_>,
    cancel: &IrManualCancel,
) -> Result<IrManualSyncOutcome> {
    crate::ir::folder_privacy::JobPrivacyCheck::reconsider_holds(
        ctx.profile_root,
        ctx.score_db,
        network_db,
    )?;
    sync_jobs_with(
        ctx,
        network_db,
        scope,
        limit,
        IrManualSyncRetry::UntilFirstFailure,
        None,
        progress,
        cancel,
    )
    .await
}

/// `sync_jobs` に再試行方針と打ち切り判定を指定できる版。
#[allow(clippy::too_many_arguments)]
pub async fn sync_jobs_with(
    ctx: &IrSyncContext<'_>,
    network_db: &mut NetworkDatabase,
    scope: IrManualSyncScope<'_>,
    limit: u32,
    retry: IrManualSyncRetry,
    mut breaker: Option<&mut IrFailureBreaker>,
    progress: IrManualProgressSink<'_>,
    cancel: &IrManualCancel,
) -> Result<IrManualSyncOutcome> {
    if matches!(scope, IrManualSyncScope::Any)
        && matches!(retry, IrManualSyncRetry::OncePerRun { .. })
    {
        bail!("once-per-run IR sync requires a provider/account scope");
    }
    let batch_capable = batch_capable_scope(ctx, scope);
    let estimated_seconds = estimated_sync_seconds(limit, batch_capable);
    progress(IrManualProgress::SyncStarted { limit, estimated_seconds });

    let mut outcome = IrManualSyncOutcome::default();
    let mut processed = 0_u32;
    let spacing = Duration::from_millis(IR_CLI_SYNC_JOB_SPACING_MS);
    let policy = crate::ir::folder_privacy::FolderPrivacy::load(ctx.profile_root)?;
    network_db.refresh_ir_folder_holds(policy.key())?;
    while processed < limit {
        if is_cancelled(cancel) {
            outcome.cancelled = true;
            break;
        }
        let retry_filter = match retry {
            IrManualSyncRetry::UntilFirstFailure => {
                IrJobRetryFilter::from_ignore_backoff(outcome.report.failed == 0)
            }
            IrManualSyncRetry::OncePerRun { started_at } => {
                IrJobRetryFilter::FailedBefore(started_at)
            }
        };
        let ignore_retry_backoff = retry_filter != IrJobRetryFilter::RespectBackoff;
        if let Some(deadline) = outcome.next_send_at {
            crate::storage::score_db::reconcile_deleted_local_scores_with_network_db(
                network_db,
                ctx.score_db,
            )?;
            let now = now_unix_seconds();
            let has_next = match scope {
                IrManualSyncScope::Kind { provider_key, account_id, kind } => !network_db
                    .pending_ir_score_jobs_for_kind(
                        provider_key,
                        account_id,
                        kind,
                        now,
                        1,
                        retry_filter,
                    )?
                    .is_empty(),
                IrManualSyncScope::Any if ignore_retry_backoff => {
                    !network_db.pending_ir_score_jobs_ignoring_backoff(now, 1)?.is_empty()
                }
                IrManualSyncScope::Any => !network_db.pending_ir_score_jobs(now, 1)?.is_empty(),
            };
            if !has_next {
                break;
            }
            if sleep_or_cancel(deadline.saturating_duration_since(Instant::now()), cancel).await {
                outcome.cancelled = true;
                break;
            }
        }
        let started = Instant::now();
        if batch_capable {
            // BMZ IR の score job は、まとめて送れるだけ送る。対象が無ければ単曲送信へ進む。
            let account = match scope {
                IrManualSyncScope::Kind { provider_key, account_id, .. } => {
                    Some((provider_key, account_id))
                }
                IrManualSyncScope::Any => None,
            };
            let step = match sync_ir_score_batch(
                network_db,
                ctx.score_db,
                ctx.profile_root,
                ctx.logs_dir,
                ctx.ir_config,
                now_unix_seconds(),
                IrBatchScope {
                    account,
                    retry: retry_filter,
                    limit: (limit - processed).min(IR_BATCH_MAX_SCORES),
                    created_at_or_before: None,
                    job_ids: None,
                },
            )
            .await
            {
                Ok(step) => step,
                Err(error) => {
                    progress(IrManualProgress::JobError);
                    return Err(error);
                }
            };
            if step.jobs > 0 {
                let counted = step.jobs - step.report.folder_held_before_send;
                if counted == 0 {
                    merge_sync_report(&mut outcome.report, step.report);
                    continue;
                }
                progress(IrManualProgress::BatchSyncing {
                    first: processed + 1,
                    last: processed.saturating_add(counted).min(limit),
                    limit,
                });
                progress(IrManualProgress::JobFinished {
                    submitted: step.report.submitted,
                    failed: step.report.failed,
                });
                processed = processed.saturating_add(counted);
                // 打ち切り判定の無い呼び出しでも、以降も同じ理由で失敗する場合は止める。
                let stop = match breaker.as_deref_mut() {
                    Some(breaker) => breaker.record_batch(&step),
                    None if step.should_stop() => IrFailureBreaker::default().record_batch(&step),
                    None => None,
                };
                let now = Instant::now();
                outcome.next_send_at =
                    Some(now + step.spacing(spacing, IR_BATCH_SCORE_SPACING_MS, now - started));
                merge_sync_report(&mut outcome.report, step.report);
                if stop.is_some() {
                    outcome.stop = stop;
                    break;
                }
                continue;
            }
        }
        progress(IrManualProgress::JobSyncing { index: processed + 1, limit });
        let sync_result = match scope {
            IrManualSyncScope::Kind { provider_key, account_id, kind } => {
                sync_pending_ir_jobs_filtered(
                    network_db,
                    ctx.score_db,
                    ctx.profile_root,
                    ctx.logs_dir,
                    ctx.ir_config,
                    IrSyncJobFilter { provider_key, account_id, kind, local_score_id: None },
                    now_unix_seconds(),
                    1,
                    retry_filter,
                    IrSyncThrottle::none(),
                )
                .await
            }
            IrManualSyncScope::Any => {
                sync_pending_ir_jobs(
                    network_db,
                    ctx.score_db,
                    ctx.profile_root,
                    ctx.logs_dir,
                    ctx.ir_config,
                    now_unix_seconds(),
                    1,
                    ignore_retry_backoff,
                    IrSyncThrottle::none(),
                )
                .await
            }
        };
        let report = match sync_result {
            Ok(report) => report,
            Err(error) => {
                progress(IrManualProgress::JobError);
                return Err(error);
            }
        };
        if report.processed == 0 {
            progress(IrManualProgress::NoQueuedJobs);
            break;
        }
        let counted = report.processed - report.folder_held_before_send;
        if counted == 0 {
            merge_sync_report(&mut outcome.report, report);
            continue;
        }
        progress(IrManualProgress::JobFinished {
            submitted: report.submitted,
            failed: report.failed,
        });
        if report.deferred > 0 {
            // IgnoreBackoff would otherwise reclaim the deferred job in this run.
            merge_sync_report(&mut outcome.report, report);
            break;
        }
        processed = processed.saturating_add(counted);
        outcome.next_send_at = Some(Instant::now() + spacing);
        let stop = breaker.as_deref_mut().and_then(|breaker| breaker.record(&report));
        merge_sync_report(&mut outcome.report, report);
        if stop.is_some() {
            outcome.stop = stop;
            break;
        }
    }
    Ok(outcome)
}

/// この範囲の job をバッチで送れるか。BMZ IR の score job を含む範囲だけ。
fn batch_capable_scope(ctx: &IrSyncContext<'_>, scope: IrManualSyncScope<'_>) -> bool {
    match scope {
        IrManualSyncScope::Kind { provider_key, kind: IrJobKind::Score, .. } => {
            crate::ir::provider_key::provider_config_for_key(ctx.ir_config, provider_key)
                .is_some_and(supports_batch_submission)
        }
        IrManualSyncScope::Kind { .. } => false,
        IrManualSyncScope::Any => ctx.ir_config.providers.iter().any(|provider| {
            provider.enabled && !provider.base_url.is_empty() && supports_batch_submission(provider)
        }),
    }
}

/// 送信間隔だけから見積もった最短の秒数。通信時間は含まない。
pub fn estimated_sync_seconds(jobs: u32, batched: bool) -> u64 {
    if batched {
        u64::from(jobs).saturating_mul(IR_BATCH_SCORE_SPACING_MS).div_ceil(1_000)
    } else {
        u64::from(jobs.saturating_sub(1)).saturating_mul(IR_CLI_SYNC_JOB_SPACING_MS).div_ceil(1_000)
    }
}
