//! Screen-independent ranking transport. UI caches and submission attempts stay in screens.
use super::bmz_official::{BmzOfficialIrClient, IrCourseRankingRequest, IrRankingRequest};
use super::sync::ensure_fresh_credentials;
use super::types::{IrCourseRankingResult, IrRankingResult, IrRankingScope};
use crate::config::profile_config::KeyModeConversionConfig;
use crate::ln_policy::LnScorePolicy;
use crate::select_options::DoubleOptionScoreBucket;
use crate::storage::library_db::ChartListItem;
use bmz_gameplay::rule::RuleMode;
use std::path::{Path, PathBuf};

/// The LR2 rule keeps its rankings local: no ranking is requested from an IR. This is a refusal
/// made before any communication, not a failed one, so screens treat it as "not fetched".
#[derive(Debug)]
pub(crate) struct LocalOnlyRule;

impl std::fmt::Display for LocalOnlyRule {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("LR2 rankings are local only")
    }
}

impl std::error::Error for LocalOnlyRule {}

/// These conversions can move notes to BGM. The ranking remains the original 7K chart's.
fn moves_notes_to_bgm(conversion: KeyModeConversionConfig) -> bool {
    matches!(
        conversion,
        KeyModeConversionConfig::SevenToSix | KeyModeConversionConfig::SevenToEight
    )
}

/// The library cannot predict a branch or the scratches/wheels removed by BATTLE AS.
pub(crate) fn library_total_notes(
    chart: &ChartListItem,
    ln_policy: LnScorePolicy,
    double_option: DoubleOptionScoreBucket,
    conversion: KeyModeConversionConfig,
) -> Option<u32> {
    if chart.has_bms_random || chart.kaleid.source.conditional || moves_notes_to_bgm(conversion) {
        return None;
    }
    let notes = chart.scored_total_notes(ln_policy);
    match double_option {
        DoubleOptionScoreBucket::Off => Some(notes),
        DoubleOptionScoreBucket::Battle => notes.checked_mul(2),
        DoubleOptionScoreBucket::BattleAutoScratch => None,
    }
}

/// Only report the played count if it represents the requested ranking.
pub(crate) fn play_total_notes(
    assist: &bmz_gameplay::session::AssistRuntime,
    applied_conversion: KeyModeConversionConfig,
    scored_total_notes: u32,
) -> Option<u32> {
    // AUTO SCRATCH raises the assist level without setting a mask bit.
    (assist.score_update_enabled()
        && assist.effective_mask == 0
        && !moves_notes_to_bgm(applied_conversion))
    .then_some(scored_total_notes)
}

/// Parameters that must match within one BMS-IR login. The login's
/// RankingSession fixes all_rules and old_ir_ghosts, including during the first fetch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BmsIrChartFilter {
    pub md5: Option<[u8; 16]>,
    pub total_notes: Option<u32>,
    pub ln_policy: LnScorePolicy,
    pub double_option: DoubleOptionScoreBucket,
    pub rule_mode: RuleMode,
}

#[derive(Debug, Clone)]
pub struct ChartRankingQuery {
    pub(crate) bms_ir_session: Option<super::bms_ir::RankingSession>,
    pub(crate) local_score_id: Option<i64>,
    pub profile_root: PathBuf,
    pub provider: String,
    pub base_url: String,
    pub chart_sha256_hex: String,
    /// Lowercase 32-digit MD5 of the chart file, including BMSON. `None` only when
    /// the file MD5 is unknown, e.g. a select row outside the library whose table
    /// data has no MD5.
    pub chart_md5_hex: Option<String>,
    pub total_notes: Option<u32>,
    pub ln_policy: LnScorePolicy,
    pub double_option: DoubleOptionScoreBucket,
    pub rule_mode: RuleMode,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CourseRankingTarget {
    pub(crate) library_course_id: Option<i64>,
    pub(crate) local_course_score_id: Option<i64>,
    pub course_hash: String,
    pub rian_course_hash_v1: String,
    pub bms_ir_course_key: Option<String>,
    pub double_option: DoubleOptionScoreBucket,
    pub gauge: String,
    pub ln_policy: String,
    pub rule_mode: RuleMode,
}

pub(crate) async fn fetch_course_ranking(
    profile_root: &Path,
    provider: &str,
    base_url: &str,
    bms_ir_session: Option<&super::bms_ir::RankingSession>,
    target: &CourseRankingTarget,
) -> anyhow::Result<IrCourseRankingResult> {
    if target.rule_mode == RuleMode::Lr2 {
        return Err(LocalOnlyRule.into());
    }
    let check = || {
        super::folder_privacy::check_course(
            profile_root,
            target.library_course_id,
            target.local_course_score_id,
        )
    };
    check()?;
    let now = now_unix_seconds();
    if crate::ir::rian_ir::is_rian_ir_provider(provider) {
        let credentials =
            ensure_fresh_credentials(profile_root, provider, base_url, now).await.ok();
        check()?;
        return crate::ir::rian_ir::RianIrClient::new(base_url)?
            .fetch_course_ranking(
                &target.rian_course_hash_v1,
                crate::ir::rian_ir::body_for_rule_mode(target.rule_mode),
                crate::ir::rian_ir::RIAN_IR_RANKING_LIMIT,
                credentials.as_ref().map(|credentials| credentials.account_id.as_str()),
            )
            .await;
    }
    let request = IrCourseRankingRequest {
        gauge: target.gauge.clone(),
        double_option: target.double_option,
        ln_policy: target.ln_policy.clone(),
        rule_mode: target.rule_mode,
        limit: 20,
    };
    if crate::ir::bms_ir::is_bms_ir_provider(provider) {
        let credentials = ensure_fresh_credentials(profile_root, provider, base_url, now).await?;
        super::bms_ir::RankingSession::check_current(
            bms_ir_session,
            base_url,
            &credentials.account_id,
        )?;
        return crate::ir::bms_ir::BmsIrClient::new(base_url)?
            .with_privacy(super::folder_privacy::RequestPrivacy::Course {
                profile_root: profile_root.to_owned(),
                library_course_id: target.library_course_id,
                local_course_score_id: target.local_course_score_id,
            })
            .fetch_course_ranking(
                &target.course_hash,
                target.bms_ir_course_key.as_deref().unwrap_or(""),
                &request,
                &credentials.account_id,
                &credentials.access_token,
            )
            .await;
    }
    let mut client = BmzOfficialIrClient::anonymous(base_url)?;
    // Global course ranking works anonymously; a signed-in request also returns
    // the player's own rank and the total.
    if let Ok(credentials) = ensure_fresh_credentials(profile_root, provider, base_url, now).await {
        client.set_access_token(credentials.access_token);
    }
    check()?;
    client.fetch_course_ranking(&target.course_hash, &request).await
}

pub(crate) async fn fetch_ranking(
    query: &ChartRankingQuery,
    scope: IrRankingScope,
) -> anyhow::Result<IrRankingResult> {
    let limit = result_ranking_limit(&query.provider);
    fetch_ranking_with_limit(query, scope, limit).await
}

pub(crate) fn result_ranking_limit(provider: &str) -> u32 {
    if crate::ir::rian_ir::is_rian_ir_provider(provider) {
        crate::ir::rian_ir::RIAN_IR_RANKING_LIMIT
    } else {
        crate::ir::types::default_ranking_limit()
    }
}

pub(crate) async fn fetch_ranking_with_limit(
    query: &ChartRankingQuery,
    scope: IrRankingScope,
    limit: u32,
) -> anyhow::Result<IrRankingResult> {
    if query.rule_mode == RuleMode::Lr2 {
        return Err(LocalOnlyRule.into());
    }
    let guard = super::folder_privacy::RequestPrivacy::Chart {
        profile_root: query.profile_root.clone(),
        local_score_id: query.local_score_id,
        sha256: Some(query.chart_sha256_hex.clone()),
        md5: query.chart_md5_hex.clone(),
    };
    guard.check()?;
    let now = now_unix_seconds();
    if crate::ir::rian_ir::is_rian_ir_provider(&query.provider) {
        let credentials =
            ensure_fresh_credentials(&query.profile_root, &query.provider, &query.base_url, now)
                .await
                .ok();
        guard.check()?;
        return crate::ir::rian_ir::RianIrClient::new(&query.base_url)?
            .fetch_ranking(
                &query.chart_sha256_hex,
                crate::ir::rian_ir::body_for_rule_mode(query.rule_mode),
                scope,
                limit.min(crate::ir::rian_ir::RIAN_IR_RANKING_LIMIT),
                credentials.as_ref().map(|credentials| credentials.account_id.as_str()),
            )
            .await;
    }
    if crate::ir::bms_ir::is_bms_ir_provider(&query.provider) {
        let credentials =
            ensure_fresh_credentials(&query.profile_root, &query.provider, &query.base_url, now)
                .await?;
        super::bms_ir::RankingSession::check_current(
            query.bms_ir_session.as_ref(),
            &query.base_url,
            &credentials.account_id,
        )?;
        return crate::ir::bms_ir::BmsIrClient::new(&query.base_url)?
            .with_privacy(guard)
            .fetch_ranking(
                &query.chart_sha256_hex,
                query.chart_md5_hex.as_deref(),
                query.total_notes,
                &IrRankingRequest {
                    scope,
                    ln_policy: query.ln_policy.as_str().to_string(),
                    double_option: query.double_option,
                    rule_mode: query.rule_mode,
                    limit,
                    offset: 0,
                },
                &credentials.account_id,
                &credentials.access_token,
            )
            .await;
    }
    let mut client = BmzOfficialIrClient::anonymous(&query.base_url)?;
    // self / rivals scope は認証必須。global は匿名でも可。
    match ensure_fresh_credentials(&query.profile_root, &query.provider, &query.base_url, now).await
    {
        Ok(credentials) => client.set_access_token(credentials.access_token),
        Err(error) if scope != IrRankingScope::Global => return Err(error),
        Err(_) => {}
    }
    guard.check()?;
    client
        .fetch_ranking(
            &query.chart_sha256_hex,
            &IrRankingRequest {
                scope,
                ln_policy: query.ln_policy.as_str().to_string(),
                double_option: query.double_option,
                rule_mode: query.rule_mode,
                limit,
                offset: 0,
            },
        )
        .await
}

pub(crate) async fn fetch_bms_ir_battle_ghost(
    query: &ChartRankingQuery,
    score_id: &str,
) -> anyhow::Result<Option<Vec<bmz_core::judge::Judge>>> {
    let credentials = ensure_fresh_credentials(
        &query.profile_root,
        &query.provider,
        &query.base_url,
        now_unix_seconds(),
    )
    .await?;
    super::folder_privacy::check_chart(
        &query.profile_root,
        None,
        Some(&query.chart_sha256_hex),
        query.chart_md5_hex.as_deref(),
    )?;
    super::bms_ir::BmsIrClient::new(&query.base_url)?
        .fetch_battle_ghost(score_id, query, &credentials.account_id, &credentials.access_token)
        .await
}

fn now_unix_seconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
