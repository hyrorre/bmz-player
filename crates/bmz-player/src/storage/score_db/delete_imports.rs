use super::*;
use crate::storage::network_db::NetworkDatabase;
use rusqlite::TransactionBehavior;

// IR downloads retain the original source_kind. A history linked to both
// sources must survive too. Never infer an import from Local or a stage.
const HISTORY: &str = "SELECT id,source_kind FROM score_history h
    WHERE source_kind IN ('Lr2','Beatoraja','Lr2Oraja','Lr2OrajaDx')
      AND (?1 IS NULL OR rule_mode=?1) AND course_score_id IS NULL
      AND NOT EXISTS (SELECT 1 FROM score_history_course_stages WHERE score_history_id=h.id)
      AND NOT EXISTS (SELECT 1 FROM score_history_sources WHERE score_history_id=h.id AND source='bmz_ir')";
// A single row may represent both an IR download and a file import.
// Remove only the imported metadata and re-evaluate the Select counters.
const SHARED: &str = "SELECT id,source_kind FROM score_history h
    WHERE source_kind IN ('Lr2','Beatoraja','Lr2Oraja','Lr2OrajaDx')
      AND (?1 IS NULL OR rule_mode=?1) AND course_score_id IS NULL
      AND NOT EXISTS (SELECT 1 FROM score_history_course_stages WHERE score_history_id=h.id)
      AND EXISTS (SELECT 1 FROM score_history_sources WHERE score_history_id=h.id AND source='bmz_ir')
      AND (h.source_min_bp IS NOT NULL OR EXISTS (SELECT 1 FROM imported_play_counts WHERE chart_history_id=h.id)
        OR EXISTS (SELECT 1 FROM imported_chart_modes WHERE history_id=h.id)
        OR EXISTS (SELECT 1 FROM imported_chart_details WHERE history_id=h.id)
        OR EXISTS (SELECT 1 FROM score_history_sources WHERE score_history_id=h.id AND source='score_db_aggregate'))";
const COURSES: &str = "SELECT c.id,a.source_kind FROM imported_course_aggregates a
    JOIN course_scores c ON c.id=a.course_score_id
    WHERE c.replay_only=0 AND (?1 IS NULL OR c.rule_mode=?1)";

/// Keep the dedicated connection (without a read lock) until confirmation.
/// SQLite data_version is only comparable across reads on the same connection.
pub(crate) struct ImportDeletion {
    db: ScoreDatabase,
    version: i64,
    history: Vec<i64>,
    courses: Vec<i64>,
    shared: Vec<i64>,
    pub rule: Option<RuleMode>,
    pub sources: [usize; 4],
    pub updates: usize,
    pub stats: bool,
}

fn data_version(conn: &Connection) -> Result<i64> {
    Ok(conn.pragma_query_value(None, "data_version", |r| r.get(0))?)
}

impl ImportDeletion {
    pub fn preview(mut db: ScoreDatabase, rule: Option<RuleMode>) -> Result<Self> {
        let tx = db.conn.transaction()?;
        let version = data_version(&tx)?;
        let filter = [rule.map(RuleMode::as_str)];
        let mut sources = [0; 4];
        let mut collect = |sql| -> Result<Vec<i64>> {
            let mut stmt = tx.prepare(sql)?;
            let mut rows = stmt.query(filter)?;
            let mut ids = Vec::new();
            while let Some(row) = rows.next()? {
                let index = match row.get::<_, String>(1)?.as_str() {
                    "Lr2" => 0,
                    "Beatoraja" => 1,
                    "Lr2Oraja" => 2,
                    "Lr2OrajaDx" => 3,
                    _ => continue,
                };
                sources[index] += 1;
                ids.push(row.get(0)?);
            }
            Ok(ids)
        };
        let history = collect(HISTORY)?;
        let courses = collect(COURSES)?;
        let shared = collect(SHARED)?;
        let updates = tx.query_row(
            "SELECT COUNT(*) FROM imported_best_updates WHERE ?1 IS NULL OR rule_mode=?1",
            filter,
            |r| r.get(0),
        )?;
        let stats = rule.is_none() && tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM imported_player_stats UNION ALL SELECT 1 FROM imported_lr2_player
              UNION ALL SELECT 1 FROM imported_daily_stats UNION ALL SELECT 1 FROM imported_key_press_counts)",
            [], |r| r.get::<_, bool>(0))?;
        tx.commit()?;
        Ok(Self { db, version, history, courses, shared, rule, sources, updates, stats })
    }

    pub fn counts(&self) -> (usize, usize) {
        (self.history.len() + self.shared.len(), self.courses.len())
    }

    pub fn is_empty(&self) -> bool {
        self.counts() == (0, 0) && self.updates == 0 && !self.stats
    }

    pub fn execute(mut self, network: &mut NetworkDatabase) -> Result<Option<String>> {
        anyhow::ensure!(!self.is_empty(), "no imported scores");
        let ids = self.history;
        let prepared = ids.clone();
        let outcome = database_delete::with_ir_deletion(
            &mut self.db,
            network,
            |_| Ok(prepared),
            |db| {
                let tx = db.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
                anyhow::ensure!(
                    data_version(&tx)? == self.version,
                    "score database changed since preview"
                );
                let mut refresh = HashSet::new();
                for id in self.shared {
                    let hash: String = tx.query_row(
                        "SELECT chart_sha256 FROM score_history WHERE id=?1",
                        [id],
                        |r| r.get(0),
                    )?;
                    refresh.insert(hash);
                    if tx.execute("UPDATE score_history SET source_min_bp=NULL WHERE id=?1 AND source_min_bp IS NOT NULL",[id])? > 0 {
                        refresh_best_bp(&tx,id)?;
                    }
                    for sql in [
                        "DELETE FROM imported_play_counts WHERE chart_history_id=?1",
                        "DELETE FROM imported_chart_modes WHERE history_id=?1",
                        "DELETE FROM imported_chart_details WHERE history_id=?1",
                        "DELETE FROM score_history_sources WHERE score_history_id=?1 AND source='score_db_aggregate'",
                    ] {
                        tx.prepare_cached(sql)?.execute([id])?;
                    }
                }
                for hash in refresh {
                    crate::storage::import_counts::refresh_chart_counts(&tx, &hash)?;
                }
                if !ids.is_empty() {
                    ScoreDatabase::purge_history_in_transaction(&tx, &ids)?;
                    let mut outbox = tx.prepare_cached(
                        "INSERT OR IGNORE INTO deleted_score_history_ids(local_score_id,deleted_at) VALUES (?1,unixepoch())")?;
                    for id in &ids {
                        outbox.execute([id])?;
                    }
                }
                {
                    let mut delete = tx.prepare_cached("DELETE FROM course_scores WHERE id=?1")?;
                    for id in self.courses {
                        delete.execute([id])?;
                    }
                }
                tx.execute(
                    "DELETE FROM imported_best_updates WHERE ?1 IS NULL OR rule_mode=?1",
                    [self.rule.map(RuleMode::as_str)],
                )?;
                if self.rule.is_none() {
                    tx.execute_batch(
                        "DELETE FROM imported_player_stats;
                        DELETE FROM imported_lr2_player;
                        DELETE FROM imported_daily_stats;
                        DELETE FROM imported_key_press_counts;",
                    )?;
                }
                tx.commit()?;
                Ok(ChartScoreDeleteResult { deleted_history_ids: ids, ..Default::default() })
            },
        )?;
        Ok(outcome.ir_sync_error)
    }
}
