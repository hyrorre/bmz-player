use super::*;
use crate::storage::collection_db::CollectionDatabase;
use rusqlite::params;
use std::collections::HashSet;

/// The low two bits identify song and chart favorites in both database formats.
pub(super) fn import(
    source: &Connection,
    table: &str,
    library: &LibraryDatabase,
    collection: &CollectionDatabase,
    now: i64,
    reviewed: &HashSet<String>,
) -> Result<ScoreImportReport> {
    let extra = optional_columns(source, table, &["title", "artist", "path"])?;
    let mut stmt = source.prepare(&format!(
        "SELECT sha256,favorite,{extra} FROM {table} WHERE (favorite & 3)<>0 ORDER BY sha256"
    ))?;
    let mut rows = stmt.query([])?;
    let mut report = ScoreImportReport::default();
    let tx = collection.conn().unchecked_transaction()?;
    let mut folders = HashSet::new();
    for song in collection.favorite_song_records()? {
        folders.insert(song.origin_folder_hint.replace('\\', "/"));
        for chart in library.list_charts_by_sha256(song.representative_sha256)? {
            folders.insert(chart.folder_path.replace('\\', "/"));
        }
    }
    while let Some(row) = rows.next()? {
        report.scanned += 1;
        let sha = row.get::<_, Option<String>>(0)?.unwrap_or_default().to_ascii_lowercase();
        if reviewed.contains(&sha) {
            report.skipped += 1;
            continue;
        }
        let Ok(hash) = hex_to_hash::<32>(&sha) else {
            report.skipped += 1;
            report.issue(ScoreImportIssueKind::MissingChart, "favorite without a SHA-256");
            continue;
        };
        let flags: i64 = row.get(1)?;
        let path = row.get::<_, Option<String>>(4)?.unwrap_or_default().replace('\\', "/");
        let (title, artist, folder) =
            if let Some(chart) = library.list_charts_by_sha256(hash)?.into_iter().next() {
                (chart.title, chart.artist, chart.folder_path.replace('\\', "/"))
            } else {
                (
                    row.get::<_, Option<String>>(2)?.unwrap_or_default(),
                    row.get::<_, Option<String>>(3)?.unwrap_or_default(),
                    path.rsplit_once('/').map_or("", |(parent, _)| parent).to_owned(),
                )
            };
        let values = params![sha, title, artist, folder, path, now];
        let mut changed = 0;
        if flags & 2 != 0 {
            changed += tx.execute(
                "INSERT INTO favorite_charts(chart_sha256, title_hint, artist_hint, folder_hint,
                                             chart_path_hint, created_at, updated_at)
                 VALUES (?1,?2,?3,?4,?5,?6,?6) ON CONFLICT(chart_sha256) DO NOTHING",
                values,
            )?;
        }
        if flags & 1 != 0 && (folder.is_empty() || folders.insert(folder.clone())) {
            changed += tx.execute(
                "INSERT INTO favorite_songs(representative_sha256, title_hint, artist_hint,
                                            origin_folder_hint, origin_chart_path_hint, created_at, updated_at)
                 VALUES (?1,?2,?3,?4,?5,?6,?6) ON CONFLICT(representative_sha256) DO NOTHING",
                values,
            )?;
        }
        report.matched += 1;
        if changed > 0 {
            report.imported += 1;
        } else {
            report.skipped += 1;
        }
    }
    tx.commit()?;
    Ok(report)
}
