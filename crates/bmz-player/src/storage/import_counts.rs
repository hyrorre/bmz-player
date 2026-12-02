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
        match self.snapshot {
            Some(counts) => counts.store_chart(conn, record, history_id),
            None => Ok(false),
        }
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
    ) -> Result<bool> {
        self.store(
            conn,
            ("chart", history_id),
            &hash_to_hex(&record.chart_sha256),
            record.source_kind,
            [record.ln_policy.as_str(), &record.rule_mode, record.double_option.as_str()],
        )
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
                target_kind, hash, source.as_str(), self.key, self.mode, ln_policy, rule_mode,
                double_option, self.plays, self.clears, date, history_id
            ],
        )? != 0)
    }
}
