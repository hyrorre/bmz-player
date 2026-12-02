use super::*;
use rusqlite::params_from_iter;

pub(super) fn lr2_player(source: &Connection, scores: &mut ScoreDatabase) -> Result<bool> {
    // Personal score files have one player. Never combine multiple player identities.
    let mut stmt = source.prepare(
        "SELECT playcount, clear, fail, playtime, maxcombo, perfect, great, good, bad, poor
         FROM player LIMIT 2",
    )?;
    let mut rows = stmt.query([])?;
    let Some(row) = rows.next()? else { return Ok(false) };
    let values = (0..10).map(|i| row.get::<_, u64>(i)).collect::<rusqlite::Result<Vec<_>>>()?;
    anyhow::ensure!(
        rows.next()?.is_none() && values[1] <= values[0],
        "invalid LR2 player counters or multiple players"
    );
    scores.conn().execute(
        "INSERT OR REPLACE INTO imported_lr2_player VALUES(1,?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
        params_from_iter(values),
    )?;
    Ok(true)
}

pub(super) fn daily_snapshots(source: &Connection, tx: &Connection) -> Result<()> {
    let mut stmt = source.prepare(
        "SELECT date, playcount, clear, playtime, maxcombo, epg, lpg, egr, lgr, egd, lgd,
                ebd, lbd, epr, lpr, ems, lms FROM player ORDER BY date",
    )?;
    let mut rows = stmt.query([])?;
    // The daily series and the latest cumulative total represent the same profile.
    // Replacing them together also handles a restored backup or a different source.
    tx.execute("DELETE FROM imported_daily_stats", [])?;
    let mut insert = tx.prepare(
        "INSERT INTO imported_daily_stats VALUES
         (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17)",
    )?;
    while let Some(row) = rows.next()? {
        let values = (0..17)
            .map(|i| row.get::<_, Option<u64>>(i).map(Option::unwrap_or_default))
            .collect::<rusqlite::Result<Vec<_>>>()?;
        anyhow::ensure!(values[2] <= values[1], "invalid daily clear count");
        insert.execute(params_from_iter(values))?;
    }
    Ok(())
}
