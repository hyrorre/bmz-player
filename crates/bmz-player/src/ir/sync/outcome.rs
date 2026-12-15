use super::*;

pub(super) struct SubmissionReceipt {
    pub(super) remote_score_id: String,
    pub(super) request_json: String,
    pub(super) response_json: String,
}

pub(super) enum SubmittedIrJob {
    SkippedBeforeSend(crate::storage::network_db::ClaimedJobDeleteState),
    SkippedLostLease,
    Replay,
    Attestation(SubmissionReceipt),
    Score { request_json: String, response_json: String, include_ranking: bool, queue_replay: bool },
}

pub(super) enum PreSendSkip {
    Deleted(crate::storage::network_db::ClaimedJobDeleteState),
    LostLease,
}

pub(super) enum FailureStage<'a> {
    Submission,
    Completion(&'a SubmissionReceipt),
}

/// Narrow pre-send DB guard wrapper that borrows `&mut NetworkDatabase` so async submission
/// futures remain `Send` (`NetworkDatabase` is `Send` but `!Sync`) without exposing arbitrary
/// DB operations to network submission helpers.
pub(super) struct PreSendDeleteCheck<'a> {
    network_db: &'a mut NetworkDatabase,
    job: &'a IrScoreJobRecord,
    profile_root: &'a Path,
    score_db_path: &'a Path,
    sync_base_now: i64,
    sync_started: std::time::Instant,
    lease: &'a mut crate::storage::network_db::IrSendingLease,
}

impl<'a> PreSendDeleteCheck<'a> {
    pub(super) fn new(
        network_db: &'a mut NetworkDatabase,
        job: &'a IrScoreJobRecord,
        profile_root: &'a Path,
        score_db_path: &'a Path,
        sync_base_now: i64,
        sync_started: std::time::Instant,
        lease: &'a mut crate::storage::network_db::IrSendingLease,
    ) -> Self {
        Self { network_db, job, profile_root, score_db_path, sync_base_now, sync_started, lease }
    }

    #[cfg(test)]
    pub(super) fn for_test(
        network_db: &'a mut NetworkDatabase,
        job: &'a IrScoreJobRecord,
        sync_base_now: i64,
        sync_started: std::time::Instant,
        lease: &'a mut crate::storage::network_db::IrSendingLease,
    ) -> Self {
        Self::new(network_db, job, Path::new(""), Path::new(""), sync_base_now, sync_started, lease)
    }

    pub(super) fn check(&mut self) -> Result<crate::storage::network_db::ClaimedJobDeleteState> {
        self.check_privacy()?;
        self.network_db.check_claimed_ir_score_job_delete_state(
            self.job.id,
            self.job.kind,
            self.job.local_score_id,
        )
    }

    pub(super) fn check_privacy(&self) -> Result<()> {
        crate::ir::folder_privacy::check_job(self.profile_root, self.score_db_path, self.job)
    }

    /// Persist rianIR's unknown-outcome auto-retry hold immediately before executing the
    /// outbound HTTP POST, checking sending-lease ownership and advancing the lease timestamp
    /// to the pre-POST moment. Returns `Ok(false)` when lease ownership has already been lost.
    pub(super) fn mark_rian_in_flight(&mut self) -> Result<bool> {
        self.check_privacy()?;
        let in_flight_now =
            self.sync_base_now.saturating_add(self.sync_started.elapsed().as_secs() as i64);
        let persisted = self.network_db.mark_ir_score_job_rian_in_flight(
            self.job.id,
            *self.lease,
            in_flight_now,
        )?;
        if persisted {
            self.lease.updated_at = in_flight_now;
        }
        Ok(persisted)
    }
}

/// Checked credentials are consumed once by the selected submission path.
///
/// `pre_send_check` is invoked right after any asynchronous preparation (such as device key
/// registration or replay upload URL negotiation) and immediately before the actual outbound
/// submission request so local score deletions occurring during async prep abort before send.
pub(super) async fn submit_ir_job(
    profile_root: &Path,
    provider: &IrProviderConfig,
    job: &IrScoreJobRecord,
    replay_path: Option<&str>,
    credentials: IrStoredCredentials,
    include_ranking: bool,
    mut pre_send_check: PreSendDeleteCheck<'_>,
) -> Result<SubmittedIrJob> {
    if crate::ir::bokutachi::is_config(provider) {
        bail!("Bokutachi jobs require the durable import worker");
    }
    match job.kind {
        IrJobKind::Replay => match submit_replay_job(
            profile_root,
            provider,
            &job.payload_json,
            replay_path,
            job.local_score_id,
            credentials,
            &mut pre_send_check,
        )
        .await?
        {
            Some(skipped) => Ok(SubmittedIrJob::SkippedBeforeSend(skipped)),
            None => Ok(SubmittedIrJob::Replay),
        },
        IrJobKind::Attestation => match submit_score_attestation_job(
            profile_root,
            provider,
            &job.payload_json,
            credentials,
            &mut pre_send_check,
        )
        .await?
        {
            Ok((remote_score_id, request_json, response_json)) => {
                Ok(SubmittedIrJob::Attestation(SubmissionReceipt {
                    remote_score_id,
                    request_json,
                    response_json,
                }))
            }
            Err(skipped) => Ok(SubmittedIrJob::SkippedBeforeSend(skipped)),
        },
        IrJobKind::Score | IrJobKind::Course => {
            if job.kind == IrJobKind::Score {
                match submit_job_payload(
                    profile_root,
                    provider,
                    &job.payload_json,
                    credentials,
                    include_ranking,
                    &mut pre_send_check,
                )
                .await?
                {
                    Ok((request_json, response_json)) => Ok(SubmittedIrJob::Score {
                        request_json,
                        response_json,
                        include_ranking,
                        queue_replay: crate::ir::folder_privacy::may_queue_replay(
                            profile_root,
                            pre_send_check.score_db_path,
                            job,
                        ),
                    }),
                    Err(PreSendSkip::Deleted(skipped)) => {
                        Ok(SubmittedIrJob::SkippedBeforeSend(skipped))
                    }
                    Err(PreSendSkip::LostLease) => Ok(SubmittedIrJob::SkippedLostLease),
                }
            } else {
                match submit_course_job_payload(
                    profile_root,
                    provider,
                    &job.payload_json,
                    credentials,
                    &mut pre_send_check,
                )
                .await?
                {
                    Some((request_json, response_json)) => Ok(SubmittedIrJob::Score {
                        request_json,
                        response_json,
                        include_ranking,
                        queue_replay: false,
                    }),
                    None => Ok(SubmittedIrJob::SkippedLostLease),
                }
            }
        }
    }
}

/// 失敗した job の次の扱い。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FailureDisposition {
    /// backoff の後に自動で送り直す。モデレーションによる拒否だけは自動では送り直さない。
    Retry,
    /// rianIR はサーバーの待ち時間と通常の backoff の長い方を使う。
    RetryWithMinimumDelay,
    /// 自動では送り直さない（`IR_JOB_NO_AUTO_RETRY_AT`）。手動の再送では送り直せる。
    NoAutoRetry,
    /// BMZ IR でプレイヤーが削除したスコア。手動の一括再送でも送り直さない。
    Deleted,
}

/// Persistence and diagnostics for one claimed job. Network submission has no DB access.
pub(super) struct JobCompletion<'a> {
    pub(super) network_db: &'a mut NetworkDatabase,
    pub(super) report: &'a mut IrSyncReport,
    pub(super) logs_dir: &'a Path,
    pub(super) job: &'a IrScoreJobRecord,
    pub(super) is_bmz_official: bool,
    pub(super) now: i64,
}

impl JobCompletion<'_> {
    pub(super) fn fail(&mut self, error: anyhow::Error, stage: FailureStage<'_>) -> Result<()> {
        self.fail_with_retry_after_margin_and_lease(error, stage, 0, None)
    }

    pub(super) fn fail_with_retry_after_margin_and_lease(
        &mut self,
        error: anyhow::Error,
        stage: FailureStage<'_>,
        retry_after_margin_seconds: u64,
        expected_lease: Option<crate::storage::network_db::IrSendingLease>,
    ) -> Result<()> {
        let (prefix, event, receipt) = match stage {
            FailureStage::Completion(receipt) => {
                ("failed to complete IR score job: ", "IR score completion failed", Some(receipt))
            }
            FailureStage::Submission => match self.job.kind {
                IrJobKind::Replay => ("replay upload failed: ", "IR replay upload failed", None),
                IrJobKind::Attestation => {
                    ("score attestation failed: ", "IR score attestation failed", None)
                }
                IrJobKind::Score | IrJobKind::Course => ("", "IR score submission failed", None),
            },
        };
        let message = format!("{prefix}{error:#}");
        let class = match stage {
            // サーバーは受理済みで、ローカル保存だけが失敗した。
            FailureStage::Completion(_) => IrSyncFailureClass::Transient,
            FailureStage::Submission => classify_submission_error(&error),
        };
        use crate::ir::rian_ir::RianSubmissionFailure;
        let rian_failure = RianSubmissionFailure::from_error(&error);
        let oversized_replay = matches!(stage, FailureStage::Submission)
            && self.is_bmz_official
            && self.job.kind == IrJobKind::Replay
            && (error.is::<crate::ir::bmz_official::ReplayTooLarge>()
                || error.is::<crate::storage::replay::ReplayTomlTooLarge>()
                || crate::ir::http_error::status_code_from_error(&error)
                    == Some(reqwest::StatusCode::PAYLOAD_TOO_LARGE));
        let disposition = if self.is_deleted_score_error(&error) {
            FailureDisposition::Deleted
        } else if oversized_replay
            || matches!(
                rian_failure,
                Some(RianSubmissionFailure::Rejected | RianSubmissionFailure::Unknown)
            )
        {
            FailureDisposition::NoAutoRetry
        } else if matches!(rian_failure, Some(RianSubmissionFailure::Retryable)) {
            FailureDisposition::RetryWithMinimumDelay
        } else {
            FailureDisposition::Retry
        };
        let retry_after_seconds = retry_after_seconds_from_error(&error).map(|seconds| {
            if disposition == FailureDisposition::RetryWithMinimumDelay {
                seconds.saturating_add(retry_after_margin_seconds)
            } else {
                seconds
            }
        });
        self.record_failure(
            message,
            class,
            retry_after_seconds,
            receipt,
            event,
            disposition,
            expected_lease,
        )
    }

    /// バッチ送信でサーバーが恒久的に拒否した要素（`rejected`）を記録する。
    ///
    /// 同じ payload を送り直しても結果は変わらないため、モデレーションによる拒否と同じく
    /// 自動再試行を止める（`IR_JOB_NO_AUTO_RETRY_AT`）。手動の再送では送り直せる。
    /// 削除済みのスコア（`SCORE_DELETED`）は単曲送信と同じく `ineligible` にする。
    /// 契約に反して一時的な分類（5xx・429・401 / 403）の拒否が返った場合は、通常の失敗として
    /// backoff の後に送り直す。
    pub(super) fn reject(&mut self, error: anyhow::Error) -> Result<()> {
        let class = classify_submission_error(&error);
        let disposition = if self.is_deleted_score_error(&error) {
            FailureDisposition::Deleted
        } else if matches!(class, IrSyncFailureClass::Job | IrSyncFailureClass::Moderated(_)) {
            FailureDisposition::NoAutoRetry
        } else {
            return self.fail(error, FailureStage::Submission);
        };
        self.record_failure(
            format!("{error:#}"),
            class,
            None,
            None,
            "IR score submission rejected",
            disposition,
            None,
        )
    }

    fn is_deleted_score_error(&self, error: &anyhow::Error) -> bool {
        is_permanently_deleted_submission_error(self.is_bmz_official, self.job.kind, error)
    }

    /// バッチ要求全体の失敗を、要求に含めた各 job へ同じ分類で記録する。
    pub(super) fn fail_as(
        &mut self,
        message: &str,
        class: IrSyncFailureClass,
        retry_after_seconds: Option<u64>,
    ) -> Result<()> {
        self.record_failure(
            message.to_string(),
            class,
            retry_after_seconds,
            None,
            "IR score submission failed",
            FailureDisposition::Retry,
            None,
        )
    }

    /// 失敗を記録する。次の扱いは `disposition` で決める。
    #[allow(clippy::too_many_arguments)]
    fn record_failure(
        &mut self,
        message: String,
        class: IrSyncFailureClass,
        retry_after_seconds: Option<u64>,
        receipt: Option<&SubmissionReceipt>,
        event: &str,
        disposition: FailureDisposition,
        expected_lease: Option<crate::storage::network_db::IrSendingLease>,
    ) -> Result<()> {
        let no_auto_retry = disposition == FailureDisposition::NoAutoRetry
            || matches!(class, IrSyncFailureClass::Moderated(_));
        let updated = if disposition == FailureDisposition::Deleted {
            // Player-initiated deletion on BMZ IR is terminal and distinct from reversible
            // moderation holds: mark ineligible so neither background sync nor bulk failed-job
            // resend re-queues it.
            self.network_db.mark_ir_score_job_ineligible(self.job.id, self.now, &message)?;
            true
        } else if let Some(lease) = expected_lease {
            if no_auto_retry {
                self.network_db.mark_ir_score_job_rejected_if_leased(
                    self.job.id,
                    lease,
                    self.now,
                    &message,
                )?
            } else if disposition == FailureDisposition::RetryWithMinimumDelay {
                self.network_db.mark_ir_score_job_failed_with_minimum_delay_if_leased(
                    self.job.id,
                    lease,
                    self.now,
                    &message,
                    retry_after_seconds,
                )?
            } else {
                self.network_db.mark_ir_score_job_failed_if_leased(
                    self.job.id,
                    lease,
                    self.now,
                    &message,
                    retry_after_seconds,
                )?
            }
        } else if no_auto_retry {
            self.network_db.mark_ir_score_job_rejected(self.job.id, self.now, &message)?;
            true
        } else if disposition == FailureDisposition::RetryWithMinimumDelay {
            self.network_db.mark_ir_score_job_failed_with_minimum_delay(
                self.job.id,
                self.now,
                &message,
                retry_after_seconds,
            )?;
            true
        } else {
            self.network_db.mark_ir_score_job_failed(
                self.job.id,
                self.now,
                &message,
                retry_after_seconds,
            )?;
            true
        };
        if !updated {
            self.report.processed = self.report.processed.saturating_sub(1);
            self.report.messages.push(format!(
                "job {}: skipped failure update (sending lease was lost)",
                self.job.id
            ));
            tracing::warn!(
                job_id = self.job.id,
                provider = self.job.provider,
                %message,
                "skipped IR score job failure update because sending lease ownership was lost"
            );
            return Ok(());
        }
        let (remote_id, request, response) =
            receipt.map_or(("", self.job.payload_json.as_str(), ""), |receipt| {
                (
                    receipt.remote_score_id.as_str(),
                    receipt.request_json.as_str(),
                    receipt.response_json.as_str(),
                )
            });
        let _ = write_ir_submission_log(
            self.logs_dir,
            self.job,
            "failed",
            remote_id,
            self.now,
            request,
            response,
            &message,
        );
        self.report.record_failure(self.job.id, class, format!("job {}: {message}", self.job.id));
        tracing::warn!(job_id = self.job.id, provider = self.job.provider, %message, "{event}");
        Ok(())
    }

    pub(super) fn complete(&mut self, submitted: SubmittedIrJob) -> Result<()> {
        self.complete_with_policy(submitted, false, None)
    }

    /// For non-idempotent providers (rianIR), once HTTP submission succeeded a local DB
    /// completion failure must not trigger an automatic HTTP resend.
    pub(super) fn complete_without_auto_retry_on_failure_with_lease(
        &mut self,
        submitted: SubmittedIrJob,
        expected_lease: crate::storage::network_db::IrSendingLease,
    ) -> Result<()> {
        self.complete_with_policy(submitted, true, Some(expected_lease))
    }

    fn complete_with_policy(
        &mut self,
        submitted: SubmittedIrJob,
        stop_auto_retry_on_completion_failure: bool,
        expected_lease: Option<crate::storage::network_db::IrSendingLease>,
    ) -> Result<()> {
        match submitted {
            SubmittedIrJob::SkippedBeforeSend(_) | SubmittedIrJob::SkippedLostLease => {
                return Ok(());
            }
            SubmittedIrJob::Replay => self.mark_succeeded()?,
            SubmittedIrJob::Attestation(receipt) => {
                self.log_success(&receipt);
                self.mark_succeeded()?;
            }
            SubmittedIrJob::Score {
                request_json,
                response_json,
                include_ranking,
                queue_replay,
            } => {
                let parsed =
                    serde_json::from_str::<crate::ir::types::IrSubmitResponse>(&response_json).ok();
                if include_ranking
                    && let Some(ranking_response) = parsed
                        .as_ref()
                        .and_then(|response| response.rankings.get(&IrRankingScope::Global))
                        .filter(|ranking| ranking.succeeded)
                    && let Some(ranking) = ranking_response.data.clone()
                {
                    self.report.included_rankings.push(IrIncludedRanking {
                        provider: self.job.provider.clone(),
                        account_id: self.job.account_id.clone(),
                        kind: self.job.kind,
                        local_score_id: self.job.local_score_id,
                        previous_rank: ranking_response.previous_rank,
                        ranking,
                    });
                }
                let remote_score_id = parsed
                    .as_ref()
                    .and_then(|response| response.score_id.clone())
                    .or_else(|| {
                        serde_json::from_str::<serde_json::Value>(&response_json).ok().and_then(
                            |value| value.get("course_score_id")?.as_str().map(str::to_string),
                        )
                    })
                    .unwrap_or_default();
                let receipt = SubmissionReceipt { remote_score_id, request_json, response_json };
                // Completing the score and scheduling its replay stay in one DB transaction.
                if let Err(error) = self.complete_score(&receipt, queue_replay) {
                    let error = if stop_auto_retry_on_completion_failure {
                        error.context(crate::ir::rian_ir::RianSubmissionFailure::Unknown)
                    } else {
                        error
                    };
                    return self.fail_with_retry_after_margin_and_lease(
                        error,
                        FailureStage::Completion(&receipt),
                        0,
                        expected_lease,
                    );
                }
            }
        }
        self.report.submitted += 1;
        Ok(())
    }

    fn mark_succeeded(&mut self) -> Result<()> {
        self.network_db.mark_ir_score_job_status(
            self.job.id,
            IrScoreJobStatus::Succeeded,
            self.now,
            "",
        )
    }

    fn log_success(&self, receipt: &SubmissionReceipt) -> String {
        write_ir_submission_log(
            self.logs_dir,
            self.job,
            "succeeded",
            &receipt.remote_score_id,
            self.now,
            &receipt.request_json,
            &receipt.response_json,
            "",
        )
    }

    fn complete_score(&mut self, receipt: &SubmissionReceipt, queue_replay: bool) -> Result<()> {
        let replay_job = if queue_replay {
            replay_job_for_score(self.job, &receipt.remote_score_id, self.now)?
        } else {
            None
        };
        let log_path = self.log_success(receipt);
        self.network_db.complete_ir_score_job(
            &NewIrScoreSubmission {
                job_id: self.job.id,
                provider: self.job.provider.clone(),
                account_id: self.job.account_id.clone(),
                kind: self.job.kind,
                local_score_id: self.job.local_score_id,
                remote_score_id: receipt.remote_score_id.clone(),
                status: "succeeded".to_string(),
                submitted_at: self.now,
                log_path,
                error: String::new(),
            },
            replay_job.as_ref(),
            &receipt.response_json,
        )
    }
}

#[cfg(test)]
mod tests;

/// BMZ 公式 IR 上で本人により削除済みのスコアに対する再送・遅延リプレイ／attestation のみ
/// 恒久的に停止する（他プロバイダーや明示コードの無い 410/404 には適用しない）。
pub(super) fn is_permanently_deleted_submission_error(
    is_bmz_official: bool,
    kind: IrJobKind,
    error: &anyhow::Error,
) -> bool {
    use crate::ir::http_error::IrDeletedScoreErrorCode;

    if !is_bmz_official {
        return false;
    }
    matches!(
        (kind, crate::ir::http_error::deleted_score_error_code(error)),
        (IrJobKind::Score, Some(IrDeletedScoreErrorCode::ScoreDeleted))
            | (
                IrJobKind::Replay | IrJobKind::Attestation,
                Some(
                    IrDeletedScoreErrorCode::ScoreDeleted | IrDeletedScoreErrorCode::ScoreNotFound
                ),
            )
    )
}

/// 送信エラーを、手動一括送信が続行できるかどうかの観点で分類する。
pub(super) fn classify_submission_error(error: &anyhow::Error) -> IrSyncFailureClass {
    // 403でもサーバーが制限コードを返した場合は、ログインし直しても解消しない。
    if let Some(code) = crate::ir::http_error::moderation_code_from_error(error) {
        return IrSyncFailureClass::Moderated(code);
    }
    let status = crate::ir::http_error::status_code_from_error(error).or_else(|| {
        error.chain().find_map(|cause| cause.downcast_ref::<reqwest::Error>()?.status())
    });
    match status {
        Some(status)
            if status == reqwest::StatusCode::UNAUTHORIZED
                || status == reqwest::StatusCode::FORBIDDEN =>
        {
            IrSyncFailureClass::Unauthorized
        }
        Some(reqwest::StatusCode::TOO_MANY_REQUESTS) => IrSyncFailureClass::RateLimited {
            retry_after_seconds: retry_after_seconds_from_error(error),
        },
        Some(status)
            if status.is_server_error() || status == reqwest::StatusCode::REQUEST_TIMEOUT =>
        {
            IrSyncFailureClass::Transient
        }
        Some(_) => IrSyncFailureClass::Job,
        // ステータスの無いreqwestエラーは接続・タイムアウト等の通信障害。
        None if error.chain().any(|cause| cause.is::<reqwest::Error>()) => {
            IrSyncFailureClass::Transient
        }
        // payloadの解析・署名など、そのjobに固有のローカルな失敗。
        None => IrSyncFailureClass::Job,
    }
}
