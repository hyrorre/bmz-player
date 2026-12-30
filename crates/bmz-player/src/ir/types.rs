use std::collections::BTreeMap;

pub use bmz_chart::model::ChartNoteCounts as IrChartNotes;
use serde::{Deserialize, Serialize};

use crate::ln_policy::LnScorePolicy;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IrRankingScope {
    Global,
    SelfAndRivals,
    Rivals,
    SelfOnly,
    AroundSelf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IrEffectiveLnMode {
    Ln,
    Cn,
    Hcn,
    Hln,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IrScoreSubmission {
    pub client: IrClientInfo,
    pub chart: IrChartPayload,
    pub rule: IrRulePayload,
    pub result: IrResultPayload,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub play_options: BTreeMap<String, serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replay: Option<IrReplayPayload>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub evidence: BTreeMap<String, serde_json::Value>,
    pub idempotency_key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IrClientInfo {
    pub name: String,
    pub version: String,
    pub platform: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IrChartPayload {
    #[serde(default)]
    pub kaleid: bmz_chart::kaleid::KaleidProvenance,
    /// Original chart file syntax. Empty only on queue jobs created before this field existed.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source_format: String,
    pub sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub md5: Option<String>,
    /// Library scan duration. Absent on jobs created before duration-aware IR payloads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length_ms: Option<u64>,
    pub ln_profile: IrChartLnProfile,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub subtitle: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub genre: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub artist: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subartists: Vec<String>,
    pub mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<i32>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub difficulty: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub judge: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bpm: Option<IrChartBpm>,
    pub notes: IrChartNotes,
    pub features: IrChartFeatures,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub urls: Option<IrChartUrls>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct IrChartUrls {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub append: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct IrChartBpm {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default)]
pub struct IrChartLnProfile {
    pub has_undefined_ln: bool,
    pub has_defined_ln: bool,
    pub has_defined_cn: bool,
    pub has_defined_hcn: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub has_defined_hln: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default)]
pub struct IrChartFeatures {
    #[serde(default)]
    pub hln: bool,
    #[serde(default)]
    pub conditional: bool,
    #[serde(default)]
    pub free_zone: bool,
    #[serde(default)]
    pub potion: bool,
    #[serde(default)]
    pub dummy: bool,
    pub random: bool,
    pub stop: bool,
    pub ln: bool,
    pub cn: bool,
    pub hcn: bool,
    pub mine: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IrRulePayload {
    pub play_mode: String,
    pub key_mode: String,
    pub gauge: String,
    pub ln_policy: LnScorePolicy,
    pub effective_ln_mode: IrEffectiveLnMode,
    pub judge_algorithm: String,
    pub scoring: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub rule_mode: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IrResultPayload {
    pub clear: String,
    pub played_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    pub judges: IrJudgePayload,
    pub ex_score: u32,
    pub max_combo: u32,
    pub notes: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pass_notes: Option<u32>,
    pub min_bp: u32,
    pub min_cb: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ghost: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct IrJudgePayload {
    pub fast: IrJudgeSidePayload,
    pub slow: IrJudgeSidePayload,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct IrJudgeSidePayload {
    pub pgreat: u32,
    pub great: u32,
    pub good: u32,
    pub bad: u32,
    pub poor: u32,
    pub empty_poor: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IrReplayPayload {
    pub hash: String,
    pub format: String,
    pub upload_intent: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IrSubmitOptions {
    #[serde(default)]
    pub ranking_scopes: Vec<IrRankingScope>,
    #[serde(default = "default_ranking_limit")]
    pub ranking_limit: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IrSubmitResponse {
    pub accepted: bool,
    pub score_id: Option<String>,
    pub best_updated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_best: Option<IrPreviousBest>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub rankings: BTreeMap<IrRankingScope, IrScopedRankingResponse>,
}

/// `POST /api/v1/scores/batch` の1スコア分の結果。
///
/// `created` / `existing` は保存済み（`existing` は同じ idempotency key の再送）。
/// `rejected` は恒久的な拒否、`failed` は保存されなかった一時的な失敗で、
/// どちらも `error` に単曲 API と同じ HTTP status と理由が入る。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IrBatchScoreResult {
    pub index: i64,
    #[serde(default)]
    pub idempotency_key: Option<String>,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accepted: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub best_updated: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_fields: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_received_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<IrBatchScoreError>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IrBatchScoreError {
    pub status: u16,
    #[serde(default)]
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minimum_version: Option<String>,
}

/// `/api/v1/scores/delete-backfills` のレスポンス。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IrLocalBackfillDeleteResponse {
    #[serde(default)]
    pub deleted_score_ids: Vec<String>,
    #[serde(default)]
    pub missing_score_ids: Vec<String>,
    /// ローカル重複に対応するが `local_backfill` と明示されていない既存 IR score。
    /// 通常プレイを誤削除しないため、サーバーは保持したまま返す。
    #[serde(default)]
    pub retained_score_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IrScopedRankingResponse {
    pub succeeded: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_rank: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<IrRankingResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IrPreviousBest {
    pub clear_type: String,
    pub ex_score: u32,
    pub max_combo: u32,
    pub min_bp: u32,
    pub min_cb: u32,
}

pub fn default_ranking_limit() -> u32 {
    100
}

/// `GET /api/v1/me/scores` のレスポンス。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IrOwnScoreHistoryResult {
    #[serde(default)]
    pub scores: Vec<IrOwnScoreHistoryEntry>,
    pub pagination: IrPagination,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IrPagination {
    pub limit: u32,
    pub offset: u32,
    pub total: u32,
    pub has_more: bool,
    #[serde(default)]
    pub next_cursor: Option<IrOwnScoreHistoryCursor>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IrOwnScoreHistoryCursor {
    pub server_received_at_ms: i64,
    pub score_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IrOwnScoreHistoryEntry {
    pub score_id: String,
    #[serde(default)]
    pub auto_scratch_scoring: Option<String>,
    /// 投稿時のidempotency key。BMS-IRなど返さないproviderでは `None`。
    #[serde(default)]
    pub idempotency_key: Option<String>,
    pub chart_sha256: String,
    pub clear: String,
    pub ex_score: u32,
    pub max_combo: u32,
    pub min_bp: u32,
    pub min_cb: u32,
    pub bp: u32,
    pub cb: u32,
    pub gauge: String,
    pub ln_policy: String,
    pub double_option: String,
    #[serde(default)]
    pub applied_double_option: String,
    #[serde(default)]
    pub source_kind: String,
    pub rule_mode: String,
    pub judges: IrJudgePayload,
    pub notes: u32,
    pub pass_notes: u32,
    #[serde(default)]
    pub duration_ms: Option<u64>,
    #[serde(default)]
    pub device_type: String,
    #[serde(default)]
    pub arrange_1p: Option<String>,
    #[serde(default)]
    pub arrange_2p: Option<String>,
    #[serde(default, deserialize_with = "deserialize_optional_i64")]
    pub random_seed: Option<i64>,
    #[serde(default)]
    pub seed_scheme: String,
    #[serde(default)]
    pub assist_mask: Option<u32>,
    #[serde(default)]
    pub played_at: Option<i64>,
    pub server_received_at: i64,
    pub verification: String,
    #[serde(default)]
    pub replay_hash: Option<String>,
}

fn deserialize_optional_i64<'de, D>(deserializer: D) -> Result<Option<i64>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum IntegerValue {
        Number(i64),
        String(String),
    }

    match Option::<IntegerValue>::deserialize(deserializer)? {
        None => Ok(None),
        Some(IntegerValue::Number(value)) => Ok(Some(value)),
        Some(IntegerValue::String(value)) => {
            value.parse::<i64>().map(Some).map_err(serde::de::Error::custom)
        }
    }
}

/// `/api/v1/auth/login` / `/api/v1/auth/refresh` のレスポンス。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IrAuthTokens {
    pub provider_key: String,
    pub access_token: String,
    pub refresh_token: String,
    #[serde(default)]
    pub expires_at: Option<i64>,
    pub player: IrPlayerInfo,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IrPlayerInfo {
    pub id: String,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub display_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IrMeResponse {
    pub player: IrPlayerInfo,
}

/// `/api/v1/scores/{id}/replay/upload-url` のレスポンス。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IrReplayUploadTarget {
    pub upload_url: String,
    #[serde(default)]
    pub token: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub required_hash: Option<String>,
}

/// `GET /api/v1/scores/{id}/replay` (ダウンロード URL 発行) のレスポンス。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IrReplayDownloadTarget {
    pub download_url: String,
    #[serde(default)]
    pub hash: Option<String>,
    #[serde(default)]
    pub format: Option<String>,
    #[serde(default)]
    pub size_bytes: Option<u64>,
    #[serde(default)]
    pub status: Option<String>,
}

/// `/api/v1/scores/{id}/replay/verify` のレスポンス。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IrReplayVerifyResult {
    pub status: String,
    #[serde(default)]
    pub size_bytes: Option<u64>,
    #[serde(default)]
    pub hash: Option<String>,
}

/// `/api/v1/rivals` のレスポンス。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IrRivalsResponse {
    #[serde(default)]
    pub rivals: Vec<IrRivalEntry>,
}

/// `/api/v1/device-keys` のレスポンス。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IrDeviceKeysResponse {
    #[serde(default)]
    pub device_keys: Vec<IrDeviceKeyEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IrDeviceKeyEntry {
    pub id: String,
    pub public_key: String,
    pub algorithm: String,
    #[serde(default)]
    pub revoked_at: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IrRivalEntry {
    pub player_id: String,
    #[serde(default)]
    pub relation_type: String,
    #[serde(default)]
    pub profile: Option<IrRivalProfile>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IrRivalProfile {
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub bio: Option<String>,
}

/// `/api/v1/charts/{sha256}/ranking` のレスポンス。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IrRankingResult {
    pub chart: IrRankingChartRef,
    pub ranking: IrRankingBody,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub all_rules: Option<IrRankingView>,
}

fn empty_if_null<'de, T, D>(deserializer: D) -> Result<T, D::Error>
where
    T: Deserialize<'de> + Default,
    D: serde::Deserializer<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

/// BMS-IR returns just `applied: false` when the chart must stay within a rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IrRankingView {
    pub applied: bool,
    pub client_view: Option<String>,
    #[serde(default, deserialize_with = "empty_if_null")]
    pub clients: Vec<String>,
    pub ir_rank_view: Option<String>,
}

/// Origin of a BMS-IR record. Only chart rankings advertise battle support.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IrRankingRecord {
    pub client_kind: String,
    pub rule_mode: String,
    pub ghost_available: Option<bool>,
    pub seed_replayable: Option<bool>,
}

fn ranking_client_name(kind: &str) -> &str {
    match kind {
        "lr2" => "LR2",
        "openlr2" => "OpenLR2",
        "lr2oraja" => "LR2oraja",
        "lr2oraja-ed" => "LR2oraja ED",
        "bmz-oraja" => "BMZ (beatoraja)",
        "bmz-lr2" => "BMZ (LR2oraja)",
        "bmz-lr2rule" => "BMZ (LR2)",
        other => other,
    }
}

impl IrRankingView {
    pub fn client_names(&self) -> String {
        self.clients.iter().map(|kind| ranking_client_name(kind)).collect::<Vec<_>>().join(", ")
    }
}

impl IrRankingRecord {
    pub fn origin_label(&self) -> String {
        let client = match self.client_kind.as_str() {
            "bmz-oraja" | "bmz-lr2" | "bmz-lr2rule" => "BMZ",
            other => ranking_client_name(other),
        };
        let rule = bmz_gameplay::rule::RuleMode::from_str_opt(&self.rule_mode)
            .map_or(self.rule_mode.as_str(), |mode| mode.display_name());
        format!("{client} / {rule}")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IrRankingChartRef {
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IrCourseRankingResult {
    pub course: IrCourseRankingCourseRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub all_rules: Option<IrRankingView>,
    #[serde(default)]
    pub rule: Option<IrCourseRankingRuleRef>,
    pub ranking: IrCourseRankingBody,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IrCourseRankingCourseRef {
    pub course_hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IrCourseRankingRuleRef {
    #[serde(default)]
    pub gauge: Option<String>,
    #[serde(default)]
    pub ln_policy: Option<String>,
    #[serde(default)]
    pub scoring: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IrCourseRankingBody {
    pub scope: IrRankingScope,
    #[serde(default)]
    pub entries: Vec<IrCourseRankingEntry>,
    /// The signed-in player's rank, also when outside `entries`.
    #[serde(rename = "self", default)]
    pub self_summary: Option<IrRankingSelfRef>,
    #[serde(default)]
    pub pagination: Option<IrRankingPagination>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IrCourseRankingEntry {
    pub rank: u32,
    #[serde(default, deserialize_with = "empty_if_null", skip_serializing_if = "String::is_empty")]
    pub name_prefix: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record: Option<IrRankingRecord>,
    pub player: IrRankingPlayer,
    pub score: IrCourseRankingScore,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IrCourseRankingScore {
    pub course_score_id: String,
    pub clear: String,
    #[serde(default)]
    pub course_clear: bool,
    pub ex_score: u32,
    pub max_combo: u32,
    pub bp: u32,
    #[serde(default)]
    pub device_type: Option<String>,
    #[serde(default)]
    pub played_at: Option<String>,
    #[serde(default)]
    pub verification: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IrRankingBody {
    pub scope: IrRankingScope,
    #[serde(default)]
    pub entries: Vec<IrRankingEntry>,
    /// 全プレイヤー中のクリア率 (%)。
    #[serde(default)]
    pub clear_rate: Option<u32>,
    #[serde(rename = "self", default)]
    pub self_summary: Option<IrRankingSelfRef>,
    #[serde(default)]
    pub pagination: Option<IrRankingPagination>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct IrRankingPagination {
    #[serde(default)]
    pub limit: u32,
    #[serde(default)]
    pub offset: u32,
    /// scope 内の総エントリ数。
    #[serde(default)]
    pub total: Option<u32>,
    #[serde(default)]
    pub has_more: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IrRankingSelfRef {
    pub rank: u32,
    #[serde(default)]
    pub score_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IrRankingEntry {
    pub rank: u32,
    #[serde(default, deserialize_with = "empty_if_null", skip_serializing_if = "String::is_empty")]
    pub name_prefix: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record: Option<IrRankingRecord>,
    #[serde(default)]
    pub scope_rank: Option<u32>,
    pub player: IrRankingPlayer,
    pub score: IrRankingScore,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IrRankingPlayer {
    pub id: String,
    pub display_name: String,
}

impl IrRankingPlayer {
    pub fn ranking_name(&self, prefix: &str) -> String {
        format!("{prefix}{}", self.display_name)
    }
}

// A malformed optional arrangement must not hide a ranking or its usable ghost.
fn ranking_seed<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<i64>, D::Error> {
    Ok(match serde_json::Value::deserialize(deserializer)? {
        serde_json::Value::String(value) => value.parse().ok(),
        serde_json::Value::Number(value) => value.as_i64(),
        _ => None,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IrRankingScore {
    /// 公開リプレイ取得に使う、IR上のスコアID。
    /// リプレイAPIを持たない互換IRでは返らない。
    #[serde(default)]
    pub score_id: Option<String>,
    pub clear: String,
    pub ex_score: u32,
    pub max_combo: u32,
    pub min_bp: u32,
    pub min_cb: u32,
    #[serde(default)]
    pub gauge: Option<String>,
    #[serde(default)]
    pub arrange_1p: Option<String>,
    #[serde(default)]
    pub arrange_2p: Option<String>,
    /// Provider arrangement seed. rianIR uses the beatoraja-compatible packed
    /// 24-bit-per-side representation. BMS-IR states the format in `seed_scheme`.
    #[serde(default, deserialize_with = "ranking_seed")]
    pub random_seed: Option<i64>,
    /// Seed format of `random_seed` ("beatoraja" / "lr2").
    /// Some providers do not send it.
    #[serde(default)]
    pub seed_scheme: Option<String>,
    #[serde(default)]
    pub double_option: Option<String>,
    #[serde(default)]
    pub verification: Option<String>,
    #[serde(default)]
    pub judges: Option<IrJudgePayload>,
    #[serde(default)]
    pub device_type: Option<String>,
    #[serde(default)]
    pub played_at: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bmz_lr2rule_and_bmz_lr2_have_different_names() {
        assert_eq!(ranking_client_name("bmz-lr2rule"), "BMZ (LR2)");
        assert_eq!(ranking_client_name("bmz-lr2"), "BMZ (LR2oraja)");
    }

    #[test]
    fn invalid_ranking_seeds_do_not_hide_the_ghost() {
        for (raw, expected) in [
            (serde_json::json!("0"), Some(0)),
            (serde_json::json!(12), Some(12)),
            (serde_json::json!("invalid"), None),
            (serde_json::json!(""), None),
            (serde_json::json!(u64::MAX), None),
        ] {
            let row: IrRankingEntry = serde_json::from_value(serde_json::json!({
                "rank":1, "player":{"id":"1","display_name":"Alice"},
                "record":{"client_kind":"bmz", "rule_mode":"Beatoraja", "ghost_available":true},
                "score":{"score_id":"1","clear":"Hard","ex_score":1,"max_combo":1,
                         "min_bp":0,"min_cb":0,"random_seed":raw}
            }))
            .unwrap();
            assert_eq!(row.score.random_seed, expected);
            assert_eq!(row.record.unwrap().ghost_available, Some(true));
        }
    }

    #[test]
    fn ranking_null_metadata_is_empty_but_invalid_types_are_rejected() {
        let view: IrRankingView =
            serde_json::from_str(r#"{"applied":false,"clients":null}"#).unwrap();
        assert!(view.clients.is_empty());
        assert!(
            serde_json::from_str::<IrRankingView>(r#"{"applied":true,"clients":"bad"}"#).is_err()
        );
        let mut row = serde_json::json!({
            "rank":1, "player":{"id":"1","display_name":"Alice"},
            "score":{"course_score_id":"c","clear":"Hard","ex_score":2,"max_combo":1,
                     "min_bp":0,"min_cb":0,"bp":0}
        });
        for prefix in [None, Some(serde_json::Value::Null)] {
            if let Some(prefix) = prefix {
                row["name_prefix"] = prefix;
            }
            assert!(
                serde_json::from_value::<IrRankingEntry>(row.clone())
                    .unwrap()
                    .name_prefix
                    .is_empty()
            );
            assert!(
                serde_json::from_value::<IrCourseRankingEntry>(row.clone())
                    .unwrap()
                    .name_prefix
                    .is_empty()
            );
        }
        row["name_prefix"] = true.into();
        assert!(serde_json::from_value::<IrRankingEntry>(row).is_err());
    }

    #[test]
    fn submit_response_decodes_included_global_ranking() {
        let response: IrSubmitResponse = serde_json::from_value(serde_json::json!({
            "accepted": true,
            "score_id": "score-1",
            "best_updated": true,
            "rankings": {
                "global": {
                    "succeeded": true,
                    "data": {
                        "chart": { "sha256": "abc" },
                        "ranking": {
                            "scope": "global",
                            "entries": [],
                            "clear_rate": 100,
                            "pagination": {
                                "limit": 20,
                                "offset": 0,
                                "total": 1,
                                "has_more": false
                            }
                        }
                    }
                }
            }
        }))
        .unwrap();

        let global = response.rankings.get(&IrRankingScope::Global).unwrap();
        assert!(global.succeeded);
        assert_eq!(global.data.as_ref().unwrap().chart.sha256, "abc");
        assert_eq!(
            global.data.as_ref().unwrap().ranking.pagination.as_ref().unwrap().total,
            Some(1)
        );
    }

    #[test]
    fn course_ranking_decodes_self_and_pagination_from_bmz_ir() {
        let ranking: IrCourseRankingResult = serde_json::from_value(serde_json::json!({
            "course": { "course_hash": "abc" },
            "ranking": {
                "scope": "global",
                "entries": [],
                "self": { "rank": 31, "score_id": "course-score", "included_in_entries": false },
                "pagination": { "limit": 20, "offset": 0, "total": 45, "has_more": true }
            }
        }))
        .unwrap();
        assert_eq!(ranking.ranking.self_summary.unwrap().rank, 31);
        assert_eq!(ranking.ranking.pagination.unwrap().total, Some(45));

        let old: IrCourseRankingResult = serde_json::from_value(serde_json::json!({
            "course": { "course_hash": "abc" },
            "ranking": { "scope": "global", "entries": [] }
        }))
        .unwrap();
        assert!(old.ranking.self_summary.is_none() && old.ranking.pagination.is_none());
    }

    #[test]
    fn local_backfill_delete_response_keeps_untagged_scores() {
        let response: IrLocalBackfillDeleteResponse = serde_json::from_value(serde_json::json!({
            "deleted_score_ids": ["backfill-score"],
            "retained_score_ids": ["verified-play-score"]
        }))
        .unwrap();

        assert_eq!(response.deleted_score_ids, ["backfill-score"]);
        assert_eq!(response.retained_score_ids, ["verified-play-score"]);
        assert!(response.missing_score_ids.is_empty());
    }

    #[test]
    fn ranking_score_decodes_seed_as_string_or_number_with_optional_scheme() {
        let base = |extra: serde_json::Value| {
            let mut value = serde_json::json!({
                "clear": "HARD",
                "ex_score": 100,
                "max_combo": 50,
                "min_bp": 1,
                "min_cb": 1
            });
            value.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            serde_json::from_value::<IrRankingScore>(value).unwrap()
        };

        let lr2 = base(serde_json::json!({
            "random_seed": "281474976710655",
            "seed_scheme": "lr2"
        }));
        assert_eq!(lr2.random_seed, Some(281_474_976_710_655));
        assert_eq!(lr2.seed_scheme.as_deref(), Some("lr2"));

        let numeric = base(serde_json::json!({ "random_seed": 42 }));
        assert_eq!(numeric.random_seed, Some(42));
        assert_eq!(numeric.seed_scheme, None);

        let missing = base(serde_json::json!({}));
        assert_eq!(missing.random_seed, None);
        assert_eq!(missing.seed_scheme, None);
    }
}
