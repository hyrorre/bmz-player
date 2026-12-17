use super::*;
use crate::storage::network_db::NetworkDatabase;

/// リザルト遷移時に呼ぶ。IR 未設定なら `None`。
///
/// 起動するタスク:
/// 1. pending スコアジョブの即時送信 (このリザルト分を含む)
/// 2. prefetch 設定が ON の scope のランキング取得
///
/// prefetch が両方 OFF でも、パネル表示時のタブ選択で遅延取得できる。
pub fn spawn_result_ir_task(
    paths: &crate::paths::ProfilePaths,
    logs_dir: PathBuf,
    ir_config: &IrConfig,
    local_score_id: i64,
    chart_sha256_hex: String,
    chart_md5_hex: Option<String>,
    ln_policy: LnScorePolicy,
    double_option: DoubleOptionScoreBucket,
    rule_mode: RuleMode,
    bokutachi_game: Option<crate::ir::bokutachi::Game>,
) -> Option<ResultIrState> {
    spawn_result_ir_task_for_target(
        paths.root_dir.clone(),
        paths.score_db.clone(),
        paths.network_db.clone(),
        logs_dir,
        ir_config,
        ResultIrTarget::Chart {
            local_score_id,
            played_kaleid: None,
            chart_sha256_hex,
            chart_md5_hex,
            ln_policy,
            double_option,
            rule_mode,
            bokutachi_game,
        },
    )
}

/// オートプレイ・リプレイ再生のリザルト用 state を作る。IR 未設定なら `None`。
///
/// 送信は行わず、IR 接続 timer も進めない。Global ranking は
/// [`ResultIrState::apply_select_cache`] で選曲キャッシュから反映する。
pub fn cached_result_ir_state(
    profile_root: PathBuf,
    ir_config: &IrConfig,
    chart_sha256_hex: String,
    chart_md5_hex: Option<String>,
    ln_policy: LnScorePolicy,
    double_option: DoubleOptionScoreBucket,
    rule_mode: RuleMode,
    bokutachi_game: Option<crate::ir::bokutachi::Game>,
    played_kaleid: bmz_chart::kaleid::KaleidProvenance,
) -> Option<ResultIrState> {
    let provider = crate::ir::provider_key::primary_provider_config(ir_config)?;
    let provider_key = crate::ir::provider_key::configured_provider_key(provider)?;
    let (sender, receiver) = channel();
    Some(ResultIrState {
        submit: IrSubmitState::Done { submitted: 0, failed: 0, message: None, status: None },
        provider_submissions: Vec::new(),
        local_submission_notice: None,
        // LR2 rankings are local only: nothing is fetched, so nothing is loading.
        global: if rule_mode == RuleMode::Lr2 {
            RankingLoadState::NotRequested
        } else {
            RankingLoadState::Loading
        },
        self_and_rivals: RankingLoadState::NotRequested,
        active_tab: ResultRankingTab::Global,
        chart_restricted: false,
        ir_connect_begin_at: None,
        ir_connect_success_at: None,
        ir_connect_fail_at: None,
        provider_name: bmz_render::scene::ResultIrRankingName::from_display_name(
            crate::ir::provider_key::configured_provider_display_name(provider)?,
        ),
        user_name: bmz_render::scene::ResultIrRankingName::from_display_name(
            &provider.account_display_name,
        ),
        global_skin_scroll_offset: 0,
        self_and_rivals_skin_scroll_offset: 0,
        source: ResultIrSource::SelectCache { resolved: false },
        _bokutachi_result_lifetime: None,
        query: ResultIrTaskQuery {
            profile_root,
            provider: provider_key.to_string(),
            account_id: provider.account_id.clone(),
            base_url: provider.base_url.clone(),
            ranking_primary: true,
            target: ResultIrTarget::Chart {
                local_score_id: 0,
                played_kaleid: Some(played_kaleid),
                chart_sha256_hex,
                chart_md5_hex,
                ln_policy,
                double_option,
                rule_mode,
                bokutachi_game,
            },
        },
        sender,
        receiver,
    })
}

pub fn spawn_course_result_ir_task(
    profile_root: PathBuf,
    score_db_path: PathBuf,
    network_db_path: PathBuf,
    logs_dir: PathBuf,
    ir_config: &IrConfig,
    local_score_id: i64,
    hashes: ResultIrCourseHashes,
    gauge: String,
    ln_policy: String,
    rule_mode: RuleMode,
) -> Option<ResultIrState> {
    spawn_result_ir_task_for_target(
        profile_root,
        score_db_path,
        network_db_path,
        logs_dir,
        ir_config,
        ResultIrTarget::Course {
            library_course_id: hashes.library_course_id,
            entry_kaleid: hashes.entry_kaleid,
            local_score_id,
            course_hash: hashes.local,
            rian_course_hash_v1: hashes.rian_v1,
            bms_ir_course_key: hashes.bms_ir,
            gauge,
            ln_policy,
            rule_mode,
        },
    )
}

pub(super) fn spawn_result_ir_task_for_target(
    profile_root: PathBuf,
    score_db_path: PathBuf,
    network_db_path: PathBuf,
    logs_dir: PathBuf,
    ir_config: &IrConfig,
    target: ResultIrTarget,
) -> Option<ResultIrState> {
    // A submit-only provider still needs Result submission feedback, even when
    // no ranking provider is configured. This does not select a ranking primary.
    let primary = crate::ir::provider_key::primary_provider_config(ir_config);
    let provider = primary.or_else(|| {
        ir_config.providers.iter().find(|p| {
            p.enabled
                && crate::ir::bokutachi::is_config(p)
                && !p.base_url.is_empty()
                && crate::ir::provider_key::configured_provider_key(p).is_some()
        })
    })?;
    let provider_key = crate::ir::provider_key::configured_provider_key(provider)?;
    let query = ResultIrTaskQuery {
        profile_root,
        provider: provider_key.to_string(),
        account_id: provider.account_id.clone(),
        base_url: provider.base_url.clone(),
        ranking_primary: primary.is_some(),
        target,
    };
    let mut submission_targets = Vec::new();
    let mut provider_submissions = Vec::new();
    for configured in &ir_config.providers {
        if !configured.enabled || configured.base_url.is_empty() {
            continue;
        }
        let Some(configured_key) = crate::ir::provider_key::configured_provider_key(configured)
        else {
            continue;
        };
        let Some(display_name) =
            crate::ir::provider_key::configured_provider_display_name(configured)
        else {
            continue;
        };
        submission_targets.push(ResultIrSubmissionTarget {
            provider: configured_key.to_string(),
            account_id: configured.account_id.clone(),
        });
        provider_submissions.push(ResultIrProviderSubmission {
            provider_key: configured_key.to_string(),
            display_name: display_name.to_string(),
            primary: configured_key == provider_key && query.ranking_primary,
            state: IrSubmitState::Sending,
            ineligible_reason: None,
        });
    }
    let (sender, receiver) = channel();
    let prefetch_global = query.supports_scope(IrRankingScope::Global);
    let bokutachi_primary = crate::ir::bokutachi::is_provider(&query.provider);
    let bokutachi_lifetime = super::bokutachi::spawn(
        &network_db_path,
        &score_db_path,
        &logs_dir,
        ir_config,
        &query,
        &submission_targets,
        &sender,
        prefetch_global && bokutachi_primary,
    );

    let mut state = ResultIrState {
        local_submission_notice: None,
        submit: IrSubmitState::Sending,
        provider_submissions,
        global: RankingLoadState::NotRequested,
        self_and_rivals: RankingLoadState::NotRequested,
        active_tab: ResultRankingTab::Global,
        chart_restricted: false,
        ir_connect_begin_at: Some(Instant::now()),
        ir_connect_success_at: None,
        ir_connect_fail_at: None,
        provider_name: bmz_render::scene::ResultIrRankingName::from_display_name(
            crate::ir::provider_key::configured_provider_display_name(provider)?,
        ),
        user_name: bmz_render::scene::ResultIrRankingName::from_display_name(
            &provider.account_display_name,
        ),
        global_skin_scroll_offset: 0,
        self_and_rivals_skin_scroll_offset: 0,
        source: ResultIrSource::Submission,
        _bokutachi_result_lifetime: bokutachi_lifetime,
        query: query.clone(),
        sender: sender.clone(),
        receiver,
    };

    let submit_sender = sender.clone();
    let ir_config = ir_config.clone();
    let submit_query = query.clone();
    let submission_targets_for_task: Vec<_> = submission_targets
        .into_iter()
        .filter(|target| !crate::ir::bokutachi::is_provider(&target.provider))
        .collect();
    let prefetch_submission_ranking = prefetch_global && !bokutachi_primary;
    // global は Result スキンの NUMBER_IR_RANK / OPTION_IR_* 表示にも使うため、
    // prefetch 設定に関わらず常に取得する。rivals scope のみ設定に従う。
    let prefetch_rivals =
        query.supports_scope(IrRankingScope::SelfAndRivals) && state_prefetch_rivals(&ir_config);
    tokio::spawn(async move {
        let now = now_unix_seconds();
        let primary_outcome = async {
            crate::storage::migration::migrate_network_db(&network_db_path)?;
            if bokutachi_primary {
                return Ok(IrSyncReport::default());
            }
            let mut network_db =
                crate::storage::network_db::NetworkDatabase::open(&network_db_path)?;
            let (kind, local_score_id) = submit_query.target.submission_job();
            sync_pending_ir_jobs_filtered(
                &mut network_db,
                &score_db_path,
                &submit_query.profile_root,
                &logs_dir,
                &ir_config,
                IrSyncJobFilter {
                    provider_key: &submit_query.provider,
                    account_id: &submit_query.account_id,
                    kind,
                    local_score_id: Some(local_score_id),
                },
                now,
                1,
                crate::storage::network_db::IrJobRetryFilter::RespectBackoff,
                IrSyncThrottle::none(),
            )
            .await
        }
        .await;
        match primary_outcome {
            Ok(report) => {
                let primary_processed = report.submitted.saturating_add(report.failed);
                let mut included_global_ranking =
                    included_global_ranking_for_query(&submit_query, &report);

                if !bokutachi_primary && primary_processed > 0 {
                    let _ = submit_sender.send(ResultIrEvent::Submit {
                        provider: submit_query.provider.clone(),
                        status: None,
                        submitted: report.submitted,
                        failed: report.failed,
                        message: report.messages.first().cloned(),
                    });
                } else if !bokutachi_primary {
                    // 常駐同期が primary job を先に claim した場合だけ、そのjobの
                    // 完了を確認する。secondary provider の応答はランキング取得を待たせない。
                    let primary_target = ResultIrSubmissionTarget {
                        provider: submit_query.provider.clone(),
                        account_id: submit_query.account_id.clone(),
                    };
                    for event in watch_result_submissions(
                        &network_db_path,
                        &submit_query,
                        std::slice::from_ref(&primary_target),
                    )
                    .await
                    {
                        let _ = submit_sender.send(event);
                    }
                }

                if prefetch_submission_ranking && included_global_ranking.is_none() {
                    match stored_included_global_ranking(&network_db_path, &submit_query) {
                        Ok(Some(ranking)) => included_global_ranking = Some(ranking),
                        Ok(None) => {}
                        Err(error) => tracing::warn!(
                            %error,
                            "failed to load the completed primary IR submission response",
                        ),
                    }
                }

                let other_submission_targets = submission_targets_for_task
                    .iter()
                    .filter(|target| {
                        target.provider != submit_query.provider
                            || target.account_id != submit_query.account_id
                    })
                    .cloned()
                    .collect::<Vec<_>>();

                start_ranking_prefetches_then(
                    &submit_query,
                    included_global_ranking,
                    prefetch_submission_ranking,
                    prefetch_rivals,
                    &submit_sender,
                    spawn_ranking_fetch,
                    async {
                        // ランキング取得はprimaryの今回分が完了した時点で開始済み。
                        // secondary送信やbacklogは別の継続処理として進める。
                        let secondary_processed = match sync_current_secondary_submissions(
                            &network_db_path,
                            &score_db_path,
                            &submit_query.profile_root,
                            &logs_dir,
                            &ir_config,
                            &submit_query,
                            &submission_targets_for_task,
                        )
                        .await
                        {
                            Ok(processed) => processed,
                            Err(error) => {
                                tracing::warn!(%error, "failed to sync current secondary IR submissions from Result");
                                0
                            }
                        };
                        let current_processed =
                            primary_processed.saturating_add(secondary_processed);

                        // 今回分を全providerについて優先した後、残りの枠でpending backlogを送る。
                        let remaining_outcome = async {
                            let mut network_db =
                                crate::storage::network_db::NetworkDatabase::open(
                                    &network_db_path,
                                )?;
                            // BMZ IR の score job はまとめて送る（ランキングは取らない）。
                            sync_pending_ir_jobs_batched(
                                &mut network_db,
                                &score_db_path,
                                &submit_query.profile_root,
                                &logs_dir,
                                &ir_config,
                                IR_SYNC_BATCH_LIMIT.saturating_sub(current_processed),
                            )
                            .await
                        }
                        .await;
                        if let Err(error) = remaining_outcome {
                            tracing::warn!(%error, "failed to sync remaining IR jobs from Result");
                        }
                        // primary状態は先に通知済みなので、残りのproviderだけを監視する。
                        for event in watch_result_submissions(
                            &network_db_path,
                            &submit_query,
                            &other_submission_targets,
                        )
                        .await
                        {
                            let _ = submit_sender.send(event);
                        }
                    },
                )
                .await;
            }
            Err(error) => {
                let message = format!("{error:#}");
                for target in &submission_targets_for_task {
                    let _ = submit_sender.send(ResultIrEvent::Submit {
                        provider: target.provider.clone(),
                        status: None,
                        submitted: 0,
                        failed: 0,
                        message: Some(message.clone()),
                    });
                }
                start_ranking_prefetches_then(
                    &submit_query,
                    None,
                    prefetch_submission_ranking,
                    prefetch_rivals,
                    &submit_sender,
                    spawn_ranking_fetch,
                    async {},
                )
                .await;
            }
        }
    });

    if prefetch_global {
        state.global = RankingLoadState::Loading;
    }
    if prefetch_rivals {
        state.self_and_rivals = RankingLoadState::Loading;
    }
    Some(state)
}

async fn start_ranking_prefetches_then<F>(
    query: &ResultIrTaskQuery,
    global_ranking: Option<ResultIrRanking>,
    prefetch_global: bool,
    prefetch_rivals: bool,
    sender: &Sender<ResultIrEvent>,
    spawn_fetch: fn(ResultIrTaskQuery, IrRankingScope, Sender<ResultIrEvent>),
    followup: F,
) where
    F: std::future::Future<Output = ()>,
{
    if prefetch_global {
        if let Some(ranking) = global_ranking {
            let _ = sender.send(ResultIrEvent::Ranking {
                provider: query.provider.clone(),
                scope: IrRankingScope::Global,
                result: Ok(ranking),
            });
        } else {
            spawn_fetch(query.clone(), IrRankingScope::Global, sender.clone());
        }
    }
    if prefetch_rivals {
        spawn_fetch(query.clone(), IrRankingScope::SelfAndRivals, sender.clone());
    }
    followup.await;
}

async fn sync_current_secondary_submissions(
    network_db_path: &std::path::Path,
    score_db_path: &std::path::Path,
    profile_root: &std::path::Path,
    logs_dir: &std::path::Path,
    ir_config: &IrConfig,
    query: &ResultIrTaskQuery,
    targets: &[ResultIrSubmissionTarget],
) -> anyhow::Result<u32> {
    let secondary_targets = current_secondary_submission_targets(query, targets);
    if secondary_targets.is_empty() {
        return Ok(0);
    }

    let mut network_db = crate::storage::network_db::NetworkDatabase::open(network_db_path)?;
    let (kind, local_score_id) = query.target.submission_job();
    let mut processed = 0u32;
    for target in secondary_targets {
        match sync_pending_ir_jobs_filtered(
            &mut network_db,
            score_db_path,
            profile_root,
            logs_dir,
            ir_config,
            IrSyncJobFilter {
                provider_key: &target.provider,
                account_id: &target.account_id,
                kind,
                local_score_id: Some(local_score_id),
            },
            now_unix_seconds(),
            1,
            crate::storage::network_db::IrJobRetryFilter::RespectBackoff,
            IrSyncThrottle::none(),
        )
        .await
        {
            Ok(report) => {
                processed =
                    processed.saturating_add(report.submitted.saturating_add(report.failed));
            }
            Err(error) => tracing::warn!(
                %error,
                provider = target.provider,
                account_id = target.account_id,
                "failed to sync current secondary IR submission from Result",
            ),
        }
    }
    Ok(processed)
}

fn current_secondary_submission_targets<'a>(
    query: &ResultIrTaskQuery,
    targets: &'a [ResultIrSubmissionTarget],
) -> Vec<&'a ResultIrSubmissionTarget> {
    targets
        .iter()
        .filter(|target| target.provider != query.provider || target.account_id != query.account_id)
        .collect()
}

/// 常駐同期との claim race があっても、今回の attempt の provider 別終端状態を待つ。
pub(super) async fn watch_result_submissions(
    network_db_path: &std::path::Path,
    query: &ResultIrTaskQuery,
    targets: &[ResultIrSubmissionTarget],
) -> Vec<ResultIrEvent> {
    const POLL_INTERVAL: Duration = Duration::from_millis(250);
    const MAX_POLLS: usize = 120;
    let (kind, local_score_id) = query.target.submission_job();
    let mut latest_jobs = Vec::new();

    for _ in 0..MAX_POLLS {
        match NetworkDatabase::open(network_db_path)
            .and_then(|db| result_submission_jobs(&db, kind, local_score_id))
        {
            Ok(jobs) => {
                latest_jobs = jobs;
                let mut events = Vec::with_capacity(targets.len());
                let mut all_finished = true;
                for target in targets {
                    let provider_jobs = latest_jobs
                        .iter()
                        .filter(|job| {
                            job.provider == target.provider && job.account_id == target.account_id
                        })
                        .cloned()
                        .collect::<Vec<_>>();
                    if let Some((submitted, failed, message)) =
                        submission_result_from_jobs(&provider_jobs)
                    {
                        events.push(ResultIrEvent::Submit {
                            provider: target.provider.clone(),
                            status: submission_status_from_jobs(&provider_jobs),
                            submitted,
                            failed,
                            message,
                        });
                    } else {
                        all_finished = false;
                    }
                }
                if all_finished {
                    return events;
                }
            }
            Err(error) => {
                let message = format!("failed to read IR submission status: {error:#}");
                return targets
                    .iter()
                    .map(|target| ResultIrEvent::Submit {
                        provider: target.provider.clone(),
                        status: None,
                        submitted: 0,
                        failed: 0,
                        message: Some(message.clone()),
                    })
                    .collect();
            }
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }

    targets
        .iter()
        .map(|target| {
            let provider_jobs = latest_jobs
                .iter()
                .filter(|job| {
                    job.provider == target.provider && job.account_id == target.account_id
                })
                .cloned()
                .collect::<Vec<_>>();
            let (submitted, failed, message) = submission_result_from_jobs(&provider_jobs)
                .unwrap_or_else(|| (0, 0, Some("timed out waiting for IR submission".to_string())));
            ResultIrEvent::Submit {
                provider: target.provider.clone(),
                submitted,
                failed,
                message,
                status: submission_status_from_jobs(&provider_jobs),
            }
        })
        .collect()
}

pub(super) fn result_submission_jobs(
    db: &NetworkDatabase,
    kind: IrJobKind,
    local_score_id: i64,
) -> anyhow::Result<Vec<IrScoreJobRecord>> {
    let mut jobs = Vec::new();
    for job in db.ir_score_jobs_for_local_score(kind, local_score_id)? {
        // A folder hold ends this Result's wait; the job's send state stays intact.
        if !db.ir_folder_holds_job(job.id)? {
            jobs.push(job);
        }
    }
    Ok(jobs)
}

fn submission_status_from_jobs(jobs: &[IrScoreJobRecord]) -> Option<IrScoreJobStatus> {
    let [job] = jobs else {
        return None;
    };
    crate::ir::bokutachi::is_provider(&job.provider)
        .then(|| IrScoreJobStatus::parse(&job.status))
        .flatten()
}

pub(super) fn submission_result_from_jobs(
    jobs: &[IrScoreJobRecord],
) -> Option<(u32, u32, Option<String>)> {
    if jobs.is_empty() {
        return Some((0, 0, None));
    }
    if jobs.iter().all(|job| crate::ir::bokutachi::is_provider(&job.provider)) {
        let submitted = jobs.iter().filter(|job| job.status == "succeeded").count() as u32;
        let failed = jobs.iter().filter(|job| job.status == "failed").count() as u32;
        let message = jobs.iter().find_map(|job| {
            (!job.last_error.is_empty()).then(|| {
                if job.status == "ineligible" {
                    format!("Bokutachi: ineligible: {}", job.last_error)
                } else {
                    job.last_error.clone()
                }
            })
        });
        return Some((submitted, failed, message));
    }
    let failed: Vec<_> =
        jobs.iter().filter(|job| job.status == IrScoreJobStatus::Failed.as_str()).collect();
    if !failed.is_empty() {
        return Some((
            0,
            failed.len() as u32,
            failed
                .iter()
                .find_map(|job| (!job.last_error.is_empty()).then(|| job.last_error.clone())),
        ));
    }
    if jobs.iter().all(|job| job.status == IrScoreJobStatus::Succeeded.as_str()) {
        return Some((jobs.len() as u32, 0, None));
    }
    None
}

pub(super) fn elapsed_since_ms(started_at: Instant) -> i32 {
    started_at.elapsed().as_millis().min(i32::MAX as u128) as i32
}

pub(super) fn state_prefetch_rivals(ir_config: &IrConfig) -> bool {
    ir_config.prefetch_rival_ranking_on_score_submit
}

pub(super) fn included_global_ranking_for_query(
    query: &ResultIrTaskQuery,
    report: &IrSyncReport,
) -> Option<ResultIrRanking> {
    let ResultIrTarget::Chart { local_score_id, chart_sha256_hex, .. } = &query.target else {
        return None;
    };
    report
        .included_rankings
        .iter()
        .find(|ranking| {
            ranking.provider == query.provider
                && ranking.account_id == query.account_id
                && ranking.kind == IrJobKind::Score
                && ranking.local_score_id == *local_score_id
                && ranking.ranking.chart.sha256 == *chart_sha256_hex
                && ranking.ranking.ranking.scope == IrRankingScope::Global
        })
        .map(|ranking| {
            chart_ranking_to_result_ir_ranking_with_previous(
                &ranking.ranking,
                ranking.previous_rank,
            )
        })
}

fn stored_included_global_ranking(
    network_db_path: &std::path::Path,
    query: &ResultIrTaskQuery,
) -> anyhow::Result<Option<ResultIrRanking>> {
    let ResultIrTarget::Chart { local_score_id, .. } = &query.target else {
        return Ok(None);
    };
    let response_json = crate::storage::network_db::NetworkDatabase::open(network_db_path)?
        .latest_ir_score_submission_response(
            &query.provider,
            &query.account_id,
            IrJobKind::Score,
            *local_score_id,
        )?;
    let Some(response_json) = response_json else {
        return Ok(None);
    };
    let response = serde_json::from_str::<IrSubmitResponse>(&response_json)?;
    Ok(included_global_ranking_from_response(query, &response))
}

pub(super) fn included_global_ranking_from_response(
    query: &ResultIrTaskQuery,
    response: &IrSubmitResponse,
) -> Option<ResultIrRanking> {
    let ResultIrTarget::Chart { chart_sha256_hex, .. } = &query.target else {
        return None;
    };
    let ranking =
        response.rankings.get(&IrRankingScope::Global).filter(|ranking| ranking.succeeded)?;
    let data = ranking.data.as_ref().filter(|data| data.chart.sha256 == *chart_sha256_hex)?;
    Some(chart_ranking_to_result_ir_ranking_with_previous(data, ranking.previous_rank))
}

pub(super) fn spawn_ranking_fetch(
    query: ResultIrTaskQuery,
    scope: IrRankingScope,
    sender: Sender<ResultIrEvent>,
) {
    tokio::spawn(async move {
        fetch_ranking_and_send(&query, scope, &sender).await;
    });
}

pub(super) async fn fetch_ranking_and_send(
    query: &ResultIrTaskQuery,
    scope: IrRankingScope,
    sender: &Sender<ResultIrEvent>,
) {
    let result = fetch_result_ranking(query, scope).await.map_err(|error| format!("{error:#}"));
    let _ = sender.send(ResultIrEvent::Ranking { provider: query.provider.clone(), scope, result });
}

pub(super) async fn fetch_result_ranking(
    query: &ResultIrTaskQuery,
    scope: IrRankingScope,
) -> anyhow::Result<ResultIrRanking> {
    match &query.target {
        ResultIrTarget::Chart {
            local_score_id,
            played_kaleid,
            chart_sha256_hex,
            chart_md5_hex,
            ln_policy,
            double_option,
            rule_mode,
            bokutachi_game,
        } => {
            if !crate::ir::bokutachi::is_provider(&query.provider) {
                let provenance = match played_kaleid {
                    Some(provenance) => provenance.clone(),
                    None => crate::storage::score_db::ScoreDatabase::open(
                        &query.profile_root.join("score.db"),
                    )?
                    .kaleid_evidence(*local_score_id)?
                    .map(|evidence| evidence.provenance)
                    .unwrap_or_default(),
                };
                let blocked = if crate::ir::bms_ir::is_bms_ir_provider(&query.provider) {
                    crate::ir::kaleid::bms_ir_block_reason(&provenance)
                } else if crate::ir::rian_ir::is_rian_ir_provider(&query.provider) {
                    crate::ir::kaleid::rian_ir_block_reason(&provenance)
                } else {
                    None
                };
                if let Some(reason) = blocked {
                    anyhow::bail!(reason);
                }
            }
            let ranking = fetch_ranking(
                &ResultIrQuery {
                    local_score_id: Some(*local_score_id),
                    profile_root: query.profile_root.clone(),
                    provider: query.provider.clone(),
                    base_url: query.base_url.clone(),
                    chart_sha256_hex: chart_sha256_hex.clone(),
                    chart_md5_hex: chart_md5_hex.clone(),
                    ln_policy: *ln_policy,
                    double_option: *double_option,
                    rule_mode: *rule_mode,
                    bokutachi_game: *bokutachi_game,
                },
                scope,
            )
            .await?;
            Ok(chart_ranking_to_result_ir_ranking(&ranking))
        }
        ResultIrTarget::Course {
            library_course_id,
            entry_kaleid,
            local_score_id,
            course_hash,
            rian_course_hash_v1,
            bms_ir_course_key,
            gauge,
            ln_policy,
            rule_mode,
            ..
        } => {
            if crate::ir::bms_ir::is_bms_ir_provider(&query.provider) {
                anyhow::ensure!(
                    !entry_kaleid.is_empty(),
                    "BMS-IR: コース各曲の拡張解釈情報がありません。"
                );
            }
            for provenance in entry_kaleid {
                let blocked = if crate::ir::bms_ir::is_bms_ir_provider(&query.provider) {
                    crate::ir::kaleid::bms_ir_block_reason(provenance)
                } else if crate::ir::rian_ir::is_rian_ir_provider(&query.provider) {
                    crate::ir::kaleid::rian_ir_block_reason(provenance)
                } else {
                    None
                };
                if let Some(reason) = blocked {
                    anyhow::bail!(reason);
                }
            }
            if scope != IrRankingScope::Global {
                anyhow::bail!("course IR ranking supports global scope only");
            }
            let ranking = crate::ir::ranking::fetch_course_ranking(
                &query.profile_root,
                &query.provider,
                &query.base_url,
                &crate::ir::ranking::CourseRankingTarget {
                    library_course_id: *library_course_id,
                    local_course_score_id: Some(*local_score_id),
                    course_hash: course_hash.clone(),
                    rian_course_hash_v1: rian_course_hash_v1.clone(),
                    bms_ir_course_key: bms_ir_course_key.clone(),
                    gauge: gauge.clone(),
                    ln_policy: ln_policy.clone(),
                    rule_mode: *rule_mode,
                },
            )
            .await?;
            Ok(course_ranking_to_result_ir_ranking(&ranking))
        }
    }
}

pub(super) fn now_unix_seconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bokutachi_result_status_does_not_depend_on_message_wording() {
        let mut job = IrScoreJobRecord {
            id: 1,
            provider: "bokutachi".into(),
            account_id: "42".into(),
            kind: IrJobKind::Course,
            local_score_id: 1,
            chart_sha256: [7; 32],
            ln_policy: LnScorePolicy::ForceLn,
            payload_json: "{}".into(),
            status: String::new(),
            attempt_count: 1,
            next_attempt_at: 0,
            last_error: "a diagnostic whose wording may change".into(),
            created_at: 1,
            updated_at: 2,
        };
        for status in [
            IrScoreJobStatus::Succeeded,
            IrScoreJobStatus::NoChange,
            IrScoreJobStatus::NotCleared,
            IrScoreJobStatus::Ineligible,
            IrScoreJobStatus::Failed,
        ] {
            job.status = status.as_str().into();
            assert_eq!(submission_status_from_jobs(std::slice::from_ref(&job)), Some(status));
            job.last_error.clear();
            assert_eq!(submission_status_from_jobs(std::slice::from_ref(&job)), Some(status));
        }
        job.status = "unexpected".into();
        assert_eq!(submission_status_from_jobs(&[job]), None);
    }

    #[tokio::test]
    async fn result_watch_finishes_neutrally_for_a_held_pending_job() {
        use crate::storage::network_db::NewIrScoreJob;

        let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
        let mut boot = data.boot();
        let provider = "bmz-official";
        let account = "account";
        let job_id = boot
            .network_db
            .enqueue_ir_score_job(&NewIrScoreJob {
                provider: provider.into(),
                account_id: account.into(),
                kind: IrJobKind::Score,
                local_score_id: 42,
                chart_sha256: [7; 32],
                ln_policy: LnScorePolicy::ForceLn,
                payload_json: "{}".into(),
                now: 1,
            })
            .unwrap();
        boot.network_db
            .conn()
            .execute("INSERT INTO ir_folder_held_jobs (job_id) VALUES (?1)", [job_id])
            .unwrap();
        let query = ResultIrTaskQuery {
            profile_root: boot.profile_paths.root_dir.clone(),
            provider: provider.into(),
            account_id: account.into(),
            base_url: "http://127.0.0.1:9".into(),
            ranking_primary: true,
            target: ResultIrTarget::Chart {
                local_score_id: 42,
                played_kaleid: None,
                chart_sha256_hex: "07".repeat(32),
                chart_md5_hex: None,
                ln_policy: LnScorePolicy::ForceLn,
                double_option: DoubleOptionScoreBucket::Off,
                rule_mode: RuleMode::Beatoraja,
                bokutachi_game: None,
            },
        };
        let targets =
            [ResultIrSubmissionTarget { provider: provider.into(), account_id: account.into() }];
        let events = tokio::time::timeout(
            Duration::from_secs(1),
            watch_result_submissions(&boot.profile_paths.network_db, &query, &targets),
        )
        .await
        .expect("a held job should finish without polling");
        assert!(matches!(
            events.as_slice(),
            [ResultIrEvent::Submit { status: None, submitted: 0, failed: 0, message: None, .. }]
        ));
        assert_eq!(
            boot.network_db.ir_score_jobs_for_local_score(IrJobKind::Score, 42).unwrap()[0].status,
            "pending"
        );
    }

    fn spawn_test_ranking_fetch(
        query: ResultIrTaskQuery,
        scope: IrRankingScope,
        sender: Sender<ResultIrEvent>,
    ) {
        tokio::spawn(async move {
            let _ = sender.send(ResultIrEvent::Ranking {
                provider: query.provider,
                scope,
                result: Ok(ResultIrRanking {
                    scope,
                    entries: Vec::new(),
                    clear_rate: None,
                    clear_counts: None,
                    self_rank: None,
                    previous_rank: None,
                    total: None,
                }),
            });
        });
    }

    #[test]
    fn current_attempt_selects_every_secondary_provider_and_account_before_backlog() {
        let query = ResultIrTaskQuery {
            profile_root: PathBuf::new(),
            provider: "bmz-official".to_string(),
            account_id: "primary-account".to_string(),
            base_url: "https://ir.example.test".to_string(),
            ranking_primary: true,
            target: ResultIrTarget::Chart {
                local_score_id: 42,
                played_kaleid: None,
                chart_sha256_hex: "chart".to_string(),
                chart_md5_hex: None,
                ln_policy: LnScorePolicy::AutoLn,
                double_option: DoubleOptionScoreBucket::Off,
                rule_mode: RuleMode::Beatoraja,
                bokutachi_game: None,
            },
        };
        let targets = vec![
            ResultIrSubmissionTarget {
                provider: "bmz-official".to_string(),
                account_id: "primary-account".to_string(),
            },
            ResultIrSubmissionTarget {
                provider: "bmz-official".to_string(),
                account_id: "secondary-account".to_string(),
            },
            ResultIrSubmissionTarget {
                provider: crate::ir::rian_ir::RIAN_IR_PROVIDER.to_string(),
                account_id: "rian-account".to_string(),
            },
        ];

        let selected = current_secondary_submission_targets(&query, &targets)
            .into_iter()
            .map(|target| (target.provider.as_str(), target.account_id.as_str()))
            .collect::<Vec<_>>();

        assert_eq!(
            selected,
            vec![
                ("bmz-official", "secondary-account"),
                (crate::ir::rian_ir::RIAN_IR_PROVIDER, "rian-account"),
            ]
        );
    }

    #[tokio::test]
    async fn global_ranking_prefetch_is_published_while_followup_work_is_pending() {
        let query = ResultIrTaskQuery {
            profile_root: PathBuf::new(),
            provider: crate::ir::rian_ir::RIAN_IR_PROVIDER.to_string(),
            account_id: String::new(),
            base_url: "https://rianir.link/".to_string(),
            ranking_primary: true,
            target: ResultIrTarget::Chart {
                local_score_id: 42,
                played_kaleid: None,
                chart_sha256_hex: "ab".repeat(32),
                chart_md5_hex: None,
                ln_policy: LnScorePolicy::AutoLn,
                double_option: DoubleOptionScoreBucket::Off,
                rule_mode: RuleMode::Beatoraja,
                bokutachi_game: None,
            },
        };
        let (sender, receiver) = channel();
        let task_query = query.clone();
        let task_sender = sender.clone();
        let task = tokio::spawn(async move {
            start_ranking_prefetches_then(
                &task_query,
                None,
                true,
                false,
                &task_sender,
                spawn_test_ranking_fetch,
                async { tokio::time::sleep(Duration::from_secs(30)).await },
            )
            .await;
        });

        let event = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                match receiver.try_recv() {
                    Ok(event) => break event,
                    Err(std::sync::mpsc::TryRecvError::Empty) => {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        panic!("ranking task disconnected before publishing its result")
                    }
                }
            }
        })
        .await
        .expect("ranking should arrive before follow-up work completes");

        match event {
            ResultIrEvent::Ranking { provider, scope, result } => {
                assert_eq!(provider, crate::ir::rian_ir::RIAN_IR_PROVIDER);
                assert_eq!(scope, IrRankingScope::Global);
                assert!(result.unwrap().entries.is_empty());
            }
            ResultIrEvent::Submit { .. } | ResultIrEvent::BokutachiAccepted { .. } => {
                panic!("expected a ranking event")
            }
        }
        assert!(!task.is_finished(), "follow-up work should still be pending");
        task.abort();
        let _ = task.await;
    }
}
