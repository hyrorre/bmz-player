//! Native bmz-player adapter for BMS-IR.
//!
//! The durable queue keeps bmz-player's provider-neutral score payload. This
//! module owns only BMS-IR authentication, eligibility, request wrapping, and
//! response decoding.

use std::borrow::Cow;

use anyhow::{Context, Result, bail};
use bmz_chart::model::ChartSourceFormat;
use bmz_core::clear::{ClearType, GaugeType};
use bmz_gameplay::rule::RuleMode;
use reqwest::{StatusCode, Url};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::config::profile_config::IrProviderConfig;
use crate::ln_policy::{ChartLnProfile, LnScorePolicy};
use crate::select_options::{DoubleOption, DoubleOptionScoreBucket};

use super::bmz_official::{IrCourseRankingRequest, IrOwnScoreHistoryRequest, IrRankingRequest};
use super::http_error::{
    http_response_error, retry_after_header, retry_after_seconds_from_error, status_code_from_error,
};
use super::rian_ir::{RianRivalScore, RianRivalScoresResponse, RianTableChart, RianTableResource};
use super::types::{
    IrAuthTokens, IrCourseRankingResult, IrOwnScoreHistoryResult, IrPlayerInfo, IrRankingResult,
    IrRivalsResponse, IrScoreSubmission, IrSubmitResponse,
};

mod ghost;
pub(crate) mod lr2_gate;
mod ranking_session;
pub(crate) use ranking_session::RankingSession;

pub const BMS_IR_PROVIDER: &str = "bms-ir";
pub const BMS_IR_PRODUCTION_BASE_URL: &str = "https://www.bms-ir.org";

/// Compile-time override for local integration builds. Normal release builds
/// keep the production endpoint and profile files cannot redirect the fixed
/// BMS-IR credential target.
pub const BMS_IR_DEFAULT_BASE_URL: &str = match option_env!("BMZ_BMS_IR_BASE_URL") {
    Some(value) => value,
    None => BMS_IR_PRODUCTION_BASE_URL,
};

const BMS_IR_KEY_MODES: &[&str] = &["4K", "5K", "6K", "7K", "8K", "9K", "10K", "14K", "24K", "48K"];

fn is_supported_key_mode(mode: &str) -> bool {
    BMS_IR_KEY_MODES.contains(&mode)
}

#[derive(Debug, Clone)]
pub struct BmsIrClient {
    privacy: Option<super::folder_privacy::RequestPrivacy>,
    base_url: Url,
    http: reqwest::Client,
}

#[derive(Debug, Clone)]
pub struct BmsIrSubmitOutcome {
    pub redacted_request_json: String,
    pub response_json: String,
}

#[derive(Debug, serde::Deserialize)]
struct BmsIrLoginResponse {
    ok: bool,
    player_id: u64,
    #[serde(default)]
    capabilities: Option<BmsIrCapabilities>,
}

#[derive(Debug, Clone, Copy, Default, serde::Deserialize)]
#[serde(default)]
pub(crate) struct BmsIrCapabilities {
    pub ranking_all_rules: bool,
    pub old_ir_ghost: bool,
    /// The server takes LR2 rule scores.
    pub lr2_rule_submit: bool,
    /// The server answers LR2 rule rankings. Read for a later change.
    pub lr2_rule_ranking: bool,
}

/// The message of a queued LR2 rule score the server no longer takes.
pub(crate) const LR2_NOT_ACCEPTED: &str = "BMS-IR does not accept LR2 rule scores";

pub(crate) fn is_old_ir_score(score_id: &str) -> bool {
    score_id.starts_with("old-ir:")
}

/// Old IR ghosts must repeat the chart filters sent to /ranking, even if
/// all_rules was not applied or the score was played under a different rule.
fn ranking_chart_fields(
    chart_sha256: &str,
    chart_md5: Option<&str>,
    total_notes: Option<u32>,
    ln_policy: &str,
    double_option: DoubleOptionScoreBucket,
    rule_mode: RuleMode,
    all_rules: bool,
) -> Value {
    let mut fields = serde_json::json!({
        "chart_sha256": chart_sha256,
        "ln_policy": ln_policy,
        "double_option": double_option.ir_value(),
        "rule_mode": rule_mode.as_str(),
    });
    // Older records may only be indexed by MD5.
    if let Some(md5) = chart_md5 {
        fields["chart_md5"] = md5.into();
    }
    if all_rules {
        fields["all_rules"] = true.into();
        if let Some(notes) = total_notes.filter(|&notes| notes > 0) {
            fields["total_notes"] = notes.into();
        }
    }
    fields
}

#[derive(Debug, serde::Deserialize)]
struct BmsIrRivalsResponse {
    rivals: Vec<super::types::IrRivalEntry>,
    #[serde(default)]
    error: Option<Value>,
    #[serde(default)]
    complete: Option<bool>,
    #[serde(default)]
    truncated: Option<bool>,
}

#[derive(Debug, serde::Deserialize)]
struct BmsIrRivalScoresResponse {
    scores: Vec<RianRivalScore>,
    etag: String,
    not_modified: bool,
    #[serde(default)]
    error: Option<Value>,
    #[serde(default)]
    complete: Option<bool>,
    #[serde(default)]
    truncated: Option<bool>,
}

#[derive(Debug, serde::Deserialize)]
struct BmsIrTablesResponse {
    data: Vec<RianTableResource>,
    #[serde(default)]
    error: Option<Value>,
    #[serde(default)]
    complete: Option<bool>,
    #[serde(default)]
    truncated: Option<bool>,
}

pub fn is_bms_ir_provider(provider: &str) -> bool {
    matches!(provider.trim().to_ascii_lowercase().as_str(), "bms-ir" | "bmsir" | "bms_ir")
}

pub fn is_bms_ir_config(provider: &IrProviderConfig) -> bool {
    is_bms_ir_provider(&provider.provider) || is_bms_ir_provider(&provider.provider_key)
}

/// Resolves the only origin that may receive a BMS-IR game token. A caller may
/// spell that same origin with a trailing slash, but a different origin is
/// rejected before any HTTP request or provider entry is created.
pub fn fixed_base_url(requested: Option<&str>) -> Result<String> {
    let configured = parse_http_base_url(BMS_IR_DEFAULT_BASE_URL)?;
    if let Some(requested) = requested {
        let requested = parse_http_base_url(requested)?;
        if requested.origin() != configured.origin() {
            bail!("BMS-IR does not allow a custom base URL");
        }
    }
    Ok(BMS_IR_DEFAULT_BASE_URL.to_string())
}

pub fn score_submission_supported(
    rule_mode: RuleMode,
    source_format: ChartSourceFormat,
    source_ln_profile: ChartLnProfile,
    ln_policy: LnScorePolicy,
    double_option: DoubleOption,
) -> bool {
    !source_ln_profile.has_defined_hln
        && ln_policy != LnScorePolicy::ForceHln
        && matches!(rule_mode, RuleMode::Beatoraja | RuleMode::Lr2Oraja)
        && matches!(
            source_format,
            ChartSourceFormat::Bms | ChartSourceFormat::Bmson | ChartSourceFormat::Pms
        )
        && matches!(
            double_option,
            DoubleOption::Off
                | DoubleOption::Flip
                | DoubleOption::Battle
                | DoubleOption::BattleAutoScratch
        )
}

/// BMS-IR へ送る形の送信値。
///
/// LR2 ルールの結果は、LR2 の記録と同じランプで送る (hyrorre/bmz-player#8 の合意)。LR2 にない
/// ランプは、ExHard を Hard に、AssistEasy と LightAssistEasy を Failed にする。FullCombo 以上と
/// ほかのルールの送信値は変えない。どの LR2 ルールの記録を送るかは [`lr2_gate`] が決める。
pub(crate) fn score_as_sent(payload: &IrScoreSubmission) -> Cow<'_, IrScoreSubmission> {
    if payload.rule.rule_mode != RuleMode::Lr2.as_str() {
        return Cow::Borrowed(payload);
    }
    let clear = match payload.result.clear.as_str() {
        "ExHard" => ClearType::Hard,
        "AssistEasy" | "LightAssistEasy" => ClearType::Failed,
        _ => return Cow::Borrowed(payload),
    };
    let mut sent = payload.clone();
    sent.result.clear = clear.as_str().to_string();
    Cow::Owned(sent)
}

pub fn ensure_score_payload_supported(payload: &IrScoreSubmission) -> Result<()> {
    if crate::ir::backfill::is_local_backfill_submission(payload) {
        bail!("BMS-IR local score backfill is disabled");
    }
    if payload.rule.rule_mode == RuleMode::Lr2.as_str() {
        return lr2_gate::ensure_lr2_score_payload_supported(payload);
    }
    if let Some(reason) = super::kaleid::bms_ir_block_reason(&payload.chart.kaleid) {
        bail!(reason);
    }
    if payload.chart.ln_profile.has_defined_hln || payload.rule.ln_policy == LnScorePolicy::ForceHln
    {
        bail!("BMS-IR acceptance of HLN charts, including FORCE conversions, is unconfirmed");
    }
    if !matches!(payload.rule.rule_mode.as_str(), "Beatoraja" | "Lr2Oraja") {
        bail!("BMS-IR rule mode is not supported");
    }
    if payload.rule.judge_algorithm != "bmz_v1" || payload.rule.scoring != "bms_ex_score_v1" {
        bail!("BMS-IR score algorithm is not supported");
    }
    if !matches!(payload.chart.source_format.as_str(), "bms" | "bmson" | "pms") {
        bail!("BMS-IR chart source format is not supported");
    }
    if !is_supported_key_mode(&payload.chart.mode) {
        bail!("BMS-IR key mode is not supported");
    }
    let course_stage =
        payload.play_options.get("course_stage").and_then(Value::as_bool).unwrap_or(false);
    let clear_supported = if course_stage {
        matches!(payload.result.clear.as_str(), "NoPlay" | "FullCombo" | "Perfect" | "Max")
    } else {
        match payload.result.clear.as_str() {
            "Failed" | "Easy" | "Normal" | "Hard" | "ExHard" | "FullCombo" | "Perfect" | "Max" => {
                true
            }
            // 実効アシストのプレイはqueueに入らないため、ここに来るLightAssistEasyは
            // ASSIST EASYゲージ (GASの最終ゲージを含む) のクリアだけ。
            // AssistEasyは実効Assistのランプなので送らない。
            "LightAssistEasy" => payload.rule.gauge == GaugeType::AssistEasy.as_str(),
            _ => false,
        }
    };
    if !clear_supported {
        bail!("BMS-IR clear type is not supported");
    }
    let double_option = payload
        .play_options
        .get("applied_double_option")
        .or_else(|| payload.play_options.get("double_option"))
        .and_then(Value::as_str)
        .unwrap_or("off");
    if !matches!(double_option, "off" | "flip" | "battle" | "battle_auto_scratch") {
        bail!("BMS-IR double option is not supported");
    }
    if payload.play_options.get("assist_mask").and_then(Value::as_u64).unwrap_or(0) != 0 {
        bail!("BMS-IR assisted scores are not supported");
    }
    Ok(())
}

impl BmsIrClient {
    pub fn new(base_url: &str) -> Result<Self> {
        // Tests reach a mock server on this machine, never the real one.
        #[cfg(test)]
        if base_url.starts_with("http://127.0.0.1:") {
            return Self::new_with_timeout(base_url, std::time::Duration::from_secs(5));
        }
        let base_url = fixed_base_url(Some(base_url))?;
        Self::new_with_timeout(&base_url, std::time::Duration::from_secs(15))
    }

    fn new_with_timeout(base_url: &str, timeout: std::time::Duration) -> Result<Self> {
        let mut base_url = parse_http_base_url(base_url)?;
        base_url.set_query(None);
        base_url.set_fragment(None);
        Ok(Self {
            base_url,
            privacy: None,
            http: reqwest::Client::builder()
                .timeout(timeout)
                .redirect(super::credentials::same_origin_redirects())
                .build()
                .context("failed to build BMS-IR HTTP client")?,
        })
    }

    /// Every `/login` goes through here, so that each one records or ends the account's wait.
    async fn check_login(
        &self,
        player_id: u64,
        game_token: &str,
        at: tokio::time::Instant,
    ) -> Result<BmsIrCapabilities> {
        if game_token.trim().is_empty() {
            bail!("BMS-IR game token is empty");
        }
        if let Some(privacy) = &self.privacy {
            privacy.check()?;
        }
        let response = self
            .http
            .post(self.endpoint("/api/bmz-player/v1/login")?)
            .json(&serde_json::json!({
                "player_id": player_id,
                "game_token": game_token,
            }))
            .send()
            .await
            .context("failed to send BMS-IR login request")?;
        let decoded: BmsIrLoginResponse =
            decode_response(response, "BMS-IR login").await.inspect_err(|error| {
                let now = at.max(tokio::time::Instant::now());
                RankingSession::record_login_failure(&self.base_url, player_id, error, now);
            })?;
        if !decoded.ok || decoded.player_id != player_id {
            bail!("BMS-IR login response did not confirm the requested player ID");
        }
        Ok(decoded.capabilities.unwrap_or_default())
    }

    /// A login the user asked for: it is sent even while automatic ones wait.
    pub async fn login(&self, player_id: &str, game_token: &str) -> Result<IrAuthTokens> {
        let player_id = parse_player_id(player_id)?;
        let capabilities =
            self.check_login(player_id, game_token, tokio::time::Instant::now()).await?;
        RankingSession::record_login(&self.base_url, player_id, capabilities);
        Ok(IrAuthTokens {
            provider_key: BMS_IR_PROVIDER.to_string(),
            access_token: game_token.to_string(),
            refresh_token: String::new(),
            expires_at: None,
            player: IrPlayerInfo {
                id: player_id.to_string(),
                email: None,
                display_name: Some(player_id.to_string()),
            },
        })
    }

    pub async fn submit_score(
        &self,
        payload: &IrScoreSubmission,
        player_id: &str,
        game_token: &str,
        include_ranking: bool,
    ) -> Result<BmsIrSubmitOutcome> {
        ensure_score_payload_supported(payload)?;
        let player_id = parse_player_id(player_id)?;
        if game_token.trim().is_empty() {
            bail!("BMS-IR game token is empty");
        }
        if payload.rule.rule_mode == RuleMode::Lr2.as_str()
            && !RankingSession::for_player(&self.base_url, player_id).lr2_rule_submit()
        {
            bail!(LR2_NOT_ACCEPTED);
        }
        let score = score_as_sent(payload);
        let request = score_request_value(player_id, game_token, score.as_ref(), include_ranking)?;
        let redacted_request_json = redacted_score_request_json(&request)?;
        let response = self
            .http
            .post(self.endpoint("/api/bmz-player/v1/score")?)
            .json(&request)
            .send()
            .await
            .context("failed to send BMS-IR score request")?;
        let decoded: IrSubmitResponse =
            decode_response(response, "BMS-IR score submission").await?;
        if !decoded.accepted {
            bail!("BMS-IR did not accept the score");
        }
        Ok(BmsIrSubmitOutcome {
            redacted_request_json,
            response_json: serde_json::to_string(&decoded)?,
        })
    }

    pub async fn submit_course_score(
        &self,
        payload: &Value,
        player_id: &str,
        game_token: &str,
    ) -> Result<BmsIrSubmitOutcome> {
        let player_id = parse_player_id(player_id)?;
        let request =
            authenticated_request_value(player_id, game_token, "course_score", payload.clone())?;
        let redacted_request_json = redacted_score_request_json(&request)?;
        let response = self
            .http
            .post(self.endpoint("/api/bmz-player/v1/course-score")?)
            .json(&request)
            .send()
            .await
            .context("failed to send BMS-IR course score request")?;
        let decoded: Value = decode_response(response, "BMS-IR course score submission").await?;
        if decoded.get("accepted").and_then(Value::as_bool) != Some(true) {
            bail!("BMS-IR did not accept the course score");
        }
        Ok(BmsIrSubmitOutcome {
            redacted_request_json,
            response_json: serde_json::to_string(&decoded)?,
        })
    }

    pub async fn fetch_ranking(
        &self,
        chart_sha256: &str,
        chart_md5: Option<&str>,
        total_notes: Option<u32>,
        request: &IrRankingRequest,
        player_id: &str,
        game_token: &str,
    ) -> Result<IrRankingResult> {
        let caps = self.ranking_capabilities(player_id, game_token).await?;
        let mut body = ranking_chart_fields(
            chart_sha256,
            chart_md5,
            total_notes,
            &request.ln_policy,
            request.double_option,
            request.rule_mode,
            caps.ranking_all_rules,
        );
        body["scope"] = serde_json::json!(request.scope);
        body["limit"] = request.limit.into();
        body["offset"] = request.offset.into();
        if caps.old_ir_ghost {
            body["old_ir_ghosts"] = true.into();
        }
        self.post_authenticated(
            "/api/bmz-player/v1/ranking",
            player_id,
            game_token,
            body,
            "BMS-IR ranking fetch",
        )
        .await
    }

    pub async fn fetch_course_ranking(
        &self,
        course_hash: &str,
        course_key: &str,
        request: &IrCourseRankingRequest,
        player_id: &str,
        game_token: &str,
    ) -> Result<IrCourseRankingResult> {
        let mut body = serde_json::json!({
            "course_hash": course_hash,
            "course_key": course_key,
            "gauge": request.gauge,
            "ln_policy": request.ln_policy,
            "rule_mode": request.rule_mode.as_str(),
            "limit": request.limit,
        });
        if self.ranking_capabilities(player_id, game_token).await?.ranking_all_rules {
            body["all_rules"] = true.into();
        }
        self.post_authenticated(
            "/api/bmz-player/v1/course-ranking",
            player_id,
            game_token,
            body,
            "BMS-IR course ranking fetch",
        )
        .await
    }

    pub async fn get_rivals(&self, player_id: &str, game_token: &str) -> Result<IrRivalsResponse> {
        let response: BmsIrRivalsResponse = self
            .post_authenticated(
                "/api/bmz-player/v1/rivals",
                player_id,
                game_token,
                Value::Object(Default::default()),
                "BMS-IR rivals fetch",
            )
            .await?;
        ensure_complete_snapshot(
            response.error.as_ref(),
            response.complete,
            response.truncated,
            "BMS-IR rivals",
        )?;
        if response.rivals.iter().any(|rival| rival.player_id.trim().is_empty()) {
            bail!("BMS-IR rivals response contains an empty player ID");
        }
        Ok(IrRivalsResponse { rivals: response.rivals })
    }

    pub async fn fetch_rival_scores(
        &self,
        rival_id: &str,
        rule_mode: RuleMode,
        etag: Option<&str>,
        player_id: &str,
        game_token: &str,
    ) -> Result<RianRivalScoresResponse> {
        let response: BmsIrRivalScoresResponse = self
            .post_authenticated(
                "/api/bmz-player/v1/rival-scores",
                player_id,
                game_token,
                serde_json::json!({
                    "rival_id": rival_id,
                    "rule_mode": rule_mode.as_str(),
                    "etag": etag.unwrap_or_default(),
                }),
                "BMS-IR rival scores fetch",
            )
            .await?;
        ensure_complete_snapshot(
            response.error.as_ref(),
            response.complete,
            response.truncated,
            "BMS-IR rival scores",
        )?;
        if !response.not_modified {
            for score in &response.scores {
                if !is_exact_hex(&score.sha256, 64) {
                    bail!("BMS-IR rival scores response contains an invalid SHA-256");
                }
            }
        }
        Ok(RianRivalScoresResponse {
            scores: response.scores,
            etag: response.etag,
            not_modified: response.not_modified,
        })
    }

    pub async fn fetch_tables(
        &self,
        player_id: &str,
        game_token: &str,
    ) -> Result<Vec<RianTableResource>> {
        let response: BmsIrTablesResponse = self
            .post_authenticated(
                "/api/bmz-player/v1/tables",
                player_id,
                game_token,
                Value::Object(Default::default()),
                "BMS-IR tables fetch",
            )
            .await?;
        ensure_complete_snapshot(
            response.error.as_ref(),
            response.complete,
            response.truncated,
            "BMS-IR tables",
        )?;
        validate_table_resources(&response.data)?;
        Ok(response.data)
    }

    pub async fn fetch_own_scores(
        &self,
        request: &IrOwnScoreHistoryRequest,
        player_id: &str,
        game_token: &str,
    ) -> Result<IrOwnScoreHistoryResult> {
        self.post_authenticated(
            "/api/bmz-player/v1/me/scores",
            player_id,
            game_token,
            serde_json::json!({
                "limit": request.limit,
                "offset": request.offset,
                "cursor_received_at_ms": request
                    .cursor
                    .as_ref()
                    .map(|cursor| cursor.server_received_at_ms),
                "cursor_score_id": request.cursor.as_ref().map(|cursor| &cursor.score_id),
            }),
            "BMS-IR own score history fetch",
        )
        .await
    }

    pub(crate) fn with_privacy(mut self, privacy: super::folder_privacy::RequestPrivacy) -> Self {
        self.privacy = Some(privacy);
        self
    }

    async fn post_authenticated<T: DeserializeOwned>(
        &self,
        path: &str,
        player_id: &str,
        game_token: &str,
        payload: Value,
        label: &str,
    ) -> Result<T> {
        let request = authenticated_fields_value(parse_player_id(player_id)?, game_token, payload)?;
        let endpoint = self.endpoint(path)?;
        const MAX_ATTEMPTS: usize = 3;
        for attempt in 0..MAX_ATTEMPTS {
            if let Some(privacy) = &self.privacy {
                privacy.check()?;
            }
            let response = self.http.post(endpoint.clone()).json(&request).send().await;
            let response = match response {
                Ok(response) => response,
                Err(error)
                    if attempt + 1 < MAX_ATTEMPTS && is_retryable_transport_error(&error) =>
                {
                    tokio::time::sleep(fallback_retry_delay(attempt)).await;
                    continue;
                }
                Err(error) => {
                    return Err(error).with_context(|| format!("failed to send {label} request"));
                }
            };
            match decode_response(response, label).await {
                Ok(decoded) => return Ok(decoded),
                Err(error) if attempt + 1 < MAX_ATTEMPTS => {
                    let Some(delay) = retry_delay_for_error(&error, attempt) else {
                        return Err(error);
                    };
                    tokio::time::sleep(delay).await;
                }
                Err(error) => return Err(error),
            }
        }
        unreachable!("bounded BMS-IR retry loop always returns")
    }

    fn endpoint(&self, path: &str) -> Result<Url> {
        self.base_url.join(path).context("failed to build BMS-IR endpoint URL")
    }
}

fn parse_http_base_url(value: &str) -> Result<Url> {
    let url = Url::parse(value.trim()).context("invalid BMS-IR base URL")?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        bail!("BMS-IR base URL must use HTTP or HTTPS");
    }
    if !url.username().is_empty() || url.password().is_some() {
        bail!("BMS-IR base URL must not contain credentials");
    }
    Ok(url)
}

fn ensure_complete_snapshot(
    error: Option<&Value>,
    complete: Option<bool>,
    truncated: Option<bool>,
    label: &str,
) -> Result<()> {
    if error.is_some() {
        bail!("{label} response contains a server error");
    }
    if complete == Some(false) || truncated == Some(true) {
        bail!("{label} response is incomplete");
    }
    Ok(())
}

fn is_exact_hex(value: &str, length: usize) -> bool {
    let value = value.trim();
    value.len() == length && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn validate_table_chart(chart: &RianTableChart) -> Result<()> {
    let md5 = chart.md5.trim();
    let sha256 = chart.sha256.trim();
    if md5.is_empty() && sha256.is_empty() {
        bail!("BMS-IR tables response contains a chart without a hash");
    }
    if (!md5.is_empty() && !is_exact_hex(md5, 32))
        || (!sha256.is_empty() && !is_exact_hex(sha256, 64))
    {
        bail!("BMS-IR tables response contains an invalid chart hash");
    }
    Ok(())
}

fn validate_table_resources(resources: &[RianTableResource]) -> Result<()> {
    for resource in resources {
        if resource.id.trim().is_empty() || resource.attributes.name.trim().is_empty() {
            bail!("BMS-IR tables response contains an invalid table");
        }
        for folder in &resource.attributes.folders {
            if folder.name.trim().is_empty() {
                bail!("BMS-IR tables response contains an unnamed folder");
            }
            for chart in &folder.charts {
                validate_table_chart(chart)?;
            }
        }
        for course in &resource.attributes.courses {
            if course.name.trim().is_empty() {
                bail!("BMS-IR tables response contains an unnamed course");
            }
            for chart in &course.charts {
                validate_table_chart(chart)?;
            }
        }
    }
    Ok(())
}

fn is_retryable_transport_error(error: &reqwest::Error) -> bool {
    error.is_timeout() || error.is_connect() || error.is_request()
}

pub(crate) const RANKING_RETRY_COOLDOWN: std::time::Duration = std::time::Duration::from_secs(10);

/// Select only retries on re-selection, after the HTTP client's own retries.
pub(crate) fn ranking_retry_delay(error: &anyhow::Error) -> Option<std::time::Duration> {
    if status_code_from_error(error) == Some(StatusCode::REQUEST_TIMEOUT)
        || error
            .downcast_ref::<reqwest::Error>()
            .is_some_and(|error| is_retryable_transport_error(error) || error.is_body())
    {
        return Some(RANKING_RETRY_COOLDOWN);
    }
    retry_delay_for_error(error, 0).map(|delay| delay.max(RANKING_RETRY_COOLDOWN))
}

fn fallback_retry_delay(attempt: usize) -> std::time::Duration {
    std::time::Duration::from_millis(100_u64.saturating_mul(1_u64 << attempt.min(8)))
}

fn retry_delay_for_error(error: &anyhow::Error, attempt: usize) -> Option<std::time::Duration> {
    let status = status_code_from_error(error)?;
    if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN)
        || (status.is_client_error() && status != StatusCode::TOO_MANY_REQUESTS)
    {
        return None;
    }
    if status == StatusCode::TOO_MANY_REQUESTS || status == StatusCode::SERVICE_UNAVAILABLE {
        let seconds = retry_after_seconds_from_error(error)
            .unwrap_or_else(|| fallback_retry_delay(attempt).as_secs().max(1));
        return Some(std::time::Duration::from_secs(seconds.min(300)));
    }
    status.is_server_error().then(|| fallback_retry_delay(attempt))
}

pub fn chart_page_url(base_url: &str, md5: &str) -> Result<String> {
    public_search_url(base_url, "/new/song", "songmd5", md5)
}

pub fn chart_search_page_url(base_url: &str, sha256: &str) -> Result<String> {
    public_search_url(base_url, "/new/songs", "keyword", sha256)
}

pub fn course_page_url(base_url: &str, course_hash: &str) -> Result<String> {
    public_search_url(base_url, "/new/courses", "q", course_hash)
}

fn public_search_url(base_url: &str, path: &str, key: &str, value: &str) -> Result<String> {
    let mut url = Url::parse(base_url.trim()).context("invalid BMS-IR public URL")?;
    url.set_path(path);
    url.set_query(None);
    url.set_fragment(None);
    url.query_pairs_mut().append_pair(key, value);
    Ok(url.to_string())
}

fn parse_player_id(value: &str) -> Result<u64> {
    let player_id = value.trim().parse::<u64>().context("BMS-IR ID must be a positive integer")?;
    if player_id == 0 {
        bail!("BMS-IR ID must be a positive integer");
    }
    Ok(player_id)
}

fn score_request_value<T: Serialize>(
    player_id: u64,
    game_token: &str,
    score: &T,
    include_ranking: bool,
) -> Result<Value> {
    Ok(serde_json::json!({
        "player_id": player_id,
        "game_token": game_token,
        "include_ranking": include_ranking,
        "score": score,
    }))
}

fn authenticated_request_value(
    player_id: u64,
    game_token: &str,
    payload_key: &str,
    payload: Value,
) -> Result<Value> {
    let mut object = serde_json::Map::new();
    object.insert(payload_key.to_string(), payload);
    authenticated_fields_value(player_id, game_token, Value::Object(object))
}

fn authenticated_fields_value(
    player_id: u64,
    game_token: &str,
    mut payload: Value,
) -> Result<Value> {
    if game_token.trim().is_empty() {
        bail!("BMS-IR game token is empty");
    }
    let object = payload.as_object_mut().context("BMS-IR request body must be an object")?;
    object.insert("player_id".to_string(), Value::from(player_id));
    object.insert("game_token".to_string(), Value::String(game_token.to_string()));
    Ok(payload)
}

fn redacted_score_request_json(request: &Value) -> Result<String> {
    let mut redacted = request.clone();
    if let Some(object) = redacted.as_object_mut() {
        object.insert("game_token".to_string(), Value::String("<redacted>".to_string()));
    }
    Ok(serde_json::to_string(&redacted)?)
}

async fn decode_response<T: DeserializeOwned>(
    response: reqwest::Response,
    context: &str,
) -> Result<T> {
    let status = response.status();
    let retry_after = retry_after_header(&response);
    let body =
        response.bytes().await.with_context(|| format!("failed to read {context} response"))?;
    if !status.is_success() {
        return Err(http_response_error(
            context,
            status,
            &String::from_utf8_lossy(&body),
            retry_after.as_deref(),
        ));
    }
    serde_json::from_slice(&body).with_context(|| format!("failed to decode {context} response"))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::mpsc;

    use super::*;
    use crate::ir::ranking::ChartRankingQuery;
    use crate::ir::types::{
        IrChartFeatures, IrChartLnProfile, IrChartNotes, IrChartPayload, IrClientInfo,
        IrEffectiveLnMode, IrJudgePayload, IrJudgeSidePayload, IrResultPayload, IrRulePayload,
    };

    struct MockResponse<'a> {
        status: &'a str,
        headers: &'a [(&'a str, &'a str)],
        body: &'a str,
    }

    fn spawn_mock_server(
        responses: Vec<MockResponse<'static>>,
    ) -> (String, mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            for response in responses {
                let (mut stream, _) = listener.accept().unwrap();
                let request = read_request(&mut stream);
                sender.send(request).unwrap();
                let extra_headers = response
                    .headers
                    .iter()
                    .map(|(name, value)| format!("{name}: {value}\r\n"))
                    .collect::<String>();
                write!(
                    stream,
                    "HTTP/1.1 {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n{}\r\n{}",
                    response.status,
                    response.body.len(),
                    extra_headers,
                    response.body
                )
                .unwrap();
            }
        });
        (format!("http://{address}"), receiver)
    }

    fn spawn_timeout_server(
        attempts: usize,
        delay: std::time::Duration,
    ) -> (String, mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            for _ in 0..attempts {
                let (mut stream, _) = listener.accept().unwrap();
                let request = read_request(&mut stream);
                let _ = sender.send(request);
                std::thread::sleep(delay);
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 13\r\nConnection: close\r\n\r\n{{\"rivals\":[]}}"
                );
            }
        });
        (format!("http://{address}"), receiver)
    }

    fn read_request(stream: &mut TcpStream) -> String {
        stream.set_read_timeout(Some(std::time::Duration::from_secs(2))).unwrap();
        let mut bytes = Vec::new();
        let mut buffer = [0_u8; 4096];
        loop {
            let read = stream.read(&mut buffer).unwrap();
            if read == 0 {
                break;
            }
            bytes.extend_from_slice(&buffer[..read]);
            let Some(header_end) = bytes.windows(4).position(|window| window == b"\r\n\r\n") else {
                continue;
            };
            let headers = String::from_utf8_lossy(&bytes[..header_end]);
            let content_length = headers
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().ok())
                        .flatten()
                })
                .unwrap_or(0);
            if bytes.len() >= header_end + 4 + content_length {
                break;
            }
        }
        String::from_utf8(bytes).unwrap()
    }

    fn request_json(request: &str) -> Value {
        serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap()
    }

    fn ok(body: &'static str) -> MockResponse<'static> {
        MockResponse { status: "200 OK", headers: &[], body }
    }

    fn sample_score_payload() -> IrScoreSubmission {
        IrScoreSubmission {
            client: IrClientInfo {
                name: "BMZ".to_string(),
                version: "0.3.0".to_string(),
                platform: "test".to_string(),
            },
            chart: IrChartPayload {
                kaleid: bmz_chart::kaleid::KaleidProvenance::imported(),
                source_format: "bms".to_string(),
                sha256: "ab".repeat(32),
                md5: Some("cd".repeat(16)),
                length_ms: Some(120_000),
                ln_profile: IrChartLnProfile::default(),
                title: "Test chart".to_string(),
                subtitle: String::new(),
                genre: String::new(),
                artist: "Test artist".to_string(),
                subartists: Vec::new(),
                mode: "7K".to_string(),
                level: Some(12),
                difficulty: "Another".to_string(),
                total: None,
                judge: None,
                bpm: None,
                notes: IrChartNotes { total: 100, ..Default::default() },
                features: IrChartFeatures::default(),
                urls: None,
                headers: BTreeMap::new(),
            },
            rule: IrRulePayload {
                play_mode: "single".to_string(),
                key_mode: "7K".to_string(),
                gauge: "Hard".to_string(),
                ln_policy: LnScorePolicy::ForceLn,
                effective_ln_mode: IrEffectiveLnMode::Ln,
                judge_algorithm: "bmz_v1".to_string(),
                scoring: "bms_ex_score_v1".to_string(),
                rule_mode: "Beatoraja".to_string(),
            },
            result: IrResultPayload {
                clear: "Hard".to_string(),
                played_at: 1_700_000_000,
                duration_ms: Some(100_000),
                judges: IrJudgePayload {
                    fast: IrJudgeSidePayload {
                        pgreat: 40,
                        great: 5,
                        good: 1,
                        bad: 1,
                        poor: 2,
                        empty_poor: 1,
                    },
                    slow: IrJudgeSidePayload {
                        pgreat: 40,
                        great: 5,
                        good: 1,
                        bad: 1,
                        poor: 2,
                        empty_poor: 1,
                    },
                },
                ex_score: 170,
                max_combo: 90,
                notes: 100,
                pass_notes: None,
                min_bp: 8,
                min_cb: 2,
                ghost: None,
            },
            play_options: BTreeMap::from([(
                "applied_double_option".to_string(),
                serde_json::json!("off"),
            )]),
            replay: None,
            evidence: BTreeMap::new(),
            idempotency_key: "score-contract-test".to_string(),
        }
    }

    #[test]
    fn provider_aliases_and_queue_eligibility_are_narrow() {
        assert!(is_bms_ir_provider("bms-ir"));
        assert!(is_bms_ir_provider("BMSIR"));
        assert!(!is_bms_ir_provider("bmz"));

        let profile = ChartLnProfile { has_undefined_ln: true, ..Default::default() };
        assert!(score_submission_supported(
            RuleMode::Beatoraja,
            ChartSourceFormat::Bms,
            profile,
            LnScorePolicy::AutoLn,
            DoubleOption::Off,
        ));
        assert!(score_submission_supported(
            RuleMode::Lr2Oraja,
            ChartSourceFormat::Bms,
            profile,
            LnScorePolicy::AutoLn,
            DoubleOption::Off,
        ));
        assert!(score_submission_supported(
            RuleMode::Beatoraja,
            ChartSourceFormat::Bmson,
            profile,
            LnScorePolicy::ForceCn,
            DoubleOption::Off,
        ));
        assert!(score_submission_supported(
            RuleMode::Beatoraja,
            ChartSourceFormat::Pms,
            profile,
            LnScorePolicy::AutoLn,
            DoubleOption::Battle,
        ));
    }

    #[test]
    fn course_stage_payload_accepts_only_rounded_clear_types() {
        let mut payload = sample_score_payload();
        payload.play_options.insert("course_stage".to_string(), serde_json::json!(true));
        payload.result.clear = "NoPlay".to_string();
        assert!(ensure_score_payload_supported(&payload).is_ok());

        payload.result.clear = "Normal".to_string();
        assert!(ensure_score_payload_supported(&payload).is_err());
    }

    fn assist_easy_gauge_payload() -> IrScoreSubmission {
        let mut payload = sample_score_payload();
        payload.rule.gauge = "AssistEasy".to_string();
        payload.result.clear = "LightAssistEasy".to_string();
        payload
    }

    #[test]
    fn light_assist_easy_is_accepted_only_for_assist_easy_gauge_clear() {
        let payload = assist_easy_gauge_payload();
        assert!(ensure_score_payload_supported(&payload).is_ok());

        // LightAssistEasy with another gauge can only come from an effective Light Assist.
        let mut other_gauge = assist_easy_gauge_payload();
        other_gauge.rule.gauge = "Normal".to_string();
        assert!(ensure_score_payload_supported(&other_gauge).is_err());

        let mut course_stage = assist_easy_gauge_payload();
        course_stage.play_options.insert("course_stage".to_string(), serde_json::json!(true));
        assert!(ensure_score_payload_supported(&course_stage).is_err());

        let mut assisted = assist_easy_gauge_payload();
        assisted.play_options.insert("assist_mask".to_string(), serde_json::json!(1));
        assert!(ensure_score_payload_supported(&assisted).is_err());
    }

    #[test]
    fn lr2_plays_are_sent_with_the_lamps_lr2_has() {
        for (clear, sent) in [
            ("NoPlay", "NoPlay"),
            ("Failed", "Failed"),
            ("AssistEasy", "Failed"),
            ("LightAssistEasy", "Failed"),
            ("Easy", "Easy"),
            ("Normal", "Normal"),
            ("Hard", "Hard"),
            ("ExHard", "Hard"),
            ("FullCombo", "FullCombo"),
            ("Perfect", "Perfect"),
            ("Max", "Max"),
        ] {
            let mut payload = sample_score_payload();
            payload.result.clear = clear.to_string();
            for rule in ["Beatoraja", "Lr2Oraja", "Dx"] {
                payload.rule.rule_mode = rule.to_string();
                assert_eq!(score_as_sent(&payload).result.clear, clear, "{rule}");
            }
            payload.rule.rule_mode = "Lr2".to_string();
            assert_eq!(score_as_sent(&payload).result.clear, sent, "{clear}");
            // The conversion does not make LR2 scores sendable.
            assert!(ensure_score_payload_supported(&payload).is_err(), "{clear}");
        }
    }

    #[test]
    fn login_capabilities_default_to_false() {
        let caps: BmsIrCapabilities = serde_json::from_str("{}").unwrap();
        assert!(!caps.lr2_rule_submit && !caps.lr2_rule_ranking);
    }

    #[test]
    fn assist_easy_lamp_stays_rejected() {
        for gauge in ["AssistEasy", "Normal"] {
            let mut payload = sample_score_payload();
            payload.rule.gauge = gauge.to_string();
            payload.result.clear = "AssistEasy".to_string();
            assert!(ensure_score_payload_supported(&payload).is_err(), "{gauge}");
        }
    }

    #[test]
    fn assist_easy_gauge_keeps_combo_and_failed_lamps_submittable() {
        for clear in ["Failed", "FullCombo", "Perfect", "Max"] {
            let mut payload = assist_easy_gauge_payload();
            payload.result.clear = clear.to_string();
            assert!(ensure_score_payload_supported(&payload).is_ok(), "{clear}");
        }
    }

    #[tokio::test]
    async fn light_assist_easy_score_request_keeps_clear_and_gauge() {
        let (base_url, requests) = spawn_mock_server(vec![ok(
            r#"{"accepted":true,"score_id":"score-1","best_updated":true}"#,
        )]);
        let client =
            BmsIrClient::new_with_timeout(&base_url, std::time::Duration::from_secs(2)).unwrap();

        client.submit_score(&assist_easy_gauge_payload(), "123", "token", false).await.unwrap();

        let request = request_json(&requests.recv().unwrap());
        assert_eq!(request["score"]["result"]["clear"], "LightAssistEasy");
        assert_eq!(request["score"]["rule"]["gauge"], "AssistEasy");
    }

    #[test]
    fn canonical_bms_ir_key_modes_include_4k_6k_and_8k() {
        for mode in BMS_IR_KEY_MODES {
            assert!(is_supported_key_mode(mode), "{mode}");
        }
        assert!(!is_supported_key_mode("3K"));
    }

    #[test]
    fn request_log_redacts_game_token_without_changing_score() {
        let request = score_request_value(
            123,
            "secret-game-token",
            &serde_json::json!({"idempotency_key": "score-1"}),
            false,
        )
        .unwrap();
        let redacted = redacted_score_request_json(&request).unwrap();
        assert!(!redacted.contains("secret-game-token"));
        let decoded: Value = serde_json::from_str(&redacted).unwrap();
        assert_eq!(decoded["game_token"], "<redacted>");
        assert_eq!(decoded["include_ranking"], false);
        assert_eq!(decoded["score"]["idempotency_key"], "score-1");
    }

    #[test]
    fn fixed_base_url_rejects_other_origins_and_accepts_its_own_trailing_slash() {
        assert!(fixed_base_url(Some("https://attacker.example/collect")).is_err());
        let configured = Url::parse(BMS_IR_DEFAULT_BASE_URL).unwrap();
        let same_origin = format!("{}/", configured.origin().ascii_serialization());
        assert_eq!(fixed_base_url(Some(&same_origin)).unwrap(), BMS_IR_DEFAULT_BASE_URL);
    }

    #[tokio::test]
    async fn login_http_contract_sends_player_id_and_game_token() {
        let (base_url, requests) = spawn_mock_server(vec![ok(r#"{"ok":true,"player_id":123}"#)]);
        let client =
            BmsIrClient::new_with_timeout(&base_url, std::time::Duration::from_secs(2)).unwrap();

        let credentials = client.login("123", "secret-token").await.unwrap();

        assert_eq!(credentials.player.id, "123");
        let request = requests.recv().unwrap();
        assert!(request.starts_with("POST /api/bmz-player/v1/login HTTP/1.1"));
        let json = request_json(&request);
        assert_eq!(json["player_id"], 123);
        assert_eq!(json["game_token"], "secret-token");
    }

    #[tokio::test]
    async fn login_negotiates_course_rankings_and_replaces_only_that_players_session() {
        let (base_url, requests) = spawn_mock_server(vec![
            ok(
                r#"{"ok":true,"player_id":123,"capabilities":{"ranking_all_rules":true,"old_ir_ghost":true}}"#,
            ),
            ok(r#"{"course":{"course_hash":"hash"},"all_rules":{"applied":true,
                "client_view":"all_clients","clients":["lr2","future"],"ir_rank_view":"both"},
                "ranking":{"scope":"global","entries":[{"rank":1,"name_prefix":"[N/s]",
                "record":{"client_kind":"future","rule_mode":"Lr2Oraja"},
                "player":{"id":"1","display_name":"Player"},
                "score":{"course_score_id":"1","clear":"Hard","ex_score":8,"max_combo":4,"bp":0}}]}}"#),
            ok(r#"{"ok":true,"player_id":456,"capabilities":{"ranking_all_rules":false}}"#),
            ok(r#"{"ok":true,"player_id":123,"capabilities":{}}"#),
        ]);
        let client =
            BmsIrClient::new_with_timeout(&base_url, std::time::Duration::from_secs(2)).unwrap();
        client.login("123", "token").await.unwrap();
        let session = RankingSession::current(&base_url, "123").unwrap();
        assert_eq!(session.all_rules(), Some(true));
        assert!(session.old_ir_ghost());
        let result = client
            .fetch_course_ranking(
                "hash",
                "key",
                &IrCourseRankingRequest {
                    gauge: "Class".into(),
                    double_option: Default::default(),
                    ln_policy: "ForceLn".into(),
                    rule_mode: RuleMode::Beatoraja,
                    limit: 20,
                },
                "123",
                "token",
            )
            .await
            .unwrap();
        assert!(requests.recv().unwrap().starts_with("POST /api/bmz-player/v1/login "));
        let request = request_json(&requests.recv().unwrap());
        assert_eq!(request["all_rules"], true);
        assert!(request.get("total_notes").is_none());
        assert!(request.get("old_ir_ghosts").is_none());
        let view = result.all_rules.unwrap();
        assert!(view.applied);
        assert_eq!(view.clients, ["lr2", "future"]);
        let row = &result.ranking.entries[0];
        assert_eq!(row.name_prefix, "[N/s]");
        assert_eq!(row.record.as_ref().unwrap().client_kind, "future");
        let other = client.ranking_capabilities("456", "other").await.unwrap();
        assert!(!other.ranking_all_rules && !other.old_ir_ghost);
        assert!(RankingSession::check_current(Some(&session), &base_url, "456").is_err());
        RankingSession::check_current(Some(&session), &base_url, "123").unwrap();
        assert!(client.ranking_capabilities("123", "token").await.unwrap().ranking_all_rules);
        client.login("123", "replacement").await.unwrap();
        let next = RankingSession::current(&base_url, "123").unwrap();
        assert_ne!(session, next);
        assert!(RankingSession::check_current(Some(&session), &base_url, "123").is_err());
        assert_eq!(next.all_rules(), Some(false));
        assert!(!next.old_ir_ghost());
        assert!(session.old_ir_ghost());
        assert_eq!(session.all_rules(), Some(true));
    }

    #[tokio::test]
    async fn saved_tokens_share_one_capability_check_and_retry_a_failed_check() {
        let (base_url, requests) = spawn_mock_server(vec![
            ok(r#"{"ok":true,"player_id":456}"#),
            ok(
                r#"{"ok":true,"player_id":123,"capabilities":{"ranking_all_rules":true,"old_ir_ghost":true}}"#,
            ),
        ]);
        let client =
            BmsIrClient::new_with_timeout(&base_url, std::time::Duration::from_secs(2)).unwrap();
        let other =
            BmsIrClient::new_with_timeout(&base_url, std::time::Duration::from_secs(2)).unwrap();
        assert!(client.ranking_capabilities("123", "token").await.is_err());
        let (a, b) = tokio::join!(
            client.ranking_capabilities("123", "token"),
            other.ranking_capabilities("123", "token"),
        );
        for caps in [a.unwrap(), b.unwrap()] {
            assert!(caps.ranking_all_rules && caps.old_ir_ghost);
        }
        assert_eq!(requests.try_iter().count(), 2);
    }

    #[tokio::test]
    async fn a_login_wait_is_per_server_and_account_and_ends_with_a_login() {
        let limited = || MockResponse {
            status: "429 Too Many Requests",
            headers: &[("Retry-After", "900")],
            body: "{}",
        };
        let (base_url, requests) = spawn_mock_server(vec![
            limited(),
            ok(r#"{"ok":true,"player_id":7700302}"#),
            ok(r#"{"ok":true,"player_id":7700301}"#),
        ]);
        let (other_url, other_requests) =
            spawn_mock_server(vec![ok(r#"{"ok":true,"player_id":7700301}"#)]);
        let client = |url: &str| {
            BmsIrClient::new_with_timeout(url, std::time::Duration::from_secs(2)).unwrap()
        };
        let first = client(&base_url);
        assert!(first.ranking_capabilities("7700301", "token").await.is_err());

        // Another token does not end the wait, and the refusal keeps what is left of it.
        let error = first.ranking_capabilities("7700301", "replaced").await.unwrap_err();
        assert_eq!(status_code_from_error(&error), Some(StatusCode::TOO_MANY_REQUESTS));
        assert!(matches!(retry_after_seconds_from_error(&error), Some(899 | 900)));

        // Another account and another server are not held back.
        first.ranking_capabilities("7700302", "token").await.unwrap();
        client(&other_url).ranking_capabilities("7700301", "token").await.unwrap();

        // A login by hand is sent during the wait, and its success ends it.
        first.login("7700301", "token").await.unwrap();
        let now = tokio::time::Instant::now();
        assert!(!RankingSession::login_waits(&base_url, "7700301", now));
        first.ranking_capabilities("7700301", "token").await.unwrap();
        assert_eq!(requests.try_iter().count(), 3);
        assert_eq!(other_requests.try_iter().count(), 1);
    }

    #[tokio::test]
    async fn a_failed_login_by_hand_never_shortens_the_wait() {
        let limited = |headers: &'static [(&'static str, &'static str)]| MockResponse {
            status: "429 Too Many Requests",
            headers,
            body: "{}",
        };
        let (base_url, requests) = spawn_mock_server(vec![
            limited(&[("Retry-After", "900")]),
            limited(&[]),
            limited(&[("Retry-After", "1800")]),
            limited(&[("Retry-After", "30")]),
            ok(r#"{"ok":true,"player_id":7700303}"#),
        ]);
        let client =
            BmsIrClient::new_with_timeout(&base_url, std::time::Duration::from_secs(2)).unwrap();
        let start = tokio::time::Instant::now();
        let waits = |seconds| {
            let at = start + std::time::Duration::from_secs(seconds);
            RankingSession::login_waits(&base_url, "7700303", at)
        };
        assert!(client.ranking_capabilities_at("7700303", "token", start).await.is_err());

        // The default minute of a 429 without the header does not replace 900 s.
        assert!(client.login("7700303", "token").await.is_err());
        assert!(waits(120) && waits(899) && !waits(960));
        // A longer wait does, and a shorter one after it does not.
        assert!(client.login("7700303", "token").await.is_err());
        assert!(waits(1799));
        assert!(client.login("7700303", "token").await.is_err());
        assert!(waits(1799) && !waits(1860));

        client.login("7700303", "token").await.unwrap();
        assert!(!waits(0));
        assert_eq!(requests.try_iter().count(), 5);
    }

    fn battle_query(base_url: &str) -> ChartRankingQuery {
        ChartRankingQuery {
            bms_ir_session: RankingSession::current(base_url, "123"),
            local_score_id: None,
            profile_root: Default::default(),
            provider: BMS_IR_PROVIDER.into(),
            base_url: base_url.into(),
            chart_sha256_hex: "ab".repeat(32),
            chart_md5_hex: Some("cd".repeat(16)),
            total_notes: Some(3414),
            ln_policy: LnScorePolicy::ForceLn,
            double_option: DoubleOptionScoreBucket::Off,
            rule_mode: RuleMode::Beatoraja,
        }
    }

    #[tokio::test]
    async fn old_ir_ghost_repeats_only_the_selected_rankings_chart_fields() {
        const BOTH: &str = r#"{"ok":true,"player_id":123,"capabilities":{"ranking_all_rules":true,"old_ir_ghost":true}}"#;
        const OLD_ONLY: &str =
            r#"{"ok":true,"player_id":123,"capabilities":{"old_ir_ghost":true}}"#;
        for (login, notes, with_md5) in [
            (BOTH, Some(7), true),
            (BOTH, None, false),
            (BOTH, Some(0), true),
            (OLD_ONLY, Some(7), true),
        ] {
            let (base_url, requests) = spawn_mock_server(vec![
                ok(login),
                ok(
                    r#"{"chart":{"sha256":"ab"},"ranking":{"scope":"self_and_rivals","entries":[]}}"#,
                ),
                ok(
                    r#"{"score_id":"old-ir:42","ghost":{"format":"lr2-ghost-text","seed_scheme":"lr2","random_seed":4979,"data":"@2qCBAZ"}}"#,
                ),
                ok(r#"{"score_id":"new:42","ghost":null}"#),
            ]);
            let client =
                BmsIrClient::new_with_timeout(&base_url, std::time::Duration::from_secs(2))
                    .unwrap();
            // The selection cache takes its session before the saved token's first request.
            let mut query = battle_query(&base_url);
            query.total_notes = notes;
            if !with_md5 {
                query.chart_md5_hex = None;
                query.ln_policy = LnScorePolicy::ForceCn;
                query.double_option = DoubleOptionScoreBucket::Battle;
            }
            if login == OLD_ONLY {
                query.rule_mode = RuleMode::Lr2Oraja;
            }
            let request = IrRankingRequest {
                scope: crate::ir::types::IrRankingScope::SelfAndRivals,
                ln_policy: query.ln_policy.as_str().into(),
                double_option: query.double_option,
                rule_mode: query.rule_mode,
                limit: 200,
                offset: 0,
            };
            client
                .fetch_ranking(
                    &query.chart_sha256_hex,
                    query.chart_md5_hex.as_deref(),
                    query.total_notes,
                    &request,
                    "123",
                    "token",
                )
                .await
                .unwrap();
            assert!(requests.recv().unwrap().starts_with("POST /api/bmz-player/v1/login "));
            let mut fields = request_json(&requests.recv().unwrap());
            assert_eq!(fields["old_ir_ghosts"], true);
            assert_eq!(fields["chart_sha256"], query.chart_sha256_hex);
            assert_eq!(
                fields.get("chart_md5").and_then(Value::as_str),
                query.chart_md5_hex.as_deref()
            );
            assert_eq!(fields["ln_policy"], request.ln_policy);
            assert_eq!(fields["rule_mode"], query.rule_mode.as_str());
            assert_eq!(fields["double_option"], query.double_option.ir_value());
            assert_eq!(fields.get("all_rules"), (login == BOTH).then_some(&Value::Bool(true)));
            let expected_notes = notes.filter(|&n| login == BOTH && n > 0).map(Value::from);
            assert_eq!(fields.get("total_notes"), expected_notes.as_ref());

            let ghost = client
                .fetch_battle_ghost("old-ir:42", &query, "123", "token")
                .await
                .unwrap()
                .unwrap();
            assert_eq!(ghost.len(), 9);
            let post = requests.recv().unwrap();
            assert!(post.starts_with("POST /api/bmz-player/v1/ghost "));
            for name in ["old_ir_ghosts", "scope", "limit", "offset"] {
                fields.as_object_mut().unwrap().remove(name);
            }
            fields["score_id"] = "old-ir:42".into();
            assert_eq!(request_json(&post), fields);

            assert!(
                client
                    .fetch_battle_ghost("new:42", &query, "123", "token")
                    .await
                    .unwrap()
                    .is_none()
            );
            assert_eq!(
                request_json(&requests.recv().unwrap()),
                serde_json::json!({
                    "score_id": "new:42", "player_id": 123, "game_token": "token"
                })
            );
        }
    }

    #[tokio::test]
    async fn old_ir_ghost_never_uses_an_unsupported_or_replaced_login() {
        let (base_url, requests) = spawn_mock_server(vec![
            ok(r#"{"ok":true,"player_id":123,"capabilities":{"old_ir_ghost":true}}"#),
            ok(r#"{"ok":true,"player_id":123,"capabilities":{"ranking_all_rules":true}}"#),
        ]);
        let client =
            BmsIrClient::new_with_timeout(&base_url, std::time::Duration::from_secs(2)).unwrap();
        client.login("123", "token").await.unwrap();
        let previous = battle_query(&base_url);
        client.login("123", "replacement").await.unwrap();
        let current = battle_query(&base_url);
        for (query, message) in [(&previous, "session changed"), (&current, "not supported")] {
            let error = client
                .fetch_battle_ghost("old-ir:42", query, "123", "replacement")
                .await
                .unwrap_err();
            assert!(error.to_string().contains(message), "{error}");
        }
        assert_eq!(requests.try_iter().count(), 2);
    }

    #[tokio::test]
    async fn battle_ghost_fetches_only_the_selected_score_and_preserves_judgements() {
        use bmz_core::judge::Judge::{Bad, EmptyPoor, Good, Great, PGreat, Poor};

        let encoded = crate::storage::score_db::encode_beatoraja_ghost(&[0, 1, 2, 3, 4]).unwrap();
        let compressed = serde_json::json!({
            "score_id": "s4",
            "ghost": {"format":"beatoraja-judge-history","seed_scheme":"beatoraja_24bit_v1","data":encoded}
        }).to_string();
        let (base_url, requests) = spawn_mock_server(vec![
            ok(
                r#"{"score_id":"s1","ghost":{"format":"beatoraja-judge-history","seed_scheme":"beatoraja","data":[0,1,2,3,4]}}"#,
            ),
            ok(
                r#"{"score_id":"s2","ghost":{"format":"lr2-ghost-text","seed_scheme":"lr2","data":"@2qCBAZ"}}"#,
            ),
            ok(r#"{"score_id":"s3","ghost":null}"#),
            ok(Box::leak(compressed.into_boxed_str())),
        ]);
        let client =
            BmsIrClient::new_with_timeout(&base_url, std::time::Duration::from_secs(2)).unwrap();
        for (score_id, expected) in [
            ("s1", Some(vec![PGreat, Great, Good, Bad, Poor])),
            ("s2", Some(vec![EmptyPoor, EmptyPoor, Great, PGreat, Great, PGreat, Good, Bad, Poor])),
            ("s3", None),
            ("s4", Some(vec![PGreat, Great, Good, Bad, Poor])),
        ] {
            let result = client
                .fetch_battle_ghost(score_id, &battle_query(&base_url), "123", "secret-token")
                .await
                .unwrap();
            assert_eq!(result, expected);
            let request = requests.recv().unwrap();
            assert!(request.starts_with("POST /api/bmz-player/v1/ghost HTTP/1.1"));
            assert_eq!(
                request_json(&request),
                serde_json::json!({"score_id": score_id, "player_id": 123, "game_token": "secret-token"})
            );
        }
    }

    #[tokio::test]
    async fn battle_ghost_rejects_mismatched_missing_and_invalid_data() {
        let bodies = [
            r#"{"score_id":"other","ghost":null}"#,
            r#"{"score_id":"s"}"#,
            r#"{"score_id":"s","ghost":null,"error":"invalid_score_id"}"#,
            r#"{"score_id":"s","ghost":{"format":"unknown","data":[0]}}"#,
            r#"{"score_id":"s","ghost":{"format":"beatoraja-judge-history","data":[5]}}"#,
            r#"{"score_id":"s","ghost":{"format":"beatoraja-judge-history","data":[]}}"#,
            r#"{"score_id":"s","ghost":{"format":"beatoraja-judge-history","data":"invalid"}}"#,
            r#"{"score_id":"s","ghost":{"format":"lr2-ghost-text","data":"D9999999999999999999999"}}"#,
        ];
        let (base_url, requests) = spawn_mock_server(bodies.into_iter().map(ok).collect());
        let client =
            BmsIrClient::new_with_timeout(&base_url, std::time::Duration::from_secs(2)).unwrap();
        for body in bodies {
            assert!(
                client
                    .fetch_battle_ghost("s", &battle_query(&base_url), "123", "secret-token")
                    .await
                    .is_err(),
                "{body}"
            );
            requests.recv().unwrap();
        }
    }

    #[tokio::test]
    async fn battle_ghost_limits_declared_and_chunked_response_sizes() {
        let size = ghost::MAX_GHOST_RESPONSE_BYTES + 1;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base_url = format!("http://{}", listener.local_addr().unwrap());
        let client =
            BmsIrClient::new_with_timeout(&base_url, std::time::Duration::from_secs(10)).unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            read_request(&mut stream);
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {size}\r\n\r\n").unwrap();
            drop(stream);
            let (mut stream, _) = listener.accept().unwrap();
            read_request(&mut stream);
            write!(stream, "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{size:x}\r\n")
                .unwrap();
            stream.write_all(&vec![b' '; size]).unwrap();
            let _ = stream.write_all(b"\r\n0\r\n\r\n");
        });
        for _ in 0..2 {
            let error = client
                .fetch_battle_ghost("s", &battle_query(&base_url), "123", "token")
                .await
                .unwrap_err();
            assert!(error.to_string().contains("download size limit"), "{error}");
        }
        server.join().unwrap();
    }

    #[tokio::test]
    async fn authenticated_endpoint_contracts_include_credentials() {
        let paths = [
            "/api/bmz-player/v1/score",
            "/api/bmz-player/v1/course-score",
            "/api/bmz-player/v1/ranking",
            "/api/bmz-player/v1/course-ranking",
            "/api/bmz-player/v1/rivals",
            "/api/bmz-player/v1/rival-scores",
            "/api/bmz-player/v1/tables",
            "/api/bmz-player/v1/me/scores",
        ];
        let (base_url, requests) = spawn_mock_server(paths.iter().map(|_| ok("{}")).collect());
        let client =
            BmsIrClient::new_with_timeout(&base_url, std::time::Duration::from_secs(2)).unwrap();

        for path in paths {
            let response: Value = client
                .post_authenticated(
                    path,
                    "123",
                    "secret-token",
                    serde_json::json!({"probe": path}),
                    "contract probe",
                )
                .await
                .unwrap();
            assert_eq!(response, serde_json::json!({}));
            let request = requests.recv().unwrap();
            assert!(request.starts_with(&format!("POST {path} HTTP/1.1")));
            let json = request_json(&request);
            assert_eq!(json["player_id"], 123);
            assert_eq!(json["game_token"], "secret-token");
            assert_eq!(json["probe"], path);
        }
    }

    #[tokio::test]
    async fn public_api_http_contracts_round_trip_all_bms_ir_resources() {
        let chart_hash: &'static str = Box::leak("ab".repeat(32).into_boxed_str());
        let course_hash: &'static str = Box::leak("cd".repeat(32).into_boxed_str());
        let ranking: &'static str = Box::leak(
            format!(
                r#"{{"chart":{{"sha256":"{chart_hash}"}},"ranking":{{"scope":"global","entries":[]}}}}"#
            )
            .into_boxed_str(),
        );
        let course_ranking: &'static str = Box::leak(
            format!(
                r#"{{"course":{{"course_hash":"{course_hash}"}},"ranking":{{"scope":"global","entries":[]}}}}"#
            )
            .into_boxed_str(),
        );
        let valid_rival_scores: &'static str = Box::leak(
            format!(
                r#"{{"scores":[{{"sha256":"{chart_hash}","ln_mode":0,"ex_score":1,"clear_type":1,"max_combo":1,"min_bp":0,"play_option":0,"arrange_1p":"OFF","arrange_2p":"OFF","double_option":"OFF","play_seed":null}}],"etag":"etag-2","not_modified":false}}"#
            )
            .into_boxed_str(),
        );
        let (base_url, requests) = spawn_mock_server(vec![
            ok(r#"{"accepted":true,"score_id":"score-1","best_updated":true}"#),
            ok(r#"{"accepted":true,"course_score_id":"course-score-1"}"#),
            ok(r#"{"ok":true,"player_id":123}"#),
            ok(ranking),
            ok(course_ranking),
            ok(r#"{"rivals":[]}"#),
            ok(valid_rival_scores),
            ok(r#"{"scores":[],"etag":"etag-2","not_modified":true}"#),
            ok(r#"{"data":[]}"#),
            ok(r#"{"scores":[],"pagination":{"limit":20,"offset":0,"total":0,"has_more":false}}"#),
        ]);
        let client =
            BmsIrClient::new_with_timeout(&base_url, std::time::Duration::from_secs(2)).unwrap();

        let mut payload = sample_score_payload();
        payload.play_options.extend([
            ("seed".into(), serde_json::json!("6481")),
            ("random_seed".into(), serde_json::json!("6481")),
            ("seed_scheme".into(), serde_json::json!("beatoraja_24bit_v1")),
        ]);
        client.submit_score(&payload, "123", "token", true).await.unwrap();
        let score_request = requests.recv().unwrap();
        assert!(score_request.starts_with("POST /api/bmz-player/v1/score HTTP/1.1"));
        let body = request_json(&score_request);
        assert_eq!(body["score"]["idempotency_key"], "score-contract-test");
        assert_eq!(body["include_ranking"], true);
        let options = &body["score"]["play_options"];
        assert_eq!(options["seed"], "6481");
        assert_eq!(options["random_seed"], "6481");
        assert_eq!(options["seed_scheme"], "beatoraja_24bit_v1");

        let course = serde_json::json!({
            "course_hash": course_hash,
            "play_options": {"double_option": "battle"},
        });
        client.submit_course_score(&course, "123", "token").await.unwrap();
        let request = requests.recv().unwrap();
        assert!(request.starts_with("POST /api/bmz-player/v1/course-score HTTP/1.1"));
        assert_eq!(request_json(&request)["course_score"], course);

        let ranking_request = IrRankingRequest {
            scope: super::super::types::IrRankingScope::Global,
            ln_policy: "ForceLn".to_string(),
            double_option: Default::default(),
            rule_mode: RuleMode::Beatoraja,
            limit: 20,
            offset: 0,
        };
        assert_eq!(
            client
                .fetch_ranking(chart_hash, None, Some(100), &ranking_request, "123", "token")
                .await
                .unwrap()
                .chart
                .sha256,
            chart_hash
        );
        assert!(requests.recv().unwrap().starts_with("POST /api/bmz-player/v1/login "));
        let ranking_http = requests.recv().unwrap();
        assert!(request_json(&ranking_http).get("all_rules").is_none());
        assert!(request_json(&ranking_http).get("old_ir_ghosts").is_none());
        assert!(request_json(&ranking_http).get("total_notes").is_none());
        assert!(ranking_http.starts_with("POST /api/bmz-player/v1/ranking HTTP/1.1"));
        assert_eq!(request_json(&ranking_http)["chart_sha256"], chart_hash);

        let course_request = IrCourseRankingRequest {
            double_option: Default::default(),
            gauge: "Class".to_string(),
            ln_policy: "ForceLn".to_string(),
            rule_mode: RuleMode::Beatoraja,
            limit: 20,
        };
        assert_eq!(
            client
                .fetch_course_ranking(
                    course_hash,
                    "efefefefefefefefefefefefefefefefcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd",
                    &course_request,
                    "123",
                    "token",
                )
                .await
                .unwrap()
                .course
                .course_hash,
            course_hash
        );
        let course_ranking_request = requests.recv().unwrap();
        assert!(
            course_ranking_request.starts_with("POST /api/bmz-player/v1/course-ranking HTTP/1.1")
        );
        assert_eq!(request_json(&course_ranking_request)["rule_mode"], "Beatoraja");
        assert!(request_json(&course_ranking_request).get("all_rules").is_none());
        assert_eq!(
            request_json(&course_ranking_request)["course_key"],
            "efefefefefefefefefefefefefefefefcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd"
        );

        assert!(client.get_rivals("123", "token").await.unwrap().rivals.is_empty());
        assert!(requests.recv().unwrap().starts_with("POST /api/bmz-player/v1/rivals HTTP/1.1"));

        let scores = client
            .fetch_rival_scores("456", RuleMode::Beatoraja, Some("etag-1"), "123", "token")
            .await
            .unwrap();
        assert_eq!(scores.etag, "etag-2");
        assert_eq!(scores.scores.len(), 1);
        assert!(
            requests.recv().unwrap().starts_with("POST /api/bmz-player/v1/rival-scores HTTP/1.1")
        );

        let not_modified = client
            .fetch_rival_scores("456", RuleMode::Beatoraja, Some("etag-2"), "123", "token")
            .await
            .unwrap();
        assert!(not_modified.not_modified);
        let _ = requests.recv().unwrap();

        assert!(client.fetch_tables("123", "token").await.unwrap().is_empty());
        assert!(requests.recv().unwrap().starts_with("POST /api/bmz-player/v1/tables HTTP/1.1"));

        let history = client
            .fetch_own_scores(
                &IrOwnScoreHistoryRequest { limit: 20, offset: 0, cursor: None },
                "123",
                "token",
            )
            .await
            .unwrap();
        assert!(history.scores.is_empty());
        assert!(requests.recv().unwrap().starts_with("POST /api/bmz-player/v1/me/scores HTTP/1.1"));
    }

    #[tokio::test]
    async fn ranking_request_includes_chart_md5_only_when_known() {
        let chart_hash = "ab".repeat(32);
        let chart_md5 = "0123456789abcdef0123456789abcdef";
        let ranking: &'static str = Box::leak(
            format!(
                r#"{{"chart":{{"sha256":"{chart_hash}"}},"ranking":{{"scope":"global","entries":[]}}}}"#
            )
            .into_boxed_str(),
        );
        let (base_url, requests) = spawn_mock_server(vec![
            ok(r#"{"ok":true,"player_id":123,"capabilities":{"ranking_all_rules":true}}"#),
            ok(ranking),
            ok(ranking),
        ]);
        let client =
            BmsIrClient::new_with_timeout(&base_url, std::time::Duration::from_secs(2)).unwrap();
        let ranking_request = IrRankingRequest {
            scope: super::super::types::IrRankingScope::Global,
            ln_policy: "ForceLn".to_string(),
            double_option: Default::default(),
            rule_mode: RuleMode::Beatoraja,
            limit: 20,
            offset: 0,
        };

        client
            .fetch_ranking(
                &chart_hash,
                Some(chart_md5),
                Some(512),
                &ranking_request,
                "123",
                "token",
            )
            .await
            .unwrap();
        assert!(requests.recv().unwrap().starts_with("POST /api/bmz-player/v1/login "));
        let with_md5 = request_json(&requests.recv().unwrap());
        assert_eq!(with_md5["all_rules"], true);
        assert!(with_md5.get("old_ir_ghosts").is_none());
        assert_eq!(with_md5["total_notes"], 512);
        assert_eq!(with_md5["chart_md5"], chart_md5);
        assert_eq!(with_md5["chart_sha256"], chart_hash.as_str());
        assert_eq!(with_md5["limit"], 20);

        client
            .fetch_ranking(&chart_hash, None, None, &ranking_request, "123", "token")
            .await
            .unwrap();
        let without_md5 = request_json(&requests.recv().unwrap());
        assert_eq!(without_md5["all_rules"], true);
        assert!(without_md5.get("total_notes").is_none());
        assert!(without_md5.get("chart_md5").is_none());
        assert_eq!(without_md5["chart_sha256"], chart_hash.as_str());
    }

    #[tokio::test]
    async fn missing_snapshot_fields_are_errors_but_explicit_empty_snapshots_are_valid() {
        let (base_url, _requests) = spawn_mock_server(vec![ok("{}")]);
        let client =
            BmsIrClient::new_with_timeout(&base_url, std::time::Duration::from_secs(2)).unwrap();
        assert!(client.get_rivals("123", "token").await.is_err());

        let (base_url, _requests) = spawn_mock_server(vec![ok(r#"{"error":"upstream failed"}"#)]);
        let client =
            BmsIrClient::new_with_timeout(&base_url, std::time::Duration::from_secs(2)).unwrap();
        assert!(client.fetch_tables("123", "token").await.is_err());

        let invalid_table = r#"{
            "data":[{"id":"table-1","attributes":{"name":"Table","folders":[{
                "name":"1","charts":[{"sha256":"bad-hash"}]
            }]}}]
        }"#;
        let (base_url, _requests) = spawn_mock_server(vec![ok(invalid_table)]);
        let client =
            BmsIrClient::new_with_timeout(&base_url, std::time::Duration::from_secs(2)).unwrap();
        assert!(client.fetch_tables("123", "token").await.is_err());

        let (base_url, _requests) =
            spawn_mock_server(vec![ok(r#"{"data":[],"error":"partial failure"}"#)]);
        let client =
            BmsIrClient::new_with_timeout(&base_url, std::time::Duration::from_secs(2)).unwrap();
        assert!(client.fetch_tables("123", "token").await.is_err());

        let (base_url, _requests) =
            spawn_mock_server(vec![ok(r#"{"rivals":[]}"#), ok(r#"{"data":[]}"#)]);
        let client =
            BmsIrClient::new_with_timeout(&base_url, std::time::Duration::from_secs(2)).unwrap();
        assert!(client.get_rivals("123", "token").await.unwrap().rivals.is_empty());
        assert!(client.fetch_tables("123", "token").await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn truncated_or_incomplete_snapshots_are_rejected() {
        let (base_url, _requests) = spawn_mock_server(vec![
            ok(r#"{"rivals":[],"truncated":true}"#),
            ok(r#"{"data":[],"complete":false}"#),
        ]);
        let client =
            BmsIrClient::new_with_timeout(&base_url, std::time::Duration::from_secs(2)).unwrap();

        assert!(client.get_rivals("123", "token").await.is_err());
        assert!(client.fetch_tables("123", "token").await.is_err());
    }

    #[tokio::test]
    async fn server_side_score_rejection_is_an_error() {
        let (base_url, _requests) = spawn_mock_server(vec![ok(
            r#"{"accepted":false,"score_id":null,"best_updated":false}"#,
        )]);
        let client =
            BmsIrClient::new_with_timeout(&base_url, std::time::Duration::from_secs(2)).unwrap();

        assert!(client.submit_score(&sample_score_payload(), "123", "token", true).await.is_err());
    }

    #[tokio::test]
    async fn invalid_rival_score_hash_rejects_the_whole_snapshot() {
        let body = r#"{
            "scores":[{
                "sha256":"bad-hash","ln_mode":0,"ex_score":1,"clear_type":1,
                "max_combo":1,"min_bp":0,"play_option":0,"arrange_1p":"OFF",
                "arrange_2p":"OFF","double_option":"OFF","play_seed":null
            }],
            "etag":"new-etag","not_modified":false
        }"#;
        let (base_url, _requests) = spawn_mock_server(vec![ok(body)]);
        let client =
            BmsIrClient::new_with_timeout(&base_url, std::time::Duration::from_secs(2)).unwrap();

        let error = client
            .fetch_rival_scores("456", RuleMode::Beatoraja, Some("old-etag"), "123", "token")
            .await
            .unwrap_err();
        assert!(error.to_string().contains("invalid SHA-256"));
    }

    #[tokio::test]
    async fn retry_after_is_honored_with_bounded_retries_and_auth_errors_do_not_retry() {
        let rate_limited = MockResponse {
            status: "429 Too Many Requests",
            headers: &[("Retry-After", "0")],
            body: r#"{"message":"slow down"}"#,
        };
        let (base_url, requests) = spawn_mock_server(vec![rate_limited, ok(r#"{"rivals":[]}"#)]);
        let client =
            BmsIrClient::new_with_timeout(&base_url, std::time::Duration::from_secs(2)).unwrap();
        assert!(client.get_rivals("123", "token").await.is_ok());
        assert_eq!(requests.try_iter().count(), 2);

        let unauthorized = MockResponse {
            status: "401 Unauthorized",
            headers: &[],
            body: r#"{"message":"invalid token"}"#,
        };
        let (base_url, requests) = spawn_mock_server(vec![unauthorized]);
        let client =
            BmsIrClient::new_with_timeout(&base_url, std::time::Duration::from_secs(2)).unwrap();
        assert!(client.get_rivals("123", "token").await.is_err());
        assert_eq!(requests.try_iter().count(), 1);

        let unavailable = || MockResponse {
            status: "503 Service Unavailable",
            headers: &[("Retry-After", "0")],
            body: r#"{"message":"busy"}"#,
        };
        let (base_url, requests) =
            spawn_mock_server(vec![unavailable(), unavailable(), unavailable()]);
        let client =
            BmsIrClient::new_with_timeout(&base_url, std::time::Duration::from_secs(2)).unwrap();
        assert!(client.get_rivals("123", "token").await.is_err());
        assert_eq!(requests.try_iter().count(), 3);
    }

    #[tokio::test]
    async fn transport_timeouts_retry_only_to_the_attempt_limit() {
        let (base_url, requests) = spawn_timeout_server(3, std::time::Duration::from_millis(60));
        let client =
            BmsIrClient::new_with_timeout(&base_url, std::time::Duration::from_millis(20)).unwrap();

        assert!(client.get_rivals("123", "token").await.is_err());
        assert_eq!(requests.try_iter().count(), 3);
    }

    #[test]
    fn select_retries_only_transient_ranking_errors_after_a_cooldown() {
        let delay = |status, retry_after| {
            ranking_retry_delay(&http_response_error("ranking", status, "", retry_after))
        };
        assert_eq!(
            delay(StatusCode::TOO_MANY_REQUESTS, Some("30")),
            Some(std::time::Duration::from_secs(30))
        );
        assert_eq!(delay(StatusCode::BAD_GATEWAY, None), Some(std::time::Duration::from_secs(10)));
        assert_eq!(
            delay(StatusCode::REQUEST_TIMEOUT, None),
            Some(std::time::Duration::from_secs(10))
        );
        for status in [StatusCode::BAD_REQUEST, StatusCode::UNAUTHORIZED, StatusCode::FORBIDDEN] {
            assert_eq!(delay(status, None), None);
        }
        assert_eq!(ranking_retry_delay(&anyhow::anyhow!("invalid data")), None);
    }

    #[test]
    fn invalid_retry_after_falls_back_and_large_values_are_capped() {
        let rate_limited = http_response_error(
            "BMS-IR request",
            StatusCode::TOO_MANY_REQUESTS,
            r#"{"message":"busy"}"#,
            Some("30"),
        );
        assert_eq!(
            retry_delay_for_error(&rate_limited, 0),
            Some(std::time::Duration::from_secs(30))
        );

        let unavailable = http_response_error(
            "BMS-IR request",
            StatusCode::SERVICE_UNAVAILABLE,
            r#"{"message":"busy"}"#,
            Some("10"),
        );
        assert_eq!(
            retry_delay_for_error(&unavailable, 0),
            Some(std::time::Duration::from_secs(10))
        );

        let missing = http_response_error(
            "BMS-IR request",
            StatusCode::TOO_MANY_REQUESTS,
            r#"{"message":"busy"}"#,
            None,
        );
        assert_eq!(retry_delay_for_error(&missing, 0), Some(std::time::Duration::from_secs(1)));

        let malformed = http_response_error(
            "BMS-IR request",
            StatusCode::TOO_MANY_REQUESTS,
            r#"{"message":"busy"}"#,
            Some("later"),
        );
        assert_eq!(retry_delay_for_error(&malformed, 0), Some(std::time::Duration::from_secs(1)));

        let excessive = http_response_error(
            "BMS-IR request",
            StatusCode::SERVICE_UNAVAILABLE,
            r#"{"message":"busy"}"#,
            Some("9999"),
        );
        assert_eq!(retry_delay_for_error(&excessive, 0), Some(std::time::Duration::from_secs(300)));
    }

    /// A valid LR2 rule score, as the queue holds it.
    fn lr2_score_payload() -> IrScoreSubmission {
        let mut payload = sample_score_payload();
        payload.rule.rule_mode = "Lr2".to_string();
        payload.rule.gauge = "Normal".to_string();
        payload.result.clear = "Normal".to_string();
        payload.result.pass_notes = Some(1);
        payload.chart.ln_profile = IrChartLnProfile::default();
        for (key, value) in [
            ("arrange_1p", serde_json::json!("normal")),
            ("arrange_2p", serde_json::json!("normal")),
            ("double_option", serde_json::json!("off")),
            ("freq_semitones", serde_json::json!(0)),
            ("constant_used", serde_json::json!(false)),
            ("g_battle", serde_json::json!(false)),
            ("gauge_auto_shift", serde_json::json!("Off")),
        ] {
            payload.play_options.insert(key.to_string(), value);
        }
        payload
    }

    #[tokio::test]
    async fn submit_score_refuses_lr2_without_the_capability() {
        // Nothing has logged in to this server, so the capability is unknown and nothing is sent.
        let (base_url, requests) = spawn_mock_server(Vec::new());
        let client =
            BmsIrClient::new_with_timeout(&base_url, std::time::Duration::from_secs(2)).unwrap();
        let payload = lr2_score_payload();
        ensure_score_payload_supported(&payload).unwrap();

        let error = client.submit_score(&payload, "123", "token", false).await.unwrap_err();
        assert_eq!(error.to_string(), LR2_NOT_ACCEPTED);
        assert_eq!(requests.try_iter().count(), 0);
    }
}
