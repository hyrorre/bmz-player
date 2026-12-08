use std::collections::HashSet;
use std::path::Path;

use anyhow::Result;
use bmz_core::clear::ClearType;
use rusqlite::{Connection, TransactionBehavior, params, params_from_iter};

use super::{ScoreDatabase, ScoreKey, hash_to_hex};
use crate::storage::network_db::NetworkDatabase;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChartScoreDeleteScope {
    /// Only the selected score bucket (`chart_sha256`, `ln_policy`, `double_option`, `rule_mode`).
    CurrentBucket(ScoreKey),
    /// All score buckets for the chart's SHA-256.
    AllBuckets { chart_sha256: [u8; 32] },
}

impl ChartScoreDeleteScope {
    pub fn chart_sha256(self) -> [u8; 32] {
        match self {
            Self::CurrentBucket(key) => key.chart_sha256,
            Self::AllBuckets { chart_sha256 } => chart_sha256,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChartScoreDeletePreview {
    pub best_bucket_count: u32,
    pub normal_history_count: u32,
    pub course_stage_history_count: u32,
    pub replay_slot_count: u32,
    pub unrecorded_play_count: u32,
    pub normal_history_ids: Vec<i64>,
    pub best_ex_score: Option<u32>,
    pub best_clear_type: Option<ClearType>,
    pub total_play_count: u32,
}

impl ChartScoreDeletePreview {
    pub fn has_anything_to_delete(&self) -> bool {
        self.best_bucket_count > 0
            || self.normal_history_count > 0
            || self.replay_slot_count > 0
            || self.unrecorded_play_count > 0
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChartScoreDeleteResult {
    pub deleted_best_buckets: u32,
    pub deleted_history_ids: Vec<i64>,
    pub deleted_replay_slots: u32,
    pub deleted_unrecorded_plays: u32,
    pub unreferenced_replay_paths: Vec<String>,
}

/// Outcome of deleting local chart scores together with cancelling unsent IR jobs.
#[derive(Debug)]
pub struct LocalChartScoreDeletionOutcome {
    pub result: ChartScoreDeleteResult,
    /// Set if any newly discovered history IDs failed to synchronize into `network.db`.
    /// Those IDs remain persisted in `score.db`'s `deleted_score_history_ids` outbox and
    /// will be cancelled before the next IR sync, but the UI must not report clean success.
    pub ir_sync_error: Option<String>,
}

/// Delete local chart scores and cancel corresponding unsent/in-flight IR jobs safely across
/// `score.db` and `network.db` using a recoverable two-phase commit protocol:
///
/// 1. Preview target history IDs without mutating `score.db`.
/// 2. Phase 1 (`network.db`): insert `'pending'` pause markers into `ir_deleted_local_scores`
///    *without* physically deleting any `ir_score_jobs` rows. If `network.db` fails, abort
///    without touching `score.db`.
/// 3. Phase 2 (`score.db`): delete local records and persist `deleted_score_history_ids` outbox
///    atomically in a single transaction. If `score.db` fails, remove the `'pending'` markers so
///    all original IR jobs (status, `attempt_count`, payload) remain intact and resumable.
/// 4. Phase 3 (`network.db`): promote deleted IDs to `'confirmed'` and physically delete
///    unfinished single-chart IR jobs, releasing any unneeded `'pending'` markers, then clear the
///    `score.db` outbox. Any Phase 3 error leaves the durable outbox in place and surfaces
///    `ir_sync_error` so the UI warns instead of reporting clean success.
pub fn execute_local_chart_score_deletion(
    score_db: &mut ScoreDatabase,
    network_db: &mut NetworkDatabase,
    scope: ChartScoreDeleteScope,
) -> Result<LocalChartScoreDeletionOutcome> {
    let preview = score_db.preview_chart_score_deletion(scope)?;
    let prepared_ids = preview.normal_history_ids;
    if !prepared_ids.is_empty() {
        network_db.prepare_delete_local_scores(&prepared_ids)?;
    }

    let result = match score_db.delete_chart_scores(scope) {
        Ok(result) => result,
        Err(error) => {
            if !prepared_ids.is_empty() {
                let _ = network_db.abort_pending_delete_local_scores(&prepared_ids);
            }
            return Err(error);
        }
    };

    let deleted_set: HashSet<i64> = result.deleted_history_ids.iter().copied().collect();
    let unremoved_prepared: Vec<i64> =
        prepared_ids.iter().copied().filter(|id| !deleted_set.contains(id)).collect();
    if !unremoved_prepared.is_empty() {
        let _ = network_db.abort_pending_delete_local_scores(&unremoved_prepared);
    }

    if !result.deleted_history_ids.is_empty()
        && let Err(error) =
            network_db.cancel_unsent_ir_jobs_for_local_scores(&result.deleted_history_ids)
    {
        return Ok(LocalChartScoreDeletionOutcome {
            result,
            ir_sync_error: Some(format!("{error:#}")),
        });
    }

    if !result.deleted_history_ids.is_empty()
        && let Err(error) =
            score_db.acknowledge_deleted_score_history_ids(&result.deleted_history_ids)
    {
        tracing::warn!(
            %error,
            "failed to clear acknowledged deleted_score_history_ids outbox rows"
        );
    }

    Ok(LocalChartScoreDeletionOutcome { result, ir_sync_error: None })
}

/// Reconcile incomplete two-phase local score deletions between `score.db` and `network.db` before
/// claiming IR jobs:
///
/// - Any ID recorded in `score.db`'s `deleted_score_history_ids` outbox was committed in
///   `score.db`: confirm it in `network.db`, physically delete unfinished single-chart IR jobs,
///   and clear the outbox.
/// - Any `'pending'` pause marker remaining in `network.db`'s `ir_deleted_local_scores` is
///   checked against `score.db.score_history`: if the row still exists, the crash happened before
///   `score.db` committed, so the `'pending'` marker is removed and the original IR job is
///   restored intact; if the row is gone, the deletion is confirmed and unfinished jobs are
///   physically deleted.
pub fn reconcile_deleted_local_scores_with_network_db(
    network_db: &mut NetworkDatabase,
    score_db_path: &Path,
) -> Result<u32> {
    if !score_db_path.is_file() {
        return Ok(0);
    }
    let mut score_db = ScoreDatabase::open(score_db_path)?;
    let mut total_cancelled = 0u32;

    let outbox_ids = score_db.pending_deleted_score_history_ids()?;
    if !outbox_ids.is_empty() {
        let cancelled = network_db.cancel_unsent_ir_jobs_for_local_scores(&outbox_ids)?;
        total_cancelled = total_cancelled.saturating_add(cancelled);
        if let Err(error) = score_db.acknowledge_deleted_score_history_ids(&outbox_ids) {
            tracing::warn!(
                %error,
                "reconciled deleted local scores in network.db but failed to clear score.db outbox"
            );
        }
    }

    let pending_in_net = network_db.pending_delete_local_score_ids()?;
    if !pending_in_net.is_empty() {
        let alive_in_score_db = score_db.existing_score_history_ids(&pending_in_net)?;
        let (still_alive, committed_gone): (Vec<i64>, Vec<i64>) =
            pending_in_net.into_iter().partition(|id| alive_in_score_db.contains(id));
        if !still_alive.is_empty() {
            network_db.abort_pending_delete_local_scores(&still_alive)?;
        }
        if !committed_gone.is_empty() {
            let cancelled = network_db.cancel_unsent_ir_jobs_for_local_scores(&committed_gone)?;
            total_cancelled = total_cancelled.saturating_add(cancelled);
        }
    }

    Ok(total_cancelled)
}

impl ScoreDatabase {
    /// Summarize what would be removed by [`Self::delete_chart_scores`] for the confirmation UI.
    pub fn preview_chart_score_deletion(
        &self,
        scope: ChartScoreDeleteScope,
    ) -> Result<ChartScoreDeletePreview> {
        let mut preview = ChartScoreDeletePreview::default();
        let sha_hex = hash_to_hex(&scope.chart_sha256());

        match scope {
            ChartScoreDeleteScope::CurrentBucket(key) => {
                let ln = key.ln_policy.as_str();
                let dbl = key.double_option.as_str();
                let rule = key.rule_mode.as_str();

                let mut stmt = self.conn.prepare(
                    "SELECT clear_type, ex_score, play_count
                     FROM score_best
                     WHERE chart_sha256 = ?1
                       AND ln_policy = ?2
                       AND double_option = ?3
                       AND rule_mode = ?4",
                )?;
                let best_rows = stmt.query_map(params![sha_hex, ln, dbl, rule], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?, row.get::<_, i64>(2)?))
                })?;
                for row in best_rows {
                    let (clear_str, ex_score, play_count) = row?;
                    preview.best_bucket_count = preview.best_bucket_count.saturating_add(1);
                    let ex = ex_score.max(0) as u32;
                    preview.best_ex_score =
                        Some(preview.best_ex_score.map_or(ex, |current| current.max(ex)));
                    if let Some(clear) = ClearType::from_label(&clear_str) {
                        preview.best_clear_type = Some(match preview.best_clear_type {
                            Some(current) if (current as u8) >= (clear as u8) => current,
                            _ => clear,
                        });
                    }
                    preview.total_play_count =
                        preview.total_play_count.saturating_add(play_count.max(0) as u32);
                }

                let mut hist_stmt = self.conn.prepare(
                    "SELECT id, course_score_id
                     FROM score_history
                     WHERE chart_sha256 = ?1
                       AND ln_policy = ?2
                       AND double_option = ?3
                       AND rule_mode = ?4
                     ORDER BY id",
                )?;
                let hist_rows = hist_stmt.query_map(params![sha_hex, ln, dbl, rule], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, Option<i64>>(1)?))
                })?;
                for row in hist_rows {
                    let (id, course_score_id) = row?;
                    if course_score_id.is_some() {
                        preview.course_stage_history_count =
                            preview.course_stage_history_count.saturating_add(1);
                    } else {
                        preview.normal_history_ids.push(id);
                    }
                }
                preview.normal_history_count = preview.normal_history_ids.len() as u32;

                preview.replay_slot_count = self.conn.query_row(
                    "SELECT COUNT(*) FROM replay_slots
                     WHERE chart_sha256 = ?1
                       AND ln_policy = ?2
                       AND double_option = ?3
                       AND rule_mode = ?4",
                    params![sha_hex, ln, dbl, rule],
                    |row| row.get::<_, i64>(0),
                )? as u32;

                preview.unrecorded_play_count = self.conn.query_row(
                    "SELECT COUNT(*) FROM score_unrecorded_plays
                     WHERE chart_sha256 = ?1
                       AND ln_policy = ?2
                       AND double_option = ?3
                       AND rule_mode = ?4",
                    params![sha_hex, ln, dbl, rule],
                    |row| row.get::<_, i64>(0),
                )? as u32;
            }
            ChartScoreDeleteScope::AllBuckets { .. } => {
                let mut stmt = self.conn.prepare(
                    "SELECT clear_type, ex_score, play_count
                     FROM score_best
                     WHERE chart_sha256 = ?1",
                )?;
                let best_rows = stmt.query_map(params![sha_hex], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?, row.get::<_, i64>(2)?))
                })?;
                for row in best_rows {
                    let (clear_str, ex_score, play_count) = row?;
                    preview.best_bucket_count = preview.best_bucket_count.saturating_add(1);
                    let ex = ex_score.max(0) as u32;
                    preview.best_ex_score =
                        Some(preview.best_ex_score.map_or(ex, |current| current.max(ex)));
                    if let Some(clear) = ClearType::from_label(&clear_str) {
                        preview.best_clear_type = Some(match preview.best_clear_type {
                            Some(current) if (current as u8) >= (clear as u8) => current,
                            _ => clear,
                        });
                    }
                    preview.total_play_count =
                        preview.total_play_count.saturating_add(play_count.max(0) as u32);
                }

                let mut hist_stmt = self.conn.prepare(
                    "SELECT id, course_score_id
                     FROM score_history
                     WHERE chart_sha256 = ?1
                     ORDER BY id",
                )?;
                let hist_rows = hist_stmt.query_map(params![sha_hex], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, Option<i64>>(1)?))
                })?;
                for row in hist_rows {
                    let (id, course_score_id) = row?;
                    if course_score_id.is_some() {
                        preview.course_stage_history_count =
                            preview.course_stage_history_count.saturating_add(1);
                    } else {
                        preview.normal_history_ids.push(id);
                    }
                }
                preview.normal_history_count = preview.normal_history_ids.len() as u32;

                preview.replay_slot_count = self.conn.query_row(
                    "SELECT COUNT(*) FROM replay_slots WHERE chart_sha256 = ?1",
                    params![sha_hex],
                    |row| row.get::<_, i64>(0),
                )? as u32;

                preview.unrecorded_play_count = self.conn.query_row(
                    "SELECT COUNT(*) FROM score_unrecorded_plays WHERE chart_sha256 = ?1",
                    params![sha_hex],
                    |row| row.get::<_, i64>(0),
                )? as u32;
            }
        }

        Ok(preview)
    }

    /// Delete local single-chart records for the chosen scope in a single transaction.
    ///
    /// Cumulative player statistics, course scores, course stage history rows
    /// (`course_score_id IS NOT NULL`), other charts, and out-of-scope buckets are preserved.
    /// Returns replay paths that are no longer referenced by any remaining row in the database.
    pub fn delete_chart_scores(
        &mut self,
        scope: ChartScoreDeleteScope,
    ) -> Result<ChartScoreDeleteResult> {
        let sha_hex = hash_to_hex(&scope.chart_sha256());
        let deleted_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_secs() as i64);
        let tx = self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut replay_candidates = HashSet::new();
        let mut deleted_history_ids = Vec::new();

        let (deleted_best_buckets, deleted_replay_slots, deleted_unrecorded_plays) = match scope {
            ChartScoreDeleteScope::CurrentBucket(key) => {
                let ln = key.ln_policy.as_str();
                let dbl = key.double_option.as_str();
                let rule = key.rule_mode.as_str();

                {
                    let mut stmt = tx.prepare(
                        "SELECT id, replay_path
                         FROM score_history
                         WHERE chart_sha256 = ?1
                           AND ln_policy = ?2
                           AND double_option = ?3
                           AND rule_mode = ?4
                           AND course_score_id IS NULL
                         ORDER BY id",
                    )?;
                    let rows = stmt.query_map(params![sha_hex, ln, dbl, rule], |row| {
                        Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
                    })?;
                    for row in rows {
                        let (id, replay_path) = row?;
                        deleted_history_ids.push(id);
                        if !replay_path.is_empty() {
                            replay_candidates.insert(replay_path);
                        }
                    }
                }
                collect_replay_paths(
                    &tx,
                    "SELECT replay_path FROM score_best
                     WHERE chart_sha256 = ?1
                       AND ln_policy = ?2
                       AND double_option = ?3
                       AND rule_mode = ?4
                       AND replay_path != ''",
                    params![sha_hex, ln, dbl, rule],
                    &mut replay_candidates,
                )?;
                collect_replay_paths(
                    &tx,
                    "SELECT replay_path FROM replay_slots
                     WHERE chart_sha256 = ?1
                       AND ln_policy = ?2
                       AND double_option = ?3
                       AND rule_mode = ?4
                       AND replay_path != ''",
                    params![sha_hex, ln, dbl, rule],
                    &mut replay_candidates,
                )?;

                let deleted_slots = tx.execute(
                    "DELETE FROM replay_slots
                     WHERE chart_sha256 = ?1
                       AND ln_policy = ?2
                       AND double_option = ?3
                       AND rule_mode = ?4",
                    params![sha_hex, ln, dbl, rule],
                )? as u32;
                let deleted_bests = tx.execute(
                    "DELETE FROM score_best
                     WHERE chart_sha256 = ?1
                       AND ln_policy = ?2
                       AND double_option = ?3
                       AND rule_mode = ?4",
                    params![sha_hex, ln, dbl, rule],
                )? as u32;
                let deleted_unrecorded = tx.execute(
                    "DELETE FROM score_unrecorded_plays
                     WHERE chart_sha256 = ?1
                       AND ln_policy = ?2
                       AND double_option = ?3
                       AND rule_mode = ?4",
                    params![sha_hex, ln, dbl, rule],
                )? as u32;
                tx.execute(
                    "DELETE FROM score_history
                     WHERE chart_sha256 = ?1
                       AND ln_policy = ?2
                       AND double_option = ?3
                       AND rule_mode = ?4
                       AND course_score_id IS NULL",
                    params![sha_hex, ln, dbl, rule],
                )?;
                tx.execute(
                    "DELETE FROM imported_best_updates
                     WHERE target_kind = 'chart'
                       AND target_hash = ?1
                       AND ln_policy = ?2
                       AND rule_mode = ?3",
                    params![sha_hex, ln, rule],
                )?;

                (deleted_bests, deleted_slots, deleted_unrecorded)
            }
            ChartScoreDeleteScope::AllBuckets { .. } => {
                {
                    let mut stmt = tx.prepare(
                        "SELECT id, replay_path
                         FROM score_history
                         WHERE chart_sha256 = ?1
                           AND course_score_id IS NULL
                         ORDER BY id",
                    )?;
                    let rows = stmt.query_map(params![sha_hex], |row| {
                        Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
                    })?;
                    for row in rows {
                        let (id, replay_path) = row?;
                        deleted_history_ids.push(id);
                        if !replay_path.is_empty() {
                            replay_candidates.insert(replay_path);
                        }
                    }
                }
                collect_replay_paths(
                    &tx,
                    "SELECT replay_path FROM score_best
                     WHERE chart_sha256 = ?1 AND replay_path != ''",
                    params![sha_hex],
                    &mut replay_candidates,
                )?;
                collect_replay_paths(
                    &tx,
                    "SELECT replay_path FROM replay_slots
                     WHERE chart_sha256 = ?1 AND replay_path != ''",
                    params![sha_hex],
                    &mut replay_candidates,
                )?;

                let deleted_slots = tx
                    .execute("DELETE FROM replay_slots WHERE chart_sha256 = ?1", params![sha_hex])?
                    as u32;
                let deleted_bests = tx
                    .execute("DELETE FROM score_best WHERE chart_sha256 = ?1", params![sha_hex])?
                    as u32;
                let deleted_unrecorded = tx.execute(
                    "DELETE FROM score_unrecorded_plays WHERE chart_sha256 = ?1",
                    params![sha_hex],
                )? as u32;
                tx.execute(
                    "DELETE FROM score_history
                     WHERE chart_sha256 = ?1 AND course_score_id IS NULL",
                    params![sha_hex],
                )?;
                tx.execute(
                    "DELETE FROM imported_best_updates
                     WHERE target_kind = 'chart' AND target_hash = ?1",
                    params![sha_hex],
                )?;

                (deleted_bests, deleted_slots, deleted_unrecorded)
            }
        };

        let mut unreferenced_replay_paths = Vec::new();
        for path in replay_candidates {
            if !replay_path_is_referenced(&tx, &path)? {
                unreferenced_replay_paths.push(path);
            }
        }
        unreferenced_replay_paths.sort();

        if !deleted_history_ids.is_empty() {
            let mut record_deleted = tx.prepare_cached(
                "INSERT OR IGNORE INTO deleted_score_history_ids (local_score_id, deleted_at)
                 VALUES (?1, ?2)",
            )?;
            for &id in &deleted_history_ids {
                record_deleted.execute(params![id, deleted_at])?;
            }
        }

        tx.commit()?;
        Ok(ChartScoreDeleteResult {
            deleted_best_buckets,
            deleted_history_ids,
            deleted_replay_slots,
            deleted_unrecorded_plays,
            unreferenced_replay_paths,
        })
    }

    pub fn pending_deleted_score_history_ids(&self) -> Result<Vec<i64>> {
        let has_table: bool = self.conn.query_row(
            "SELECT EXISTS(
                SELECT 1 FROM sqlite_master
                WHERE type = 'table' AND name = 'deleted_score_history_ids'
            )",
            [],
            |row| row.get(0),
        )?;
        if !has_table {
            return Ok(Vec::new());
        }
        let mut stmt = self.conn.prepare(
            "SELECT local_score_id FROM deleted_score_history_ids ORDER BY local_score_id ASC",
        )?;
        let rows = stmt.query_map([], |row| row.get::<_, i64>(0))?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(Into::into)
    }

    pub fn acknowledge_deleted_score_history_ids(&mut self, ids: &[i64]) -> Result<()> {
        const DELETE_CHUNK_SIZE: usize = 500;
        if ids.is_empty() {
            return Ok(());
        }
        let tx = self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for chunk in ids.chunks(DELETE_CHUNK_SIZE) {
            let placeholders = std::iter::repeat_n("?", chunk.len()).collect::<Vec<_>>().join(", ");
            let sql = format!(
                "DELETE FROM deleted_score_history_ids WHERE local_score_id IN ({placeholders})"
            );
            tx.execute(&sql, params_from_iter(chunk.iter()))?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn existing_score_history_ids(&self, ids: &[i64]) -> Result<HashSet<i64>> {
        const QUERY_CHUNK_SIZE: usize = 500;
        let mut existing = HashSet::new();
        for chunk in ids.chunks(QUERY_CHUNK_SIZE) {
            let placeholders = std::iter::repeat_n("?", chunk.len()).collect::<Vec<_>>().join(", ");
            let sql = format!("SELECT id FROM score_history WHERE id IN ({placeholders})");
            let mut stmt = self.conn.prepare(&sql)?;
            let rows =
                stmt.query_map(params_from_iter(chunk.iter()), |row| row.get::<_, i64>(0))?;
            for row in rows {
                existing.insert(row?);
            }
        }
        Ok(existing)
    }
}

fn collect_replay_paths<P: rusqlite::Params>(
    conn: &Connection,
    sql: &str,
    params: P,
    out: &mut HashSet<String>,
) -> Result<()> {
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map(params, |row| row.get::<_, String>(0))?;
    for row in rows {
        let path = row?;
        if !path.is_empty() {
            out.insert(path);
        }
    }
    Ok(())
}

fn replay_path_is_referenced(conn: &Connection, replay_path: &str) -> Result<bool> {
    let referenced: i64 = conn.query_row(
        "SELECT
            EXISTS(SELECT 1 FROM score_history WHERE replay_path = ?1)
            OR EXISTS(SELECT 1 FROM score_best WHERE replay_path = ?1)
            OR EXISTS(SELECT 1 FROM replay_slots WHERE replay_path = ?1)
            OR EXISTS(SELECT 1 FROM course_replays WHERE replay_path = ?1)",
        params![replay_path],
        |row| row.get(0),
    )?;
    Ok(referenced != 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ln_policy::LnScorePolicy;
    use crate::select_options::DoubleOptionScoreBucket;
    use crate::storage::migration::{NETWORK_MIGRATIONS, SCORE_MIGRATIONS, run_migrations};
    use crate::storage::network_db::NetworkDatabase;
    use bmz_gameplay::rule::RuleMode;

    fn open_score_db() -> ScoreDatabase {
        let mut conn = Connection::open_in_memory().unwrap();
        crate::storage::common::configure_connection(&conn).unwrap();
        run_migrations(&mut conn, SCORE_MIGRATIONS).unwrap();
        ScoreDatabase::from_connection(conn)
    }

    fn open_network_db() -> NetworkDatabase {
        let mut conn = Connection::open_in_memory().unwrap();
        crate::storage::common::configure_connection(&conn).unwrap();
        run_migrations(&mut conn, NETWORK_MIGRATIONS).unwrap();
        NetworkDatabase::from_connection(conn)
    }

    fn insert_bucket_fixture(
        db: &ScoreDatabase,
        sha_hex: &str,
        ln: &str,
        dbl: &str,
        rule: &str,
        ex: i64,
        replay: &str,
        course_score_id: Option<i64>,
    ) -> i64 {
        db.conn
            .execute(
                "INSERT INTO score_history (
                    chart_sha256, ln_policy, double_option, rule_mode, played_at, clear_type,
                    gauge_type, total_notes, ex_score, bp, cb, max_combo,
                    fast_pgreat, slow_pgreat, fast_great, slow_great, fast_good, slow_good,
                    fast_bad, slow_bad, fast_poor, slow_poor, fast_empty_poor, slow_empty_poor,
                    arrange, arrange_2p, gauge_option, assist_mask, autoplay, replay_path,
                    course_score_id
                 ) VALUES (
                    ?1, ?2, ?3, ?4, 1000, 'Normal', 'Normal', 100, ?5, 5, 3, 50,
                    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
                    'Normal', 'Normal', 'Normal', 0, 0, ?6, ?7
                 )",
                params![sha_hex, ln, dbl, rule, ex, replay, course_score_id],
            )
            .unwrap();
        let history_id = db.conn.last_insert_rowid();
        db.conn
            .execute(
                "INSERT OR REPLACE INTO score_best (
                    chart_sha256, ln_policy, double_option, rule_mode, clear_type, gauge_type,
                    ex_score, bp, cb, max_combo,
                    fast_pgreat, slow_pgreat, fast_great, slow_great, fast_good, slow_good,
                    fast_bad, slow_bad, fast_poor, slow_poor, fast_empty_poor, slow_empty_poor,
                    played_at, replay_path, play_count, clear_count, best_score_history_id
                 ) VALUES (
                    ?1, ?2, ?3, ?4, 'Normal', 'Normal', ?5, 5, 3, 50,
                    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
                    1000, ?6, 2, 1, ?7
                 )",
                params![sha_hex, ln, dbl, rule, ex, replay, history_id],
            )
            .unwrap();
        db.conn
            .execute(
                "INSERT OR REPLACE INTO replay_slots (
                    chart_sha256, ln_policy, double_option, rule_mode, slot, rule,
                    replay_path, played_at, ex_score, bp, cb, max_combo
                 ) VALUES (?1, ?2, ?3, ?4, 0, 'SCORE', ?5, 1000, ?6, 5, 3, 50)",
                params![sha_hex, ln, dbl, rule, replay, ex],
            )
            .unwrap();
        db.conn
            .execute(
                "INSERT OR REPLACE INTO score_unrecorded_plays (
                    chart_sha256, ln_policy, double_option, rule_mode, played_at
                 ) VALUES (?1, ?2, ?3, ?4, 1000)",
                params![sha_hex, ln, dbl, rule],
            )
            .unwrap();
        history_id
    }

    #[test]
    fn delete_current_bucket_preserves_other_buckets_charts_stats_and_shared_course_replays() {
        let mut db = open_score_db();
        let sha_a = [0xAA; 32];
        let sha_b = [0xBB; 32];
        let sha_a_hex = hash_to_hex(&sha_a);
        let sha_b_hex = hash_to_hex(&sha_b);

        // Seed cumulative stats.
        db.conn
            .execute("UPDATE player_stats SET play_count = 42, clear_count = 30 WHERE id = 1", [])
            .unwrap();

        // Seed a course score and a shared course stage replay.
        db.conn
            .execute(
                "INSERT INTO course_scores (
                    course_hash, title, ex_score, max_ex_score, clear_type, gauge_type,
                    gauge_value, max_combo, bp, course_failed, course_clear, trophies_json,
                    played_at
                 ) VALUES ('chash', 'Course', 500, 600, 'Normal', 'Normal', 80.0, 100, 10, 0, 1, '[]', 900)",
                [],
            )
            .unwrap();
        let course_id = db.conn.last_insert_rowid();
        db.conn
            .execute(
                "INSERT INTO course_replays (course_score_id, position, chart_sha256, replay_path)
                 VALUES (?1, 0, ?2, 'replay/shared.rep')",
                params![course_id, sha_a_hex],
            )
            .unwrap();

        // Normal play + course stage play in target bucket; another bucket; another chart.
        let ln_auto = LnScorePolicy::AutoLn.as_str();
        let ln_cn = LnScorePolicy::AutoCn.as_str();
        let dbl_off = DoubleOptionScoreBucket::Off.as_str();
        let rule_br = RuleMode::Beatoraja.as_str();

        let normal_id = insert_bucket_fixture(
            &db,
            &sha_a_hex,
            ln_auto,
            dbl_off,
            rule_br,
            180,
            "replay/normal_only.rep",
            None,
        );
        let course_stage_id = insert_bucket_fixture(
            &db,
            &sha_a_hex,
            ln_auto,
            dbl_off,
            rule_br,
            190,
            "replay/shared.rep",
            Some(course_id),
        );
        let other_bucket_id = insert_bucket_fixture(
            &db,
            &sha_a_hex,
            ln_cn,
            dbl_off,
            rule_br,
            170,
            "replay/other_bucket.rep",
            None,
        );
        let other_chart_id = insert_bucket_fixture(
            &db,
            &sha_b_hex,
            ln_auto,
            dbl_off,
            rule_br,
            160,
            "replay/other_chart.rep",
            None,
        );

        let key = ScoreKey::with_options(
            sha_a,
            LnScorePolicy::AutoLn,
            DoubleOptionScoreBucket::Off,
            RuleMode::Beatoraja,
        );
        let preview =
            db.preview_chart_score_deletion(ChartScoreDeleteScope::CurrentBucket(key)).unwrap();
        assert_eq!(preview.best_bucket_count, 1);
        assert_eq!(preview.normal_history_count, 1);
        assert_eq!(preview.course_stage_history_count, 1);
        assert_eq!(preview.normal_history_ids, vec![normal_id]);
        assert_eq!(preview.replay_slot_count, 1);

        let result = db.delete_chart_scores(ChartScoreDeleteScope::CurrentBucket(key)).unwrap();
        assert_eq!(result.deleted_best_buckets, 1);
        assert_eq!(result.deleted_history_ids, vec![normal_id]);
        assert_eq!(result.deleted_replay_slots, 1);
        assert_eq!(result.deleted_unrecorded_plays, 1);
        assert_eq!(result.unreferenced_replay_paths, vec!["replay/normal_only.rep".to_string()]);

        // Course stage history, other bucket, other chart, and cumulative stats survive.
        let remaining_history: Vec<i64> = db
            .conn
            .prepare("SELECT id FROM score_history ORDER BY id")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(remaining_history, vec![course_stage_id, other_bucket_id, other_chart_id]);

        let target_best_count: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM score_best
                 WHERE chart_sha256 = ?1 AND ln_policy = ?2 AND double_option = ?3 AND rule_mode = ?4",
                params![sha_a_hex, ln_auto, dbl_off, rule_br],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(target_best_count, 0);

        let stats_plays: i64 = db
            .conn
            .query_row("SELECT play_count FROM player_stats WHERE id = 1", [], |row| row.get(0))
            .unwrap();
        assert_eq!(stats_plays, 42);

        // AllBuckets removes remaining normal buckets of sha_a while keeping sha_b.
        let all_result = db
            .delete_chart_scores(ChartScoreDeleteScope::AllBuckets { chart_sha256: sha_a })
            .unwrap();
        assert_eq!(all_result.deleted_history_ids, vec![other_bucket_id]);
        assert_eq!(
            all_result.unreferenced_replay_paths,
            vec!["replay/other_bucket.rep".to_string()]
        );
        let sha_b_bests: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM score_best WHERE chart_sha256 = ?1",
                [&sha_b_hex],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(sha_b_bests, 1);
    }

    #[test]
    fn cancel_unsent_ir_jobs_keeps_succeeded_jobs_and_ledger() {
        let mut net = open_network_db();
        let conn = net.conn();
        for (id, status) in [(101i64, "pending"), (102, "failed"), (103, "succeeded")] {
            conn.execute(
                "INSERT INTO ir_score_jobs (
                    provider, account_id, kind, local_score_id, chart_sha256, ln_policy,
                    payload_json, status, attempt_count, next_attempt_at, created_at, updated_at,
                    submission_key
                 ) VALUES ('bmz', 'acc1', 'score', ?1, 'aa', 'ln', '{}', ?2, 0, 0, 1, 1, ?3)",
                params![id, status, format!("sub-{id}")],
            )
            .unwrap();
        }
        assert_eq!(net.count_unsent_ir_jobs_for_local_scores(&[101, 102, 103]).unwrap(), 2);
        assert_eq!(net.cancel_unsent_ir_jobs_for_local_scores(&[101, 102, 103]).unwrap(), 2);
        assert_eq!(net.count_unsent_ir_jobs_for_local_scores(&[101, 102, 103]).unwrap(), 0);

        let remaining_statuses: Vec<(i64, String)> = net
            .conn()
            .prepare("SELECT local_score_id, status FROM ir_score_jobs ORDER BY local_score_id")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(remaining_statuses, vec![(103, "succeeded".to_string())]);
    }

    #[test]
    fn cancel_in_flight_sending_job_blocks_lease_expiry_failure_retry_replay_and_attestation() {
        use crate::storage::network_db::{
            IrJobKind, IrJobRetryFilter, NewIrScoreJob, NewIrScoreSubmission,
        };

        let mut net = open_network_db();
        let sha = [0x33u8; 32];
        let sending_job_id = net
            .enqueue_ir_score_job(&NewIrScoreJob {
                provider: "bmz".into(),
                account_id: "acc1".into(),
                kind: IrJobKind::Score,
                local_score_id: 201,
                chart_sha256: sha,
                ln_policy: LnScorePolicy::AutoLn,
                payload_json: r#"{"idempotency_key":"sub-201"}"#.into(),
                now: 100,
            })
            .unwrap();
        // Background sync claims job 201, transitioning it to `sending`.
        let claimed = net.claim_pending_ir_score_jobs(100, 10, false).unwrap();
        assert_eq!(claimed.len(), 1);
        assert_eq!(claimed[0].id, sending_job_id);

        // Score 202 already succeeded and has a ledger entry.
        let succeeded_job_id = net
            .enqueue_ir_score_job(&NewIrScoreJob {
                provider: "bmz".into(),
                account_id: "acc1".into(),
                kind: IrJobKind::Score,
                local_score_id: 202,
                chart_sha256: sha,
                ln_policy: LnScorePolicy::AutoLn,
                payload_json: r#"{"idempotency_key":"sub-202"}"#.into(),
                now: 100,
            })
            .unwrap();
        net.complete_ir_score_job(
            &NewIrScoreSubmission {
                job_id: succeeded_job_id,
                provider: "bmz".into(),
                account_id: "acc1".into(),
                kind: IrJobKind::Score,
                local_score_id: 202,
                remote_score_id: "remote-202".into(),
                status: "succeeded".into(),
                submitted_at: 110,
                log_path: String::new(),
                error: String::new(),
            },
            None,
            "{}",
        )
        .unwrap();

        // Course job with the same numeric ID space must stay untouched.
        let course_job_id = net
            .enqueue_ir_score_job(&NewIrScoreJob {
                provider: "bmz".into(),
                account_id: "acc1".into(),
                kind: IrJobKind::Course,
                local_score_id: 201,
                chart_sha256: sha,
                ln_policy: LnScorePolicy::AutoLn,
                payload_json: r#"{"idempotency_key":"course-201"}"#.into(),
                now: 100,
            })
            .unwrap();

        // In-flight `sending` job is counted and cancelled while succeeded/course jobs stay.
        assert_eq!(net.count_unsent_ir_jobs_for_local_scores(&[201, 202]).unwrap(), 1);
        assert_eq!(net.cancel_unsent_ir_jobs_for_local_scores(&[201, 202]).unwrap(), 1);
        assert!(net.is_local_score_deleted(201).unwrap());
        assert!(net.is_local_score_deleted(202).unwrap());

        // 1. After lease expiration, job 201 must not be re-claimed by any claim method.
        assert!(
            net.claim_pending_ir_score_jobs_for_kind(
                "bmz",
                "acc1",
                IrJobKind::Score,
                10_000,
                10,
                IrJobRetryFilter::ExplicitResend,
            )
            .unwrap()
            .is_empty()
        );
        assert!(
            net.claim_pending_ir_score_job_for_local_score(
                "bmz",
                "acc1",
                IrJobKind::Score,
                201,
                10_000,
                true,
            )
            .unwrap()
            .is_empty()
        );

        // 2. If the in-flight HTTP request later fails, mark_failed / mark_rejected must not
        // error or resurrect retries.
        net.mark_ir_score_job_failed(sending_job_id, 120, "network timeout", None).unwrap();
        net.mark_ir_score_job_rejected(sending_job_id, 125, "rejected").unwrap();

        // 3. If the in-flight HTTP request actually succeeded remotely, completion must not fail
        // on missing FK and must NEVER enqueue a follow-up replay job.
        let follow_up_replay = NewIrScoreJob {
            provider: "bmz".into(),
            account_id: "acc1".into(),
            kind: IrJobKind::Replay,
            local_score_id: 201,
            chart_sha256: sha,
            ln_policy: LnScorePolicy::AutoLn,
            payload_json: r#"{"remote_score_id":"remote-201"}"#.into(),
            now: 130,
        };
        net.complete_ir_score_job(
            &NewIrScoreSubmission {
                job_id: sending_job_id,
                provider: "bmz".into(),
                account_id: "acc1".into(),
                kind: IrJobKind::Score,
                local_score_id: 201,
                remote_score_id: "remote-201".into(),
                status: "succeeded".into(),
                submitted_at: 130,
                log_path: String::new(),
                error: String::new(),
            },
            Some(&follow_up_replay),
            "{}",
        )
        .unwrap();

        // 4. Follow-up attestation enqueue skips locally deleted scores even though the ledger
        // row for already-submitted score 202 is preserved.
        assert_eq!(net.enqueue_ir_score_attestation_jobs("bmz", "acc1", 140).unwrap(), 0);
        assert!(
            net.has_successful_ir_score_submission("bmz", "acc1", IrJobKind::Score, 202).unwrap()
        );

        let remaining_jobs: Vec<(i64, String, String)> = net
            .conn()
            .prepare("SELECT id, kind, status FROM ir_score_jobs ORDER BY id")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(
            remaining_jobs,
            vec![
                (succeeded_job_id, "score".to_string(), "succeeded".to_string()),
                (course_job_id, "course".to_string(), "pending".to_string()),
            ]
        );
    }

    #[test]
    fn execute_local_chart_score_deletion_aborts_before_mutating_score_db_when_network_db_fails() {
        let mut score_db = open_score_db();
        let mut net = open_network_db();
        let sha = [0x44u8; 32];
        let sha_hex = hash_to_hex(&sha);
        let key = ScoreKey::with_options(
            sha,
            LnScorePolicy::AutoLn,
            DoubleOptionScoreBucket::Off,
            RuleMode::Beatoraja,
        );
        let history_id = insert_bucket_fixture(
            &score_db,
            &sha_hex,
            LnScorePolicy::AutoLn.as_str(),
            DoubleOptionScoreBucket::Off.as_str(),
            RuleMode::Beatoraja.as_str(),
            120,
            "replay/a.rep",
            None,
        );
        net.conn()
            .execute(
                "INSERT INTO ir_score_jobs (
                    provider, account_id, kind, local_score_id, chart_sha256, ln_policy,
                    payload_json, status, attempt_count, next_attempt_at, created_at, updated_at,
                    submission_key
                 ) VALUES ('bmz', 'acc1', 'score', ?1, ?2, 'ln', '{}', 'pending', 0, 0, 1, 1, 'sub-1')",
                params![history_id, sha_hex],
            )
            .unwrap();
        // Force network.db writes to fail.
        net.conn()
            .execute(
                "CREATE TRIGGER fail_deleted_insert BEFORE INSERT ON ir_deleted_local_scores
                 BEGIN SELECT RAISE(ABORT, 'simulated network.db write failure'); END;",
                [],
            )
            .unwrap();

        let err = execute_local_chart_score_deletion(
            &mut score_db,
            &mut net,
            ChartScoreDeleteScope::CurrentBucket(key),
        )
        .unwrap_err();
        assert!(format!("{err:#}").contains("simulated network.db write failure"));

        // score.db must remain completely intact because network.db failed first.
        let remaining_best: i64 = score_db
            .conn
            .query_row("SELECT COUNT(*) FROM score_best", [], |row| row.get(0))
            .unwrap();
        let remaining_history: i64 = score_db
            .conn
            .query_row("SELECT COUNT(*) FROM score_history", [], |row| row.get(0))
            .unwrap();
        assert_eq!(remaining_best, 1);
        assert_eq!(remaining_history, 1);
    }

    #[test]
    fn reconcile_deleted_local_scores_recovers_after_crash_between_dbs() {
        let dir = tempfile::tempdir().unwrap();
        let score_db_path = dir.path().join("score.db");
        let mut score_db = {
            let mut conn = Connection::open(&score_db_path).unwrap();
            crate::storage::common::configure_connection(&conn).unwrap();
            run_migrations(&mut conn, SCORE_MIGRATIONS).unwrap();
            ScoreDatabase::from_connection(conn)
        };
        let mut net = open_network_db();
        let sha = [0x55u8; 32];
        let sha_hex = hash_to_hex(&sha);
        let key = ScoreKey::with_options(
            sha,
            LnScorePolicy::AutoLn,
            DoubleOptionScoreBucket::Off,
            RuleMode::Beatoraja,
        );
        let history_id = insert_bucket_fixture(
            &score_db,
            &sha_hex,
            LnScorePolicy::AutoLn.as_str(),
            DoubleOptionScoreBucket::Off.as_str(),
            RuleMode::Beatoraja.as_str(),
            150,
            "",
            None,
        );
        net.conn()
            .execute(
                "INSERT INTO ir_score_jobs (
                    provider, account_id, kind, local_score_id, chart_sha256, ln_policy,
                    payload_json, status, attempt_count, next_attempt_at, created_at, updated_at,
                    submission_key
                 ) VALUES ('bmz', 'acc1', 'score', ?1, ?2, 'ln', '{}', 'sending', 0, 0, 1, 1, 'sub-crash')",
                params![history_id, sha_hex],
            )
            .unwrap();

        // Simulate score.db committing deletion while the process crashes before updating network.db.
        let deleted =
            score_db.delete_chart_scores(ChartScoreDeleteScope::CurrentBucket(key)).unwrap();
        assert_eq!(deleted.deleted_history_ids, vec![history_id]);
        assert_eq!(score_db.pending_deleted_score_history_ids().unwrap(), vec![history_id]);

        // Before the next IR sync claims jobs, reconciliation drains score.db's outbox into network.db.
        let cancelled =
            reconcile_deleted_local_scores_with_network_db(&mut net, &score_db_path).unwrap();
        assert_eq!(cancelled, 1);
        assert!(net.is_local_score_deleted(history_id).unwrap());
        assert!(score_db.pending_deleted_score_history_ids().unwrap().is_empty());
        assert!(net.claim_pending_ir_score_jobs(10_000, 10, true).unwrap().is_empty());
    }

    #[test]
    fn execute_local_chart_score_deletion_preserves_ir_jobs_and_attempts_when_score_db_fails() {
        let mut score_db = open_score_db();
        let mut net = open_network_db();
        let sha = [0x66u8; 32];
        let sha_hex = hash_to_hex(&sha);
        let key = ScoreKey::with_options(
            sha,
            LnScorePolicy::AutoLn,
            DoubleOptionScoreBucket::Off,
            RuleMode::Beatoraja,
        );
        let history_id = insert_bucket_fixture(
            &score_db,
            &sha_hex,
            LnScorePolicy::AutoLn.as_str(),
            DoubleOptionScoreBucket::Off.as_str(),
            RuleMode::Beatoraja.as_str(),
            175,
            "replay/keep.rep",
            None,
        );
        net.conn()
            .execute(
                "INSERT INTO ir_score_jobs (
                    provider, account_id, kind, local_score_id, chart_sha256, ln_policy,
                    payload_json, status, attempt_count, next_attempt_at, last_error,
                    created_at, updated_at, submission_key
                 ) VALUES (
                    'bmz', 'acc1', 'score', ?1, ?2, 'AutoLn',
                    '{\"idempotency_key\":\"keep-me\"}', 'failed', 3, 50, 'timeout',
                    1, 10, 'keep-me'
                 )",
                params![history_id, sha_hex],
            )
            .unwrap();
        // Force score.db deletion to fail after network.db Phase 1 pause succeeds.
        score_db
            .conn
            .execute(
                "CREATE TRIGGER fail_score_delete BEFORE DELETE ON score_history
                 BEGIN SELECT RAISE(ABORT, 'simulated score.db delete failure'); END;",
                [],
            )
            .unwrap();

        let err = execute_local_chart_score_deletion(
            &mut score_db,
            &mut net,
            ChartScoreDeleteScope::CurrentBucket(key),
        )
        .unwrap_err();
        assert!(format!("{err:#}").contains("simulated score.db delete failure"));

        // Pause marker must be rolled back and the original IR job + attempt_count preserved intact.
        assert!(!net.is_local_score_delete_pending(history_id).unwrap());
        assert!(!net.is_local_score_deleted(history_id).unwrap());
        let (status, attempts, payload, last_error): (String, i64, String, String) = net
            .conn()
            .query_row(
                "SELECT status, attempt_count, payload_json, last_error
                 FROM ir_score_jobs
                 WHERE local_score_id = ?1",
                [history_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(status, "failed");
        assert_eq!(attempts, 3);
        assert_eq!(payload, "{\"idempotency_key\":\"keep-me\"}");
        assert_eq!(last_error, "timeout");
        let claimed = net.claim_pending_ir_score_jobs(100, 10, false).unwrap();
        assert_eq!(claimed.len(), 1);
        assert_eq!(claimed[0].local_score_id, history_id);
        assert_eq!(claimed[0].attempt_count, 3);
    }

    #[test]
    fn reconcile_restores_paused_ir_jobs_after_crash_before_score_db_commit() {
        let dir = tempfile::tempdir().unwrap();
        let score_db_path = dir.path().join("score.db");
        let score_db = {
            let mut conn = Connection::open(&score_db_path).unwrap();
            crate::storage::common::configure_connection(&conn).unwrap();
            run_migrations(&mut conn, SCORE_MIGRATIONS).unwrap();
            ScoreDatabase::from_connection(conn)
        };
        let mut net = open_network_db();
        let sha = [0x77u8; 32];
        let sha_hex = hash_to_hex(&sha);
        let history_id = insert_bucket_fixture(
            &score_db,
            &sha_hex,
            LnScorePolicy::AutoLn.as_str(),
            DoubleOptionScoreBucket::Off.as_str(),
            RuleMode::Beatoraja.as_str(),
            190,
            "",
            None,
        );
        net.conn()
            .execute(
                "INSERT INTO ir_score_jobs (
                    provider, account_id, kind, local_score_id, chart_sha256, ln_policy,
                    payload_json, status, attempt_count, next_attempt_at, last_error,
                    created_at, updated_at, submission_key
                 ) VALUES (
                    'bmz', 'acc1', 'score', ?1, ?2, 'AutoLn',
                    '{\"idempotency_key\":\"paused-crash\"}', 'failed', 2, 10, '503',
                    1, 5, 'paused-crash'
                 )",
                params![history_id, sha_hex],
            )
            .unwrap();
        drop(score_db);

        // Phase 1 committed in network.db, then process crashed before score.db committed.
        net.prepare_delete_local_scores(&[history_id]).unwrap();
        assert!(net.is_local_score_delete_pending(history_id).unwrap());
        // While paused, claim must NOT touch or delete the job.
        assert!(net.claim_pending_ir_score_jobs(100, 10, true).unwrap().is_empty());

        // On restart, reconciliation inspects score.db, sees history_id still alive, and restores it.
        let cancelled =
            reconcile_deleted_local_scores_with_network_db(&mut net, &score_db_path).unwrap();
        assert_eq!(cancelled, 0);
        assert!(net.pending_delete_local_score_ids().unwrap().is_empty());
        assert!(!net.is_local_score_deleted(history_id).unwrap());

        let claimed = net.claim_pending_ir_score_jobs(100, 10, false).unwrap();
        assert_eq!(claimed.len(), 1);
        assert_eq!(claimed[0].local_score_id, history_id);
        assert_eq!(claimed[0].attempt_count, 2);
        assert_eq!(claimed[0].payload_json, "{\"idempotency_key\":\"paused-crash\"}");
    }

    #[test]
    fn reconcile_confirms_paused_ir_jobs_after_crash_between_score_commit_and_phase3() {
        let dir = tempfile::tempdir().unwrap();
        let score_db_path = dir.path().join("score.db");
        let mut score_db = {
            let mut conn = Connection::open(&score_db_path).unwrap();
            crate::storage::common::configure_connection(&conn).unwrap();
            run_migrations(&mut conn, SCORE_MIGRATIONS).unwrap();
            ScoreDatabase::from_connection(conn)
        };
        let mut net = open_network_db();
        let sha = [0x88u8; 32];
        let sha_hex = hash_to_hex(&sha);
        let key = ScoreKey::with_options(
            sha,
            LnScorePolicy::AutoLn,
            DoubleOptionScoreBucket::Off,
            RuleMode::Beatoraja,
        );
        let history_id = insert_bucket_fixture(
            &score_db,
            &sha_hex,
            LnScorePolicy::AutoLn.as_str(),
            DoubleOptionScoreBucket::Off.as_str(),
            RuleMode::Beatoraja.as_str(),
            195,
            "",
            None,
        );
        net.conn()
            .execute(
                "INSERT INTO ir_score_jobs (
                    provider, account_id, kind, local_score_id, chart_sha256, ln_policy,
                    payload_json, status, attempt_count, next_attempt_at, created_at, updated_at,
                    submission_key
                 ) VALUES ('bmz', 'acc1', 'score', ?1, ?2, 'ln', '{}', 'pending', 1, 0, 1, 1, 'sub-p2')",
                params![history_id, sha_hex],
            )
            .unwrap();

        // Phase 1 in network.db + Phase 2 in score.db succeeded, then crash before Phase 3.
        net.prepare_delete_local_scores(&[history_id]).unwrap();
        score_db.delete_chart_scores(ChartScoreDeleteScope::CurrentBucket(key)).unwrap();
        drop(score_db);

        let cancelled =
            reconcile_deleted_local_scores_with_network_db(&mut net, &score_db_path).unwrap();
        assert_eq!(cancelled, 1);
        assert!(net.is_local_score_deleted(history_id).unwrap());
        assert!(net.pending_delete_local_score_ids().unwrap().is_empty());
        assert!(net.claim_pending_ir_score_jobs(10_000, 10, true).unwrap().is_empty());
    }
}
