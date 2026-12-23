use anyhow::Result;
use bmz_render::snapshot::{KeyPressCounts, KeyPressTotals};
use rusqlite::TransactionBehavior;

use super::ScoreDatabase;

impl ScoreDatabase {
    #[cfg(test)]
    pub(crate) fn key_press_totals(&self, local_date: i64) -> Result<KeyPressTotals> {
        Ok(self.key_press_breakdown(local_date)?.0)
    }

    /// Read combined and imported totals from one snapshot. Sum the two
    /// sources separately so that their combined u64 total need not fit i64.
    pub(crate) fn key_press_breakdown(
        &self,
        local_date: i64,
    ) -> Result<(KeyPressTotals, KeyPressTotals)> {
        let mut totals = KeyPressTotals::default();
        let mut imported = KeyPressTotals::default();
        let mut stmt = self.conn.prepare(
            "SELECT side, skin_offset, SUM(presses),
                    SUM(CASE WHEN local_date = ?1 THEN presses ELSE 0 END), 0
             FROM key_press_counts GROUP BY side, skin_offset
             UNION ALL
             SELECT side, skin_offset, SUM(presses),
                    SUM(CASE WHEN local_date = ?1 THEN presses ELSE 0 END), 1
             FROM imported_key_press_counts GROUP BY side, skin_offset",
        )?;
        let mut rows = stmt.query([local_date])?;
        while let Some(row) = rows.next()? {
            let side: usize = row.get(0)?;
            let offset: usize = row.get(1)?;
            if side < totals.total.len() && offset < totals.total[side].len() {
                let total: u64 = row.get(2)?;
                let today: u64 = row.get(3)?;
                totals.total[side][offset] += total;
                totals.today[side][offset] += today;
                if row.get::<_, bool>(4)? {
                    imported.total[side][offset] = total;
                    imported.today[side][offset] = today;
                }
            }
        }
        Ok((totals, imported))
    }

    /// Persist the delta, never a replacement computed from a possibly old snapshot.
    pub(crate) fn add_key_presses(
        &mut self,
        local_date: i64,
        delta: &KeyPressCounts,
    ) -> Result<()> {
        let tx = self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        {
            let mut insert = tx.prepare(
                "INSERT INTO key_press_counts (local_date, side, skin_offset, presses)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(local_date, side, skin_offset)
                 DO UPDATE SET presses = presses + excluded.presses",
            )?;
            for (side, lanes) in delta.iter().enumerate() {
                for (offset, &presses) in lanes.iter().enumerate() {
                    if presses > 0 {
                        insert.execute((local_date, side, offset, presses))?;
                    }
                }
            }
        }
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::migration::{SCORE_MIGRATIONS, run_migrations, run_score_migrations};
    use rusqlite::Connection;

    impl ScoreDatabase {
        // Finish the competing transaction exactly when the caller asks for
        // the writer lock. A deferred read-to-write upgrade in WAL mode fails
        // without waiting, even with a busy timeout.
        pub(in crate::storage) fn hold_key_press_writer_until_next_write(&mut self) {
            let writer = ScoreDatabase::open(&self.file_path().unwrap()).unwrap();
            writer
                .conn()
                .execute_batch(
                    "BEGIN IMMEDIATE;
                     INSERT INTO key_press_counts (local_date, side, skin_offset, presses)
                     VALUES (20261221, 0, 1, 1)
                     ON CONFLICT DO UPDATE SET presses = presses + 1;",
                )
                .unwrap();
            self.conn_mut()
                .busy_handler(Some(move |_| writer.conn().execute_batch("COMMIT").is_ok()))
                .unwrap();
        }
    }

    #[test]
    fn upgrade_keeps_scores_and_sums_each_side_and_local_day() {
        let mut conn = Connection::open_in_memory().unwrap();
        let before = SCORE_MIGRATIONS.partition_point(|m| m.version < 51);
        run_migrations(&mut conn, &SCORE_MIGRATIONS[..before]).unwrap();
        conn.execute(
            "INSERT INTO imported_player_stats VALUES
             (1, 42, 5, 1000, 50, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1)",
            [],
        )
        .unwrap();
        run_score_migrations(&mut conn).unwrap();
        let mut db = ScoreDatabase::from_connection(conn);
        assert_eq!(db.key_press_totals(20261222).unwrap(), KeyPressTotals::default());
        let mut delta = KeyPressCounts::default();
        delta[0][1] = 3;
        delta[1][1] = 6;
        delta[1][26] = 2;
        db.add_key_presses(20261221, &delta).unwrap();
        delta[0][1] = 7;
        delta[1][1] = 0;
        db.add_key_presses(20261222, &delta).unwrap();
        db.add_key_presses(20261222, &delta).unwrap();
        run_score_migrations(db.conn_mut()).unwrap();
        let counts = db.key_press_totals(20261222).unwrap();
        assert_eq!((counts.total[0][1], counts.today[0][1]), (17, 14));
        assert_eq!((counts.total[1][1], counts.today[1][1]), (6, 0));
        assert_eq!((counts.total[1][26], counts.today[1][26]), (6, 4));
        let saved: i64 = db
            .conn()
            .query_row("SELECT play_count FROM imported_player_stats", [], |row| row.get(0))
            .unwrap();
        assert_eq!(saved, 42);
        let rows: usize = db
            .conn()
            .query_row("SELECT COUNT(*) FROM key_press_counts", [], |row| row.get(0))
            .unwrap();
        assert_eq!(rows, 5);
    }

    #[test]
    fn failed_batch_leaves_all_lanes_unmodified() {
        let mut conn = Connection::open_in_memory().unwrap();
        run_score_migrations(&mut conn).unwrap();
        let mut db = ScoreDatabase::from_connection(conn);
        let mut delta = KeyPressCounts::default();
        delta[0][0] = 9;
        delta[1][1] = u64::MAX;
        assert!(db.add_key_presses(20261221, &delta).is_err());
        assert_eq!(db.key_press_totals(20261221).unwrap(), KeyPressTotals::default());
    }
}
