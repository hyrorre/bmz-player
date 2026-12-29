use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;

use anyhow::{Context, Result, bail};
use tokio::sync::Mutex;

use crate::config::profile_config::{IrConfig, IrProviderConfig};
use crate::storage::network_db::{
    IrJobKind, IrJobRetryFilter, IrScoreJobRecord, IrScoreJobStatus, NetworkDatabase,
    NewIrScoreJob, NewIrScoreSubmission,
};
use crate::storage::score_db::ScoreDatabase;

use super::bmz_official::{BmzOfficialIrClient, retry_after_seconds_from_error};
#[cfg(test)]
use super::credentials::save_credentials;
use super::credentials::{
    IrStoredCredentials, credential_origin, load_credentials, replace_refreshed_credentials,
};
use crate::ir::types::{IrRankingResult, IrRankingScope, IrScoreSubmission, IrSubmitOptions};

mod capability;
pub(crate) use capability::run_bms_ir_capability_warmup;

static CREDENTIAL_REFRESH_LOCK: Mutex<()> = Mutex::const_new(());

#[derive(Debug, Default, Clone)]
pub struct IrSyncReport {
    /// Claimed jobs, including jobs held by the folder privacy policy.
    pub processed: u32,
    /// Jobs moved back to the queue under the folder privacy policy.
    pub folder_held: u32,
    /// Holds identified before submission processing could make HTTP requests.
    pub(crate) folder_held_before_send: u32,
    pub submitted: u32,
    pub failed: u32,
    pub messages: Vec<String>,
    /// 送信レスポンスに同梱されたランキングと、そのレスポンスを返したローカル job。
    ///
    /// 同じ譜面を複数回送信するバッチでは chart hash だけで ranking を選ぶと、
    /// 古い試行の応答を今回のリザルトへ表示してしまう。Result 側が今回の
    /// score_history_id と照合できるよう、job の識別子を一緒に保持する。
    pub included_rankings: Vec<IrIncludedRanking>,
    /// `failed` の内訳。送信順に並ぶ。
    pub failures: Vec<IrSyncFailure>,
}

impl IrSyncReport {
    pub(crate) fn record_failure(
        &mut self,
        job_id: i64,
        class: IrSyncFailureClass,
        message: String,
    ) {
        self.failed += 1;
        self.messages.push(message);
        self.failures.push(IrSyncFailure { job_id, class });
    }
}

/// 送信失敗の性質。手動の一括送信が次のjobへ進むか止まるかの判断に使う。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IrSyncFailureClass {
    /// IR がアカウントまたは譜面の制限で送信を拒否した（恒久拒否）。
    /// jobは自動再試行の対象から外し、アカウント単位なら同じアカウントのjobを送らない。
    Moderated(crate::ir::IrModerationCode),
    /// そのjobの内容に起因する失敗（4xxの検証エラー、payload不正など）。他のjobは送れる見込みがある。
    Job,
    /// 通信障害・5xx・ローカル保存の失敗など、時間を置けば解消し得る失敗。
    Transient,
    /// 認証・ログイン状態・provider設定の問題。以降のjobも同じ理由で失敗する。
    Unauthorized,
    /// 429。サーバーが送信を制限している。
    RateLimited { retry_after_seconds: Option<u64> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IrSyncFailure {
    pub job_id: i64,
    pub class: IrSyncFailureClass,
}

#[derive(Debug, Clone)]
pub struct IrIncludedRanking {
    pub provider: String,
    pub account_id: String,
    pub kind: IrJobKind,
    pub local_score_id: i64,
    pub previous_rank: Option<u32>,
    pub ranking: IrRankingResult,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct IrReplayJobPayload {
    remote_score_id: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct IrScoreAttestationJobPayload {
    remote_score_id: String,
}

pub const IR_SYNC_BATCH_LIMIT: u32 = 20;
pub const IR_SYNC_JOB_SPACING_MS: u64 = 3_100;
/// 手動の `ir sync` / local backfill 用。結果画面・常駐同期の待機時間とは分ける。
pub const IR_CLI_SYNC_BATCH_LIMIT: u32 = 100;
pub const IR_CLI_SYNC_JOB_SPACING_MS: u64 = 200;
pub const IR_SYNC_LOOP_INTERVAL_SECS: u64 = 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IrSyncThrottle {
    pub job_spacing_ms: u64,
}

#[derive(Debug, Clone, Copy)]
pub struct IrSyncJobFilter<'a> {
    pub provider_key: &'a str,
    pub account_id: &'a str,
    pub kind: IrJobKind,
    /// `Some` の場合は、その Result attempt の job だけを同期する。
    pub local_score_id: Option<i64>,
}

impl IrSyncThrottle {
    pub const fn none() -> Self {
        Self { job_spacing_ms: 0 }
    }

    pub const fn rate_limited() -> Self {
        Self { job_spacing_ms: IR_SYNC_JOB_SPACING_MS }
    }

    fn job_delay(self) -> Option<std::time::Duration> {
        if self.job_spacing_ms == 0 {
            None
        } else {
            Some(std::time::Duration::from_millis(self.job_spacing_ms))
        }
    }
}

/// 保存済み credentials を読み、失効が近ければ refresh して保存し直す。
pub async fn ensure_fresh_credentials(
    profile_root: &Path,
    provider_key: &str,
    base_url: &str,
    now: i64,
) -> Result<IrStoredCredentials> {
    let _guard = CREDENTIAL_REFRESH_LOCK.lock().await;
    let Some(credentials) = load_credentials(profile_root, provider_key, base_url)? else {
        bail!("not signed in to IR provider '{provider_key}'; run `bmz ir login` first");
    };
    if !credentials.needs_refresh(now) {
        return Ok(credentials);
    }
    let client = BmzOfficialIrClient::anonymous(base_url)?;
    let tokens = client
        .refresh(&credentials.refresh_token)
        .await
        .with_context(|| format!("failed to refresh IR token for '{provider_key}'"))?;
    anyhow::ensure!(tokens.provider_key == provider_key, "IR refresh changed the provider key");
    let refreshed = IrStoredCredentials {
        provider: tokens.provider_key,
        origin: credential_origin(base_url)?,
        account_id: tokens.player.id,
        display_name: tokens
            .player
            .display_name
            .unwrap_or_else(|| credentials.display_name.clone()),
        access_token: tokens.access_token,
        refresh_token: tokens.refresh_token,
        expires_at: tokens.expires_at,
    };
    replace_refreshed_credentials(profile_root, &credentials, &refreshed)?;
    Ok(refreshed)
}

pub(crate) async fn credentials_for_account(
    profile_root: &Path,
    provider: &IrProviderConfig,
    account_id: &str,
    now: i64,
) -> Result<IrStoredCredentials> {
    let provider_key = crate::ir::provider_key::configured_provider_key(provider)
        .context("IR provider key is not set; log in again")?;
    let credentials =
        ensure_fresh_credentials(profile_root, provider_key, &provider.base_url, now).await?;
    if credentials.account_id != account_id {
        bail!("IR request belongs to account '{account_id}'; sign in to that account to retry");
    }
    Ok(credentials)
}

/// pending / failed (retry時刻到達済み) の IR スコアジョブを送信する。
pub async fn sync_pending_ir_jobs(
    network_db: &mut NetworkDatabase,
    score_db_path: &Path,
    profile_root: &Path,
    logs_dir: &Path,
    ir_config: &IrConfig,
    now: i64,
    limit: u32,
    ignore_retry_backoff: bool,
    throttle: IrSyncThrottle,
) -> Result<IrSyncReport> {
    sync_pending_ir_jobs_with_filter(
        network_db,
        score_db_path,
        profile_root,
        logs_dir,
        ir_config,
        now,
        limit,
        IrJobRetryFilter::from_ignore_backoff(ignore_retry_backoff),
        throttle,
        None,
    )
    .await
}

pub async fn sync_pending_ir_jobs_filtered(
    network_db: &mut NetworkDatabase,
    score_db_path: &Path,
    profile_root: &Path,
    logs_dir: &Path,
    ir_config: &IrConfig,
    filter: IrSyncJobFilter<'_>,
    now: i64,
    limit: u32,
    retry: IrJobRetryFilter,
    throttle: IrSyncThrottle,
) -> Result<IrSyncReport> {
    sync_pending_ir_jobs_with_filter(
        network_db,
        score_db_path,
        profile_root,
        logs_dir,
        ir_config,
        now,
        limit,
        retry,
        throttle,
        Some(filter),
    )
    .await
}

mod batch;
mod evidence;
mod outcome;
mod payload;
mod process;
mod replay;
#[cfg(test)]
mod rian_retry_tests;

pub(crate) use batch::merge_sync_report;
pub use batch::{
    IR_BACKGROUND_BATCH_SCORE_SPACING_MS, IR_BATCH_FRESH_JOB_SECONDS, IR_BATCH_MAX_BODY_BYTES,
    IR_BATCH_MAX_SCORES, IR_BATCH_SCORE_SPACING_MS, IrBatchScope, IrBatchStep,
    supports_batch_submission, sync_ir_score_batch, sync_next_ir_jobs,
    sync_pending_ir_jobs_batched,
};
use evidence::*;
use outcome::*;
use payload::*;
use process::*;
use replay::*;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ln_policy::LnScorePolicy;

    #[tokio::test]
    async fn refresh_does_not_forward_tokens_to_another_origin() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let source = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let destination = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        destination.set_nonblocking(true).unwrap();
        let base_url = format!("http://{}", source.local_addr().unwrap());
        let other_url = format!("http://{}", destination.local_addr().unwrap());
        let location = other_url.clone();
        let server = tokio::spawn(async move {
            let (mut stream, _) = source.accept().await.unwrap();
            let mut request = [0; 4096];
            assert!(stream.read(&mut request).await.unwrap() > 0);
            let response = format!(
                "HTTP/1.1 307 Temporary Redirect\r\nLocation: {location}/refresh\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        });
        let root = tempfile::tempdir().unwrap();
        let credentials = IrStoredCredentials {
            provider: "test-ir".into(),
            origin: base_url.clone(),
            account_id: "account".into(),
            display_name: String::new(),
            access_token: "expired".into(),
            refresh_token: "refresh".into(),
            expires_at: Some(1),
        };
        save_credentials(root.path(), &credentials).unwrap();
        let wrong_origin =
            ensure_fresh_credentials(root.path(), "test-ir", &other_url, 100).await.unwrap_err();
        assert!(wrong_origin.to_string().contains("not signed in"));
        let error = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            ensure_fresh_credentials(root.path(), "test-ir", &base_url, 100),
        )
        .await
        .unwrap()
        .unwrap_err();
        assert!(format!("{error:#}").contains("IR redirect changed the origin"), "{error:#}");
        server.await.unwrap();
        assert_eq!(destination.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
        assert_eq!(load_credentials(root.path(), "test-ir", &base_url).unwrap(), Some(credentials));
    }

    #[tokio::test]
    async fn queued_credentials_require_the_original_account() {
        let stamp =
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let root =
            std::env::temp_dir().join(format!("bmz-ir-job-account-{}-{stamp}", std::process::id()));
        let mut provider = IrProviderConfig::bmz_ir();
        provider.provider_key = "bmz-test".into();
        let key = crate::ir::provider_key::configured_provider_key(&provider).unwrap();
        let mut credentials = IrStoredCredentials {
            provider: key.to_string(),
            origin: credential_origin(&provider.base_url).unwrap(),
            account_id: "account-b".into(),
            display_name: String::new(),
            access_token: "token-b".into(),
            refresh_token: String::new(),
            expires_at: None,
        };
        save_credentials(&root, &credentials).unwrap();
        let error = credentials_for_account(&root, &provider, "account-a", 100).await.unwrap_err();
        assert!(error.to_string().contains("belongs to account 'account-a'"));
        credentials.account_id = "account-a".into();
        credentials.access_token = "token-a".into();
        save_credentials(&root, &credentials).unwrap();
        let checked = credentials_for_account(&root, &provider, "account-a", 100).await.unwrap();
        credentials.account_id = "account-b".into();
        save_credentials(&root, &credentials).unwrap();
        assert_eq!(checked.account_id, "account-a");
        assert_eq!(checked.access_token, "token-a");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn ir_sync_throttles_keep_background_and_cli_budgets_separate() {
        assert_eq!(IR_SYNC_BATCH_LIMIT, 20);
        assert_eq!(IR_SYNC_JOB_SPACING_MS, 3_100);
        assert_eq!(IR_CLI_SYNC_BATCH_LIMIT, 100);
        assert_eq!(IR_CLI_SYNC_JOB_SPACING_MS, 200);
        assert_eq!(IR_SYNC_LOOP_INTERVAL_SECS, 30);
        assert_eq!(
            IrSyncThrottle::rate_limited().job_delay(),
            Some(std::time::Duration::from_millis(3_100))
        );
        assert_eq!(IrSyncThrottle::none().job_delay(), None);
    }

    #[test]
    fn score_submission_requests_the_default_ranking_limit() {
        let options = score_submit_options(true);

        assert_eq!(options.ranking_scopes, vec![IrRankingScope::Global]);
        assert_eq!(options.ranking_limit, crate::ir::types::default_ranking_limit());
        assert_eq!(options.ranking_limit, 100);
    }

    #[test]
    fn submit_only_score_submission_does_not_request_ranking() {
        let options = score_submit_options(false);

        assert!(options.ranking_scopes.is_empty());
        assert_eq!(options.ranking_limit, crate::ir::types::default_ranking_limit());
    }

    #[test]
    fn score_submission_requests_ranking_only_from_configured_primary() {
        let mut primary = IrProviderConfig::bms_ir();
        primary.provider_key = crate::ir::bms_ir::BMS_IR_PROVIDER.to_string();
        primary.enabled = true;
        let url = "https://submit-ranking.test";
        primary.account_id = "123".into();
        primary.base_url = url.into();
        let mut submit_only = IrProviderConfig::rian_ir();
        submit_only.provider_key = crate::ir::rian_ir::RIAN_IR_PROVIDER.to_string();
        submit_only.enabled = true;
        let config = IrConfig {
            primary_provider: crate::ir::bms_ir::BMS_IR_PROVIDER.to_string(),
            providers: vec![primary, submit_only],
            ..IrConfig::default()
        };

        assert!(!score_submission_includes_ranking(&config, crate::ir::bms_ir::BMS_IR_PROVIDER));
        crate::ir::bms_ir::RankingSession::logged_in(&url.parse().unwrap(), 123, false);
        assert!(score_submission_includes_ranking(&config, crate::ir::bms_ir::BMS_IR_PROVIDER));
        assert!(!score_submission_includes_ranking(&config, crate::ir::rian_ir::RIAN_IR_PROVIDER));
        crate::ir::bms_ir::RankingSession::logged_in(&url.parse().unwrap(), 123, true);
        assert!(!score_submission_includes_ranking(&config, crate::ir::bms_ir::BMS_IR_PROVIDER));
    }

    #[test]
    fn replay_verification_rejects_non_verified_status() {
        assert!(ensure_replay_verified("rejected").is_err());
        assert!(ensure_replay_verified("verified").is_ok());
    }

    #[test]
    fn queued_local_backfill_is_blocked_for_submit_only_legacy_providers() {
        let payload: IrScoreSubmission = serde_json::from_value(serde_json::json!({
            "client": { "name": "BMZ", "version": "test", "platform": "test" },
            "chart": {
                "sha256": "00",
                "ln_profile": {
                    "has_undefined_ln": false,
                    "has_defined_ln": false,
                    "has_defined_cn": true,
                    "has_defined_hcn": false
                },
                "mode": "7K",
                "notes": { "total": 0, "ln": 0, "cn": 0, "hcn": 0, "mine": 0 },
                "features": {
                    "random": false,
                    "stop": false,
                    "ln": false,
                    "cn": true,
                    "hcn": false,
                    "mine": false
                }
            },
            "rule": {
                "play_mode": "single",
                "key_mode": "7K",
                "gauge": "Hard",
                "ln_policy": "ForceCn",
                "effective_ln_mode": "cn",
                "judge_algorithm": "bmz_v1",
                "scoring": "bms_ex_score_v1"
            },
            "result": {
                "clear": "Hard",
                "played_at": 0,
                "judges": {
                    "fast": { "pgreat": 0, "great": 0, "good": 0, "bad": 0, "poor": 0, "empty_poor": 0 },
                    "slow": { "pgreat": 0, "great": 0, "good": 0, "bad": 0, "poor": 0, "empty_poor": 0 }
                },
                "ex_score": 0,
                "max_combo": 0,
                "notes": 0,
                "min_bp": 0,
                "min_cb": 0
            },
            "play_options": { "submission_source": "local_backfill" },
            "idempotency_key": "test"
        }))
        .unwrap();
        let rian = IrProviderConfig::rian_ir();
        let bms_ir = IrProviderConfig::bms_ir();
        let bmz = IrProviderConfig::bmz_ir();

        let error = ensure_score_payload_allowed(&rian, &payload).unwrap_err();
        assert_eq!(error.to_string(), "rianIR local score backfill is disabled");
        let error = ensure_score_payload_allowed(&bms_ir, &payload).unwrap_err();
        assert_eq!(error.to_string(), "BMS-IR local score backfill is disabled");
        assert!(ensure_score_payload_allowed(&bmz, &payload).is_ok());
    }

    #[test]
    fn bms_ir_score_completion_never_enqueues_replay_upload() {
        let job = IrScoreJobRecord {
            id: 7,
            provider: crate::ir::bms_ir::BMS_IR_PROVIDER.to_string(),
            account_id: "123".to_string(),
            kind: IrJobKind::Score,
            local_score_id: 42,
            chart_sha256: [1; 32],
            ln_policy: LnScorePolicy::AutoLn,
            payload_json: "not parsed for submit-only provider".to_string(),
            status: "sending".to_string(),
            attempt_count: 0,
            next_attempt_at: 0,
            last_error: String::new(),
            created_at: 100,
            updated_at: 100,
        };

        assert!(replay_job_for_score(&job, "remote-score", 123).unwrap().is_none());
    }

    #[test]
    fn ir_submission_log_is_jsonl_under_logs_dir() {
        let stamp =
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let logs_dir = std::env::temp_dir()
            .join(format!("bmz-player-ir-submission-log-{}-{stamp}", std::process::id()));
        let job = IrScoreJobRecord {
            id: 7,
            provider: "bmz-official".to_string(),
            account_id: "account-1".to_string(),
            kind: IrJobKind::Score,
            local_score_id: 42,
            chart_sha256: [1; 32],
            ln_policy: LnScorePolicy::ForceLn,
            payload_json: String::new(),
            status: "sending".to_string(),
            attempt_count: 0,
            next_attempt_at: 0,
            last_error: String::new(),
            created_at: 100,
            updated_at: 100,
        };

        let log_path = write_ir_submission_log(
            &logs_dir,
            &job,
            "succeeded",
            "remote-1",
            123,
            "{\"score\":1}",
            "{\"accepted\":true}",
            "",
        );

        assert_eq!(log_path, "ir-submissions.jsonl");
        let line = std::fs::read_to_string(logs_dir.join(&log_path)).unwrap();
        let value: serde_json::Value = serde_json::from_str(line.trim_end()).unwrap();
        assert_eq!(value["provider"], "bmz-official");
        assert_eq!(value["kind"], "score");
        assert_eq!(value["payload"]["score"], 1);
        assert_eq!(value["response"]["accepted"], true);

        let _ = std::fs::remove_dir_all(logs_dir);
    }

    #[test]
    fn legacy_course_payload_defaults_missing_rule_mode() {
        let mut payload = serde_json::json!({
            "idempotency_key": "bmz-course-legacy-1",
            "play_options": {
                "seed": 1783820891178268800_i64,
                "random_seed": 42
            },
            "rule": {
                "gauge": "Class",
                "ln_policy": "AutoLn",
                "scoring": "bms_ex_score_v1"
            }
        });

        normalize_legacy_course_payload(&mut payload);

        assert_eq!(payload["idempotency_key"], "bmz-course-legacy-1");
        assert_eq!(payload["rule"]["rule_mode"], "Beatoraja");
        assert_eq!(payload["play_options"]["seed"], "1783820891178268800");
        assert_eq!(payload["play_options"]["random_seed"], "42");
    }

    #[test]
    fn legacy_integer_seed_value_becomes_decimal_string() {
        let mut seed = serde_json::json!(1783820891178268800_i64);

        normalize_integer_value_to_string(&mut seed);

        assert_eq!(seed, "1783820891178268800");
    }

    #[test]
    fn legacy_course_payload_keeps_existing_rule_mode() {
        let mut payload = serde_json::json!({
            "rule": {
                "rule_mode": "Dx"
            }
        });

        normalize_legacy_course_payload(&mut payload);

        assert_eq!(payload["rule"]["rule_mode"], "Dx");
    }

    pub(super) fn sample_score_submission_json(sha_hex: &str, idempotency_key: &str) -> String {
        serde_json::json!({
            "client": { "name": "BMZ", "version": "test", "platform": "test" },
            "chart": {
                "sha256": sha_hex,
                "ln_profile": {
                    "has_undefined_ln": false,
                    "has_defined_ln": false,
                    "has_defined_cn": true,
                    "has_defined_hcn": false
                },
                "mode": "7K",
                "notes": { "total": 100, "ln": 0, "cn": 0, "hcn": 0, "mine": 0 },
                "features": {
                    "random": false,
                    "stop": false,
                    "ln": false,
                    "cn": false,
                    "hcn": false,
                    "mine": false
                }
            },
            "rule": {
                "play_mode": "single",
                "key_mode": "7K",
                "gauge": "Normal",
                "ln_policy": "AutoLn",
                "effective_ln_mode": "ln",
                "judge_algorithm": "bmz_v1",
                "scoring": "bms_ex_score_v1"
            },
            "result": {
                "clear": "Normal",
                "played_at": 1000,
                "judges": {
                    "fast": { "pgreat": 50, "great": 0, "good": 0, "bad": 0, "poor": 0, "empty_poor": 0 },
                    "slow": { "pgreat": 50, "great": 0, "good": 0, "bad": 0, "poor": 0, "empty_poor": 0 }
                },
                "ex_score": 200,
                "max_combo": 100,
                "notes": 100,
                "min_bp": 0,
                "min_cb": 0
            },
            "play_options": {},
            "idempotency_key": idempotency_key
        })
        .to_string()
    }

    /// A profile with queued LR2 rule scores for one BMS-IR account.
    struct Lr2JobCase {
        _dir: tempfile::TempDir,
        profile_root: std::path::PathBuf,
        logs_dir: std::path::PathBuf,
        score_db_path: std::path::PathBuf,
        ir_config: IrConfig,
        net: NetworkDatabase,
        job_ids: Vec<i64>,
    }

    impl Lr2JobCase {
        fn new(base_url: &str, player_id: &str, jobs: i64) -> Self {
            let base_url = base_url.to_string();
            let dir = tempfile::tempdir().unwrap();
            let profile_root = dir.path().join("profile");
            let logs_dir = dir.path().join("logs");
            std::fs::create_dir_all(&profile_root).unwrap();
            std::fs::create_dir_all(&logs_dir).unwrap();
            let score_db_path = profile_root.join("score.db");
            {
                let mut conn = rusqlite::Connection::open(&score_db_path).unwrap();
                crate::storage::common::configure_connection(&conn).unwrap();
                crate::storage::migration::run_migrations(
                    &mut conn,
                    crate::storage::migration::SCORE_MIGRATIONS,
                )
                .unwrap();
            }
            let mut conn = rusqlite::Connection::open(profile_root.join("network.db")).unwrap();
            crate::storage::common::configure_connection(&conn).unwrap();
            crate::storage::migration::run_migrations(
                &mut conn,
                crate::storage::migration::NETWORK_MIGRATIONS,
            )
            .unwrap();
            let mut net = NetworkDatabase::from_connection(conn);

            let mut provider = IrProviderConfig::bms_ir();
            provider.provider_key = crate::ir::bms_ir::BMS_IR_PROVIDER.to_string();
            provider.base_url = base_url.clone();
            provider.account_id = player_id.to_string();
            provider.enabled = true;
            save_credentials(
                &profile_root,
                &IrStoredCredentials {
                    provider: provider.provider_key.clone(),
                    origin: credential_origin(&base_url).unwrap(),
                    account_id: player_id.to_string(),
                    display_name: String::new(),
                    access_token: "game-token".into(),
                    refresh_token: String::new(),
                    expires_at: None,
                },
            )
            .unwrap();

            let sha = [0x33u8; 32];
            let mut payload: IrScoreSubmission =
                serde_json::from_str(&sample_score_submission_json(&"33".repeat(32), "idem-lr2"))
                    .unwrap();
            payload.chart.mode = "7K".into();
            payload.chart.source_format = "bms".into();
            payload.chart.ln_profile = Default::default();
            payload.chart.kaleid = bmz_chart::kaleid::KaleidProvenance::imported();
            payload.rule.rule_mode = "Lr2".into();
            payload.rule.effective_ln_mode = crate::ir::types::IrEffectiveLnMode::Ln;
            payload.rule.judge_algorithm = "bmz_v1".into();
            payload.rule.scoring = "bms_ex_score_v1".into();
            payload.rule.gauge = "Normal".into();
            payload.result.clear = "Normal".into();
            payload.result.judges.fast.pgreat = 1;
            payload.result.pass_notes = Some(1);
            for (key, value) in [
                ("arrange_1p", serde_json::json!("normal")),
                ("arrange_2p", serde_json::json!("normal")),
                ("double_option", serde_json::json!("off")),
                ("applied_double_option", serde_json::json!("off")),
                ("freq_semitones", serde_json::json!(0)),
                ("constant_used", serde_json::json!(false)),
                ("g_battle", serde_json::json!(false)),
            ] {
                payload.play_options.insert(key.to_string(), value);
            }
            crate::ir::bms_ir::ensure_score_payload_supported(&payload).unwrap();
            let job_ids = (101..101 + jobs)
                .map(|local_score_id| {
                    // Jobs with one idempotency key would be one job.
                    payload.idempotency_key = format!("idem-lr2-{local_score_id}");
                    net.enqueue_ir_score_job(&NewIrScoreJob {
                        provider: provider.provider_key.clone(),
                        account_id: player_id.to_string(),
                        kind: IrJobKind::Score,
                        local_score_id,
                        chart_sha256: sha,
                        ln_policy: LnScorePolicy::ForceLn,
                        payload_json: serde_json::to_string(&payload).unwrap(),
                        now: 100,
                    })
                    .unwrap()
                })
                .collect();

            let ir_config = IrConfig {
                primary_provider: String::new(),
                providers: vec![provider],
                ..IrConfig::default()
            };
            Self { _dir: dir, profile_root, logs_dir, score_db_path, ir_config, net, job_ids }
        }
    }

    /// A queued LR2 rule score goes only to a BMS-IR that says, at send time, that it takes them.
    #[tokio::test]
    async fn a_queued_lr2_score_is_sent_only_when_bms_ir_accepts_it() {
        use std::sync::{Arc, Mutex as StdMutex};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        // The login cache is shared by the whole process; each case has its own player.
        for (accepts, player_id) in [(false, "7700101"), (true, "7700102")] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base_url = format!("http://{}", listener.local_addr().unwrap());
            let requests: Arc<StdMutex<Vec<String>>> = Arc::default();
            let seen = Arc::clone(&requests);
            let login = format!(
                r#"{{"ok":true,"player_id":{player_id},"capabilities":{{"lr2_rule_submit":{accepts}}}}}"#
            );
            let server = tokio::spawn(async move {
                loop {
                    let (mut stream, _) = listener.accept().await.unwrap();
                    let mut buf = vec![0u8; 65_536];
                    let read = stream.read(&mut buf).await.unwrap();
                    let line = String::from_utf8_lossy(&buf[..read])
                        .lines()
                        .next()
                        .unwrap_or_default()
                        .to_owned();
                    let body = if line.contains("/login") {
                        login.clone()
                    } else {
                        r#"{"accepted":true,"score_id":"remote-1","best_updated":true}"#.to_owned()
                    };
                    seen.lock().unwrap().push(line);
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    stream.write_all(response.as_bytes()).await.unwrap();
                }
            });

            let case = Lr2JobCase::new(&base_url, player_id, 1);
            let (mut net, job_id) = (case.net, case.job_ids[0]);
            let report = sync_pending_ir_jobs(
                &mut net,
                &case.score_db_path,
                &case.profile_root,
                &case.logs_dir,
                &case.ir_config,
                500,
                10,
                true,
                IrSyncThrottle::none(),
            )
            .await
            .unwrap();
            server.abort();

            let requests = requests.lock().unwrap();
            let status: (String, Option<String>) = net
                .conn()
                .query_row(
                    "SELECT status, last_error FROM ir_score_jobs WHERE id = ?1",
                    [job_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap();
            assert!(requests[0].contains("/api/bmz-player/v1/login"), "{requests:?}");
            if accepts {
                assert_eq!(report.submitted, 1, "{status:?} {requests:?}");
                assert!(requests.len() > 1);
            } else {
                assert_eq!(report.submitted, 0);
                assert_eq!(requests.len(), 1, "{requests:?}");
                assert_eq!(
                    status.1.as_deref(),
                    Some("BMS-IR does not accept LR2 rule scores"),
                    "{status:?}"
                );
            }
        }
    }

    /// A failed capability lookup before an LR2 score is sent is handled like a failed send.
    #[tokio::test]
    async fn a_failed_capability_lookup_keeps_retry_after_and_account_restrictions() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        // With `Retry-After` the first job waits that long; without it the first backoff step.
        for (status, header, body, wait, player_id) in [
            ("429 Too Many Requests", "Retry-After: 4000\r\n", "{}", 4000, "7700103"),
            ("429 Too Many Requests", "", "{}", 60, "7700106"),
            ("403 Forbidden", "", r#"{"data":{"code":"ACCOUNT_BANNED"}}"#, 0, "7700104"),
        ] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base_url = format!("http://{}", listener.local_addr().unwrap());
            let logins = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let seen = std::sync::Arc::clone(&logins);
            let server = tokio::spawn(async move {
                loop {
                    let (mut stream, _) = listener.accept().await.unwrap();
                    let mut buf = vec![0u8; 65_536];
                    let _ = stream.read(&mut buf).await.unwrap();
                    seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let response = format!(
                        "HTTP/1.1 {status}\r\n{header}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    stream.write_all(response.as_bytes()).await.unwrap();
                }
            });
            let case = Lr2JobCase::new(&base_url, player_id, 2);
            let mut net = case.net;
            let report = sync_pending_ir_jobs(
                &mut net,
                &case.score_db_path,
                &case.profile_root,
                &case.logs_dir,
                &case.ir_config,
                500,
                10,
                true,
                IrSyncThrottle::none(),
            )
            .await
            .unwrap();

            let jobs: Vec<(String, i64)> = net
                .conn()
                .prepare("SELECT status, next_attempt_at FROM ir_score_jobs ORDER BY id")
                .unwrap()
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap();
            let logged_in = || logins.load(std::sync::atomic::Ordering::SeqCst);
            if status.starts_with("429") {
                assert_eq!(logged_in(), 1, "{report:?}");
                let deferred = ("failed".to_string(), 500 + wait);
                assert_eq!(jobs, [deferred.clone(), deferred], "{report:?}");
                // A wall clock that jumps ahead makes the jobs due, not the login.
                for (now, expected) in [(100_000, 1), (200_000, 2)] {
                    if expected == 2 {
                        crate::ir::bms_ir::RankingSession::end_login_wait(&base_url, player_id);
                    }
                    sync_pending_ir_jobs(
                        &mut net,
                        &case.score_db_path,
                        &case.profile_root,
                        &case.logs_dir,
                        &case.ir_config,
                        now,
                        10,
                        false,
                        IrSyncThrottle::none(),
                    )
                    .await
                    .unwrap();
                    assert_eq!(logged_in(), expected, "now {now}");
                }
            } else {
                // A banned account: nothing of it is retried by itself, the second job included.
                assert!(jobs.iter().all(|job| job.0 == "failed"), "{jobs:?} {report:?}");
                assert!(
                    jobs.iter()
                        .all(|job| job.1 == crate::storage::network_db::IR_JOB_NO_AUTO_RETRY_AT),
                    "{jobs:?} {report:?}"
                );
                // The second job is rejected for the account without asking the server.
                assert_eq!((report.failures.len(), logged_in()), (2, 1), "{report:?}");
            }
            server.abort();
        }
    }

    async fn run_two_job_mid_batch_delete_case(confirm_delete: bool) {
        use std::sync::{Arc, Mutex as StdMutex};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let dir = tempfile::tempdir().unwrap();
        let profile_root = dir.path().join("profile");
        let logs_dir = dir.path().join("logs");
        std::fs::create_dir_all(&profile_root).unwrap();
        std::fs::create_dir_all(&logs_dir).unwrap();
        let score_db_path = profile_root.join("score.db");
        let network_db_path = profile_root.join("network.db");
        let _score_db = {
            let mut conn = rusqlite::Connection::open(&score_db_path).unwrap();
            crate::storage::common::configure_connection(&conn).unwrap();
            crate::storage::migration::run_migrations(
                &mut conn,
                crate::storage::migration::SCORE_MIGRATIONS,
            )
            .unwrap();
            ScoreDatabase::from_connection(conn)
        };
        let mut net = {
            let mut conn = rusqlite::Connection::open(&network_db_path).unwrap();
            crate::storage::common::configure_connection(&conn).unwrap();
            crate::storage::migration::run_migrations(
                &mut conn,
                crate::storage::migration::NETWORK_MIGRATIONS,
            )
            .unwrap();
            NetworkDatabase::from_connection(conn)
        };

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_url = format!("http://{}", listener.local_addr().unwrap());

        let mut provider = IrProviderConfig::bmz_ir();
        provider.provider_key = "bmz-test".into();
        provider.base_url = base_url.clone();
        provider.enabled = true;
        let ir_config = IrConfig {
            primary_provider: String::new(),
            providers: vec![provider],
            ..IrConfig::default()
        };
        save_credentials(
            &profile_root,
            &IrStoredCredentials {
                provider: "bmz-test".into(),
                origin: credential_origin(&base_url).unwrap(),
                account_id: "acc1".into(),
                display_name: "Tester".into(),
                access_token: "token-1".into(),
                refresh_token: String::new(),
                expires_at: None,
            },
        )
        .unwrap();

        let sha1 = [0x11u8; 32];
        let sha2 = [0x22u8; 32];
        let sha1_hex = "11".repeat(32);
        let sha2_hex = "22".repeat(32);
        let job1_id = net
            .enqueue_ir_score_job(&NewIrScoreJob {
                provider: "bmz-test".into(),
                account_id: "acc1".into(),
                kind: IrJobKind::Score,
                local_score_id: 101,
                chart_sha256: sha1,
                ln_policy: LnScorePolicy::AutoLn,
                payload_json: sample_score_submission_json(&sha1_hex, "idem-job-1"),
                now: 100,
            })
            .unwrap();
        let job2_id = net
            .enqueue_ir_score_job(&NewIrScoreJob {
                provider: "bmz-test".into(),
                account_id: "acc1".into(),
                kind: IrJobKind::Score,
                local_score_id: 102,
                chart_sha256: sha2,
                ln_policy: LnScorePolicy::AutoLn,
                payload_json: sample_score_submission_json(&sha2_hex, "idem-job-2"),
                now: 101,
            })
            .unwrap();
        // Give job2 a prior failure attempt (ordered strictly after job1's next_attempt_at = 100)
        // so we can verify pause preserves attempt_count when job1 runs first.
        net.conn()
            .execute(
                "UPDATE ir_score_jobs
                 SET status = 'failed', attempt_count = 2, next_attempt_at = 101, last_error = '503'
                 WHERE id = ?1",
                [job2_id],
            )
            .unwrap();

        let score_submission_bodies: Arc<StdMutex<Vec<String>>> =
            Arc::new(StdMutex::new(Vec::new()));
        let all_bodies: Arc<StdMutex<Vec<String>>> = Arc::new(StdMutex::new(Vec::new()));
        let server_score_bodies = Arc::clone(&score_submission_bodies);
        let server_all_bodies = Arc::clone(&all_bodies);
        let server_net_path = network_db_path.clone();
        let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();

        let server = tokio::spawn(async move {
            let mut score_request_index = 0usize;
            loop {
                let accept = tokio::select! {
                    _ = &mut stop_rx => break,
                    res = listener.accept() => res,
                };
                let (mut stream, _) = accept.unwrap();
                let mut raw = Vec::new();
                let mut buf = [0u8; 4096];
                let mut content_length = 0usize;
                let mut header_end = None;
                loop {
                    let n = stream.read(&mut buf).await.unwrap();
                    if n == 0 {
                        break;
                    }
                    raw.extend_from_slice(&buf[..n]);
                    if header_end.is_none()
                        && let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n")
                    {
                        header_end = Some(pos + 4);
                        let headers = String::from_utf8_lossy(&raw[..pos]);
                        for line in headers.lines() {
                            if let Some((k, v)) = line.split_once(':')
                                && k.eq_ignore_ascii_case("content-length")
                            {
                                content_length = v.trim().parse().unwrap_or(0);
                            }
                        }
                    }
                    if let Some(end) = header_end
                        && raw.len() >= end + content_length
                    {
                        break;
                    }
                }
                let request_line = header_end
                    .map(|end| {
                        String::from_utf8_lossy(&raw[..end])
                            .lines()
                            .next()
                            .unwrap_or_default()
                            .to_owned()
                    })
                    .unwrap_or_default();
                let body = header_end
                    .map(|end| String::from_utf8_lossy(&raw[end..]).into_owned())
                    .unwrap_or_default();
                server_all_bodies.lock().unwrap().push(body.clone());

                let is_score_submit = request_line.starts_with("POST /api/v1/scores");
                if is_score_submit {
                    server_score_bodies.lock().unwrap().push(body);
                    score_request_index += 1;

                    // While the first job is in flight, delete or pause the already-claimed second
                    // job from another connection (simulating /deletescore on the UI thread or
                    // another process).
                    if score_request_index == 1 {
                        let mut concurrent_net = NetworkDatabase::open(&server_net_path).unwrap();
                        if confirm_delete {
                            concurrent_net.cancel_unsent_ir_jobs_for_local_scores(&[102]).unwrap();
                        } else {
                            concurrent_net.prepare_delete_local_scores(&[102]).unwrap();
                        }
                    }

                    let response_body = format!(
                        r#"{{"accepted":true,"score_id":"remote-{score_request_index}","best_updated":true}}"#
                    );
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        response_body.len(),
                        response_body
                    );
                    stream.write_all(response.as_bytes()).await.unwrap();
                } else {
                    // Reject auxiliary endpoints (e.g. device key registration) so score submission
                    // proceeds immediately without extra retries.
                    let response_body = r#"{"error":"not found"}"#;
                    let response = format!(
                        "HTTP/1.1 404 Not Found\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        response_body.len(),
                        response_body
                    );
                    stream.write_all(response.as_bytes()).await.unwrap();
                }
            }
        });

        let report = sync_pending_ir_jobs(
            &mut net,
            &score_db_path,
            &profile_root,
            &logs_dir,
            &ir_config,
            500,
            10,
            true,
            IrSyncThrottle::none(),
        )
        .await
        .unwrap();

        let _ = stop_tx.send(());
        server.await.unwrap();

        let score_bodies = score_submission_bodies.lock().unwrap();
        assert_eq!(score_bodies.len(), 1, "only the first score job must be submitted over HTTP");
        assert!(score_bodies[0].contains("idem-job-1"));
        assert!(
            all_bodies.lock().unwrap().iter().all(|body| !body.contains("idem-job-2")),
            "deleted/paused second job payload must never appear in any outbound HTTP request"
        );
        assert_eq!(report.submitted, 1);
        assert_eq!(report.failed, 0);

        // Verify job1 succeeded while job2 was either deleted or released back without sending.
        let job1_status: String = net
            .conn()
            .query_row("SELECT status FROM ir_score_jobs WHERE id = ?1", [job1_id], |r| r.get(0))
            .unwrap();
        assert_eq!(job1_status, "succeeded");

        if confirm_delete {
            let job2_count: i64 = net
                .conn()
                .query_row("SELECT COUNT(*) FROM ir_score_jobs WHERE id = ?1", [job2_id], |r| {
                    r.get(0)
                })
                .unwrap();
            assert_eq!(job2_count, 0);
            assert!(net.is_local_score_deleted(102).unwrap());
        } else {
            let (status, attempts): (String, i64) = net
                .conn()
                .query_row(
                    "SELECT status, attempt_count FROM ir_score_jobs WHERE id = ?1",
                    [job2_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap();
            assert_eq!(status, "failed");
            assert_eq!(attempts, 2);
            assert!(net.is_local_score_delete_pending(102).unwrap());
        }
    }

    #[tokio::test]
    async fn claimed_subsequent_job_deleted_mid_batch_is_never_submitted() {
        run_two_job_mid_batch_delete_case(true).await;
    }

    #[tokio::test]
    async fn claimed_subsequent_job_paused_mid_batch_is_released_and_never_submitted() {
        run_two_job_mid_batch_delete_case(false).await;
    }

    async fn run_delete_during_device_key_registration_case(kind: IrJobKind, confirm_delete: bool) {
        use std::sync::{Arc, Mutex as StdMutex};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let dir = tempfile::tempdir().unwrap();
        let profile_root = dir.path().join("profile");
        let logs_dir = dir.path().join("logs");
        std::fs::create_dir_all(&profile_root).unwrap();
        std::fs::create_dir_all(&logs_dir).unwrap();
        let score_db_path = profile_root.join("score.db");
        let network_db_path = profile_root.join("network.db");
        let _score_db = {
            let mut conn = rusqlite::Connection::open(&score_db_path).unwrap();
            crate::storage::common::configure_connection(&conn).unwrap();
            crate::storage::migration::run_migrations(
                &mut conn,
                crate::storage::migration::SCORE_MIGRATIONS,
            )
            .unwrap();
            ScoreDatabase::from_connection(conn)
        };
        let mut net = {
            let mut conn = rusqlite::Connection::open(&network_db_path).unwrap();
            crate::storage::common::configure_connection(&conn).unwrap();
            crate::storage::migration::run_migrations(
                &mut conn,
                crate::storage::migration::NETWORK_MIGRATIONS,
            )
            .unwrap();
            NetworkDatabase::from_connection(conn)
        };

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_url = format!("http://{}", listener.local_addr().unwrap());

        let mut provider = IrProviderConfig::bmz_ir();
        provider.provider_key = "bmz-test".into();
        provider.base_url = base_url.clone();
        provider.enabled = true;
        let ir_config = IrConfig {
            primary_provider: String::new(),
            providers: vec![provider],
            ..IrConfig::default()
        };
        save_credentials(
            &profile_root,
            &IrStoredCredentials {
                provider: "bmz-test".into(),
                origin: credential_origin(&base_url).unwrap(),
                account_id: "acc1".into(),
                display_name: "Tester".into(),
                access_token: "token-1".into(),
                refresh_token: String::new(),
                expires_at: None,
            },
        )
        .unwrap();

        let sha = [0x33u8; 32];
        let sha_hex = "33".repeat(32);
        let local_score_id = 303;
        let payload_json = match kind {
            IrJobKind::Score => sample_score_submission_json(&sha_hex, "idem-devkey-score"),
            IrJobKind::Attestation => {
                serde_json::json!({ "remote_score_id": "remote-303" }).to_string()
            }
            _ => unreachable!(),
        };
        let job_id = net
            .enqueue_ir_score_job(&NewIrScoreJob {
                provider: "bmz-test".into(),
                account_id: "acc1".into(),
                kind,
                local_score_id,
                chart_sha256: sha,
                ln_policy: LnScorePolicy::AutoLn,
                payload_json,
                now: 100,
            })
            .unwrap();
        net.conn()
            .execute(
                "UPDATE ir_score_jobs
                 SET status = 'failed', attempt_count = 3, next_attempt_at = 100, last_error = '503'
                 WHERE id = ?1",
                [job_id],
            )
            .unwrap();

        let request_lines: Arc<StdMutex<Vec<String>>> = Arc::new(StdMutex::new(Vec::new()));
        let server_lines = Arc::clone(&request_lines);
        let server_net_path = network_db_path.clone();
        let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();

        let server = tokio::spawn(async move {
            loop {
                let accept = tokio::select! {
                    _ = &mut stop_rx => break,
                    res = listener.accept() => res,
                };
                let (mut stream, _) = accept.unwrap();
                let mut raw = Vec::new();
                let mut buf = [0u8; 4096];
                let mut content_length = 0usize;
                let mut header_end = None;
                loop {
                    let n = stream.read(&mut buf).await.unwrap();
                    if n == 0 {
                        break;
                    }
                    raw.extend_from_slice(&buf[..n]);
                    if header_end.is_none()
                        && let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n")
                    {
                        header_end = Some(pos + 4);
                        let headers = String::from_utf8_lossy(&raw[..pos]);
                        for line in headers.lines() {
                            if let Some((k, v)) = line.split_once(':')
                                && k.eq_ignore_ascii_case("content-length")
                            {
                                content_length = v.trim().parse().unwrap_or(0);
                            }
                        }
                    }
                    if let Some(end) = header_end
                        && raw.len() >= end + content_length
                    {
                        break;
                    }
                }
                let request_line = header_end
                    .map(|end| {
                        String::from_utf8_lossy(&raw[..end])
                            .lines()
                            .next()
                            .unwrap_or_default()
                            .to_owned()
                    })
                    .unwrap_or_default();
                server_lines.lock().unwrap().push(request_line.clone());

                if request_line.starts_with("POST /api/v1/device-keys") {
                    // While awaiting device key registration, delete or pause the target score
                    // from another DB connection before returning 200 OK for the key registration.
                    let mut concurrent_net = NetworkDatabase::open(&server_net_path).unwrap();
                    if confirm_delete {
                        concurrent_net
                            .cancel_unsent_ir_jobs_for_local_scores(&[local_score_id])
                            .unwrap();
                    } else {
                        concurrent_net.prepare_delete_local_scores(&[local_score_id]).unwrap();
                    }
                    let body = r#"{"id":"dev-key-1"}"#;
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    stream.write_all(response.as_bytes()).await.unwrap();
                } else {
                    let body = r#"{"accepted":true,"score_id":"unexpected","best_updated":true}"#;
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    stream.write_all(response.as_bytes()).await.unwrap();
                }
            }
        });

        let report = sync_pending_ir_jobs(
            &mut net,
            &score_db_path,
            &profile_root,
            &logs_dir,
            &ir_config,
            500,
            10,
            true,
            IrSyncThrottle::none(),
        )
        .await
        .unwrap();

        let _ = stop_tx.send(());
        server.await.unwrap();

        let lines = request_lines.lock().unwrap();
        assert_eq!(
            lines.iter().filter(|l| l.starts_with("POST /api/v1/device-keys")).count(),
            1,
            "expected exactly one device key registration request, got: {lines:?}"
        );
        assert!(
            lines.iter().all(|l| !l.starts_with("POST /api/v1/scores")),
            "score/attestation submission must not be sent after deletion during device key registration; got: {lines:?}"
        );
        assert_eq!(report.submitted, 0);
        assert_eq!(report.failed, 0);

        if confirm_delete {
            let count: i64 = net
                .conn()
                .query_row("SELECT COUNT(*) FROM ir_score_jobs WHERE id = ?1", [job_id], |r| {
                    r.get(0)
                })
                .unwrap();
            assert_eq!(count, 0);
            assert!(net.is_local_score_deleted(local_score_id).unwrap());
        } else {
            let (status, attempts): (String, i64) = net
                .conn()
                .query_row(
                    "SELECT status, attempt_count FROM ir_score_jobs WHERE id = ?1",
                    [job_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap();
            assert_eq!(status, "failed");
            assert_eq!(attempts, 3);
            assert!(net.is_local_score_delete_pending(local_score_id).unwrap());
        }
    }

    #[tokio::test]
    async fn score_deleted_during_device_key_registration_is_never_submitted() {
        run_delete_during_device_key_registration_case(IrJobKind::Score, true).await;
    }

    #[tokio::test]
    async fn score_paused_during_device_key_registration_is_released_and_never_submitted() {
        run_delete_during_device_key_registration_case(IrJobKind::Score, false).await;
    }

    #[tokio::test]
    async fn attestation_deleted_during_device_key_registration_is_never_submitted() {
        run_delete_during_device_key_registration_case(IrJobKind::Attestation, true).await;
    }

    #[tokio::test]
    async fn attestation_paused_during_device_key_registration_is_released_and_never_submitted() {
        run_delete_during_device_key_registration_case(IrJobKind::Attestation, false).await;
    }

    /// Serves `/login` with `login` and every other request with `score`, recording each request line.
    async fn spawn_bms_ir_server(
        login: (&'static str, String),
        score: &'static str,
    ) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>, tokio::task::JoinHandle<()>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_url = format!("http://{}", listener.local_addr().unwrap());
        let requests: std::sync::Arc<std::sync::Mutex<Vec<String>>> = Default::default();
        let seen = std::sync::Arc::clone(&requests);
        let server = tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut buf = vec![0u8; 65_536];
                let read = stream.read(&mut buf).await.unwrap();
                let line = String::from_utf8_lossy(&buf[..read])
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .to_owned();
                let (status, body) = if line.contains("/login") {
                    (login.0, login.1.clone())
                } else {
                    ("200 OK", score.to_owned())
                };
                seen.lock().unwrap().push(line);
                let response = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(response.as_bytes()).await.unwrap();
            }
        });
        (base_url, requests, server)
    }

    /// A BMS-IR score of the given rule, valid for queueing and sending.
    fn bms_ir_score_payload(rule_mode: &str) -> IrScoreSubmission {
        let mut payload: IrScoreSubmission =
            serde_json::from_str(&sample_score_submission_json(&"33".repeat(32), "idem-score"))
                .unwrap();
        payload.chart.mode = "7K".into();
        payload.chart.source_format = "bms".into();
        payload.chart.ln_profile = Default::default();
        payload.chart.kaleid = bmz_chart::kaleid::KaleidProvenance::imported();
        payload.rule.rule_mode = rule_mode.into();
        payload.rule.effective_ln_mode = crate::ir::types::IrEffectiveLnMode::Ln;
        payload.rule.judge_algorithm = "bmz_v1".into();
        payload.rule.scoring = "bms_ex_score_v1".into();
        payload.rule.gauge = "Normal".into();
        payload.result.clear = "Normal".into();
        payload.result.judges.fast.pgreat = 1;
        payload.result.pass_notes = Some(1);
        if rule_mode == "Lr2" {
            for (key, value) in [
                ("arrange_1p", serde_json::json!("normal")),
                ("arrange_2p", serde_json::json!("normal")),
                ("double_option", serde_json::json!("off")),
                ("applied_double_option", serde_json::json!("off")),
                ("freq_semitones", serde_json::json!(0)),
                ("constant_used", serde_json::json!(false)),
                ("g_battle", serde_json::json!(false)),
            ] {
                payload.play_options.insert(key.to_string(), value);
            }
        }
        payload
    }

    /// Opens the score and network databases of a profile, as the sync reads them.
    fn open_sync_databases(profile_root: &std::path::Path) -> NetworkDatabase {
        {
            let mut conn = rusqlite::Connection::open(profile_root.join("score.db")).unwrap();
            crate::storage::common::configure_connection(&conn).unwrap();
            crate::storage::migration::run_migrations(
                &mut conn,
                crate::storage::migration::SCORE_MIGRATIONS,
            )
            .unwrap();
        }
        let mut conn = rusqlite::Connection::open(profile_root.join("network.db")).unwrap();
        crate::storage::common::configure_connection(&conn).unwrap();
        crate::storage::migration::run_migrations(
            &mut conn,
            crate::storage::migration::NETWORK_MIGRATIONS,
        )
        .unwrap();
        NetworkDatabase::from_connection(conn)
    }

    /// A saved BMS-IR login for `player_id` on `base_url`, and the config that sends to it.
    fn save_bms_ir_login(
        profile_root: &std::path::Path,
        base_url: &str,
        player_id: &str,
    ) -> IrConfig {
        let mut provider = IrProviderConfig::bms_ir();
        provider.provider_key = crate::ir::bms_ir::BMS_IR_PROVIDER.to_string();
        provider.base_url = base_url.to_string();
        provider.account_id = player_id.to_string();
        provider.enabled = true;
        save_credentials(
            profile_root,
            &IrStoredCredentials {
                provider: provider.provider_key.clone(),
                origin: credential_origin(base_url).unwrap(),
                account_id: player_id.to_string(),
                display_name: String::new(),
                access_token: "game-token".into(),
                refresh_token: String::new(),
                expires_at: None,
            },
        )
        .unwrap();
        IrConfig {
            primary_provider: String::new(),
            providers: vec![provider],
            ..IrConfig::default()
        }
    }

    #[tokio::test]
    async fn a_capability_lookup_failure_keeps_the_lr2_job_for_retry() {
        let dir = tempfile::tempdir().unwrap();
        let profile_root = dir.path().join("profile");
        let logs_dir = dir.path().join("logs");
        std::fs::create_dir_all(&profile_root).unwrap();
        std::fs::create_dir_all(&logs_dir).unwrap();
        let mut net = open_sync_databases(&profile_root);
        let (base_url, requests, server) = spawn_bms_ir_server(
            ("500 Internal Server Error", r#"{"ok":false}"#.to_owned()),
            r#"{"accepted":true,"score_id":"remote-1","best_updated":true}"#,
        )
        .await;
        let player_id = "7700301";
        let ir_config = save_bms_ir_login(&profile_root, &base_url, player_id);
        let payload = bms_ir_score_payload("Lr2");
        crate::ir::bms_ir::ensure_score_payload_supported(&payload).unwrap();
        let job_id = net
            .enqueue_ir_score_job(&NewIrScoreJob {
                provider: crate::ir::bms_ir::BMS_IR_PROVIDER.to_string(),
                account_id: player_id.to_string(),
                kind: IrJobKind::Score,
                local_score_id: 101,
                chart_sha256: [0x33u8; 32],
                ln_policy: LnScorePolicy::ForceLn,
                payload_json: serde_json::to_string(&payload).unwrap(),
                now: 100,
            })
            .unwrap();

        let report = sync_pending_ir_jobs(
            &mut net,
            &profile_root.join("score.db"),
            &profile_root,
            &logs_dir,
            &ir_config,
            500,
            10,
            true,
            IrSyncThrottle::none(),
        )
        .await
        .unwrap();
        server.abort();

        let requests = requests.lock().unwrap();
        let (status, next_attempt_at): (String, i64) = net
            .conn()
            .query_row(
                "SELECT status, next_attempt_at FROM ir_score_jobs WHERE id = ?1",
                [job_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(report.submitted, 0);
        // A rejected job is also stored as failed, but it is never retried on its own.
        assert_eq!(status, "failed");
        assert!(
            next_attempt_at < crate::storage::network_db::IR_JOB_NO_AUTO_RETRY_AT,
            "{next_attempt_at}"
        );
        // Only the capability lookup was asked; the score itself was never sent.
        assert!(!requests.is_empty());
        assert!(requests.iter().all(|line| line.contains("/login")), "{requests:?}");
    }

    #[tokio::test]
    async fn other_rule_jobs_are_sent_without_a_capability_lookup() {
        let dir = tempfile::tempdir().unwrap();
        let profile_root = dir.path().join("profile");
        let logs_dir = dir.path().join("logs");
        std::fs::create_dir_all(&profile_root).unwrap();
        std::fs::create_dir_all(&logs_dir).unwrap();
        let mut net = open_sync_databases(&profile_root);
        // A login would fail, so a lookup made for this job would keep it from being sent.
        let (base_url, requests, server) = spawn_bms_ir_server(
            ("500 Internal Server Error", r#"{"ok":false}"#.to_owned()),
            r#"{"accepted":true,"score_id":"remote-1","best_updated":true}"#,
        )
        .await;
        let player_id = "7700302";
        let ir_config = save_bms_ir_login(&profile_root, &base_url, player_id);
        let payload = bms_ir_score_payload("Beatoraja");
        net.enqueue_ir_score_job(&NewIrScoreJob {
            provider: crate::ir::bms_ir::BMS_IR_PROVIDER.to_string(),
            account_id: player_id.to_string(),
            kind: IrJobKind::Score,
            local_score_id: 102,
            chart_sha256: [0x33u8; 32],
            ln_policy: LnScorePolicy::ForceLn,
            payload_json: serde_json::to_string(&payload).unwrap(),
            now: 100,
        })
        .unwrap();

        let report = sync_pending_ir_jobs(
            &mut net,
            &profile_root.join("score.db"),
            &profile_root,
            &logs_dir,
            &ir_config,
            500,
            10,
            true,
            IrSyncThrottle::none(),
        )
        .await
        .unwrap();
        server.abort();

        let requests = requests.lock().unwrap();
        assert_eq!(report.submitted, 1, "{requests:?}");
        assert_eq!(requests.len(), 1, "{requests:?}");
        assert!(requests[0].contains("/api/bmz-player/v1/score"), "{requests:?}");
        let session = crate::ir::bms_ir::RankingSession::current(&base_url, player_id).unwrap();
        assert!(!session.is_known());
    }
}
