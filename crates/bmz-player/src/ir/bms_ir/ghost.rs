use anyhow::{Context, Result, bail};
use bmz_core::judge::Judge;
use serde::Deserialize;
use serde_json::Value;

use super::{
    BmsIrClient, RankingSession, authenticated_fields_value, is_old_ir_score, parse_player_id,
    ranking_chart_fields,
};
use crate::ir::ranking::ChartRankingQuery;
use crate::storage::score_db::{battle_ghost_judges, decode_battle_ghost};
use crate::storage::score_import::decode_lr2_battle_ghost;

pub(super) const MAX_GHOST_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Deserialize)]
struct GhostResponse {
    score_id: String,
    // Only an explicit null represents a score without a ghost.
    #[serde(deserialize_with = "Option::deserialize")]
    ghost: Option<Ghost>,
    error: Option<Value>,
}

#[derive(Deserialize)]
#[serde(tag = "format", content = "data")]
enum Ghost {
    #[serde(rename = "beatoraja-judge-history")]
    History(JudgeHistory),
    #[serde(rename = "lr2-ghost-text")]
    Lr2(String),
}

// Cross-client rankings also return BMZ's gzip/base64url representation.
// Keep the exact judgement count in both cases for the EX and chart checks.
#[derive(Deserialize)]
#[serde(untagged)]
enum JudgeHistory {
    Encoded(String),
    Codes(Vec<u8>),
}

impl BmsIrClient {
    /// Fetch once on opponent selection. A retry delay would block the play launch.
    pub(crate) async fn fetch_battle_ghost(
        &self,
        score_id: &str,
        query: &ChartRankingQuery,
        player_id: &str,
        game_token: &str,
    ) -> Result<Option<Vec<Judge>>> {
        if score_id.trim().is_empty() {
            bail!("BMS-IR battle score ID is empty");
        }
        RankingSession::check_current(
            query.bms_ir_session.as_ref(),
            self.base_url.as_str(),
            player_id,
        )?;
        let mut fields = if is_old_ir_score(score_id) {
            let session = query
                .bms_ir_session
                .as_ref()
                .filter(|session| session.old_ir_ghost())
                .context("BMS-IR old IR ghosts are not supported")?;
            ranking_chart_fields(
                &query.chart_sha256_hex,
                query.chart_md5_hex.as_deref(),
                query.total_notes,
                query.ln_policy.as_str(),
                query.double_option,
                query.rule_mode,
                session.all_rules() == Some(true),
            )
        } else {
            serde_json::json!({})
        };
        fields["score_id"] = score_id.into();
        let request = authenticated_fields_value(parse_player_id(player_id)?, game_token, fields)?;
        let mut response = self
            .http
            .post(self.endpoint("/api/bmz-player/v1/ghost")?)
            .json(&request)
            .send()
            .await
            .context("failed to request BMS-IR battle ghost")?;
        if !response.status().is_success() {
            bail!("BMS-IR battle ghost request failed: {}", response.status());
        }
        if response.content_length().is_some_and(|n| n > MAX_GHOST_RESPONSE_BYTES as u64) {
            bail!("BMS-IR battle ghost exceeds the download size limit");
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            if chunk.len() > MAX_GHOST_RESPONSE_BYTES - bytes.len() {
                bail!("BMS-IR battle ghost exceeds the download size limit");
            }
            bytes.extend_from_slice(&chunk);
        }
        let body: GhostResponse =
            serde_json::from_slice(&bytes).context("invalid BMS-IR battle ghost response")?;
        if body.error.is_some() || body.score_id != score_id {
            bail!("BMS-IR battle ghost response does not match the requested score");
        }
        match body.ghost {
            Some(Ghost::History(JudgeHistory::Codes(codes))) => {
                battle_ghost_judges(&codes).map(Some)
            }
            Some(Ghost::History(JudgeHistory::Encoded(text))) => {
                decode_battle_ghost(&text).map(Some)
            }
            Some(Ghost::Lr2(text)) => decode_lr2_battle_ghost(&text).map(Some),
            None => Ok(None),
        }
    }
}
