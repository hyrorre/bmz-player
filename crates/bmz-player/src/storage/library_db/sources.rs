use super::*;

#[cfg(test)]
mod tests;
use crate::chart_source::{ChartLocator, ResolvedChartSource};
use anyhow::{Context, bail};
use bmz_chart::import::{
    AssetLookup, BmsRandomSource, ImportResult, import_chart_bytes_with_encoding,
};

/// A single copy's identity, assets and metadata must travel together.
#[derive(Debug, Clone)]
pub struct ChartSource {
    pub chart: ChartListItem,
    pub path: PathBuf,
    pub import_version: i64,
    root_id: Option<i64>,
}

/// Result of verifying a chart source for path-based playback, optionally refreshing
/// the library entry when the file at the selected path changed on disk.
#[derive(Debug, Clone)]
pub struct VerifiedChartSource {
    pub source: ChartSource,
    pub refreshed: bool,
    /// Exact bytes read during verification/refresh so playback preload can reuse them
    /// without re-reading from disk.
    pub verified_bytes: Option<std::sync::Arc<Vec<u8>>>,
}

impl ChartSource {
    pub fn locator(&self) -> Result<ChartLocator> {
        ChartLocator::parse(&self.path)
    }
    fn active(&self, roots: &scope::SongRootScope) -> bool {
        file_active(&self.path, self.root_id, roots)
    }

    pub(crate) fn readable(&self) -> bool {
        file_readable(&self.path)
    }
}

fn file_active(path: &Path, root_id: Option<i64>, roots: &scope::SongRootScope) -> bool {
    if roots.is_unrestricted() {
        return true;
    }
    let path = path.to_string_lossy();
    roots.contains_file_in_enabled_root(&path)
        || (!roots.contains_file(&path)
            && (root_id.is_none() || roots.contains_file_in_partial_scan(&path)))
}

fn file_readable(path: &Path) -> bool {
    ChartLocator::parse(path).is_ok_and(|locator| locator.readable())
}

/// A file linked to a listed chart: (path, root id, chart import version).
type OwnChartFile = (PathBuf, Option<i64>, i64);

#[derive(Clone, Copy, PartialEq, Eq)]
enum SourceLookup {
    VerifyFiles,
    Registered,
    RegisteredReplacements,
}

pub(crate) fn prime_archive_generations(conn: &Connection) -> Result<()> {
    let mut stmt = conn.prepare("SELECT path, stamp, generation FROM song_archive_fingerprints")?;
    let rows = stmt.query_map([], |row| {
        Ok(crate::song_archive::GenerationRecord {
            path: PathBuf::from(row.get::<_, String>(0)?),
            stamp: row.get(1)?,
            generation: crate::song_archive::ArchiveGeneration { fingerprint: row.get(2)? },
        })
    })?;
    for record in rows {
        crate::song_archive::remember_generation(record?);
    }
    Ok(())
}

fn sources_for_hash(conn: &Connection, column: &str, hash: &str) -> Result<Vec<ChartSource>> {
    debug_assert!(matches!(column, "sha256" | "md5"));
    let mut stmt = conn.prepare(&format!(
        "SELECT {CHART_LIST_ITEM_COLUMNS_C}, f.path, f.root_id, c.import_version
         FROM charts c
         JOIN chart_file_links l ON l.chart_id = c.id
         JOIN chart_files f ON f.id = l.chart_file_id
         WHERE c.{column} = ?1
         ORDER BY c.import_version DESC, c.id DESC, f.path COLLATE NOCASE"
    ))?;
    let rows = stmt.query_map([hash], |row| {
        Ok(ChartSource {
            chart: chart_list_item_from_row(row)?,
            path: PathBuf::from(row.get::<_, String>("path")?),
            root_id: row.get("root_id")?,
            import_version: row.get("import_version")?,
        })
    })?;
    rows.collect::<rusqlite::Result<Vec<_>>>().map_err(Into::into)
}

pub(crate) fn available_chart_id_for_hash(
    conn: &Connection,
    column: &str,
    hash: &str,
    preferred: Option<i64>,
) -> Result<Option<i64>> {
    Ok(available_chart_for_hash(conn, column, hash, preferred)?.map(|chart| chart.chart_id))
}

fn available_chart_for_hash(
    conn: &Connection,
    column: &str,
    hash: &str,
    preferred: Option<i64>,
) -> Result<Option<ChartListItem>> {
    let roots = scope::SongRootScope::load(conn)?;
    let mut sources = sources_for_hash(conn, column, hash)?;
    sources.sort_by_key(|source| source.chart.chart_id != preferred.unwrap_or(-1));
    Ok(sources
        .into_iter()
        .find(|source| source.active(&roots) && source.readable())
        .map(|source| source.chart))
}

impl LibraryDatabase {
    /// Capture candidates and IR exclusions from one scan generation. Leave
    /// file and archive readability checks to the caller after committing.
    pub(crate) fn chart_query_snapshot(
        &self,
        sha256: [u8; 32],
    ) -> Result<(Vec<ChartSource>, Vec<PathBuf>)> {
        let read = self.conn.unchecked_transaction()?;
        let roots = scope::SongRootScope::load(&read)?;
        let mut candidates = sources_for_hash(&read, "sha256", &hash_to_hex(&sha256))?;
        // Disabled roots still count for IR privacy. Preserve the usual hash
        // lookup order when narrowing the list of playable candidates.
        let mut paths: Vec<_> = candidates.iter().map(|source| source.path.clone()).collect();
        candidates.retain(|source| source.active(&roots));
        let md5s: HashSet<_> = candidates.iter().map(|source| source.chart.md5).collect();
        for md5 in md5s {
            paths.extend(self.ir_chart_paths(None, Some(&hash_to_hex(&md5)))?);
        }
        read.commit()?;
        paths.sort_unstable();
        paths.dedup();
        Ok((candidates, paths))
    }

    pub(crate) fn ir_chart_paths(
        &self,
        sha256: Option<&str>,
        md5: Option<&str>,
    ) -> Result<Vec<PathBuf>> {
        let mut paths = Vec::new();
        for (column, hash) in [("sha256", sha256), ("md5", md5)] {
            let Some(hash) = hash else { continue };
            let sql = format!(
                "SELECT f.path FROM charts c
                 JOIN chart_file_links l ON l.chart_id = c.id
                 JOIN chart_files f ON f.id = l.chart_file_id
                 WHERE c.{column} = ?1"
            );
            let mut statement = self.conn.prepare_cached(&sql)?;
            let rows = statement.query_map([hash.to_ascii_lowercase()], |row| {
                row.get::<_, String>(0).map(PathBuf::from)
            })?;
            for row in rows {
                paths.push(row?);
            }
        }
        Ok(paths)
    }

    /// Resolve a list in batches, sharing root lookup and file checks for duplicates.
    pub fn available_chart_sources(
        &self,
        charts: &[&ChartListItem],
    ) -> Result<HashMap<i64, ChartSource>> {
        self.chart_sources_for_list(charts, SourceLookup::VerifyFiles)
    }

    /// Use the last successful scan's file registrations, without touching song disks.
    /// Missing registrations are pruned by complete scans; playback still verifies files.
    /// Files linked to each listed chart, in the order the hash lookup prefers a chart's
    /// own copies.
    fn own_chart_files(
        &self,
        charts: &[&ChartListItem],
    ) -> Result<HashMap<i64, Vec<OwnChartFile>>> {
        crate::storage::common::fill_temp_values(
            &self.conn,
            "requested_chart_ids",
            charts.iter().map(|chart| chart.chart_id),
        )?;
        let mut stmt = self.conn.prepare_cached(
            "SELECT l.chart_id, f.path, f.root_id, c.import_version
             FROM temp.requested_chart_ids r
             JOIN chart_file_links l ON l.chart_id = r.value
             JOIN chart_files f ON f.id = l.chart_file_id
             JOIN charts c ON c.id = l.chart_id
             ORDER BY l.chart_id, f.path COLLATE NOCASE",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                (PathBuf::from(row.get::<_, String>(1)?), row.get(2)?, row.get(3)?),
            ))
        })?;
        let mut files: HashMap<i64, Vec<OwnChartFile>> = HashMap::with_capacity(charts.len());
        for row in rows {
            let (chart_id, file) = row?;
            files.entry(chart_id).or_default().push(file);
        }
        Ok(files)
    }

    pub fn registered_chart_sources(
        &self,
        charts: &[&ChartListItem],
    ) -> Result<HashMap<i64, ChartSource>> {
        self.chart_sources_for_list(charts, SourceLookup::Registered)
    }

    /// The Select list already owns the metadata for each original copy.
    pub(crate) fn registered_chart_replacements(
        &self,
        charts: &[&ChartListItem],
    ) -> Result<HashMap<i64, ChartSource>> {
        self.chart_sources_for_list(charts, SourceLookup::RegisteredReplacements)
    }

    fn chart_sources_for_list(
        &self,
        charts: &[&ChartListItem],
        lookup: SourceLookup,
    ) -> Result<HashMap<i64, ChartSource>> {
        if charts.is_empty() {
            return Ok(HashMap::new());
        }
        let verify_files = lookup == SourceLookup::VerifyFiles;
        let roots = scope::SongRootScope::load(&self.conn)?;
        let mut readable = HashMap::new();
        let mut resolved = HashMap::new();
        // A listed chart is almost always its own active copy. Reading only its file rows
        // avoids re-reading every chart row by hash (68k charts: ~1.3 s); the hash lookup
        // below remains for charts whose own copy is inactive or unreadable.
        let own_files = self.own_chart_files(charts)?;
        let mut remaining = Vec::new();
        for chart in charts {
            let own =
                own_files.get(&chart.chart_id).into_iter().flatten().find(|(path, root_id, _)| {
                    file_active(path, *root_id, &roots)
                        && (!verify_files
                            || *readable.entry(path.clone()).or_insert_with(|| file_readable(path)))
                });
            match own {
                Some(_) if lookup == SourceLookup::RegisteredReplacements => {}
                Some((path, root_id, import_version)) => {
                    resolved.insert(
                        chart.chart_id,
                        ChartSource {
                            chart: (*chart).clone(),
                            path: path.clone(),
                            import_version: *import_version,
                            root_id: *root_id,
                        },
                    );
                }
                None => remaining.push(*chart),
            }
        }
        if remaining.is_empty() {
            return Ok(resolved);
        }
        let charts = remaining.as_slice();
        let mut hashes: Vec<_> = charts.iter().map(|chart| hash_to_hex(&chart.sha256)).collect();
        hashes.sort_unstable();
        hashes.dedup();
        let mut candidates: HashMap<[u8; 32], Vec<ChartSource>> = HashMap::new();
        for chunk in hashes.chunks(CHART_HASH_LOOKUP_BATCH_SIZE) {
            let placeholders = std::iter::repeat_n("?", chunk.len()).collect::<Vec<_>>().join(",");
            let mut stmt = self.conn.prepare(&format!(
                "SELECT {CHART_LIST_ITEM_COLUMNS_C}, f.path, f.root_id, c.import_version
                 FROM charts c
                 JOIN chart_file_links l ON l.chart_id = c.id
                 JOIN chart_files f ON f.id = l.chart_file_id
                 WHERE c.sha256 IN ({placeholders})
                 ORDER BY c.import_version DESC, c.id DESC, f.path COLLATE NOCASE"
            ))?;
            let rows = stmt.query_map(rusqlite::params_from_iter(chunk), |row| {
                Ok(ChartSource {
                    chart: chart_list_item_from_row(row)?,
                    path: PathBuf::from(row.get::<_, String>("path")?),
                    root_id: row.get("root_id")?,
                    import_version: row.get("import_version")?,
                })
            })?;
            for row in rows {
                let source = row?;
                if source.active(&roots) {
                    candidates.entry(source.chart.sha256).or_default().push(source);
                }
            }
        }
        for chart in charts {
            if let Some(sources) = candidates.get(&chart.sha256) {
                // Preserve each requested copy's assets, even for identical hashes.
                let preferred = sources.iter().filter(|s| s.chart.chart_id == chart.chart_id);
                let fallback = sources.iter().filter(|s| s.chart.chart_id != chart.chart_id);
                if let Some(source) = preferred.chain(fallback).find(|source| {
                    !verify_files
                        || *readable.entry(source.path.clone()).or_insert_with(|| source.readable())
                }) && (lookup != SourceLookup::RegisteredReplacements
                    || chart.chart_id != source.chart.chart_id)
                {
                    resolved.insert(chart.chart_id, source.clone());
                }
            }
        }
        Ok(resolved)
    }

    /// Metadata consumers (score/replay import and IR) do not require chart files.
    /// Prefer the newest parser version and active copies, excluding stale copies
    /// from duplicate-consistency checks when a better metadata tier is available.
    pub fn preferred_chart_metadata(&self, sha256: [u8; 32]) -> Result<Vec<ChartSource>> {
        let roots = scope::SongRootScope::load(&self.conn)?;
        let mut sources = sources_for_hash(&self.conn, "sha256", &hash_to_hex(&sha256))?;
        let rank = |source: &ChartSource| (source.import_version, source.active(&roots));
        if let Some(best) = sources.iter().map(&rank).max() {
            sources.retain(|source| rank(source) == best);
        }
        sources.sort_by_cached_key(|source| {
            (!source.readable(), std::cmp::Reverse(source.chart.chart_id))
        });
        sources.dedup_by_key(|source| source.chart.chart_id);
        Ok(sources)
    }

    pub fn available_chart_id_by_sha256(&self, sha256: [u8; 32]) -> Result<Option<i64>> {
        Ok(self.available_chart_by_sha256(sha256)?.map(|chart| chart.chart_id))
    }

    /// Return the metadata of the same active, readable copy without a second lookup.
    pub(crate) fn available_chart_by_sha256(
        &self,
        sha256: [u8; 32],
    ) -> Result<Option<ChartListItem>> {
        available_chart_for_hash(&self.conn, "sha256", &hash_to_hex(&sha256), None)
    }

    pub fn available_chart_source(&self, chart_id: i64) -> Result<Option<ChartSource>> {
        Ok(self
            .chart_source_candidates(chart_id, false)?
            .into_iter()
            .find(|source| source.readable()))
    }

    /// Resolve the copy before creating a play/skin session. A readable file may
    /// have been overwritten since scanning, so availability alone is insufficient.
    pub fn verified_chart_source(&self, chart_id: i64) -> Result<ChartSource> {
        Ok(self.verified_chart_source_with_bytes(chart_id)?.source)
    }

    pub fn verified_chart_source_with_bytes(&self, chart_id: i64) -> Result<VerifiedChartSource> {
        let mut errors = Vec::new();
        for source in self.chart_source_candidates(chart_id, true)? {
            if self.archive_import_is_current(&source) {
                return Ok(VerifiedChartSource { source, refreshed: false, verified_bytes: None });
            }
            match source.locator().and_then(|locator| locator.read_bytes()) {
                Ok(bytes)
                    if bmz_chart::hash::compute_chart_identity(&bytes).file_sha256
                        == source.chart.sha256 =>
                {
                    return Ok(VerifiedChartSource {
                        source,
                        refreshed: false,
                        verified_bytes: Some(std::sync::Arc::new(bytes)),
                    });
                }
                Ok(_) => errors
                    .push(format!("{}: file hash changed; rescan library", source.path.display())),
                Err(error) => errors.push(format!("{}: {error}", source.path.display())),
            }
        }
        bail!(
            "no usable chart file for chart {chart_id}: {}",
            if errors.is_empty() {
                "no copy in enabled song roots".to_string()
            } else {
                errors.join("; ")
            }
        )
    }

    /// Resolve a chart source for normal path-based single-chart playback.
    ///
    /// If the file at the selected chart's own path is readable but its SHA-256
    /// differs from the registered value, re-parse those exact bytes and update
    /// the library entry in place so playback can proceed with the new chart.
    pub fn verify_or_refresh_chart_source(
        &mut self,
        chart_id: i64,
        scanned_at: i64,
    ) -> Result<VerifiedChartSource> {
        let Some(own_source) = self.own_chart_source(chart_id)? else {
            return self.verified_chart_source_with_bytes(chart_id);
        };
        let roots = scope::SongRootScope::load(&self.conn)?;
        if !own_source.active(&roots) && own_source.root_id.is_some() {
            return self.verified_chart_source_with_bytes(chart_id);
        }
        if self.archive_import_is_current(&own_source) {
            return Ok(VerifiedChartSource {
                source: own_source,
                refreshed: false,
                verified_bytes: None,
            });
        }
        let locator = own_source.locator()?;
        if let ChartLocator::Archive { container, entry } = &locator {
            match crate::song_archive::read_chart(container, entry, &Default::default()) {
                Ok(read) => {
                    let actual_sha256 =
                        bmz_chart::hash::compute_chart_identity(&read.bytes).file_sha256;
                    if actual_sha256 == own_source.chart.sha256 {
                        return Ok(VerifiedChartSource {
                            source: own_source,
                            refreshed: false,
                            verified_bytes: Some(std::sync::Arc::new(read.bytes)),
                        });
                    }
                    let index = crate::song_archive::inspect(container, &Default::default())?;
                    anyhow::ensure!(
                        read.generation == index.generation,
                        "archive changed during chart refresh"
                    );
                    let updated_source = self.refresh_archive_chart_source_from_bytes(
                        &own_source,
                        container,
                        entry,
                        &index,
                        &read.bytes,
                        actual_sha256,
                        scanned_at,
                    )?;
                    return Ok(VerifiedChartSource {
                        source: updated_source,
                        refreshed: true,
                        verified_bytes: Some(std::sync::Arc::new(read.bytes)),
                    });
                }
                Err(_) => {
                    return self.verified_chart_source_with_bytes(chart_id);
                }
            }
        }
        let bytes = match locator.read_bytes() {
            Ok(bytes) => bytes,
            Err(_) => {
                return self.verified_chart_source_with_bytes(chart_id);
            }
        };
        let actual_sha256 = bmz_chart::hash::compute_chart_identity(&bytes).file_sha256;
        if actual_sha256 == own_source.chart.sha256 {
            return Ok(VerifiedChartSource {
                source: own_source,
                refreshed: false,
                verified_bytes: Some(std::sync::Arc::new(bytes)),
            });
        }
        let updated_source =
            self.refresh_chart_source_from_bytes(&own_source, &bytes, actual_sha256, scanned_at)?;
        Ok(VerifiedChartSource {
            source: updated_source,
            refreshed: true,
            verified_bytes: Some(std::sync::Arc::new(bytes)),
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn refresh_archive_chart_source_from_bytes(
        &mut self,
        source: &ChartSource,
        container: &Path,
        entry: &str,
        archive_index: &crate::song_archive::ArchiveIndex,
        bytes: &[u8],
        new_sha256: [u8; 32],
        scanned_at: i64,
    ) -> Result<ChartSource> {
        let metadata = std::fs::metadata(container)
            .with_context(|| format!("failed to stat changed archive {}", container.display()))?;
        let modified_at = crate::storage::common::chart_mtime_seconds(metadata.modified().ok());
        let file_size = bytes.len() as u64;
        let (revision, encoding) = self.chart_encoding(&new_sha256)?;
        let mut import = import_chart_bytes_with_encoding(
            &source.path,
            bytes,
            BmsRandomSource::Seed(None),
            AssetLookup::Resolve { warn_missing: false },
            encoding,
        )
        .with_context(|| format!("failed to parse changed chart {}", source.path.display()))?;
        anyhow::ensure!(
            import.chart.identity.file_sha256 == new_sha256,
            "{}: parsed chart hash mismatch during refresh",
            source.path.display()
        );
        import.chart.metadata.preview_file =
            crate::chart_source::ArchivePreviewFiles::new(archive_index)
                .resolve(entry, &import.chart.metadata.preview_file);
        let record = ChartImportRecord {
            root_id: source.root_id,
            file_path: &source.path,
            file_size,
            modified_at,
            scanned_at,
            chart: &import.chart,
        };
        let tx = self.conn.transaction()?;
        check_encoding_revision(&tx, revision)?;
        let (updated_chart_id, chart_file_id) = Self::write_chart_import(&tx, &record)?;
        Self::write_scan_warnings(&tx, chart_file_id, &import.warnings, scanned_at)?;
        // This entry no longer belongs to the last complete scan. Neither the old
        // nor the new fingerprint describes every registered entry until a rescan.
        tx.execute(
            "DELETE FROM song_archive_scans WHERE path = ?1",
            [library_path_key(container)],
        )?;
        tx.commit()?;
        if let Some(folder) = source.path.parent() {
            self.update_folder_document_flags(&[(
                folder.to_path_buf(),
                crate::chart_source::archive_folder_has_document(archive_index, entry),
            )])?;
        }
        self.own_chart_source(updated_chart_id)?.with_context(|| {
            format!("refreshed chart {} missing from library", source.path.display())
        })
    }

    fn own_chart_source(&self, chart_id: i64) -> Result<Option<ChartSource>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {CHART_LIST_ITEM_COLUMNS_C}, f.path, f.root_id, c.import_version
             FROM charts c
             JOIN chart_file_links l ON l.chart_id = c.id
             JOIN chart_files f ON f.id = l.chart_file_id
             WHERE c.id = ?1
             ORDER BY f.path COLLATE NOCASE
             LIMIT 1"
        ))?;
        stmt.query_row([chart_id], |row| {
            Ok(ChartSource {
                chart: chart_list_item_from_row(row)?,
                path: PathBuf::from(row.get::<_, String>("path")?),
                root_id: row.get("root_id")?,
                import_version: row.get("import_version")?,
            })
        })
        .optional()
        .map_err(Into::into)
    }

    fn refresh_chart_source_from_bytes(
        &mut self,
        source: &ChartSource,
        bytes: &[u8],
        new_sha256: [u8; 32],
        scanned_at: i64,
    ) -> Result<ChartSource> {
        let metadata = std::fs::metadata(&source.path)
            .with_context(|| format!("failed to stat changed chart {}", source.path.display()))?;
        let modified_at = crate::storage::common::chart_mtime_seconds(metadata.modified().ok());
        let file_size = bytes.len() as u64;
        let (revision, encoding) = self.chart_encoding(&new_sha256)?;
        let import = import_chart_bytes_with_encoding(
            &source.path,
            bytes,
            BmsRandomSource::Seed(None),
            AssetLookup::Resolve { warn_missing: true },
            encoding,
        )
        .with_context(|| format!("failed to parse changed chart {}", source.path.display()))?;
        anyhow::ensure!(
            import.chart.identity.file_sha256 == new_sha256,
            "{}: parsed chart hash mismatch during refresh",
            source.path.display()
        );
        let record = ChartImportRecord {
            root_id: source.root_id,
            file_path: &source.path,
            file_size,
            modified_at,
            scanned_at,
            chart: &import.chart,
        };
        let tx = self.conn.transaction()?;
        check_encoding_revision(&tx, revision)?;
        let (updated_chart_id, chart_file_id) = Self::write_chart_import(&tx, &record)?;
        Self::write_scan_warnings(&tx, chart_file_id, &import.warnings, scanned_at)?;
        tx.commit()?;
        if let Some(folder) = source.path.parent() {
            self.update_folder_document_flags(&[(
                folder.to_path_buf(),
                crate::storage::scan::folder_has_document(folder),
            )])?;
        }
        self.own_chart_source(updated_chart_id)?.with_context(|| {
            format!("refreshed chart {} missing from library", source.path.display())
        })
    }

    /// An archive chart imported from the archive's current generation is unchanged by
    /// construction, so the window thread need not decode the entry to re-hash it.
    fn archive_import_is_current(&self, source: &ChartSource) -> bool {
        let Ok(ChartLocator::Archive { container, entry }) = source.locator() else {
            return false;
        };
        let Some((generation, version)) = self
            .conn
            .query_row(
                "SELECT generation, import_version FROM song_archive_scans WHERE path = ?1",
                [library_path_key(&container)],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
            )
            .optional()
            .ok()
            .flatten()
        else {
            return false;
        };
        if metadata_version(version) != metadata_version(source.import_version) {
            return false;
        }
        // inspect() only re-hashes when the archive's metadata stamp changed.
        crate::song_archive::inspect(&container, &Default::default()).is_ok_and(|index| {
            index.generation.fingerprint == generation
                && index
                    .entries
                    .iter()
                    .any(|candidate| !candidate.is_directory && candidate.name == entry)
        })
    }

    /// Seed remembered whole-archive hashes so unchanged archives are not re-read.
    pub fn prime_archive_generations(&self) -> Result<()> {
        prime_archive_generations(&self.conn)
    }

    pub fn store_archive_generation(
        &self,
        record: &crate::song_archive::GenerationRecord,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO song_archive_fingerprints (path, stamp, generation) VALUES (?1, ?2, ?3)
             ON CONFLICT(path) DO UPDATE SET stamp = excluded.stamp, generation = excluded.generation
             WHERE stamp IS NOT excluded.stamp OR generation IS NOT excluded.generation",
            rusqlite::params![
                record.path.to_string_lossy(),
                record.stamp,
                record.generation.fingerprint
            ],
        )?;
        Ok(())
    }

    fn chart_source_candidates(
        &self,
        chart_id: i64,
        explicit_import: bool,
    ) -> Result<Vec<ChartSource>> {
        let Some(sha) = self.chart_sha256_by_chart_id(chart_id)? else {
            return Ok(Vec::new());
        };
        let roots = scope::SongRootScope::load(&self.conn)?;
        let mut sources = sources_for_hash(&self.conn, "sha256", &hash_to_hex(&sha))?;
        sources.retain(|source| {
            source.active(&roots)
                || (explicit_import
                    && source.chart.chart_id == chart_id
                    && source.root_id.is_none())
        });
        // Preserve the selected folder and its assets when that copy is usable.
        sources.sort_by_key(|source| source.chart.chart_id != chart_id);
        Ok(sources)
    }

    /// Recheck at load time, including the file hash, and try another copy on failure.
    pub fn load_chart_source(
        &self,
        chart_id: i64,
        random: BmsRandomSource,
    ) -> Result<(ChartSource, ImportResult)> {
        self.load_chart_source_with_verified_bytes(chart_id, random, None)
    }

    pub(crate) fn load_chart_source_with_verified_bytes(
        &self,
        chart_id: i64,
        random: BmsRandomSource,
        verified_bytes: Option<&[u8]>,
    ) -> Result<(ChartSource, ImportResult)> {
        self.load_source_using(chart_id, |source| {
            anyhow::ensure!(
                !source.locator()?.is_archive(),
                "archive playback requires an explicit cache root: {}",
                source.path.display()
            );
            if let Some(bytes) = verified_bytes
                && source.chart.chart_id == chart_id
            {
                return self.import_chart_source(source, &source.path, bytes, random.clone(), true);
            }
            let bytes = source.locator()?.read_bytes()?;
            self.import_chart_source(source, &source.path, &bytes, random.clone(), true)
        })
    }

    /// Metadata-only import. No cache directory is created and assets are not materialized.
    pub fn load_chart_source_bytes(
        &self,
        chart_id: i64,
        random: BmsRandomSource,
    ) -> Result<(ChartSource, ImportResult)> {
        self.load_chart_source_bytes_with_verified_bytes(chart_id, random, None)
    }

    pub(crate) fn load_chart_source_bytes_with_verified_bytes(
        &self,
        chart_id: i64,
        random: BmsRandomSource,
        verified_bytes: Option<&[u8]>,
    ) -> Result<(ChartSource, ImportResult)> {
        self.load_source_using(chart_id, |source| {
            if let Some(bytes) = verified_bytes
                && source.chart.chart_id == chart_id
            {
                return self.import_chart_source(
                    source,
                    &source.path,
                    bytes,
                    random.clone(),
                    false,
                );
            }
            let bytes = source.locator()?.read_bytes()?;
            self.import_chart_source(source, &source.path, &bytes, random.clone(), false)
        })
    }

    /// Import with assets ready to load. Archive charts read the chart and every asset it uses
    /// into memory; the returned source keeps those entries alive.
    pub fn load_chart_source_with_assets(
        &self,
        chart_id: i64,
        random: BmsRandomSource,
    ) -> Result<(ChartSource, ResolvedChartSource, ImportResult)> {
        self.resolve_chart_source_for_play(chart_id, random, true)
    }

    pub(crate) fn resolve_chart_source_for_play(
        &self,
        chart_id: i64,
        random: BmsRandomSource,
        prefetch_assets: bool,
    ) -> Result<(ChartSource, ResolvedChartSource, ImportResult)> {
        self.resolve_chart_source_for_play_with_verified_bytes(
            chart_id,
            random,
            prefetch_assets,
            None,
        )
    }

    pub(crate) fn resolve_chart_source_for_play_with_verified_bytes(
        &self,
        chart_id: i64,
        random: BmsRandomSource,
        prefetch_assets: bool,
        verified_bytes: Option<&[u8]>,
    ) -> Result<(ChartSource, ResolvedChartSource, ImportResult)> {
        let (source, (resolved, import)) = self.load_source_using(chart_id, |source| {
            let resolved = source.locator()?.resolve_with_archive_prefetch(prefetch_assets)?;
            let owned_bytes;
            let bytes = if let Some(bytes) = verified_bytes
                && source.chart.chart_id == chart_id
            {
                bytes
            } else {
                owned_bytes = bmz_song_resource::read_file(&resolved.path)?;
                &owned_bytes
            };
            let import =
                self.import_chart_source(source, &resolved.path, bytes, random.clone(), true)?;
            resolved.validate_chart_assets(&import.chart)?;
            if prefetch_assets {
                resolved.load_chart_assets(&import.chart)?;
            }
            Ok((resolved, import))
        })?;
        Ok((source, resolved, import))
    }

    fn import_chart_source(
        &self,
        source: &ChartSource,
        path: &Path,
        bytes: &[u8],
        random: BmsRandomSource,
        warn_missing: bool,
    ) -> Result<ImportResult> {
        let (_, encoding) = self.chart_encoding(&source.chart.sha256)?;
        let import = import_chart_bytes_with_encoding(
            path,
            bytes,
            random,
            AssetLookup::Resolve { warn_missing },
            encoding,
        )?;
        verify_import(source, &import)?;
        Ok(import)
    }

    fn load_source_using<T>(
        &self,
        chart_id: i64,
        mut load: impl FnMut(&ChartSource) -> Result<T>,
    ) -> Result<(ChartSource, T)> {
        let mut errors = Vec::new();
        for source in self.chart_source_candidates(chart_id, true)? {
            match load(&source)
                .with_context(|| format!("failed to read chart {}", source.path.display()))
            {
                Ok(loaded) => return Ok((source, loaded)),
                Err(error) => errors.push(format!("{error:#}")),
            }
        }
        bail!(
            "no usable chart file for chart {chart_id}: {}",
            if errors.is_empty() {
                "no copy in enabled song roots".to_string()
            } else {
                errors.join("; ")
            }
        )
    }

    /// Resolve at list refresh, never from the per-frame renderer.
    pub fn available_table_entries_at_level(
        &self,
        source_url: &str,
        level: Option<&str>,
    ) -> Result<Vec<TableEntryListItem>> {
        self.table_entries_with_sources(source_url, level, SourceLookup::VerifyFiles)
    }

    pub fn registered_table_entries_at_level(
        &self,
        source_url: &str,
        level: Option<&str>,
    ) -> Result<Vec<TableEntryListItem>> {
        self.table_entries_with_sources(source_url, level, SourceLookup::Registered)
    }

    fn table_entries_with_sources(
        &self,
        source_url: &str,
        level: Option<&str>,
        lookup: SourceLookup,
    ) -> Result<Vec<TableEntryListItem>> {
        let rows = self.list_table_entries_with_chart_at_level(source_url, level)?;
        let charts: Vec<_> = rows.iter().filter_map(|entry| entry.chart.as_ref()).collect();
        let sources = self.chart_sources_for_list(&charts, lookup)?;
        rows.into_iter()
            .map(|mut entry| {
                entry.chart = entry.chart.and_then(|chart| {
                    sources.get(&chart.chart_id).map(|source| source.chart.clone())
                });
                Ok(entry)
            })
            .collect()
    }
}

fn verify_import(source: &ChartSource, import: &ImportResult) -> Result<()> {
    anyhow::ensure!(
        import.chart.identity.file_sha256 == source.chart.sha256,
        "{}: file hash changed; rescan library",
        source.path.display()
    );
    Ok(())
}
