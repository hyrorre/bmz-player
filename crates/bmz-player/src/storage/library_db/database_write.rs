use super::*;

impl LibraryDatabase {
    /// The paths omitted by all roots. Check the stored path against discovery
    /// before allocating it or normalizing it for the lexical scope checks.
    pub(crate) fn chart_paths_not_discovered(
        &self,
        discovered: &HashSet<&str>,
        only_root: Option<&Path>,
    ) -> Result<ChartPathIndex> {
        let prefix = only_root.map(library_path_key);
        let prefix = prefix.as_deref().map(|root| root.trim_end_matches('/'));
        let mut stmt;
        let mut query = if let Some([drive, b':', ..]) = prefix.map(str::as_bytes)
            && drive.is_ascii_alphabetic()
        {
            // These disjoint ranges all use the existing binary path index. Keep
            // namespace-prefixed paths and non-ASCII initials for the full scope check.
            stmt = self.conn.prepare_cached(
                r"SELECT id, path FROM chart_files WHERE path GLOB ?1
                  UNION ALL SELECT id, path FROM chart_files WHERE path GLOB ?2
                  UNION ALL SELECT id, path FROM chart_files WHERE path GLOB '/*'
                  UNION ALL SELECT id, path FROM chart_files WHERE path GLOB '\*'
                  UNION ALL SELECT id, path FROM chart_files WHERE path >= char(128)",
            )?;
            let drive = char::from(*drive);
            stmt.query([
                format!("{}:*", drive.to_ascii_lowercase()),
                format!("{}:*", drive.to_ascii_uppercase()),
            ])?
        } else {
            stmt = self.conn.prepare_cached("SELECT id, path FROM chart_files")?;
            stmt.query([])?
        };
        let mut rows = Vec::new();
        while let Some(row) = query.next()? {
            let path = row.get_ref(1)?.as_str()?;
            if prefix.is_none_or(|root| may_start_with_root(path, root))
                && !discovered.contains(path)
            {
                rows.push(IndexedChartPath {
                    id: row.get(0)?,
                    path: path.to_owned(),
                    key: scope_key(path),
                });
            }
        }
        Ok(ChartPathIndex { rows })
    }

    /// Only remove confirmed missing files within a successfully scanned scope.
    /// Do not infer deletion from timestamps: unchanged imports keep old timestamps.
    ///
    /// A registration that any root of this scan discovered is present and kept. A
    /// chart deleted after its discovery is removed by the next scan, not by a second
    /// stat of every chart here. For the rest, a complete native discovery
    /// (`omission_proves_absence`) shows that the registration is gone or outside the
    /// scope, such as an unchosen link alias or an excluded name; other root scopes can
    /// still retain it. Otherwise (an index such as Everything may lag) only the file
    /// system or a decoded archive index decides, and only `Ok(false)` proves absence.
    pub(crate) fn prune_missing_chart_files(
        &mut self,
        index: &mut ChartPathIndex,
        request: &PruneRequest<'_>,
        moved_paths: &HashSet<String>,
    ) -> Result<usize> {
        let mut report = crate::storage::scan::ScanReport::default();
        self.collect_missing_chart_files(index, request, &mut report.removals)?;
        // Only the revalidated merge inventory proves an intentional move.
        // Never extend that authorization to unrelated missing registrations.
        let approved = (report.pending_removal_count()
            >= crate::storage::scan::REMOVAL_CONFIRMATION_LIMIT
            && report.removals.values().all(|path| moved_paths.contains(path)))
        .then(|| report.removals.clone());
        self.finish_song_scan(&mut report, None, approved.as_ref())?;
        Ok(report.into_completed_summary()?.removed_files)
    }

    pub(crate) fn collect_missing_chart_files(
        &self,
        index: &mut ChartPathIndex,
        request: &PruneRequest<'_>,
        candidates: &mut crate::storage::scan::RemovalCandidates,
    ) -> Result<()> {
        use rayon::prelude::*;

        let root_path = library_path_key(request.root);
        let root = RootScope::new(&root_path, request.recursive);
        let root_key = scope_key(&root_path);
        let mut missing = Vec::new();
        let mut files_to_check = Vec::new();
        // Only a successfully scanned generation may prove that a chart vanished.
        // Rechecking the generation also protects against rewrites after the scan.
        let mut archive_entries: HashMap<PathBuf, Option<std::collections::HashSet<String>>> =
            HashMap::new();
        let mut containers_gone: HashMap<PathBuf, bool> = HashMap::new();
        let mut song_folders = HashMap::new();
        // A root cannot protect its own omitted entries. A root enclosing this one
        // (a configured library above a partial scan) knows nothing about this scope
        // that the scan did not just read, so it cannot keep a confirmed absence.
        // Any other scope (an offline, disabled, unscanned or nested root) can.
        let mut enclosing_roots = Vec::new();
        let mut other_roots = Vec::new();
        for other in request.protected_roots {
            let other = RootScope::of(other);
            if other.is_root_key(&root_key) {
                continue;
            }
            if other.contains_key(&root_key) {
                enclosing_roots.push(other);
            } else {
                other_roots.push(other);
            }
        }
        for IndexedChartPath { id, path, key } in &index.rows {
            if !root.contains_key(key) {
                continue;
            }
            let locator = crate::chart_source::ChartLocator::parse(Path::new(path));
            let exact_archive = root.is_root_key(key)
                && matches!(locator, Ok(crate::chart_source::ChartLocator::Archive { .. }));
            if !exact_archive && other_roots.iter().any(|other| other.contains_key(key)) {
                // An offline, disabled, or unscanned root cannot prove absence.
                continue;
            }
            // The enclosing root's scan may have chosen a different alias. An
            // indexed discovery can lag, so in either case verify omissions.
            let enclosed =
                !exact_archive && enclosing_roots.iter().any(|other| other.contains_key(key));
            if request.omission_proves_absence && !enclosed {
                missing.push(*id);
                continue;
            }
            if !exact_archive
                && locator
                    .as_ref()
                    .is_ok_and(|locator| hidden_by_song_folder(locator, &root, &mut song_folders))
            {
                missing.push(*id);
                continue;
            }
            match locator {
                Ok(crate::chart_source::ChartLocator::File(file)) => {
                    files_to_check.push((*id, file))
                }
                Ok(crate::chart_source::ChartLocator::Archive { container, entry }) => {
                    let gone = *containers_gone
                        .entry(container.clone())
                        .or_insert_with(|| matches!(container.try_exists(), Ok(false)));
                    let vanished = gone
                        || archive_entries
                            .entry(container.clone())
                            .or_insert_with(|| {
                                let listing = crate::song_archive::chart_listing(
                                    &container,
                                    &Default::default(),
                                )
                                .ok()?;
                                let generation: String = self
                                    .conn
                                    .query_row(
                                        "SELECT generation FROM song_archive_scans WHERE path = ?1",
                                        [library_path_key(&container)],
                                        |row| row.get(0),
                                    )
                                    .ok()?;
                                (generation == listing.generation.fingerprint).then(|| {
                                    listing.charts.iter().map(|chart| chart.name.clone()).collect()
                                })
                            })
                            .as_ref()
                            .is_some_and(|entries| !entries.contains(&entry));
                    if vanished {
                        missing.push(*id);
                    }
                }
                Err(_) => {}
            }
        }
        // One stat per undiscovered registration, in parallel for slow or remote volumes.
        missing.extend(
            files_to_check
                .par_iter()
                .filter(|(_, file)| matches!(file.try_exists(), Ok(false)))
                .map(|(id, _)| *id)
                .collect::<Vec<_>>(),
        );
        if !missing.is_empty() {
            let removed: HashSet<i64> = missing.into_iter().collect();
            index.rows.retain(|row| {
                if removed.contains(&row.id) {
                    candidates.insert(row.id, row.path.clone());
                    false
                } else {
                    true
                }
            });
        }
        Ok(())
    }

    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)?;
        configure_connection(&conn)?;
        Ok(Self { conn })
    }

    pub fn open_read_only(path: &Path) -> Result<Self> {
        let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        conn.busy_timeout(std::time::Duration::from_millis(100))?;
        Ok(Self { conn })
    }

    #[cfg(test)]
    pub(crate) fn from_connection(conn: Connection) -> Self {
        Self { conn }
    }

    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    pub fn conn_mut(&mut self) -> &mut Connection {
        &mut self.conn
    }

    /// トランザクションを管理せずにチャートをupsertする。
    /// `conn` にはアクティブなトランザクション（またはコネクション）を渡す。
    /// 戻り値は `(chart_id, chart_file_id)`。
    pub fn write_chart_import(
        conn: &Connection,
        record: &ChartImportRecord<'_>,
    ) -> Result<(i64, i64)> {
        let prepared = ChartImportAnalysis::new(record.chart).encode(record.chart)?;
        let source = ChartImportSource {
            root_id: record.root_id,
            file_path: record.file_path,
            file_size: record.file_size,
            modified_at: record.modified_at,
            scanned_at: record.scanned_at,
            preview_file: &record.chart.metadata.preview_file,
        };
        Self::write_prepared_chart_import(conn, &source, &prepared)
    }

    pub(in crate::storage) fn write_prepared_chart_import(
        conn: &Connection,
        source: &ChartImportSource<'_>,
        prepared: &PreparedChartImport,
    ) -> Result<(i64, i64)> {
        let chart_file_id = upsert_chart_file(conn, source, prepared)?;

        let existing_chart_id: Option<i64> = conn
            .prepare_cached("SELECT chart_id FROM chart_file_links WHERE chart_file_id = ?1")?
            .query_row(params![chart_file_id], |row| row.get(0))
            .optional()?;

        let previous_hashes: Option<(String, String)> = if let Some(existing_id) = existing_chart_id
        {
            conn.prepare_cached("SELECT sha256, md5 FROM charts WHERE id = ?1")?
                .query_row(params![existing_id], |row| Ok((row.get(0)?, row.get(1)?)))
                .optional()?
        } else {
            None
        };

        let chart_id = write_chart(conn, existing_chart_id, source, prepared)?;
        if existing_chart_id.is_none() {
            conn.prepare_cached(
                "INSERT INTO chart_file_links (chart_id, chart_file_id) VALUES (?1, ?2)",
            )?
            .execute(params![chart_id, chart_file_id])?;
        }

        write_chart_analysis(conn, chart_id, prepared)?;
        if let Some((old_sha256, old_md5)) = previous_hashes
            && (old_sha256 != prepared.sha256 || old_md5 != prepared.md5)
        {
            super::super::course_db::refresh_course_entries_for_chart(
                conn,
                chart_id,
                &old_sha256,
                &old_md5,
            )?;
        }
        super::super::course_db::refresh_course_entries_for_chart(
            conn,
            chart_id,
            &prepared.sha256,
            &prepared.md5,
        )?;

        Ok((chart_id, chart_file_id))
    }

    pub fn upsert_chart_import(&mut self, record: &ChartImportRecord<'_>) -> Result<i64> {
        let tx = self.conn.transaction()?;
        let (chart_id, _) = Self::write_chart_import(&tx, record)?;
        tx.commit()?;
        Ok(chart_id)
    }

    pub fn chart_id_by_title(&self, title: &str) -> Result<Option<i64>> {
        self.conn
            .query_row("SELECT id FROM charts WHERE title = ?1 LIMIT 1", params![title], |row| {
                row.get(0)
            })
            .optional()
            .map_err(Into::into)
    }

    pub fn chart_id_by_sha256(&self, sha256: [u8; 32]) -> Result<Option<i64>> {
        self.conn
            .query_row(
                "SELECT id FROM charts WHERE sha256 = ?1 LIMIT 1",
                params![hash_to_hex(&sha256)],
                |row| row.get(0),
            )
            .optional()
            .map_err(Into::into)
    }
}

/// Cheap rejection before allocating a scope key for every unrelated registration.
/// Unicode case folding and extended Windows namespaces use the full scope check.
fn may_start_with_root(path: &str, root: &str) -> bool {
    let separator = |byte| if byte == b'\\' { b'/' } else { byte };
    if path.as_bytes().get(2) == Some(&b'?') {
        return true;
    }
    for (candidate, expected) in path.bytes().zip(root.bytes()) {
        if !candidate.is_ascii() || !expected.is_ascii() {
            return true;
        }
        if !separator(candidate).eq_ignore_ascii_case(&separator(expected)) {
            return false;
        }
    }
    true
}

fn hidden_by_song_folder(
    locator: &crate::chart_source::ChartLocator,
    root: &RootScope,
    song_folders: &mut HashMap<PathBuf, bool>,
) -> bool {
    use crate::storage::scan::{enclosing_song_folders, folder_has_loose_chart};

    enclosing_song_folders(locator.container_path(), locator.is_archive())
        .take_while(|path| {
            let key = scope_key(&path.to_string_lossy());
            root.is_root_key(&key) || root.contains_key(&key)
        })
        .any(|path| {
            *song_folders.entry(path.to_path_buf()).or_insert_with(|| folder_has_loose_chart(path))
        })
}

/// A chart that moved, or whose alias path was replaced by the chosen one, keeps its
/// place in "new songs": remaining files with the same hash take the earliest
/// `first_seen_at` of the removed ones.
pub(super) fn inherit_first_seen_at(tx: &Connection, removed_file_ids: &[i64]) -> Result<()> {
    let mut stmt = tx.prepare_cached(
        "UPDATE chart_files
         SET first_seen_at = removed.first_seen_at
         FROM (SELECT sha256, first_seen_at FROM chart_files WHERE id = ?1) AS removed
         WHERE chart_files.sha256 = removed.sha256
           AND removed.sha256 <> ''
           AND chart_files.first_seen_at > removed.first_seen_at",
    )?;
    for &file_id in removed_file_ids {
        stmt.execute([file_id])?;
    }
    Ok(())
}

pub(super) fn delete_chart_files(tx: &Connection, file_ids: &[i64]) -> Result<()> {
    for &file_id in file_ids {
        let chart_ids = {
            let mut stmt =
                tx.prepare("SELECT chart_id FROM chart_file_links WHERE chart_file_id = ?1")?;
            stmt.query_map([file_id], |row| row.get::<_, i64>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        tx.execute("DELETE FROM chart_import_warnings WHERE chart_file_id = ?1", [file_id])?;
        tx.execute("DELETE FROM chart_file_links WHERE chart_file_id = ?1", [file_id])?;
        tx.execute("DELETE FROM chart_files WHERE id = ?1", [file_id])?;
        for chart_id in chart_ids {
            let linked: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM chart_file_links WHERE chart_id = ?1)",
                [chart_id],
                |row| row.get(0),
            )?;
            if !linked {
                tx.execute(
                    "UPDATE course_entries SET chart_id = NULL WHERE chart_id = ?1",
                    [chart_id],
                )?;
                tx.execute("DELETE FROM charts WHERE id = ?1", [chart_id])?;
            }
        }
    }
    if !file_ids.is_empty() {
        super::super::course_db::repair_course_entry_chart_links_with_stats(tx)?;
    }
    Ok(())
}
