use super::*;
use crate::storage::network_db::IrSendingLease;

pub(super) async fn sync_pending_ir_jobs_with_filter(
    network_db: &mut NetworkDatabase,
    score_db_path: &Path,
    profile_root: &Path,
    logs_dir: &Path,
    ir_config: &IrConfig,
    now: i64,
    limit: u32,
    retry: IrJobRetryFilter,
    throttle: IrSyncThrottle,
    filter: Option<IrSyncJobFilter<'_>>,
) -> Result<IrSyncReport> {
    let sync_started = std::time::Instant::now();
    let mut report = IrSyncReport::default();
    // Reconcile any locally deleted score history IDs persisted in score.db's outbox before
    // claiming jobs so a crash or transient network.db failure during /deletescore cannot
    // auto-resend deleted plays.
    crate::storage::score_db::reconcile_deleted_local_scores_with_network_db(
        network_db,
        score_db_path,
    )?;
    let privacy = crate::ir::folder_privacy::JobPrivacyCheck::load(profile_root, score_db_path)?;
    network_db.refresh_ir_folder_holds(privacy.policy_key())?;
    let jobs = match filter {
        Some(IrSyncJobFilter {
            provider_key,
            account_id,
            kind,
            local_score_id: Some(local_score_id),
        }) => network_db.claim_pending_ir_score_job_for_local_score_with_retry(
            provider_key,
            account_id,
            kind,
            local_score_id,
            now,
            retry,
        )?,
        Some(IrSyncJobFilter { provider_key, account_id, kind, local_score_id: None }) => {
            network_db.claim_pending_ir_score_jobs_for_kind(
                provider_key,
                account_id,
                kind,
                now,
                limit,
                retry,
            )?
        }
        None => network_db.claim_pending_ir_score_jobs(
            now,
            limit,
            retry != IrJobRetryFilter::RespectBackoff,
        )?,
    };
    report.processed = u32::try_from(jobs.len()).unwrap_or(u32::MAX);
    let explicit_single_resend = retry == IrJobRetryFilter::ExplicitResend
        && filter.is_some_and(|f| f.local_score_id.is_some());
    let eligibility = jobs
        .iter()
        .map(|job| {
            let blocked = privacy.hold_if_blocked(network_db, job, now)?;
            if !blocked && explicit_single_resend {
                network_db.release_ir_folder_hold(job.id)?;
            }
            Ok(blocked)
        })
        .collect::<Result<Vec<_>>>();
    let held = match eligibility {
        Ok(held) => held,
        Err(error) => {
            network_db.release_claimed_ir_score_jobs(&jobs, now)?;
            return Err(error);
        }
    };
    let jobs: Vec<_> =
        jobs.into_iter().zip(held).filter_map(|(job, held)| (!held).then_some(job)).collect();
    report.folder_held = report.processed - jobs.len() as u32;
    report.folder_held_before_send = report.folder_held;
    let job_count = jobs.len();
    let replay_paths = match replay_paths_for_jobs(score_db_path, &jobs) {
        Ok(paths) => paths,
        Err(error) => {
            let message = format!("failed to resolve replay paths: {error:#}");
            for job in &jobs {
                if crate::ir::rian_ir::requires_explicit_resend(job) {
                    let held = crate::ir::rian_ir::preserve_unknown_outcome_error(&message);
                    network_db.mark_ir_score_job_rejected(job.id, now, &held)?;
                } else {
                    network_db.mark_ir_score_job_failed(job.id, now, &message, None)?;
                }
            }
            return Err(error);
        }
    };
    // アカウント停止・BANを返したアカウント。同じバッチの残りのjobは送らずに拒否として記録する
    // （送っても同じ理由で拒否され、refreshやログインを繰り返すだけになる）。
    let mut restricted_accounts: Vec<(String, String, crate::ir::IrModerationCode, String)> =
        Vec::new();
    for (index, job) in jobs.into_iter().enumerate() {
        let job_now = now.saturating_add(sync_started.elapsed().as_secs() as i64);
        let mut active_lease = job.sending_lease(now);
        if should_skip_deleted_claimed_job(network_db, &job, active_lease, job_now, &mut report)? {
            continue;
        }
        if mark_legacy_battle_as_ineligible(network_db, &job, job_now, &mut report)? {
            continue;
        }
        let rian_job = is_rian_job(ir_config, &job);
        let was_unknown_hold = crate::ir::rian_ir::requires_explicit_resend(&job);
        if was_unknown_hold && !explicit_single_resend {
            if mark_job_rejected(
                network_db,
                &job,
                rian_job.then_some(active_lease),
                job_now,
                &job.last_error,
            )? {
                report.record_failure(
                    job.id,
                    IrSyncFailureClass::Job,
                    format!("job {}: {}", job.id, job.last_error),
                );
            } else {
                record_skipped_lost_lease(&job, &mut report);
            }
            continue;
        }
        if let Some((_, _, code, message)) =
            restricted_accounts.iter().find(|(provider, account, _, _)| {
                *provider == job.provider && *account == job.account_id
            })
        {
            if mark_job_rejected(
                network_db,
                &job,
                rian_job.then_some(active_lease),
                job_now,
                message,
            )? {
                report.record_failure(
                    job.id,
                    IrSyncFailureClass::Moderated(*code),
                    format!("job {}: {message}", job.id),
                );
            } else {
                record_skipped_lost_lease(&job, &mut report);
            }
            continue;
        }
        let Some(provider) = provider_config(ir_config, &job.provider) else {
            let updated = if was_unknown_hold {
                let held = crate::ir::rian_ir::preserve_unknown_outcome_error(
                    "provider is not configured",
                );
                mark_job_rejected(
                    network_db,
                    &job,
                    rian_job.then_some(active_lease),
                    job_now,
                    &held,
                )?
            } else {
                mark_job_failed(
                    network_db,
                    &job,
                    rian_job.then_some(active_lease),
                    job_now,
                    "provider is not configured",
                )?
            };
            if updated {
                report.record_failure(
                    job.id,
                    IrSyncFailureClass::Unauthorized,
                    format!("job {}: provider '{}' not configured", job.id, job.provider),
                );
            } else {
                record_skipped_lost_lease(&job, &mut report);
            }
            continue;
        };
        let rian_provider = rian_job || crate::ir::rian_ir::is_rian_ir_config(provider);
        let rian_lease = rian_provider.then_some(active_lease);
        // A queued BMZ-only job may predate recognition of a custom rianIR origin.
        // Reject it before fetching credentials, negotiating an upload, or registering keys.
        let eligibility = match job.kind {
            IrJobKind::Replay | IrJobKind::Attestation if rian_provider => {
                Err(anyhow::anyhow!("rianIR does not support {} jobs", job.kind.as_str()))
            }
            IrJobKind::Score if rian_provider || crate::ir::bms_ir::is_bms_ir_config(provider) => {
                serde_json::from_str::<IrScoreSubmission>(&job.payload_json)
                    .map_err(anyhow::Error::from)
                    .and_then(|payload| ensure_score_payload_allowed(provider, &payload))
            }
            IrJobKind::Course => serde_json::from_str::<serde_json::Value>(&job.payload_json)
                .map_err(anyhow::Error::from)
                .and_then(|payload| crate::ir::kaleid::ensure_course_supported(provider, &payload)),
            _ => Ok(()),
        };
        if let Err(error) = eligibility {
            let message = format!("{error:#}");
            let stored = if was_unknown_hold {
                crate::ir::rian_ir::preserve_unknown_outcome_error(&message)
            } else {
                message.clone()
            };
            if mark_job_rejected(network_db, &job, rian_lease, job_now, &stored)? {
                report.record_failure(
                    job.id,
                    IrSyncFailureClass::Job,
                    format!("job {}: {message}", job.id),
                );
            } else {
                record_skipped_lost_lease(&job, &mut report);
            }
            continue;
        }
        // Keep the checked token for this job: loading it again during submission
        // could pick up a different account after a concurrent login.
        let credentials =
            match credentials_for_account(profile_root, provider, &job.account_id, job_now).await {
                Ok(credentials) => credentials,
                Err(error) => {
                    let message = format!("{error:#}");
                    // token refresh がアカウントのBANで拒否された場合は再ログインを促さない。
                    let class = match crate::ir::http_error::moderation_code_from_error(&error) {
                        Some(code) => IrSyncFailureClass::Moderated(code),
                        None => IrSyncFailureClass::Unauthorized,
                    };
                    let updated = if let IrSyncFailureClass::Moderated(code) = class {
                        let updated =
                            mark_job_rejected(network_db, &job, rian_lease, job_now, &message)?;
                        if updated {
                            restricted_accounts.push((
                                job.provider.clone(),
                                job.account_id.clone(),
                                code,
                                message.clone(),
                            ));
                        }
                        updated
                    } else if was_unknown_hold {
                        let held = crate::ir::rian_ir::preserve_unknown_outcome_error(&message);
                        mark_job_rejected(network_db, &job, rian_lease, job_now, &held)?
                    } else {
                        mark_job_failed(network_db, &job, rian_lease, job_now, &message)?
                    };
                    if updated {
                        report.record_failure(job.id, class, format!("job {}: {message}", job.id));
                    } else {
                        record_skipped_lost_lease(&job, &mut report);
                    }
                    continue;
                }
            };
        // A queued LR2 rule score goes only to a server that said, at this login, that it takes
        // them. A lookup that fails here is handled below like a failed send.
        let mut lookup_error = None;
        if job.kind == IrJobKind::Score
            && crate::ir::bms_ir::is_bms_ir_config(provider)
            && serde_json::from_str::<IrScoreSubmission>(&job.payload_json)
                .is_ok_and(|payload| payload.rule.rule_mode == "Lr2")
        {
            let accepted = async {
                crate::ir::bms_ir::BmsIrClient::new(&provider.base_url)?
                    .ranking_capabilities(&credentials.account_id, &credentials.access_token)
                    .await
                    .map(|capabilities| capabilities.lr2_rule_submit)
            }
            .await;
            match accepted {
                Ok(true) => {}
                Ok(false) => {
                    let message = crate::ir::bms_ir::LR2_NOT_ACCEPTED;
                    if mark_job_rejected(network_db, &job, None, job_now, message)? {
                        report.record_failure(
                            job.id,
                            IrSyncFailureClass::Job,
                            format!("job {}: {message}", job.id),
                        );
                    } else {
                        record_skipped_lost_lease(&job, &mut report);
                    }
                    continue;
                }
                Err(error) => lookup_error = Some(error),
            }
        }
        if should_skip_deleted_claimed_job(network_db, &job, active_lease, job_now, &mut report)? {
            continue;
        }
        let include_ranking = job.kind == IrJobKind::Score
            && score_submission_includes_ranking(ir_config, &job.provider);
        let submitted = match lookup_error {
            Some(error) => Err(error),
            None => {
                submit_ir_job(
                    profile_root,
                    provider,
                    &job,
                    replay_paths.get(&job.id).and_then(Option::as_deref),
                    credentials,
                    include_ranking,
                    PreSendDeleteCheck::new(
                        network_db,
                        &job,
                        profile_root,
                        score_db_path,
                        now,
                        sync_started,
                        &mut active_lease,
                    ),
                )
                .await
            }
        };
        match submitted {
            Ok(SubmittedIrJob::SkippedBeforeSend(state)) => {
                record_skipped_deleted_claimed_job(
                    network_db,
                    &job,
                    active_lease,
                    state,
                    job_now,
                    &mut report,
                )?;
                continue;
            }
            Ok(SubmittedIrJob::SkippedLostLease) => {
                record_skipped_lost_lease(&job, &mut report);
                continue;
            }
            Ok(submitted) => {
                let mut completion = JobCompletion {
                    network_db,
                    report: &mut report,
                    logs_dir,
                    job: &job,
                    is_bmz_official: crate::ir::bmz_official::is_bmz_rival_provider(provider),
                    now: job_now,
                };
                if rian_provider {
                    completion.complete_without_auto_retry_on_failure_with_lease(
                        submitted,
                        active_lease,
                    )?;
                } else {
                    completion.complete(submitted)?;
                }
            }
            Err(error) if error.is::<crate::ir::folder_privacy::FolderIrDisabled>() => {
                if crate::ir::folder_privacy::hold_job_if_blocked(
                    network_db,
                    profile_root,
                    score_db_path,
                    &job,
                    now,
                )? {
                    report.folder_held += 1;
                } else {
                    network_db.release_claimed_ir_score_jobs(std::slice::from_ref(&job), now)?;
                    report.processed -= 1;
                }
                continue;
            }
            Err(error) => {
                // If an unknown-outcome job fails before reaching rianIR (e.g. connect or
                // request-build error during explicit resend), preserve the no-auto-retry hold.
                let error = if was_unknown_hold
                    && crate::ir::rian_ir::RianSubmissionFailure::from_error(&error).is_none()
                {
                    error.context(crate::ir::rian_ir::RianSubmissionFailure::Unknown)
                } else {
                    error
                };
                // Start the advertised wait when the rejection arrives, not when the request
                // was started. Leave existing timing unchanged for other providers.
                let (failure_now, retry_after_margin) = if matches!(
                    crate::ir::rian_ir::RianSubmissionFailure::from_error(&error),
                    Some(crate::ir::rian_ir::RianSubmissionFailure::Retryable)
                ) {
                    let elapsed = sync_started.elapsed();
                    // Both `now` and `elapsed.as_secs()` truncate sub-second remainders, so
                    // the real response time can be up to almost 2 seconds later. Keep
                    // `updated_at` non-future and add the rounding margin only to the
                    // Retry-After deadline so second-boundary polling cannot retry early.
                    let margin = 1_u64 + u64::from(elapsed.subsec_nanos() != 0);
                    (now.saturating_add(elapsed.as_secs() as i64), margin)
                } else {
                    (job_now, 0)
                };
                let mut completion = JobCompletion {
                    network_db,
                    report: &mut report,
                    logs_dir,
                    job: &job,
                    is_bmz_official: crate::ir::bmz_official::is_bmz_rival_provider(provider),
                    now: failure_now,
                };
                let account_restriction = crate::ir::http_error::moderation_code_from_error(&error)
                    .filter(|code| code.is_account_level())
                    .map(|code| (code, format!("{error:#}")));
                completion.fail_with_retry_after_margin_and_lease(
                    error,
                    FailureStage::Submission,
                    retry_after_margin,
                    rian_provider.then_some(active_lease),
                )?;
                if let Some((code, message)) = account_restriction {
                    restricted_accounts.push((
                        job.provider.clone(),
                        job.account_id.clone(),
                        code,
                        message,
                    ));
                }
            }
        }
        if index + 1 < job_count
            && let Some(delay) = throttle.job_delay()
        {
            tokio::time::sleep(delay).await;
        }
    }
    let finished_at = now.saturating_add(sync_started.elapsed().as_secs() as i64);
    let pruned = network_db.prune_succeeded_ir_score_jobs(finished_at)?;
    if pruned > 0 {
        tracing::debug!(pruned, "pruned succeeded IR score jobs");
    }
    Ok(report)
}

/// 旧来の BATTLE AS スコアは送らずに対象外として記録する。記録したら true。
pub(super) fn mark_legacy_battle_as_ineligible(
    network_db: &mut NetworkDatabase,
    job: &IrScoreJobRecord,
    now: i64,
    report: &mut IrSyncReport,
) -> Result<bool> {
    let legacy = job.kind == IrJobKind::Score
        && serde_json::from_str::<serde_json::Value>(&job.payload_json).is_ok_and(|payload| {
            let options = &payload["play_options"];
            crate::ir::payload::is_legacy_battle_as(
                options["double_option"].as_str(),
                options["source_kind"].as_str(),
                options["auto_scratch_scoring"].as_str(),
            )
        });
    if legacy {
        // Excluded by the submission policy, so this is not a send failure.
        let message = crate::ir::payload::LEGACY_BATTLE_AS_MESSAGE;
        network_db.mark_ir_score_job_status(job.id, IrScoreJobStatus::Ineligible, now, message)?;
        report.messages.push(format!("job {}: {message}", job.id));
    }
    Ok(legacy)
}

fn should_skip_deleted_claimed_job(
    network_db: &mut NetworkDatabase,
    job: &IrScoreJobRecord,
    lease: IrSendingLease,
    now: i64,
    report: &mut IrSyncReport,
) -> Result<bool> {
    use crate::storage::network_db::ClaimedJobDeleteState;

    let state =
        network_db.check_claimed_ir_score_job_delete_state(job.id, job.kind, job.local_score_id)?;
    if state == ClaimedJobDeleteState::Active {
        return Ok(false);
    }
    record_skipped_deleted_claimed_job(network_db, job, lease, state, now, report)?;
    Ok(true)
}

fn is_rian_job(ir_config: &IrConfig, job: &IrScoreJobRecord) -> bool {
    crate::ir::rian_ir::is_rian_ir_provider(&job.provider)
        || ir_config.providers.iter().any(|provider| {
            crate::ir::rian_ir::is_rian_ir_config(provider)
                && crate::ir::provider_key::configured_provider_key(provider)
                    == Some(job.provider.as_str())
        })
}

fn mark_job_rejected(
    network_db: &mut NetworkDatabase,
    job: &IrScoreJobRecord,
    expected_lease: Option<IrSendingLease>,
    now: i64,
    message: &str,
) -> Result<bool> {
    match expected_lease {
        Some(lease) => network_db.mark_ir_score_job_rejected_if_leased(job.id, lease, now, message),
        None => {
            network_db.mark_ir_score_job_rejected(job.id, now, message)?;
            Ok(true)
        }
    }
}

fn mark_job_failed(
    network_db: &mut NetworkDatabase,
    job: &IrScoreJobRecord,
    expected_lease: Option<IrSendingLease>,
    now: i64,
    message: &str,
) -> Result<bool> {
    match expected_lease {
        Some(lease) => {
            network_db.mark_ir_score_job_failed_if_leased(job.id, lease, now, message, None)
        }
        None => {
            network_db.mark_ir_score_job_failed(job.id, now, message, None)?;
            Ok(true)
        }
    }
}

fn record_skipped_lost_lease(job: &IrScoreJobRecord, report: &mut IrSyncReport) {
    report.processed = report.processed.saturating_sub(1);
    report
        .messages
        .push(format!("job {}: skipped before submission (sending lease was lost)", job.id));
    tracing::warn!(
        job_id = job.id,
        provider = job.provider,
        "skipping IR job because sending lease ownership was lost"
    );
}

fn record_skipped_deleted_claimed_job(
    network_db: &mut NetworkDatabase,
    job: &IrScoreJobRecord,
    lease: IrSendingLease,
    state: crate::storage::network_db::ClaimedJobDeleteState,
    now: i64,
    report: &mut IrSyncReport,
) -> Result<()> {
    use crate::storage::network_db::ClaimedJobDeleteState;

    match state {
        ClaimedJobDeleteState::Active => Ok(()),
        ClaimedJobDeleteState::PausedPendingDelete => {
            if !network_db.release_paused_sending_ir_score_job(job.id, lease, now)? {
                record_skipped_lost_lease(job, report);
                return Ok(());
            }
            report.processed = report.processed.saturating_sub(1);
            report.messages.push(format!(
                "job {}: skipped before submission (local score deletion pending)",
                job.id
            ));
            Ok(())
        }
        ClaimedJobDeleteState::Deleted => {
            report.processed = report.processed.saturating_sub(1);
            report
                .messages
                .push(format!("job {}: skipped before submission (local score deleted)", job.id));
            Ok(())
        }
    }
}
