use super::*;
use anyhow::Context as _;

pub(super) fn enabled_provider(ir_config: &IrConfig) -> Option<(String, String)> {
    let provider = crate::ir::provider_key::primary_provider_config(ir_config)?;
    Some((
        crate::ir::provider_key::configured_provider_key(provider)?.to_string(),
        provider.base_url.clone(),
    ))
}

pub(super) fn spawn_fetch(
    query: ResultIrQuery,
    context: String,
    sha256: [u8; 32],
    requested_at: Instant,
    sender: Sender<FetchResult>,
) {
    tracing::debug!(chart = %query.chart_sha256_hex, "fetching select IR ranking");
    tokio::spawn(async move {
        let result = async {
            let global =
                crate::ir::ranking::fetch_ranking_with_limit(&query, IrRankingScope::Global, 200)
                    .await?;
            // Self-and-Rivals / Rivals scope は要認証。未ログイン等で失敗しても
            // グローバルランキング表示は維持する。
            let (self_and_rivals, rivals) =
                if crate::ir::rian_ir::is_rian_ir_provider(&query.provider) {
                    (None, None)
                } else {
                    let self_and_rivals = crate::ir::ranking::fetch_ranking_with_limit(
                        &query,
                        IrRankingScope::SelfAndRivals,
                        200,
                    )
                    .await;
                    let rivals = crate::ir::ranking::fetch_ranking_with_limit(
                        &query,
                        IrRankingScope::Rivals,
                        200,
                    )
                    .await;
                    (Some(self_and_rivals), Some(rivals))
                };
            anyhow::Ok((global, self_and_rivals, rivals))
        }
        .await;
        let _ = sender.send((context, sha256, requested_at, result));
    });
}

pub(super) fn spawn_course_fetch(
    provider: String,
    base_url: String,
    bms_ir_session: Option<RankingSession>,
    profile_root: std::path::PathBuf,
    context: String,
    target: SelectCourseIrTarget,
    requested_at: Instant,
    sender: Sender<CourseFetchResult>,
) {
    tokio::spawn(async move {
        let result = crate::ir::ranking::fetch_course_ranking(
            &profile_root,
            &provider,
            &base_url,
            bms_ir_session.as_ref(),
            &target,
        )
        .await;
        let _ = sender.send((context, target, requested_at, result));
    });
}

pub(super) fn spawn_rival_fetch(
    target: SelectRivalFetchTarget,
    profile_root: &Path,
    requested_at: Instant,
    sender: Sender<RivalFetchResult>,
) {
    let network_db_path = profile_root.join("network.db");
    let profile_root = profile_root.to_path_buf();
    tokio::spawn(async move {
        let result = async {
            crate::storage::migration::migrate_network_db(&network_db_path)?;
            let mut database = crate::storage::network_db::NetworkDatabase::open(&network_db_path)?;
            let cache = database.rival_score_cache_state(
                &target.provider,
                &target.rival_id,
                &target.body,
            )?;
            let (scores, etag) = if let Some(account_id) = &target.bmz_account_id {
                let credentials = crate::ir::sync::ensure_fresh_credentials(
                    &profile_root,
                    &target.provider,
                    &target.base_url,
                    now_unix_seconds(),
                )
                .await?;
                anyhow::ensure!(credentials.account_id == *account_id, "BMZ IR account changed");
                let client = crate::ir::bmz_official::BmzOfficialIrClient::new(
                    &target.base_url,
                    credentials.access_token,
                )?;
                let scores = client
                    .fetch_rival_best_scores(&target.rival_id, target.rule_mode)
                    .await?
                    .into_iter()
                    .map(convert_bmz_rival_score)
                    .collect::<anyhow::Result<Vec<_>>>()?;
                (scores, String::new())
            } else {
                let etag = (!cache.etag.is_empty()).then_some(cache.etag.as_str());
                let response = if crate::ir::bms_ir::is_bms_ir_provider(&target.provider) {
                    let credentials = crate::ir::sync::ensure_fresh_credentials(
                        &profile_root,
                        &target.provider,
                        &target.base_url,
                        now_unix_seconds(),
                    )
                    .await?;
                    crate::ir::bms_ir::BmsIrClient::new(&target.base_url)?
                        .fetch_rival_scores(
                            &target.rival_id,
                            target.rule_mode,
                            etag,
                            &credentials.account_id,
                            &credentials.access_token,
                        )
                        .await?
                } else {
                    crate::ir::rian_ir::RianIrClient::new(&target.base_url)?
                        .fetch_rival_scores(&target.rival_id, &target.body, etag)
                        .await?
                };
                if response.not_modified {
                    return database.rival_scores(&target.provider, &target.rival_id, &target.body);
                }
                let scores = response
                    .scores
                    .into_iter()
                    .map(convert_rival_score)
                    .collect::<anyhow::Result<Vec<_>>>()?;
                (scores, response.etag)
            };
            let fetched_at = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_secs().min(i64::MAX as u64) as i64)
                .unwrap_or(0);
            database.replace_rival_scores(
                &target.provider,
                &target.rival_id,
                &target.body,
                &scores,
                &etag,
                fetched_at,
            )?;
            anyhow::Ok(scores)
        }
        .await
        .map(|scores| index_rival_scores(&target.provider, scores))
        .map_err(|error| format!("{error:#}"));
        let _ = sender.send((target, requested_at, result));
    });
}

pub(super) fn index_rival_scores(provider: &str, scores: Vec<IrRivalScoreRecord>) -> RivalScores {
    let discard_seed = crate::ir::bms_ir::is_bms_ir_provider(provider);
    scores
        .into_iter()
        .map(|mut score| {
            // BMS-IR does not identify the seed format.
            if discard_seed {
                score.play_seed = None;
            }
            ((score.chart_sha256, score.ln_mode, score.bmz_identity), score)
        })
        .collect()
}

fn convert_rival_score(
    score: crate::ir::rian_ir::RianRivalScore,
) -> anyhow::Result<IrRivalScoreRecord> {
    Ok(IrRivalScoreRecord {
        chart_sha256: hex_to_hash::<32>(&score.sha256)
            .with_context(|| format!("invalid rival score SHA-256: {}", score.sha256))?,
        ln_mode: score.ln_mode,
        bmz_identity: None,
        ex_score: score.ex_score,
        clear_type: score.clear_type,
        max_combo: score.max_combo,
        min_bp: score.min_bp,
        play_option: score.play_option,
        arrange_1p: score.arrange_1p,
        arrange_2p: score.arrange_2p,
        double_option: score.double_option,
        play_seed: score.play_seed,
    })
}

pub(super) fn convert_bmz_rival_score(
    score: crate::ir::bmz_official::BmzRivalBestScore,
) -> anyhow::Result<IrRivalScoreRecord> {
    let identity = BmzRivalScoreIdentity::from_values(&score.ln_policy, &score.double_option)
        .context("invalid BMZ IR rival score identity")?;
    // BMZ IR also accepts the legacy clear labels used by older score submissions.
    let clear_label = match score.clear_type.as_str() {
        "no_play" => "NoPlay",
        "failed" => "Failed",
        "assisted_easy_clear" => "AssistEasy",
        "easy_clear" => "Easy",
        "clear" => "Normal",
        "hard_clear" => "Hard",
        "ex_hard_clear" => "ExHard",
        "full_combo" => "FullCombo",
        "perfect" => "Perfect",
        label => label,
    };
    let clear = bmz_core::clear::ClearType::from_label(clear_label)
        .context("invalid BMZ IR rival clear type")?;
    Ok(IrRivalScoreRecord {
        chart_sha256: hex_to_hash::<32>(&score.chart_sha256)?,
        ln_mode: 0,
        bmz_identity: Some(identity),
        ex_score: score.ex_score,
        clear_type: clear as i32,
        max_combo: score.max_combo,
        min_bp: score.min_bp,
        play_option: 0,
        arrange_1p: score.arrange_1p.unwrap_or_default(),
        arrange_2p: score.arrange_2p.unwrap_or_default(),
        double_option: score.applied_double_option.unwrap_or(score.double_option),
        play_seed: score.play_seed,
    })
}

fn now_unix_seconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs().min(i64::MAX as u64) as i64)
        .unwrap_or(0)
}

/// rivals scope ランキングの先頭 (ライバル中ベスト) をスキン用に変換する。
pub(super) fn top_rival_snapshot(rivals: &IrRankingResult) -> Option<SelectRivalSnapshot> {
    let entry = rivals.ranking.entries.first()?;
    Some(SelectRivalSnapshot {
        display_name: entry.player.ranking_name(&entry.name_prefix),
        numeric_score_available: true,
        ex_score: entry.score.ex_score,
        clear_index: bmz_core::clear::ClearType::from_label(&entry.score.clear)
            .map_or(0, |clear| clear as i64),
        max_combo: entry.score.max_combo,
        bp: entry.score.min_bp,
        judge_counts: entry.score.judges.map(|judges| SelectRivalJudgeCounts {
            pgreat: judges.fast.pgreat.saturating_add(judges.slow.pgreat),
            great: judges.fast.great.saturating_add(judges.slow.great),
            good: judges.fast.good.saturating_add(judges.slow.good),
            bad: judges.fast.bad.saturating_add(judges.slow.bad),
            poor: judges.fast.poor.saturating_add(judges.slow.poor),
        }),
    })
}

pub(super) fn ranking_targets(ranking: &IrRankingResult) -> Vec<ResolvedTarget> {
    ranking
        .ranking
        .entries
        .iter()
        .map(|entry| {
            ResolvedTarget::from_ranking(
                &entry.player.ranking_name(&entry.name_prefix),
                entry.score.ex_score,
            )
        })
        .collect()
}

pub(super) fn battle_entries(
    ranking: &IrRankingResult,
    bms_ir_session: Option<&RankingSession>,
) -> Vec<SelectIrBattleEntry> {
    // BMS-IR identifies its seed format explicitly. Other IRs default to beatoraja.
    let default_seed_scheme =
        if bms_ir_session.is_some() { SeedScheme::Unknown } else { SeedScheme::Beatoraja24 };
    // A partial all_rules response must not authorize an unconfirmed seed or ghost.
    let legacy = ranking.all_rules.is_none()
        && bms_ir_session.and_then(RankingSession::all_rules) != Some(true);
    ranking
        .ranking
        .entries
        .iter()
        .map(|entry| {
            let record = entry.record.as_ref();
            // Only legacy rankings can infer availability from score_id or a raw seed.
            // Validate the format in seed_for once the source key mode is known.
            let old_ir =
                entry.score.score_id.as_deref().is_some_and(crate::ir::bms_ir::is_old_ir_score);
            let ghost_available = match bms_ir_session {
                Some(session) if old_ir => {
                    session.old_ir_ghost() && record.and_then(|r| r.ghost_available) == Some(true)
                }
                _ => record.and_then(|r| r.ghost_available).unwrap_or(legacy),
            };
            let seed_scheme =
                SeedScheme::from_ir_value(entry.score.seed_scheme.as_deref(), default_seed_scheme);
            let random_seed = entry
                .score
                .random_seed
                .filter(|_| record.and_then(|r| r.seed_replayable).unwrap_or(legacy));
            SelectIrBattleEntry {
                rank: entry.rank,
                player_id: entry.player.id.clone(),
                player_name: entry.player.ranking_name(&entry.name_prefix),
                score_id: entry.score.score_id.clone(),
                ghost_available,
                ex_score: entry.score.ex_score,
                clear: entry.score.clear.clone(),
                bp: entry.score.min_bp,
                max_combo: entry.score.max_combo,
                gauge: entry.score.gauge.clone(),
                verification: entry.score.verification.clone(),
                arrange_1p: entry.score.arrange_1p.clone(),
                arrange_2p: entry.score.arrange_2p.clone(),
                random_seed,
                seed_scheme,
                double_option: entry.score.double_option.clone(),
            }
        })
        .collect()
}

pub(super) fn result_ranking_targets(ranking: &ResultIrRanking) -> Vec<ResolvedTarget> {
    ranking
        .entries
        .iter()
        .map(|entry| ResolvedTarget::from_ranking(&entry.player_name, entry.ex_score))
        .collect()
}

pub(super) fn elapsed_since_ms(started_at: Instant) -> i32 {
    started_at.elapsed().as_millis().min(i32::MAX as u128) as i32
}

pub(super) fn next_target_above(
    scores_desc: &[ResolvedTarget],
    current_ex_score: u32,
) -> Option<ResolvedTarget> {
    if scores_desc.is_empty() {
        return None;
    }
    for (index, score) in scores_desc.iter().enumerate() {
        if score.ex_score <= current_ex_score {
            return Some(scores_desc[index.saturating_sub(1)].clone());
        }
    }
    scores_desc.first().cloned()
}
