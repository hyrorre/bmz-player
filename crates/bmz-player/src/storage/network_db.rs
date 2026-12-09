use std::path::Path;

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params, params_from_iter};

use super::common::{configure_connection, hash_to_hex, hex_to_hash};
use crate::ln_policy::LnScorePolicy;

const SUCCEEDED_IR_SCORE_JOB_RETENTION_SECONDS: i64 = 30 * 24 * 60 * 60;
const SUCCEEDED_IR_SCORE_JOB_RETAIN_RECENT_COUNT: u32 = 500;
/// 恒久拒否されたjobの `next_attempt_at`（9999-12-31T23:59:59Z）。自動再試行はここに届かない。
pub const IR_JOB_NO_AUTO_RETRY_AT: i64 = 253_402_300_799;
pub(crate) const IR_JOB_SENDING_STALE_AFTER_SECONDS: i64 = 300;
/// rianIR の結果不明ジョブを識別する `last_error` マーカー。
/// 自動同期・一括再送・期限切れ `sending` 回収から除外し、個別の明示的再送だけを許可する。
pub(crate) const RIAN_UNKNOWN_OUTCOME_MARKER: &str =
    "rianIR submission outcome is unknown; automatic retry stopped";

/// `claim_*` で獲得した `sending` 行の所有権チェック用トークン。
///
/// スキーマ変更なしで lease の更新時刻と試行回数を保持し、lease 期限切れ後に
/// 別 worker が再 claim したジョブへの重複送信や状態上書きを防ぐ。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct IrSendingLease {
    pub(crate) updated_at: i64,
    pub(crate) attempt_count: u32,
}

pub struct NetworkDatabase {
    conn: Connection,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IrScoreJobStatus {
    NotCleared,
    Ineligible,
    NoChange,
    Pending,
    Sending,
    Succeeded,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaimedJobDeleteState {
    /// Job still exists and is neither paused nor deleted locally.
    Active,
    /// Local score deletion is paused in Phase 1 (`state = 'pending'`).
    PausedPendingDelete,
    /// Local score deletion is confirmed (`state = 'confirmed'`) or the job row was deleted.
    Deleted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IrBackfillResendOutcome {
    Enqueued,
    AlreadyPending,
    Busy,
    PayloadUnavailable,
    NeedsPayload,
}

mod bokutachi;
mod model;
mod operations;
mod rows;

pub use model::{
    BmzRivalScoreIdentity, IrJobKind, IrJobRetryFilter, IrLocalScoreCleanupReport,
    IrRivalScoreCacheState, IrRivalScoreRecord, IrScoreBatchClaim, IrScoreJobBacklog,
    IrScoreJobListFilter, IrScoreJobRecord, IrScoreJobStatusCounts, IrScoreJobSummary,
    IrSubmittedScoreLink, NewIrScoreJob, NewIrScoreSubmission,
};

#[cfg(test)]
#[path = "network_db/tests.rs"]
mod tests;
