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

impl ChartSource {
    pub fn locator(&self) -> Result<ChartLocator> {
        ChartLocator::parse(&self.path)
    }
    fn active(&self, roots: &scope::SongRootScope) -> bool {
        file_active(&self.path, self.root_id, roots)
    }

    fn readable(&self) -> bool {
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
    let roots = scope::SongRootScope::load(conn)?;
    let mut sources = sources_for_hash(conn, column, hash)?;
    sources.sort_by_key(|source| source.chart.chart_id != preferred.unwrap_or(-1));
    Ok(sources
        .into_iter()
        .find(|source| source.active(&roots) && source.readable())
        .map(|source| source.chart.chart_id))
}

impl LibraryDatabase {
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
        available_chart_id_for_hash(&self.conn, "sha256", &hash_to_hex(&sha256), None)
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
        let mut errors = Vec::new();
        for source in self.chart_source_candidates(chart_id, true)? {
            if self.archive_import_is_current(&source) {
                return Ok(source);
            }
            match source.locator().and_then(|locator| locator.read_bytes()) {
                Ok(bytes)
                    if bmz_chart::hash::compute_chart_identity(&bytes).file_sha256
                        == source.chart.sha256 =>
                {
                    return Ok(source);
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
        self.load_source_using(chart_id, |source| {
            anyhow::ensure!(
                !source.locator()?.is_archive(),
                "archive playback requires an explicit cache root: {}",
                source.path.display()
            );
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
        self.load_source_using(chart_id, |source| {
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
        let (source, (resolved, import)) = self.load_source_using(chart_id, |source| {
            let resolved = source.locator()?.resolve_with_archive_prefetch(prefetch_assets)?;
            let bytes = bmz_song_resource::read_file(&resolved.path)?;
            let import =
                self.import_chart_source(source, &resolved.path, &bytes, random.clone(), true)?;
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
