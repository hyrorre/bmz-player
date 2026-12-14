use super::content_cache::{ChartContentCache, ImportWork, ScanImportError};
use super::*;
use crate::chart_source::{ArchivePreviewFiles, ChartLocator};
use crate::song_archive::{self, ArchiveControl};
use crate::storage::library_db::{ChartImportSource, encoding_revision_matches};
use rusqlite::OptionalExtension;

/// A failed decoder/CRC must roll back the whole container, including earlier members.
pub(super) fn import_archive<'a>(
    db: &mut LibraryDatabase,
    container: &Path,
    root_id: i64,
    scanned_at: i64,
    force: bool,
    fingerprints: &HashMap<String, super::super::library_db::ChartFileFingerprint>,
    entries: &[&str],
    expected: &song_archive::ArchiveGeneration,
    control: &ArchiveControl,
    (encoding_revision, cache): (i64, impl FnOnce() -> &'a ChartContentCache),
) -> Result<ScanReport> {
    // Discovery already listed the archive. Its metadata stamp still mapping to the same
    // generation shows it is unchanged without reading the index again (the index cache
    // holds only a few archives); an unknown stamp falls back to inspecting it.
    let record = song_archive::generation_record(container);
    let current = match &record {
        Some(record) => record.generation.clone(),
        None => song_archive::chart_listing(container, control)?.generation.clone(),
    };
    anyhow::ensure!(current == *expected, "archive changed after discovery");
    if let Some(record) = record.or_else(|| song_archive::generation_record(container)) {
        db.store_archive_generation(&record)?;
    }
    let archive_key = crate::storage::library_db::library_path_key(container);
    let previous: Option<(String, i64)> = db
        .conn()
        .query_row(
            "SELECT generation, import_version FROM song_archive_scans WHERE path = ?1",
            [&archive_key],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    // Failed charts report their failed_import_version (0 for older rows). They are
    // recorded for this generation, so an unchanged archive is not decoded again just to
    // fail once more.
    let registered = entries.iter().all(|entry| {
        fingerprints.get(*entry).is_some_and(|fingerprint| {
            matches!(metadata_version(fingerprint.import_version), 0 | CHART_IMPORT_VERSION)
        })
    });
    let mut report = ScanReport::default();
    if !force
        && registered
        && previous.as_ref().is_some_and(|(generation, version)| {
            generation == &current.fingerprint && metadata_version(*version) == CHART_IMPORT_VERSION
        })
    {
        report.summary.skipped = usize_to_u32(entries.len());
        return Ok(report);
    }
    let mark_scanned = |conn: &rusqlite::Connection| {
        // An unchanged generation keeps its recorded failures instead of retrying every scan.
        conn.execute("INSERT INTO song_archive_scans (path, generation, import_version) VALUES (?1, ?2, ?3)
            ON CONFLICT(path) DO UPDATE SET generation = excluded.generation, import_version = excluded.import_version",
            rusqlite::params![archive_key, current.fingerprint, CHART_IMPORT_VERSION])
    };
    if entries.is_empty() {
        let listing = song_archive::chart_listing(container, control)?;
        anyhow::ensure!(listing.generation == *expected, "archive changed after discovery");
        if listing.charts.is_empty() {
            // Pruning needs the scanned generation even when there is nothing to decode.
            mark_scanned(db.conn())?;
            return Ok(report);
        }
    }
    let allowed: HashSet<&str> = entries.iter().copied().collect();
    // Importing needs the entry list for preview lookup; it also rechecks the generation.
    let index = song_archive::inspect(container, control)?;
    anyhow::ensure!(index.generation == *expected, "archive changed after discovery");
    let modified_at = chart_mtime_seconds(Some(std::fs::metadata(container)?.modified()?));
    let started = Instant::now();
    let cache = cache();
    let previews = ArchivePreviewFiles::new(&index);
    let tx = db.conn_mut().transaction()?;
    let scanned = song_archive::scan_charts(container, control, |entry, bytes| {
        let path =
            ChartLocator::Archive { container: container.to_path_buf(), entry: entry.name.clone() }
                .to_path_buf();
        if !allowed.contains(crate::storage::library_db::library_path_key(&path).as_str()) {
            return Ok(());
        }
        let mut work = ImportWork::default();
        let result = cache.import(&path, bytes, &mut work);
        match result {
            Ok(chart) => {
                let preview_file =
                    previews.resolve(&entry.name, chart.prepared.declared_preview_file());
                let record = ChartImportSource {
                    root_id: Some(root_id),
                    file_path: &path,
                    file_size: bytes.len() as u64,
                    modified_at,
                    scanned_at,
                    preview_file: &preview_file,
                };
                let (_, chart_file_id) =
                    LibraryDatabase::write_prepared_chart_import(&tx, &record, &chart.prepared)?;
                report.summary.warnings += LibraryDatabase::write_scan_warnings(
                    &tx,
                    chart_file_id,
                    &chart.warnings,
                    scanned_at,
                )? as u32;
                report.summary.imported += 1;
                report.summary.reused += u32::from(work.reused);
            }
            Err(ScanImportError::Encode(error)) => return Err(error),
            Err(ScanImportError::Chart(error)) => {
                let message = error.to_string();
                LibraryDatabase::write_failed_chart(
                    &tx,
                    Some(root_id),
                    &path,
                    bytes.len() as u64,
                    modified_at,
                    scanned_at,
                    &message,
                    super::import::failed_import_version(&error),
                )?;
                report.summary.failed += 1;
                report.failures.push(ScanFailure { path, message });
            }
        }
        Ok(())
    })?;
    anyhow::ensure!(
        scanned.generation == index.generation,
        "archive changed between discovery and import"
    );
    mark_scanned(&tx)?;
    if !encoding_revision_matches(&tx, encoding_revision)? {
        // Decoded with outdated overrides: keep the previous registrations and the
        // previous archive scan record, so the next scan imports the archive again.
        drop(tx);
        tracing::warn!(
            archive = %container.display(),
            "chart encoding overrides changed during the archive import; deferring it"
        );
        let mut deferred = ScanReport::default();
        deferred.summary.deferred = usize_to_u32(entries.len());
        return Ok(deferred);
    }
    tx.commit()?;
    report.timing.parse_ms = started.elapsed().as_millis();
    Ok(report)
}
