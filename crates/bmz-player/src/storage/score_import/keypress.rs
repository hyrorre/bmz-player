use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, Transaction};

use super::table_exists;
use crate::datetime::local_date;

/// Like the cumulative player stats, one snapshot covers the whole beatoraja
/// family, independent of the rule selected for chart scores.
pub(super) fn replace(source: &Connection, tx: &Transaction<'_>) -> Result<()> {
    if !table_exists(source, "keypress")? {
        return Ok(());
    }
    let mut stmt = source.prepare("SELECT date, side, skin_offset, [count] FROM keypress")?;
    let mut rows = stmt.query([])?;
    tx.execute("DELETE FROM imported_key_press_counts", [])?;
    let mut insert = tx.prepare(
        "INSERT INTO imported_key_press_counts (local_date, side, skin_offset, presses)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(side, skin_offset, local_date) DO UPDATE SET presses=presses+excluded.presses",
    )?;
    while let Some(row) = rows.next()? {
        // ScoreDatabaseAccessor.today() stores local midnight in Unix seconds.
        let seconds: i64 = row.get(0)?;
        ensure!((1..100_000_000_000).contains(&seconds), "invalid keypress date");
        let side: i64 = row.get(1)?;
        let offset: i64 = row.get(2)?;
        let count: i64 = row.get(3)?;
        insert
            .execute((local_date(seconds), side, offset, count))
            .context("invalid keypress row")?;
    }
    // Reject a snapshot that would make SQLite's per-lane SUM overflow on load.
    tx.query_row(
        "SELECT MAX(total) FROM (
            SELECT SUM(presses) AS total FROM imported_key_press_counts GROUP BY side, skin_offset
        )",
        [],
        |_| Ok(()),
    )
    .context("invalid keypress totals")?;
    Ok(())
}
