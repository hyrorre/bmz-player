use anyhow::Result;
use rusqlite::{Connection, params};

use super::common::hash_to_hex;
use super::score_db::{CourseScoreInsert, ScoreRecord, ScoreSourceKind};

pub(super) fn has_counts(conn: &Connection, kind: &str) -> Result<bool> {
    match conn.prepare_cached("SELECT 1 FROM imported_play_counts WHERE target_kind=?1 LIMIT 1") {
        Ok(mut statement) => Ok(statement.exists([kind])?),
        Err(rusqlite::Error::SqliteFailure(_, Some(message)))
            if message == "no such table: imported_play_counts" =>
        {
            Ok(false)
        }
        Err(error) => Err(error.into()),
    }
}

pub(super) fn refresh_chart_counts(conn: &Connection, hash: &str) -> Result<()> {
    conn.prepare_cached(concat!(
        "WITH targets(hash) AS (VALUES (?1)), ",
        include_str!("migration/refresh_chart_counts.sql")
    ))?
    .execute([hash])?;
    Ok(())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum CourseImportOutcome {
    Inserted,
    Corrected,
    Unchanged,
}

/// Different beatoraja LN modes can resolve to the same BMZ score key.
#[derive(Clone, Copy, Default)]
pub(super) struct ChartImportCounts<'a> {
    pub source_mode: Option<i64>,
    pub snapshot: Option<ImportCounts<'a>>,
    /// None for aggregates, source timestamp (zero if unknown) for scoredatalog.
    pub log_date: Option<i64>,
    pub details: ExternalDetails<'a>,
}

#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct ExternalDetails<'a> {
    pub avg_us: Option<i64>,
    pub trophy: Option<&'a str>,
    pub op_history: Option<i64>,
    pub best_gauge: Option<i64>,
    pub lamps: [Option<i64>; 3],
}

pub(super) struct CourseDetails<'a> {
    pub judges: [u32; 12],
    pub split: bool,
    pub options: ExternalDetails<'a>,
}

impl ChartImportCounts<'_> {
    pub(super) fn store(
        self,
        conn: &Connection,
        record: &ScoreRecord,
        history_id: i64,
    ) -> Result<bool> {
        if let Some(mode) = self.source_mode {
            conn.execute("INSERT OR IGNORE INTO imported_chart_modes(history_id, source_mode) VALUES (?1, ?2)",
                params![history_id, mode])?;
        }
        let mut changed = false;
        let d = self.details;
        if d != ExternalDetails::default() {
            changed = conn.execute(
                "INSERT INTO imported_chart_details VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)
                 ON CONFLICT(history_id,mode,aggregate_row,date) DO UPDATE SET
                 (avg_us,trophy,op_history,best_gauge,clear_db,clear_sd,clear_ex)=
                 (coalesce(?5,avg_us),coalesce(?6,trophy),coalesce(?7,op_history),coalesce(?8,best_gauge),
                  coalesce(?9,clear_db),coalesce(?10,clear_sd),coalesce(?11,clear_ex))
                 WHERE (?5 IS NOT NULL AND ?5 IS NOT avg_us) OR (?6 IS NOT NULL AND ?6 IS NOT trophy)
                 OR (?7 IS NOT NULL AND ?7 IS NOT op_history) OR (?8 IS NOT NULL AND ?8 IS NOT best_gauge)
                 OR (?9 IS NOT NULL AND ?9 IS NOT clear_db) OR (?10 IS NOT NULL AND ?10 IS NOT clear_sd)
                 OR (?11 IS NOT NULL AND ?11 IS NOT clear_ex)",
                params![history_id,self.source_mode.unwrap_or(0),self.log_date.is_none(),self.log_date.unwrap_or(0),
                    d.avg_us,d.trophy,d.op_history,d.best_gauge,d.lamps[0],d.lamps[1],d.lamps[2]])? > 0;
        }
        if let Some(counts) = self.snapshot {
            changed |= counts.store_chart(conn, record, history_id, self.log_date.is_some())?;
        }
        Ok(changed)
    }
}

/// Cumulative counters for one row of the original score table.
#[derive(Clone, Copy)]
pub(super) struct ImportCounts<'a> {
    pub key: &'a str,
    pub mode: i64,
    pub plays: u32,
    pub clears: u32,
    pub date: i64,
}

impl ImportCounts<'_> {
    pub(super) fn store_chart(
        self,
        conn: &Connection,
        record: &ScoreRecord,
        history_id: i64,
        log: bool,
    ) -> Result<bool> {
        let hash = hash_to_hex(&record.chart_sha256);
        let key = params![hash, record.source_kind.as_str(), self.key, self.mode];
        if log {
            // A real score.db takes precedence. Log-only imports use the latest valid counters,
            // independently of row order or repeated imports of an older log.
            let superseded: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM imported_play_counts i
                WHERE target_kind='chart' AND target_hash=?1 AND source_kind=?2 AND source_key=lower(?3) AND source_mode=?4
                AND (NOT EXISTS (SELECT 1 FROM imported_log_count_origins l WHERE
                  (l.target_kind,l.target_hash,l.source_kind,l.source_key,l.source_mode)=
                  (i.target_kind,i.target_hash,i.source_kind,i.source_key,i.source_mode))
                  OR (played_at,play_count,clear_count)>=(?5,?6,?7)))",
                  params![hash,record.source_kind.as_str(),self.key,self.mode,self.date,self.plays,self.clears],|r|r.get(0))?;
            if superseded || self.date == 0 {
                return Ok(false);
            }
        }
        let changed = self.store(
            conn,
            ("chart", history_id),
            &hash,
            record.source_kind,
            [record.ln_policy.as_str(), &record.rule_mode, record.double_option.as_str()],
        )?;
        let marker = if log {
            "INSERT OR IGNORE INTO imported_log_count_origins VALUES('chart',?1,?2,lower(?3),?4)"
        } else {
            "DELETE FROM imported_log_count_origins WHERE target_kind='chart' AND target_hash=?1 AND source_kind=?2 AND source_key=lower(?3) AND source_mode=?4"
        };
        Ok(conn.execute(marker, key)? > 0 || changed)
    }

    pub(super) fn store_course(
        self,
        conn: &Connection,
        record: &CourseScoreInsert,
        source: ScoreSourceKind,
        history_id: i64,
    ) -> Result<bool> {
        self.store(
            conn,
            ("course", history_id),
            &record.course_hash,
            source,
            [record.ln_policy.as_str(), record.rule_mode.as_str(), ""],
        )
    }

    fn store(
        self,
        conn: &Connection,
        target: (&str, i64),
        hash: &str,
        source: ScoreSourceKind,
        bucket: [&str; 3],
    ) -> Result<bool> {
        let (target_kind, history_id) = target;
        let [ln_policy, rule_mode, double_option] = bucket;
        // Legacy LR2 -> LR2oraja counters use the raw MD5 sequence. Namespace
        // only the new destination so the two snapshots can coexist in v43+.
        let native_key;
        let source_key = if source == ScoreSourceKind::Lr2 && rule_mode == "Lr2" {
            native_key = format!("lr2:{}", self.key);
            &native_key
        } else {
            self.key
        };
        let date = if target_kind == "course" { 0 } else { self.date };
        Ok(conn.execute(
            "INSERT INTO imported_play_counts(target_kind,target_hash,source_kind,source_key,source_mode,
                ln_policy,rule_mode,double_option,play_count,clear_count,played_at,chart_history_id,course_score_id)
             VALUES (?1,?2,?3,lower(?4),?5,?6,?7,?8,?9,?10,?11,
                     CASE WHEN ?1='chart' THEN ?12 END,CASE WHEN ?1='course' THEN ?12 END)
             ON CONFLICT(target_kind,target_hash,source_kind,source_key,source_mode) DO UPDATE SET
               (ln_policy,rule_mode,double_option,play_count,clear_count,played_at) = (?6,?7,?8,?9,?10,?11),
               chart_history_id=excluded.chart_history_id, course_score_id=excluded.course_score_id
             WHERE (ln_policy,rule_mode,double_option,play_count,clear_count,played_at) <> (?6,?7,?8,?9,?10,?11)
                OR COALESCE(chart_history_id,course_score_id) <> ?12",
            params![
                target_kind, hash, source.as_str(), source_key, self.mode, ln_policy, rule_mode,
                double_option, self.plays, self.clears, date, history_id
            ],
        )? != 0)
    }
}
