use anyhow::{Context, Result, bail};
use bmz_gameplay::rule::RuleMode;
use reqwest::Url;

use crate::select_options::DoubleOptionScoreBucket;

#[cfg(test)]
use super::http_error::response_error_summary;
pub(crate) use super::http_error::retry_after_seconds_from_error;
use super::http_error::{http_response_error, retry_after_header};
use super::types::{
    IrAuthTokens, IrCourseRankingResult, IrDeviceKeysResponse, IrLocalBackfillDeleteResponse,
    IrMeResponse, IrOwnScoreHistoryCursor, IrOwnScoreHistoryResult, IrRankingResult,
    IrRankingScope, IrReplayDownloadTarget, IrReplayUploadTarget, IrReplayVerifyResult,
    IrRivalsResponse, IrScoreSubmission, IrSubmitOptions, IrSubmitResponse,
};

pub const BMZ_IR_PROVIDER: &str = "bmz";
/// バッチ送信1要求の待ち時間の上限。届かなければ一時的な失敗として後で同じ key で送り直す。
/// claim の期限（300 秒）の中で再試行まで終えられる長さにする。
pub(crate) const IR_BATCH_REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

/// `submit_score_batch` の結果。
#[derive(Debug)]
pub(crate) enum IrBatchHttpResult {
    /// 2xx の応答本文（`{"results":[...]}` のはず）。照合は呼び出し側で行う。
    Results(String),
    /// バッチ API の無いサーバー（404 / 405）。
    Unsupported,
    /// 本文またはスコア数が上限を超えた（413 / `BATCH_TOO_LARGE`）。
    TooLarge,
}
pub const BMZ_IR_DEFAULT_BASE_URL: &str = "https://bmz-player.hyrorre.workers.dev/";

pub(crate) fn is_bmz_rival_provider(
    config: &crate::config::profile_config::IrProviderConfig,
) -> bool {
    matches!(config.provider.trim().to_ascii_lowercase().as_str(), "bmz" | "bmz-official")
}
// Keep in sync with MAX_REPLAY_BYTES in bmz-ir-web/shared/constants/ir.ts.
const MAX_REPLAY_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug)]
pub(crate) struct ReplayTooLarge(u64);

impl std::fmt::Display for ReplayTooLarge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "BMZ IR replay exceeds the 4 MiB upload limit ({} bytes)", self.0)
    }
}

impl std::error::Error for ReplayTooLarge {}

pub(crate) fn check_replay_size(size: u64) -> std::result::Result<(), ReplayTooLarge> {
    if size > MAX_REPLAY_BYTES as u64 {
        return Err(ReplayTooLarge(size));
    }
    Ok(())
}

pub(crate) fn decode_download(
    bytes: &[u8],
    target: &IrReplayDownloadTarget,
) -> Result<crate::storage::replay::ReplayFile> {
    use sha2::{Digest, Sha256};
    check_replay_size(bytes.len() as u64)?;
    anyhow::ensure!(target.size_bytes == Some(bytes.len() as u64), "IR replay size mismatch");
    let hash = crate::storage::common::hash_to_hex(&Sha256::digest(bytes));
    anyhow::ensure!(target.hash.as_deref() == Some(&hash), "IR replay hash mismatch");
    anyhow::ensure!(
        target.format.as_deref() == Some(crate::storage::replay::replay_format(bytes)),
        "IR replay format mismatch"
    );
    crate::storage::replay::decode_replay(bytes, MAX_REPLAY_BYTES)
}

pub(super) fn read_replay_for_upload(path: &std::path::Path) -> Result<Vec<u8>> {
    use std::io::Read;

    let file = std::fs::File::open(path)?;
    let size = file.metadata()?.len();
    check_replay_size(size)?;
    // The file can grow between the metadata check and the read.
    let mut bytes = Vec::with_capacity(size as usize);
    file.take(MAX_REPLAY_BYTES as u64 + 1).read_to_end(&mut bytes)?;
    check_replay_size(bytes.len() as u64)?;
    let text = crate::storage::replay::replay_toml(&bytes, MAX_REPLAY_BYTES)?;
    anyhow::ensure!(!text.is_empty(), "empty replay");
    std::str::from_utf8(&text).context("invalid replay UTF-8")?;
    Ok(bytes)
}

#[derive(Debug, Clone)]
pub struct BmzOfficialIrClient {
    base_url: Url,
    access_token: Option<String>,
    http: reqwest::Client,
}

#[derive(Debug, Clone)]
pub struct IrRankingRequest {
    pub scope: IrRankingScope,
    pub ln_policy: String,
    pub double_option: DoubleOptionScoreBucket,
    pub rule_mode: RuleMode,
    pub limit: u32,
    pub offset: u32,
}

#[derive(Debug, Clone)]
pub struct IrCourseRankingRequest {
    pub double_option: DoubleOptionScoreBucket,
    pub gauge: String,
    pub ln_policy: String,
    pub rule_mode: RuleMode,
    pub limit: u32,
}

#[derive(Debug, Clone)]
pub struct IrOwnScoreHistoryRequest {
    pub limit: u32,
    pub offset: u32,
    pub cursor: Option<IrOwnScoreHistoryCursor>,
}

#[derive(serde::Deserialize)]
pub(crate) struct BmzRivalBestScore {
    pub chart_sha256: String,
    pub ln_policy: String,
    pub double_option: String,
    pub ex_score: u32,
    pub clear_type: String,
    pub max_combo: u32,
    pub min_bp: i32,
    pub arrange_1p: Option<String>,
    pub arrange_2p: Option<String>,
    pub applied_double_option: Option<String>,
    pub play_seed: Option<i64>,
}

#[derive(serde::Deserialize)]
struct BmzRivalBestScoresPage {
    scores: Vec<BmzRivalBestScore>,
    next_cursor: Option<String>,
}

impl BmzOfficialIrClient {
    pub fn new(base_url: &str, access_token: impl Into<String>) -> Result<Self> {
        let mut client = Self::anonymous(base_url)?;
        client.set_access_token(access_token);
        Ok(client)
    }

    /// ログイン前 (token なし) のクライアント。`login` / `refresh` / 匿名 ranking 用。
    pub fn anonymous(base_url: &str) -> Result<Self> {
        Ok(Self {
            base_url: parse_base_url(base_url)?,
            access_token: None,
            http: reqwest::Client::builder()
                .redirect(super::credentials::same_origin_redirects())
                .build()
                .context("failed to build BMZ IR HTTP client")?,
        })
    }

    pub fn set_access_token(&mut self, access_token: impl Into<String>) {
        self.access_token = Some(access_token.into());
    }

    pub async fn login(&self, email: &str, password: &str) -> Result<IrAuthTokens> {
        let url = self.base_url.join("/api/v1/auth/login")?;
        let response = self
            .http
            .post(url)
            .json(&serde_json::json!({
                "email": email,
                "password": password,
                "client_type": "desktop",
            }))
            .send()
            .await
            .context("failed to send BMZ IR login request")?;
        decode_response(response, "BMZ IR login").await
    }

    pub async fn refresh(&self, refresh_token: &str) -> Result<IrAuthTokens> {
        let url = self.base_url.join("/api/v1/auth/refresh")?;
        let response = self
            .http
            .post(url)
            .json(&serde_json::json!({
                "refresh_token": refresh_token,
                "client_type": "desktop",
            }))
            .send()
            .await
            .context("failed to send BMZ IR refresh request")?;
        decode_response(response, "BMZ IR token refresh").await
    }

    pub async fn logout(&self, refresh_token: &str) -> Result<()> {
        let url = self.base_url.join("/api/v1/auth/logout")?;
        let response = self
            .http
            .post(url)
            .bearer_auth(self.require_token()?)
            .json(&serde_json::json!({ "refresh_token": refresh_token }))
            .send()
            .await
            .context("failed to send BMZ IR logout request")?;
        let _: serde_json::Value = decode_response(response, "BMZ IR logout").await?;
        Ok(())
    }

    pub async fn me(&self) -> Result<IrMeResponse> {
        let url = self.base_url.join("/api/v1/me")?;
        let response = self
            .http
            .get(url)
            .bearer_auth(self.require_token()?)
            .send()
            .await
            .context("failed to send BMZ IR me request")?;
        decode_response(response, "BMZ IR me").await
    }

    /// score の replay アップロード用署名 URL を取得する。
    pub async fn replay_upload_url(&self, score_id: &str) -> Result<IrReplayUploadTarget> {
        let url = self.base_url.join(&format!("/api/v1/scores/{score_id}/replay/upload-url"))?;
        let response = self
            .http
            .post(url)
            .bearer_auth(self.require_token()?)
            .send()
            .await
            .context("failed to request BMZ IR replay upload URL")?;
        decode_response(response, "BMZ IR replay upload URL").await
    }

    /// upload-url で得た endpoint へ replay 本体を PUT する。
    /// server 側は認証 + 所有者チェックを行うため Bearer トークンを付ける。
    pub async fn upload_replay(&self, upload_url: &str, bytes: Vec<u8>) -> Result<()> {
        check_replay_size(bytes.len() as u64)?;
        let upload_url = Url::parse(upload_url).context("invalid BMZ IR replay upload URL")?;
        anyhow::ensure!(
            upload_url.origin() == self.base_url.origin(),
            "IR replay upload URL changed the origin"
        );
        let response = self
            .http
            .put(upload_url)
            .bearer_auth(self.require_token()?)
            .header("content-type", "application/octet-stream")
            .body(bytes)
            .send()
            .await
            .context("failed to upload BMZ IR replay")?;
        let status = response.status();
        if !status.is_success() {
            let retry_after = retry_after_header(&response);
            let body = response.text().await.unwrap_or_default();
            return Err(http_response_error(
                "BMZ IR replay upload",
                status,
                &body,
                retry_after.as_deref(),
            ));
        }
        Ok(())
    }

    /// 公開リプレイをダウンロードする。戻り値は (bytes, 申告 hash)。
    pub async fn download_replay(&self, score_id: &str) -> Result<(Vec<u8>, String)> {
        let (bytes, target) = self.download_replay_with_metadata(score_id).await?;
        Ok((bytes, target.hash.unwrap_or_default()))
    }

    /// 公開リプレイをメタデータ付きでダウンロードする。
    pub async fn download_replay_with_metadata(
        &self,
        score_id: &str,
    ) -> Result<(Vec<u8>, IrReplayDownloadTarget)> {
        self.download_replay_with_metadata_limit(score_id, MAX_REPLAY_BYTES).await
    }

    /// 公開リプレイを上限付きでダウンロードする。Content-Length が無い応答も
    /// chunk ごとに検査し、上限を超える本文を保持しない。
    pub async fn download_replay_with_metadata_limit(
        &self,
        score_id: &str,
        max_bytes: usize,
    ) -> Result<(Vec<u8>, IrReplayDownloadTarget)> {
        self.download_replay_impl(score_id, max_bytes, || Ok(())).await
    }

    pub(crate) async fn download_replay_checked(
        &self,
        score_id: &str,
        check: impl Fn() -> Result<()>,
    ) -> Result<(Vec<u8>, IrReplayDownloadTarget)> {
        self.download_replay_impl(score_id, MAX_REPLAY_BYTES, check).await
    }

    async fn download_replay_impl(
        &self,
        score_id: &str,
        max_bytes: usize,
        check: impl Fn() -> Result<()>,
    ) -> Result<(Vec<u8>, IrReplayDownloadTarget)> {
        let max_bytes = max_bytes.min(MAX_REPLAY_BYTES);
        let url = self.base_url.join(&format!("/api/v1/scores/{score_id}/replay"))?;
        check()?;
        let response = self
            .http
            .get(url)
            .send()
            .await
            .context("failed to request BMZ IR replay download URL")?;
        let target: IrReplayDownloadTarget =
            decode_response(response, "BMZ IR replay download URL").await?;
        let download_url =
            Url::parse(&target.download_url).context("invalid BMZ IR replay download URL")?;
        anyhow::ensure!(
            download_url.origin() == self.base_url.origin(),
            "IR replay download URL changed the origin"
        );
        check()?;
        let mut body =
            self.http.get(download_url).send().await.context("failed to download BMZ IR replay")?;
        let status = body.status();
        if !status.is_success() {
            bail!("BMZ IR replay download failed: {status}");
        }
        if body.content_length().is_some_and(|length| length > max_bytes as u64) {
            bail!("BMZ IR replay exceeds the download size limit");
        }
        let mut bytes =
            Vec::with_capacity(body.content_length().unwrap_or(0).min(max_bytes as u64) as usize);
        while let Some(chunk) = body.chunk().await.context("failed to read BMZ IR replay body")? {
            if bytes.len().saturating_add(chunk.len()) > max_bytes {
                bail!("BMZ IR replay exceeds the download size limit");
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok((bytes, target))
    }

    /// アップロード済み replay の hash 検証をサーバーへ依頼する。
    pub async fn verify_replay(&self, score_id: &str) -> Result<IrReplayVerifyResult> {
        let url = self.base_url.join(&format!("/api/v1/scores/{score_id}/replay/verify"))?;
        let response = self
            .http
            .post(url)
            .bearer_auth(self.require_token()?)
            .send()
            .await
            .context("failed to request BMZ IR replay verification")?;
        decode_response(response, "BMZ IR replay verification").await
    }

    /// 既に受理されたscoreへ device key のattestationを追加する。
    pub async fn attest_score(
        &self,
        score_id: &str,
        request: &serde_json::Value,
    ) -> Result<serde_json::Value> {
        let url = self.base_url.join(&format!("/api/v1/scores/{score_id}/attestations"))?;
        let response = self
            .http
            .post(url)
            .bearer_auth(self.require_token()?)
            .json(request)
            .send()
            .await
            .context("failed to submit BMZ IR score attestation")?;
        decode_response(response, "BMZ IR score attestation").await
    }

    /// 自分の device key を失効させる。
    pub async fn revoke_device_key(&self, key_id: &str) -> Result<()> {
        let url = self.base_url.join(&format!("/api/v1/device-keys/{key_id}"))?;
        let response = self
            .http
            .delete(url)
            .bearer_auth(self.require_token()?)
            .send()
            .await
            .context("failed to send BMZ IR device key revocation")?;
        let _: serde_json::Value =
            decode_response(response, "BMZ IR device key revocation").await?;
        Ok(())
    }

    /// 自分の device key 一覧を取得する。
    pub async fn list_device_keys(&self) -> Result<IrDeviceKeysResponse> {
        let url = self.base_url.join("/api/v1/device-keys")?;
        let response = self
            .http
            .get(url)
            .bearer_auth(self.require_token()?)
            .send()
            .await
            .context("failed to send BMZ IR device key list request")?;
        decode_response(response, "BMZ IR device key list").await
    }

    pub async fn fetch_ranking(
        &self,
        chart_sha256_hex: &str,
        request: &IrRankingRequest,
    ) -> Result<IrRankingResult> {
        let url = self.chart_ranking_url(chart_sha256_hex, request)?;
        let mut builder = self.http.get(url);
        if let Some(token) = &self.access_token {
            builder = builder.bearer_auth(token);
        }
        let response = builder.send().await.context("failed to send BMZ IR ranking request")?;
        decode_response(response, "BMZ IR ranking fetch").await
    }

    pub async fn fetch_course_ranking(
        &self,
        course_hash: &str,
        request: &IrCourseRankingRequest,
    ) -> Result<IrCourseRankingResult> {
        let url = self.course_ranking_url(course_hash, request)?;
        let mut builder = self.http.get(url);
        if let Some(token) = &self.access_token {
            builder = builder.bearer_auth(token);
        }
        let response =
            builder.send().await.context("failed to send BMZ IR course ranking request")?;
        decode_response(response, "BMZ IR course ranking fetch").await
    }

    pub async fn fetch_own_scores(
        &self,
        request: &IrOwnScoreHistoryRequest,
    ) -> Result<IrOwnScoreHistoryResult> {
        let mut url = self.base_url.join("/api/v1/me/scores")?;
        url.query_pairs_mut()
            .append_pair("limit", &request.limit.to_string())
            .append_pair("offset", &request.offset.to_string());
        if let Some(cursor) = &request.cursor {
            url.query_pairs_mut()
                .append_pair("cursor_received_at_ms", &cursor.server_received_at_ms.to_string())
                .append_pair("cursor_score_id", &cursor.score_id);
        }
        let response = self
            .http
            .get(url)
            .bearer_auth(self.require_token()?)
            .send()
            .await
            .context("failed to send BMZ IR own score history request")?;
        decode_response(response, "BMZ IR own score history fetch").await
    }

    /// Ed25519 公開鍵をサーバーへ登録し、device key id を返す。
    pub async fn register_device_key(&self, public_key_hex: &str) -> Result<String> {
        let url = self.base_url.join("/api/v1/device-keys")?;
        let response = self
            .http
            .post(url)
            .bearer_auth(self.require_token()?)
            .json(&serde_json::json!({ "public_key": public_key_hex, "algorithm": "ed25519" }))
            .send()
            .await
            .context("failed to send BMZ IR device key registration")?;
        let value: serde_json::Value =
            decode_response(response, "BMZ IR device key registration").await?;
        value
            .get("id")
            .and_then(|id| id.as_str())
            .map(str::to_string)
            .context("device key registration response missing id")
    }

    pub async fn get_rivals(&self) -> Result<IrRivalsResponse> {
        let url = self.base_url.join("/api/v1/rivals")?;
        let response = self
            .http
            .get(url)
            .bearer_auth(self.require_token()?)
            .send()
            .await
            .context("failed to send BMZ IR rivals request")?;
        decode_response(response, "BMZ IR rivals fetch").await
    }

    pub(crate) async fn fetch_rival_best_scores(
        &self,
        rival_id: &str,
        rule_mode: RuleMode,
    ) -> Result<Vec<BmzRivalBestScore>> {
        let mut base = self.base_url.join("/api/v1/rivals/")?;
        base.path_segments_mut()
            .map_err(|_| anyhow::anyhow!("invalid BMZ IR base URL"))?
            .pop_if_empty()
            .extend([rival_id, "scores"]);
        base.query_pairs_mut().append_pair("rule_mode", rule_mode.as_str());
        let mut cursor = None::<String>;
        let mut scores = Vec::new();
        loop {
            let mut url = base.clone();
            if let Some(cursor) = &cursor {
                url.query_pairs_mut().append_pair("cursor", cursor);
            }
            let response = self
                .http
                .get(url)
                .bearer_auth(self.require_token()?)
                .send()
                .await
                .context("failed to send BMZ IR rival scores request")?;
            let page: BmzRivalBestScoresPage =
                decode_response(response, "BMZ IR rival scores fetch").await?;
            let Some(next) = page.next_cursor else {
                scores.extend(page.scores);
                return Ok(scores);
            };
            if page.scores.is_empty()
                || next.is_empty()
                || cursor.as_ref().is_some_and(|previous| next <= *previous)
            {
                bail!("BMZ IR rival scores cursor did not advance");
            }
            scores.extend(page.scores);
            cursor = Some(next);
        }
    }

    pub async fn set_rival(&self, target_player_id: &str, add: bool) -> Result<()> {
        let url = self.base_url.join("/api/v1/rivals")?;
        let action = if add { "add" } else { "remove" };
        let response = self
            .http
            .post(url)
            .bearer_auth(self.require_token()?)
            .json(&serde_json::json!({ "target_player_id": target_player_id, "action": action }))
            .send()
            .await
            .context("failed to send BMZ IR rival update")?;
        let _: serde_json::Value = decode_response(response, "BMZ IR rival update").await?;
        Ok(())
    }

    /// コーススコアを送信する (`POST /api/v1/course-scores`)。
    pub async fn submit_course_score(
        &self,
        payload: &serde_json::Value,
    ) -> Result<serde_json::Value> {
        let url = self.base_url.join("/api/v1/course-scores")?;
        let response = self
            .http
            .post(url)
            .bearer_auth(self.require_token()?)
            .json(payload)
            .send()
            .await
            .context("failed to send BMZ IR course score submission")?;
        decode_response(response, "BMZ IR course score submission").await
    }

    pub async fn submit_score(
        &self,
        request: &IrScoreSubmission,
        options: &IrSubmitOptions,
    ) -> Result<IrSubmitResponse> {
        let url = self.score_submit_url(options)?;
        let response = self
            .http
            .post(url)
            .bearer_auth(self.require_token()?)
            .json(request)
            .send()
            .await
            .context("failed to send BMZ IR score submission")?;
        decode_response(response, "BMZ IR score submission").await
    }

    /// 複数スコアを1要求で送る (`POST /api/v1/scores/batch`)。
    ///
    /// `body` は呼び出し側が大きさを確かめた `{"scores":[...]}`。要素の解釈と照合は呼び出し側で行う。
    /// 対応していないサーバー（404 / 405）と本文が大きすぎる場合は、エラーではなく結果で返す。
    pub(crate) async fn submit_score_batch(&self, body: Vec<u8>) -> Result<IrBatchHttpResult> {
        const LABEL: &str = "BMZ IR score batch submission";
        let url = self.base_url.join("/api/v1/scores/batch")?;
        let response = self
            .http
            .post(url)
            .bearer_auth(self.require_token()?)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .timeout(IR_BATCH_REQUEST_TIMEOUT)
            .body(body)
            .send()
            .await
            .context("failed to send BMZ IR score batch submission")?;
        let status = response.status();
        if status == reqwest::StatusCode::NOT_FOUND
            || status == reqwest::StatusCode::METHOD_NOT_ALLOWED
        {
            return Ok(IrBatchHttpResult::Unsupported);
        }
        let retry_after = retry_after_header(&response);
        let text =
            response.text().await.with_context(|| format!("failed to read {LABEL} response"))?;
        if status == reqwest::StatusCode::PAYLOAD_TOO_LARGE
            || (status == reqwest::StatusCode::BAD_REQUEST
                && serde_json::from_str::<serde_json::Value>(&text).is_ok_and(|body| {
                    body.pointer("/data/code").and_then(serde_json::Value::as_str)
                        == Some("BATCH_TOO_LARGE")
                }))
        {
            return Ok(IrBatchHttpResult::TooLarge);
        }
        if !status.is_success() {
            return Err(http_response_error(LABEL, status, &text, retry_after.as_deref()));
        }
        Ok(IrBatchHttpResult::Results(text))
    }

    /// 古い local_backfill score を削除し、サーバー側の best score 集計も再構築する。
    pub async fn delete_local_backfill_scores(
        &self,
        score_ids: &[String],
    ) -> Result<IrLocalBackfillDeleteResponse> {
        let url = self.base_url.join("/api/v1/scores/delete-backfills")?;
        let response = self
            .http
            .post(url)
            .bearer_auth(self.require_token()?)
            .json(&serde_json::json!({ "score_ids": score_ids }))
            .send()
            .await
            .context("failed to delete BMZ IR local backfill scores")?;
        decode_response(response, "BMZ IR local backfill cleanup").await
    }

    fn require_token(&self) -> Result<&str> {
        self.access_token.as_deref().context("BMZ IR access token is not set; login first")
    }

    fn score_submit_url(&self, options: &IrSubmitOptions) -> Result<Url> {
        let mut url = self.base_url.join("/api/v1/scores")?;
        if !options.ranking_scopes.is_empty() {
            let scopes =
                options.ranking_scopes.iter().map(scope_query_value).collect::<Vec<_>>().join(",");
            url.query_pairs_mut()
                .append_pair("include", "rankings")
                .append_pair("ranking_scopes", &scopes)
                .append_pair("ranking_limit", &options.ranking_limit.to_string());
        }
        Ok(url)
    }

    fn chart_ranking_url(&self, chart_sha256_hex: &str, request: &IrRankingRequest) -> Result<Url> {
        let mut url = self.base_url.join(&format!("/api/v1/charts/{chart_sha256_hex}/ranking"))?;
        url.query_pairs_mut()
            .append_pair("scope", scope_query_value(&request.scope))
            .append_pair("ln_policy", &request.ln_policy)
            .append_pair("rule_mode", request.rule_mode.as_str())
            .append_pair("limit", &request.limit.to_string())
            .append_pair("offset", &request.offset.to_string());
        if let Some(double_option) = request.double_option.ir_query_value() {
            url.query_pairs_mut().append_pair("double_option", double_option);
        }
        Ok(url)
    }

    fn course_ranking_url(
        &self,
        course_hash: &str,
        request: &IrCourseRankingRequest,
    ) -> Result<Url> {
        let mut url = self.base_url.join(&format!("/api/v1/courses/{course_hash}/ranking"))?;
        url.query_pairs_mut()
            .append_pair("gauge", &request.gauge)
            .append_pair("double_option", request.double_option.ir_value())
            .append_pair("ln_policy", &request.ln_policy)
            .append_pair("rule_mode", request.rule_mode.as_str())
            .append_pair("limit", &request.limit.to_string());
        Ok(url)
    }
}

fn parse_base_url(base_url: &str) -> Result<Url> {
    Url::parse(base_url).context("invalid BMZ IR base URL")
}

async fn decode_response<T: serde::de::DeserializeOwned>(
    response: reqwest::Response,
    label: &str,
) -> Result<T> {
    let status = response.status();
    if !status.is_success() {
        let retry_after = retry_after_header(&response);
        let body = response.text().await.unwrap_or_default();
        return Err(http_response_error(label, status, &body, retry_after.as_deref()));
    }
    response.json().await.with_context(|| format!("failed to decode {label} response"))
}

#[cfg(test)]
#[tokio::test]
async fn collision_response_is_an_error_even_with_a_success_body() {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
        let mut request = [0; 4096];
        assert!(stream.read(&mut request).unwrap() > 0);
        let body =
            r#"{"accepted":true,"score_id":"old","statusMessage":"idempotency key collision"}"#;
        write!(
            stream,
            "HTTP/1.1 409 Conflict\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
    });
    let response = reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .get(format!("http://{address}"))
        .send()
        .await
        .unwrap();
    let error = decode_response::<serde_json::Value>(response, "BMZ IR score").await.unwrap_err();
    assert!(error.to_string().contains("409"));
    assert!(error.to_string().contains("idempotency key collision"));
    server.join().unwrap();
}

fn scope_query_value(scope: &IrRankingScope) -> &'static str {
    match scope {
        IrRankingScope::Global => "global",
        IrRankingScope::SelfAndRivals => "self_and_rivals",
        IrRankingScope::Rivals => "rivals",
        IrRankingScope::SelfOnly => "self",
        IrRankingScope::AroundSelf => "around_self",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::{TcpListener, TcpStream};

    #[test]
    fn stored_flate2_and_node_replays_survive_upload_and_battle_decode() {
        use sha2::{Digest, Sha256};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("legacy.toml");
        // flate2 level 6 and node:zlib level 1. Never recreate these for retries.
        for line in include_str!("../../tests/fixtures/replay-gzip.hex").lines() {
            let bytes = crate::storage::common::hex_to_hash::<85>(line).unwrap();
            std::fs::write(&path, bytes).unwrap();
            let mut target = IrReplayDownloadTarget {
                download_url: String::new(),
                hash: Some(crate::storage::common::hash_to_hex(&Sha256::digest(bytes))),
                size_bytes: Some(bytes.len() as u64),
                format: Some("bmz-replay-gzip-v1".into()),
                status: Some("verified".into()),
            };
            for _ in 0..2 {
                let uploaded = read_replay_for_upload(&path).unwrap();
                assert_eq!(uploaded, bytes);
                let file = decode_download(&uploaded, &target).unwrap();
                assert_eq!(file.chart_sha256_bytes().unwrap(), [1; 32]);
                assert_eq!(file.version, 5);
                let cache = dir.path().join("ir/score.bmzreplay");
                crate::storage::replay::cache_download(&cache, &uploaded).unwrap();
                assert_eq!(std::fs::read(cache).unwrap(), bytes);
            }
            target.size_bytes = None;
            assert!(decode_download(&bytes, &target).is_err());
            target.size_bytes = Some(bytes.len() as u64);
            target.format = Some("bmz-replay-v1".into());
            assert!(decode_download(&bytes, &target).is_err());
            target.format = Some("bmz-replay-gzip-v1".into());
            target.hash = Some("00".repeat(32));
            assert!(decode_download(&bytes, &target).is_err());
        }
    }

    async fn replay_request(listener: &TcpListener, path: &str) -> TcpStream {
        let (stream, _) = listener.accept().await.unwrap();
        let mut stream = BufReader::new(stream);
        let mut line = String::new();
        stream.read_line(&mut line).await.unwrap();
        assert_eq!(line, format!("GET {path} HTTP/1.1\r\n"));
        loop {
            line.clear();
            assert_ne!(stream.read_line(&mut line).await.unwrap(), 0);
            if line == "\r\n" {
                return stream.into_inner();
            }
        }
    }

    async fn reply_with_replay_url(listener: &TcpListener, url: &str) {
        let mut stream = replay_request(listener, "/api/v1/scores/test/replay").await;
        let body = serde_json::json!({"download_url": url}).to_string();
        let reply = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(reply.as_bytes()).await.unwrap();
    }

    #[tokio::test]
    async fn rival_scores_fetches_every_cursor_page() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let first = "/api/v1/rivals/rival/scores?rule_mode=Beatoraja";
            for (path, ln_policy, next_cursor) in [
                (first.to_string(), "ForceCn", Some("page-2")),
                (format!("{first}&cursor=page-2"), "ForceLn", None),
            ] {
                let mut stream = replay_request(&listener, &path).await;
                let body = serde_json::json!({"scores":[{
                    "chart_sha256": "aa".repeat(32), "ln_policy": ln_policy,
                    "double_option": "off", "ex_score": 1800, "clear_type": "Hard",
                    "max_combo": 900, "min_bp": 3, "play_seed": 42
                }], "next_cursor":next_cursor})
                .to_string();
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(reply.as_bytes()).await.unwrap();
            }
        });
        let client = BmzOfficialIrClient::new(&base, "token").unwrap();
        let scores = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            client.fetch_rival_best_scores("rival", RuleMode::Beatoraja),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(scores.len(), 2);
        assert_eq!(scores[0].ln_policy, "ForceCn");
        assert_eq!(scores[1].ln_policy, "ForceLn");
        assert_eq!(scores[1].play_seed, Some(42));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn replay_size_limit_guards_direct_put_before_contacting_the_endpoint() {
        use tokio::io::AsyncReadExt;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/upload", listener.local_addr().unwrap());
        let client = BmzOfficialIrClient::new(&url, "test").unwrap();
        let too_large = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            client.upload_replay(&url, vec![0; MAX_REPLAY_BYTES + 1]),
        )
        .await
        .unwrap()
        .unwrap_err();
        assert!(too_large.to_string().contains("4 MiB"));
        let receive = async {
            let (stream, _) = listener.accept().await.unwrap();
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            assert_eq!(line, "PUT /upload HTTP/1.1\r\n");
            loop {
                line.clear();
                assert!(reader.read_line(&mut line).await.unwrap() > 0);
                if line == "\r\n" {
                    break;
                }
            }
            let mut bytes = vec![0; MAX_REPLAY_BYTES];
            reader.read_exact(&mut bytes).await.unwrap();
            assert!(bytes.iter().all(|&byte| byte == 42));
            reader
                .get_mut()
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .await
                .unwrap();
        };
        let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            tokio::join!(client.upload_replay(&url, vec![42; MAX_REPLAY_BYTES]), receive)
        })
        .await
        .unwrap();
        result.unwrap();
    }

    #[tokio::test]
    async fn replay_download_rejects_a_different_origin_before_connecting() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let destination = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client =
            BmzOfficialIrClient::anonymous(&format!("http://{}", listener.local_addr().unwrap()))
                .unwrap();
        let url = format!("http://{}/raw", destination.local_addr().unwrap());
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            let (result, ()) = tokio::join!(
                client.download_replay("test"),
                reply_with_replay_url(&listener, &url),
            );
            assert!(result.unwrap_err().to_string().contains("changed the origin"));
            assert!(
                tokio::time::timeout(std::time::Duration::from_millis(50), destination.accept())
                    .await
                    .is_err()
            );
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn replay_download_enforces_limit_with_or_without_content_length() {
        for (chunked, size) in
            [(false, MAX_REPLAY_BYTES + 1), (true, MAX_REPLAY_BYTES + 1), (true, MAX_REPLAY_BYTES)]
        {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base_url = format!("http://{}", listener.local_addr().unwrap());
            let client = BmzOfficialIrClient::anonymous(&base_url).unwrap();
            let serve = async {
                reply_with_replay_url(&listener, &format!("{base_url}/raw")).await;
                let mut stream = replay_request(&listener, "/raw").await;
                if chunked {
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{size:x}\r\n"
                    );
                    stream.write_all(header.as_bytes()).await.unwrap();
                    stream.write_all(&vec![b'x'; size]).await.unwrap();
                    // An oversized response can be dropped before the closing delimiter.
                    let _ = stream.write_all(b"\r\n0\r\n\r\n").await;
                } else {
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n"
                    );
                    stream.write_all(header.as_bytes()).await.unwrap();
                }
            };
            let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(10), async {
                tokio::join!(client.download_replay("test"), serve)
            })
            .await
            .unwrap();
            if size > MAX_REPLAY_BYTES {
                assert!(result.unwrap_err().to_string().contains("download size limit"));
            } else {
                assert_eq!(result.unwrap().0.len(), size);
            }
        }
    }

    #[test]
    fn submit_url_includes_optional_ranking_scopes() {
        let client = BmzOfficialIrClient::new("https://ir.example.test", "token").unwrap();
        let url = client
            .score_submit_url(&IrSubmitOptions {
                ranking_scopes: vec![IrRankingScope::Global, IrRankingScope::SelfAndRivals],
                ranking_limit: 50,
            })
            .unwrap();

        assert_eq!(
            url.as_str(),
            "https://ir.example.test/api/v1/scores?include=rankings&ranking_scopes=global%2Cself_and_rivals&ranking_limit=50"
        );
    }

    #[tokio::test]
    async fn course_ranking_filters_the_requested_rule_and_leaves_lr2_local() {
        use crate::bootstrap::profile_tests::ProfileTestDir;
        use crate::ir::ranking::{CourseRankingTarget, LocalOnlyRule, fetch_course_ranking};

        let data = ProfileTestDir::new();
        let boot = data.boot();
        let root = &boot.profile_paths.root_dir;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let mut target = CourseRankingTarget {
            library_course_id: None,
            local_course_score_id: None,
            course_hash: "ab".repeat(32),
            rian_course_hash_v1: String::new(),
            bms_ir_course_key: None,
            gauge: "Class".into(),
            ln_policy: "ForceCn".into(),
            double_option: DoubleOptionScoreBucket::Battle,
            rule_mode: RuleMode::Lr2,
        };
        let error = fetch_course_ranking(root, "bmz-test", &base, None, &target).await.unwrap_err();
        assert!(error.is::<LocalOnlyRule>());
        for rule in RuleMode::ALL.into_iter().filter(|&rule| rule != RuleMode::Lr2) {
            target.rule_mode = rule;
            let serve = async {
                let path = format!(
                    "/api/v1/courses/{}/ranking?gauge=Class&double_option=battle&ln_policy=ForceCn&rule_mode={}&limit=20",
                    target.course_hash,
                    rule.as_str()
                );
                let mut stream = replay_request(&listener, &path).await;
                let body = serde_json::json!({"course": {"course_hash": target.course_hash}, "ranking": {"scope": "global"}}).to_string();
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(reply.as_bytes()).await.unwrap();
            };
            let fetch = fetch_course_ranking(root, "bmz-test", &base, None, &target);
            let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(10), async {
                tokio::join!(fetch, serve)
            })
            .await
            .unwrap();
            assert_eq!(result.unwrap().course.course_hash, target.course_hash);
        }
    }

    #[test]
    fn course_ranking_url_includes_rule_filters() {
        let client = BmzOfficialIrClient::anonymous("https://ir.example.test").unwrap();
        let url = client
            .course_ranking_url(
                &"ab".repeat(32),
                &IrCourseRankingRequest {
                    double_option: DoubleOptionScoreBucket::Battle,
                    gauge: "Class".to_string(),
                    ln_policy: "AutoLn".to_string(),
                    rule_mode: RuleMode::Dx,
                    limit: 20,
                },
            )
            .unwrap();

        assert_eq!(
            url.as_str(),
            format!(
                "https://ir.example.test/api/v1/courses/{}/ranking?gauge=Class&double_option=battle&ln_policy=AutoLn&rule_mode=Dx&limit=20",
                "ab".repeat(32)
            )
        );
    }

    #[test]
    fn anonymous_client_rejects_authenticated_calls() {
        let client = BmzOfficialIrClient::anonymous("https://ir.example.test").unwrap();
        assert!(client.require_token().is_err());
    }

    #[test]
    fn error_summary_extracts_server_status_message() {
        let summary = response_error_summary(
            reqwest::StatusCode::TOO_MANY_REQUESTS,
            r#"{"statusCode":429,"statusMessage":"Too many requests","stack":[]}"#,
            None,
        );
        assert_eq!(summary, "429 Too Many Requests Too many requests");
    }

    #[test]
    fn error_summary_includes_retry_after_when_present() {
        let summary = response_error_summary(
            reqwest::StatusCode::TOO_MANY_REQUESTS,
            r#"{"statusCode":429,"statusMessage":"Too many requests","stack":[]}"#,
            Some("42"),
        );
        assert_eq!(summary, "429 Too Many Requests Too many requests (retry after 42s)");
    }

    #[test]
    fn http_error_exposes_retry_after_seconds_to_sync() {
        let error = http_response_error(
            "BMZ IR score submission",
            reqwest::StatusCode::TOO_MANY_REQUESTS,
            r#"{"statusMessage":"Too many requests"}"#,
            Some("123"),
        );

        assert_eq!(retry_after_seconds_from_error(&error), Some(123));
        assert!(error.to_string().contains("retry after 123s"));
    }

    #[test]
    fn error_summary_reads_nitro_error_body() {
        // Nitro の標準エラー本文。`error` は文字列ではなく boolean になる。
        let body = r#"{
  "error": true,
  "url": "https://ir.example.test/api/v1/scores",
  "statusCode": 422,
  "statusMessage": "BMZ Player v0.5.4 or later is required for score submission",
  "message": "BMZ Player v0.5.4 or later is required for score submission",
  "data": { "code": "CLIENT_VERSION_UNSUPPORTED", "minimum_version": "0.5.4" }
}"#;
        let summary = response_error_summary(reqwest::StatusCode::UNPROCESSABLE_ENTITY, body, None);
        assert_eq!(
            summary,
            "422 Unprocessable Entity BMZ Player v0.5.4 or later is required for score submission"
        );
    }

    #[test]
    fn error_summary_skips_blank_and_non_string_fields() {
        let summary = response_error_summary(
            reqwest::StatusCode::BAD_REQUEST,
            r#"{"statusMessage":"  ","message":42,"error":"payload must be an object"}"#,
            None,
        );
        assert_eq!(summary, "400 Bad Request payload must be an object");
    }

    #[test]
    fn error_summary_falls_back_to_message_field() {
        let summary = response_error_summary(
            reqwest::StatusCode::BAD_REQUEST,
            r#"{"message":"rule.ln_policy is invalid"}"#,
            None,
        );
        assert_eq!(summary, "400 Bad Request rule.ln_policy is invalid");
    }

    #[test]
    fn error_summary_omits_non_json_body() {
        let summary = response_error_summary(
            reqwest::StatusCode::INTERNAL_SERVER_ERROR,
            "secret token leaked in html error page",
            None,
        );
        assert_eq!(summary, "500 Internal Server Error (response body omitted, 38 bytes)");
        assert!(!summary.contains("secret"));
    }

    #[test]
    fn error_summary_truncates_long_messages() {
        let long = "a".repeat(500);
        let summary = response_error_summary(
            reqwest::StatusCode::BAD_REQUEST,
            &format!(r#"{{"statusMessage":"{long}"}}"#),
            None,
        );
        assert_eq!(summary.len(), "400 Bad Request ".len() + 200);
    }
}
