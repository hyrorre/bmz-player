use super::*;
use crate::config::profile_config::ScoreModes;
use crate::storage::score_db::ScoreKey;

const SCORE_COLUMNS: &str = "sha256, total_notes, has_undefined_ln, has_defined_ln, has_defined_cn,
                       has_defined_hcn, has_defined_hln, undefined_ln_pairs, defined_ln_pairs,
                       defined_cn_pairs, defined_hcn_pairs, defined_hln_pairs, mode";

fn score_input(
    row: &rusqlite::Row<'_>,
    setting: LnPolicySetting,
    rule_mode: impl Into<ScoreModes> + Copy,
) -> rusqlite::Result<(ScoreKey, u32)> {
    let (setting, rule_mode) = rule_mode
        .into()
        .resolve(bmz_core::lane::KeyMode::from_str_opt(row.get_ref(12)?.as_str()?), setting);
    let profile = ChartLnProfile {
        has_undefined_ln: row.get(2)?,
        has_defined_ln: row.get(3)?,
        has_defined_cn: row.get(4)?,
        has_defined_hcn: row.get(5)?,
        has_defined_hln: row.get(6)?,
    };
    let counts = ChartLnCounts {
        undefined_ln_pairs: row.get(7)?,
        defined_ln_pairs: row.get(8)?,
        defined_cn_pairs: row.get(9)?,
        defined_hcn_pairs: row.get(10)?,
        defined_hln_pairs: row.get(11)?,
    };
    let sha256 = hex_to_hash(row.get_ref(0)?.as_str()?)?;
    let policy = crate::ln_policy::score_ln_policy(setting, profile);
    Ok((
        ScoreKey::new(sha256, policy).with_rule_mode(rule_mode),
        counts.scored_total_notes_for_setting(row.get(1)?, setting),
    ))
}

const FOLDER_IN_SONG_ROOT: &str = "rtrim(replace(folder_path, char(92), '/'), '/') = roots.path
    OR instr(replace(folder_path, char(92), '/'), roots.path || '/') = 1";

const ANALYSIS_SUMMARY_COLUMNS: &str =
    "chart_id, normal_notes, long_notes, scratch_notes, long_scratch_notes,
    density, peak_density, end_density, main_bpm";

const CHART_TITLE_ORDER: &str =
    "title COLLATE NOCASE, artist COLLATE NOCASE, play_level COLLATE NOCASE, id";
const CHART_COPY_ORDER: &str =
    "folder_path COLLATE NOCASE, title COLLATE NOCASE, play_level COLLATE NOCASE, id";

fn song_roots_json(roots: &[String]) -> serde_json::Result<String> {
    let roots: Vec<_> =
        roots.iter().map(|r| r.replace('\\', "/").trim_end_matches('/').to_owned()).collect();
    serde_json::to_string(&roots)
}

impl LibraryDatabase {
    /// Returns every chart row with the given file SHA-256.
    ///
    /// BMS collections often contain the same file in multiple folders; callers
    /// that resolve user collection state should keep those folder contexts.
    pub fn list_charts_by_sha256(&self, sha256: [u8; 32]) -> Result<Vec<ChartListItem>> {
        self.charts_by_sha256_from(sha256, "charts")
    }

    /// Keep registered layouts and the path lookup in one SQLite snapshot.
    /// A scan may otherwise recycle a chart id for another copy in between.
    pub(crate) fn with_export_charts<T>(
        &self,
        sha256: [u8; 32],
        select: impl FnOnce(&[ChartListItem]) -> Result<T>,
    ) -> Result<T> {
        let tx = self.conn.unchecked_transaction()?;
        let result = select(&self.export_charts_by_sha256(sha256)?)?;
        tx.commit()?;
        Ok(result)
    }

    /// CLI exports may run before the GUI has upgraded the on-disk library.
    fn export_charts_by_sha256(&self, sha256: [u8; 32]) -> Result<Vec<ChartListItem>> {
        let version: i64 = self.conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
        match version {
            // v50 added the rank fields. Older libraries cannot supply the full
            // chart row, so use the export's own import as for an unregistered file.
            ..50 => Ok(Vec::new()),
            // Use the same default as the v53 migration, without modifying the library.
            50..=52 => self.charts_by_sha256_from(sha256, "(SELECT *, 0 AS lr2_dsc FROM charts)"),
            _ => self.list_charts_by_sha256(sha256),
        }
    }

    fn charts_by_sha256_from(
        &self,
        sha256: [u8; 32],
        source: &'static str,
    ) -> Result<Vec<ChartListItem>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {CHART_LIST_ITEM_COLUMNS}
             FROM {source} AS charts
             WHERE sha256 = ?1
             ORDER BY {CHART_COPY_ORDER}"
        ))?;
        let rows = stmt.query_map(params![hash_to_hex(&sha256)], chart_list_item_from_row)?;
        rows.collect::<std::result::Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// Folder paths of every chart row for each SHA-256, in one query.
    ///
    /// Binds the hashes as JSON instead of filling a temp table: temp writes
    /// advance `total_changes()`, which collection-flag caches use as a revision.
    pub fn folder_paths_by_sha256(
        &self,
        sha256s: &[[u8; 32]],
    ) -> Result<HashMap<[u8; 32], Vec<String>>> {
        if sha256s.is_empty() {
            return Ok(HashMap::new());
        }
        let hashes = serde_json::to_string(
            &sha256s.iter().map(|sha256| hash_to_hex(sha256)).collect::<Vec<_>>(),
        )?;
        let mut stmt = self.conn.prepare_cached(
            "SELECT sha256, folder_path FROM charts
             WHERE sha256 IN (SELECT value FROM json_each(?1))
             ORDER BY folder_path COLLATE NOCASE",
        )?;
        let rows = stmt
            .query_map([hashes], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?;
        let mut folders: HashMap<[u8; 32], Vec<String>> = HashMap::new();
        for row in rows {
            let (sha256, folder) = row?;
            folders.entry(hex_to_hash::<32>(&sha256)?).or_default().push(folder);
        }
        Ok(folders)
    }

    pub fn chart_sha256_by_md5(&self, md5: [u8; 16]) -> Result<Option<[u8; 32]>> {
        let result: Option<String> = self
            .conn
            .query_row(
                "SELECT sha256 FROM charts WHERE md5 = ?1 ORDER BY id DESC LIMIT 1",
                params![hash_to_hex(&md5)],
                |row| row.get(0),
            )
            .optional()?;
        match result {
            Some(hex) => Ok(Some(hex_to_hash::<32>(&hex)?)),
            None => Ok(None),
        }
    }

    pub fn chart_sha256_by_chart_id(&self, chart_id: i64) -> Result<Option<[u8; 32]>> {
        let result: Option<String> = self
            .conn
            .query_row(
                "SELECT sha256 FROM charts WHERE id = ?1 LIMIT 1",
                params![chart_id],
                |row| row.get(0),
            )
            .optional()?;
        match result {
            Some(hex) => Ok(Some(hex_to_hash::<32>(&hex)?)),
            None => Ok(None),
        }
    }

    pub fn chart_file_id_by_path(&self, path: &Path) -> Result<Option<i64>> {
        self.conn
            .query_row(
                "SELECT id FROM chart_files WHERE path = ?1",
                params![path_key(path)],
                |row| row.get(0),
            )
            .optional()
            .map_err(Into::into)
    }

    /// Returns the chart id linked to a chart file path, trying common path normalizations.
    pub fn chart_id_by_chart_file_path(&self, path: &Path) -> Result<Option<i64>> {
        self.matching_chart_id(path, &[])
    }

    pub(crate) fn matching_chart_id(
        &self,
        path: &Path,
        copies: &[ChartListItem],
    ) -> Result<Option<i64>> {
        // A scan can store relative paths or "..". Match those spellings
        // before trying the target of a symlink with its own registration.
        let aliases = copies
            .iter()
            .filter_map(|row| {
                let path = Path::new(row.source_path.as_deref()?);
                Some((row.chart_id, chart_file_path_candidates(path, false)))
            })
            .collect::<Vec<_>>();
        for candidate in chart_file_path_candidates(path, true) {
            if let Some(chart_file_id) = self.chart_file_id_by_path(Path::new(&candidate))?
                && let Some(id) = self
                    .conn
                    .query_row(
                        "SELECT chart_id FROM chart_file_links WHERE chart_file_id = ?1 LIMIT 1",
                        params![chart_file_id],
                        |row| row.get::<_, i64>(0),
                    )
                    .optional()?
                && (copies.is_empty() || copies.iter().any(|row| row.chart_id == id))
            {
                return Ok(Some(id));
            }
            if let Some((id, _)) = aliases.iter().find(|(_, keys)| keys.contains(&candidate)) {
                return Ok(Some(*id));
            }
        }
        Ok(None)
    }

    /// トランザクションを管理せずにインポート警告を置き換える。
    /// 戻り値は実際に挿入した（重複排除後の）警告行数。
    pub fn write_import_warnings(
        conn: &Connection,
        chart_file_id: i64,
        warnings: &[ImportWarning],
        created_at: i64,
    ) -> Result<usize> {
        Self::store_import_warnings(conn, chart_file_id, warnings, created_at, false)
    }

    /// Scan warnings keep their original rows while their ordered content matches.
    pub(in crate::storage) fn write_scan_warnings(
        conn: &Connection,
        chart_file_id: i64,
        warnings: &[ImportWarning],
        scanned_at: i64,
    ) -> Result<usize> {
        Self::store_import_warnings(conn, chart_file_id, warnings, scanned_at, true)
    }

    fn store_import_warnings(
        conn: &Connection,
        chart_file_id: i64,
        warnings: &[ImportWarning],
        created_at: i64,
        reuse_existing: bool,
    ) -> Result<usize> {
        // 同一 (code, message) の警告は1行にまとめる。
        // 非対応チャンネル等はオブジェクトごとに警告が出るため、重複排除しないと
        // warnings テーブルが数千行/チャート規模に膨張する。
        let mut seen = std::collections::HashSet::new();
        let mut ordered = Vec::new();
        for warning in warnings {
            let (code, message) = warning_details(warning);
            if seen.insert((code.clone(), message.clone())) {
                ordered.push((code, message));
            }
        }
        if reuse_existing && !ordered.is_empty() {
            let mut select = conn.prepare_cached(
                "SELECT code, message FROM chart_import_warnings
                 WHERE chart_file_id = ?1 ORDER BY id",
            )?;
            let mut rows = select.query([chart_file_id])?;
            let mut matches = true;
            for (code, message) in &ordered {
                let Some(row) = rows.next()? else {
                    matches = false;
                    break;
                };
                if row.get_ref(0)?.as_str()? != code || row.get_ref(1)?.as_str()? != message {
                    matches = false;
                    break;
                }
            }
            if matches && rows.next()?.is_none() {
                return Ok(ordered.len());
            }
        }
        conn.prepare_cached("DELETE FROM chart_import_warnings WHERE chart_file_id = ?1")?
            .execute(params![chart_file_id])?;
        if !ordered.is_empty() {
            let mut insert = conn.prepare_cached(
                "INSERT INTO chart_import_warnings (chart_file_id, code, message, created_at)
                VALUES (?1, ?2, ?3, ?4)",
            )?;
            for (code, message) in &ordered {
                insert.execute(params![chart_file_id, code, message, created_at])?;
            }
        }
        Ok(ordered.len())
    }

    pub fn replace_import_warnings(
        &mut self,
        chart_file_id: i64,
        warnings: &[ImportWarning],
        created_at: i64,
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        Self::write_import_warnings(&tx, chart_file_id, warnings, created_at)?;
        tx.commit()?;
        Ok(())
    }

    pub fn upsert_root(&mut self, path: &Path, enabled: bool, recursive: bool) -> Result<i64> {
        let path = path_key(path);
        self.conn
            .prepare_cached(
                "INSERT INTO roots (path, enabled, recursive)
                VALUES (?1, ?2, ?3)
                ON CONFLICT(path) DO UPDATE SET
                    enabled = excluded.enabled,
                    recursive = excluded.recursive",
            )?
            .execute(params![path, enabled, recursive])?;

        self.conn
            .prepare_cached("SELECT id FROM roots WHERE path = ?1")?
            .query_row(params![path], |row| row.get(0))
            .map_err(Into::into)
    }

    pub fn update_root_scanned_at(&mut self, root_id: i64, scanned_at: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE roots SET last_scan_at = ?1 WHERE id = ?2",
            params![scanned_at, root_id],
        )?;
        Ok(())
    }

    /// Returns how many chart rows changed their document flag.
    pub fn update_folder_document_flags(
        &mut self,
        folder_flags: &[(PathBuf, bool)],
    ) -> Result<usize> {
        if folder_flags.is_empty() {
            return Ok(0);
        }

        // Visit neighboring folder index entries together during large rescans.
        // Stable order preserves the last flag for equivalent normalized paths.
        let mut ordered: Vec<_> =
            folder_flags.iter().map(|(folder, flag)| (library_path_key(folder), flag)).collect();
        ordered.sort_by(|a, b| a.0.cmp(&b.0));
        let tx = self.conn.transaction()?;
        let mut changed = 0;
        {
            // Unchanged rows are not rewritten, so a rescan adds nothing to the WAL.
            let mut stmt = tx.prepare_cached(
                "UPDATE charts SET has_document = ?1
                 WHERE folder_path = ?2 AND has_document IS NOT ?1",
            )?;
            for (folder, has_document) in ordered {
                changed += stmt.execute(params![has_document, folder])?;
            }
        }
        tx.commit()?;
        Ok(changed)
    }

    /// トランザクションを管理せずに失敗チャートを記録する。戻り値は `chart_file_id`。
    /// `failed_import_version` is the importer that failed on these exact bytes, or 0 to
    /// retry on the next scan (read errors may be transient).
    #[allow(clippy::too_many_arguments)]
    pub fn write_failed_chart(
        conn: &Connection,
        root_id: Option<i64>,
        file_path: &Path,
        file_size: u64,
        modified_at: i64,
        scanned_at: i64,
        message: &str,
        failed_import_version: i64,
    ) -> Result<i64> {
        let chart_file_id: i64 = conn
            .prepare_cached(
                "INSERT INTO chart_files (
                root_id, path, file_size, modified_at, md5, sha256, scanned_at,
                first_seen_at, parse_status, failed_import_version
            ) VALUES (?1, ?2, ?3, ?4, '', '', ?5, ?5, 'Failed', ?6)
            ON CONFLICT(path) DO UPDATE SET
                root_id = excluded.root_id,
                file_size = excluded.file_size,
                modified_at = excluded.modified_at,
                scanned_at = excluded.scanned_at,
                parse_status = excluded.parse_status,
                failed_import_version = excluded.failed_import_version
            RETURNING id",
            )?
            .query_row(
                params![
                    root_id,
                    path_key(file_path),
                    file_size as i64,
                    modified_at,
                    scanned_at,
                    failed_import_version
                ],
                |row| row.get(0),
            )?;
        let previous_chart_id: Option<i64> = conn
            .query_row(
                "SELECT chart_id FROM chart_file_links WHERE chart_file_id = ?1",
                params![chart_file_id],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(chart_id) = previous_chart_id {
            conn.prepare_cached("DELETE FROM chart_file_links WHERE chart_file_id = ?1")?
                .execute(params![chart_file_id])?;
            conn.prepare_cached("UPDATE course_entries SET chart_id = NULL WHERE chart_id = ?1")?
                .execute(params![chart_id])?;
            conn.prepare_cached(
                "DELETE FROM charts
                 WHERE id = ?1
                   AND NOT EXISTS (SELECT 1 FROM chart_file_links WHERE chart_id = ?1)",
            )?
            .execute(params![chart_id])?;
        }
        conn.prepare_cached("DELETE FROM chart_import_warnings WHERE chart_file_id = ?1")?
            .execute(params![chart_file_id])?;
        conn.prepare_cached(
            "INSERT INTO chart_import_warnings (chart_file_id, code, message, created_at)
            VALUES (?1, 'ImportFailed', ?2, ?3)",
        )?
        .execute(params![chart_file_id, message, scanned_at])?;
        Ok(chart_file_id)
    }

    pub fn upsert_failed_chart_file(
        &mut self,
        root_id: Option<i64>,
        file_path: &Path,
        file_size: u64,
        modified_at: i64,
        scanned_at: i64,
        message: &str,
    ) -> Result<i64> {
        let tx = self.conn.transaction()?;
        let chart_file_id = Self::write_failed_chart(
            &tx,
            root_id,
            file_path,
            file_size,
            modified_at,
            scanned_at,
            message,
            0,
        )?;
        tx.commit()?;
        Ok(chart_file_id)
    }

    pub fn list_charts(&self, limit: u32, offset: u32) -> Result<Vec<ChartListItem>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {CHART_LIST_ITEM_COLUMNS}
            FROM charts
            ORDER BY title COLLATE NOCASE, artist COLLATE NOCASE, play_level COLLATE NOCASE
            LIMIT ?1 OFFSET ?2"
        ))?;

        let rows = stmt.query_map(params![limit, offset], chart_list_item_from_row)?;
        rows.collect::<std::result::Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn list_all_charts(&self) -> Result<Vec<ChartListItem>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {CHART_LIST_ITEM_COLUMNS}
             FROM charts
             ORDER BY title COLLATE NOCASE, artist COLLATE NOCASE, play_level COLLATE NOCASE"
        ))?;
        let rows = stmt.query_map([], chart_list_item_from_row)?;
        rows.collect::<std::result::Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// Key filter candidates for a skin that requests installed modes only.
    /// Called on the Select list worker, never in the draw loop.
    pub(crate) fn chart_modes_in_song_roots(
        &self,
        roots: &[String],
        rules: ScoreModes,
    ) -> Result<Vec<String>> {
        if roots.is_empty() {
            return Ok(Vec::new());
        }
        let mut stmt = self.conn.prepare(&format!(
            "WITH roots(path) AS MATERIALIZED (SELECT value FROM json_each(?1)),
                  folders AS (SELECT DISTINCT folder_path FROM charts)
             SELECT DISTINCT mode, lr2_dsc FROM charts WHERE folder_path IN (
                 SELECT folder_path FROM folders WHERE EXISTS (
                     SELECT 1 FROM roots WHERE {FOLDER_IN_SONG_ROOT}
                 )
             )"
        ))?;
        let rows = stmt.query_map([song_roots_json(roots)?], |row| {
            let mode: String = row.get(0)?;
            Ok(rules
                .select_mode(bmz_core::lane::KeyMode::from_str_opt(&mode), row.get(1)?)
                .map_or(mode, |m| m.as_str().to_owned()))
        })?;
        let mut modes = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        modes.sort_unstable();
        modes.dedup();
        Ok(modes)
    }

    /// Apply the Select root filter once per distinct folder, before decoding and
    /// sorting chart metadata. Keep rowid order for ties in the original list.
    /// A bounded probe can skip the title sort when the caller ranks by play count.
    pub(crate) fn list_charts_in_song_roots(
        &self,
        roots: &[String],
        probe_limit: Option<usize>,
    ) -> Result<Vec<ChartListItem>> {
        if roots.is_empty() {
            return Ok(Vec::new());
        }
        let order_or_limit = match probe_limit {
            Some(limit) => format!("LIMIT {limit}"),
            None => "ORDER BY title COLLATE NOCASE, artist COLLATE NOCASE, play_level COLLATE NOCASE, id".into(),
        };
        let mut stmt = self.conn.prepare(&format!(
            "WITH roots(path) AS MATERIALIZED (SELECT value FROM json_each(?1)),
                  folders AS (SELECT DISTINCT folder_path FROM charts)
             SELECT {CHART_LIST_ITEM_COLUMNS} FROM charts WHERE folder_path IN (
                 SELECT folder_path FROM folders WHERE EXISTS (
                     SELECT 1 FROM roots
                     WHERE {FOLDER_IN_SONG_ROOT}
                 )
             )
             {order_or_limit}"
        ))?;
        let rows = stmt.query_map([song_roots_json(roots)?], chart_list_item_from_row)?;
        rows.collect::<std::result::Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// Prefer checking a small active library directly. Until background migration
    /// creates the path index, probing the whole library would defeat the shortcut.
    pub(crate) fn small_song_root_charts(
        &self,
        roots: &[String],
        limit: usize,
    ) -> Result<Option<Vec<ChartListItem>>> {
        let indexed: bool = self.conn.prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name = 'idx_charts_select_folder')"
        )?.query_row([], |row| row.get(0))?;
        if !indexed {
            return Ok(None);
        }
        // In binary collation '/' is immediately before '0'. These bounds match
        // literal descendants, including archive paths and SQL wildcard characters.
        let folder = "rtrim(replace(folder_path, char(92), '/'), '/')";
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT charts.id FROM json_each(?1) r CROSS JOIN charts
             WHERE {folder} = r.value OR ({folder} >= r.value || '/' AND {folder} < r.value || '0')
             LIMIT ?2"
        ))?;
        let rows = stmt.query_map(params![song_roots_json(roots)?, limit + 1], |row| row.get(0))?;
        let ids = rows.collect::<rusqlite::Result<Vec<i64>>>()?;
        if ids.len() > limit {
            return Ok(None);
        }
        self.list_charts_by_ids_in_song_roots(&ids, None).map(Some)
    }

    pub(crate) fn list_charts_by_hashes_in_song_roots(
        &self,
        hashes: &[String],
        roots: Option<&[String]>,
    ) -> Result<Vec<ChartListItem>> {
        self.list_charts_by_candidates("sha256", hashes, roots, CHART_TITLE_ORDER)
    }

    pub(crate) fn favorite_chart_copies(
        &self,
        hashes: &[String],
        roots: Option<&[String]>,
    ) -> Result<Vec<ChartListItem>> {
        self.list_charts_by_candidates("sha256", hashes, roots, CHART_COPY_ORDER)
    }

    pub(crate) fn list_charts_by_ids_in_song_roots(
        &self,
        ids: &[i64],
        roots: Option<&[String]>,
    ) -> Result<Vec<ChartListItem>> {
        self.list_charts_by_candidates("id", ids, roots, CHART_TITLE_ORDER)
    }

    fn list_charts_by_candidates(
        &self,
        column: &str,
        candidates: &[impl serde::Serialize],
        roots: Option<&[String]>,
        order: &str,
    ) -> Result<Vec<ChartListItem>> {
        if candidates.is_empty() || roots.is_some_and(<[String]>::is_empty) {
            return Ok(Vec::new());
        }
        let mut stmt = self.conn.prepare_cached(&format!(
            "WITH roots(path) AS MATERIALIZED (SELECT value FROM json_each(?2))
             SELECT {CHART_LIST_ITEM_COLUMNS} FROM charts
             WHERE {column} IN (SELECT value FROM json_each(?1))
               AND (?2 IS NULL OR EXISTS (SELECT 1 FROM roots WHERE {FOLDER_IN_SONG_ROOT}))
             ORDER BY {order}"
        ))?;
        let roots = roots.map(song_roots_json).transpose()?;
        let rows = stmt.query_map(
            params![serde_json::to_string(candidates)?, roots],
            chart_list_item_from_row,
        )?;
        rows.collect::<std::result::Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub(crate) fn chart_ids_first_seen_between(&self, start: i64, end: i64) -> Result<Vec<i64>> {
        // For charts linked to multiple files the caller checks the earliest timestamp.
        let mut stmt = self.conn.prepare_cached(
            "SELECT DISTINCT l.chart_id FROM chart_files f
             JOIN chart_file_links l ON l.chart_file_id = f.id
             WHERE f.first_seen_at >= ?1 AND f.first_seen_at < ?2",
        )?;
        let rows = stmt.query_map(params![start, end], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Returns the first time each chart was discovered through any linked file.
    pub fn chart_first_seen_at_by_chart_ids(&self, chart_ids: &[i64]) -> Result<HashMap<i64, i64>> {
        if chart_ids.is_empty() {
            return Ok(HashMap::new());
        }

        let mut unique_ids = chart_ids.to_vec();
        unique_ids.sort_unstable();
        unique_ids.dedup();
        let mut out = HashMap::with_capacity(unique_ids.len());
        for chunk in unique_ids.chunks(CHART_ANALYSIS_LOOKUP_BATCH_SIZE) {
            let placeholders = std::iter::repeat_n("?", chunk.len()).collect::<Vec<_>>().join(", ");
            let sql = format!(
                "SELECT cfl.chart_id, MIN(cf.first_seen_at)
                 FROM chart_file_links cfl
                 JOIN chart_files cf ON cf.id = cfl.chart_file_id
                 WHERE cfl.chart_id IN ({placeholders})
                 GROUP BY cfl.chart_id"
            );
            let mut stmt = self.conn.prepare(&sql)?;
            let rows = stmt
                .query_map(rusqlite::params_from_iter(chunk.iter().copied()), |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })?;
            for row in rows {
                let (chart_id, first_seen_at) = row?;
                out.insert(chart_id, first_seen_at);
            }
        }
        Ok(out)
    }

    /// Returns distinct immediate child folder names directly under `parent_path`.
    /// Only the last path component (name) is returned, not the full path.
    pub fn list_child_folder_names(&self, parent_path: &str) -> Result<Vec<String>> {
        let parent_path = to_folder_key(parent_path);
        // 直下の子だけが欲しいので、子孫を 1 回引いて Rust 側で
        // 直下名を抽出する。range 条件 ( `folder_path >= prefix AND < end` )
        // により idx_charts_folder_path をレンジスキャンで使える。
        let descendants = self.list_descendant_folder_paths_for_key(&parent_path)?;
        let mut names: Vec<String> = Vec::new();
        let prefix_len = parent_path.len() + 1; // including the trailing '/'
        for path in descendants {
            let rest = &path[prefix_len..];
            let name = match rest.find('/') {
                Some(idx) => &rest[..idx],
                None => rest,
            };
            if name.is_empty() {
                continue;
            }
            names.push(name.to_string());
        }
        names.sort_by_key(|name| name.to_lowercase());
        names.dedup();
        Ok(names)
    }

    /// Returns all distinct `folder_path` values that are strict descendants of
    /// `parent_path` (i.e. starting with `parent_path + '/'`).
    ///
    /// Uses a range condition on the indexed `folder_path` column, so it scales
    /// to libraries with tens of thousands of charts without a full table scan.
    pub fn list_descendant_folder_paths(&self, parent_path: &str) -> Result<Vec<String>> {
        let parent_path = to_folder_key(parent_path);
        self.list_descendant_folder_paths_for_key(&parent_path)
    }

    fn list_descendant_folder_paths_for_key(&self, parent_key: &str) -> Result<Vec<String>> {
        // ASCII '/' は 0x2F、'0' は 0x30。`prefix..end` は `prefix` で始まる
        // 文字列だけを範囲指定でき、idx_charts_folder_path を使ったレンジ
        // スキャンになる。
        let prefix = format!("{parent_key}/");
        let end = format!("{parent_key}0");
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT folder_path FROM charts
             WHERE folder_path >= ?1 AND folder_path < ?2",
        )?;
        let rows = stmt.query_map(params![prefix, end], |row| row.get(0))?;
        rows.collect::<std::result::Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// Returns charts in any of the given folder paths.
    ///
    /// Reuses a single prepared `WHERE folder_path = ?1` statement instead of
    /// expanding to `IN (?,?,...)`, so the SQLite bind-variable limit
    /// (`SQLITE_MAX_VARIABLE_NUMBER`) is never hit even for huge folder sets.
    pub fn list_charts_in_folders(&self, folder_paths: &[&str]) -> Result<Vec<ChartListItem>> {
        self.map_charts_in_folders(folder_paths, CHART_LIST_ITEM_COLUMNS, chart_list_item_from_row)
    }

    pub(crate) fn folder_score_inputs(
        &self,
        folder_paths: &[&str],
        setting: LnPolicySetting,
        rule_mode: impl Into<ScoreModes> + Copy,
    ) -> Result<Vec<(ScoreKey, u32)>> {
        self.map_charts_in_folders(folder_paths, SCORE_COLUMNS, |row| {
            score_input(row, setting, rule_mode)
        })
    }

    pub(crate) fn table_score_inputs(
        &self,
        source: &str,
        level: Option<&str>,
        setting: LnPolicySetting,
        rule_mode: impl Into<ScoreModes> + Copy,
    ) -> Result<Vec<(ScoreKey, u32)>> {
        let mut sql = String::from(
            "SELECT e.md5,e.sha256 FROM difficulty_table_entries e
            JOIN difficulty_tables t ON t.id=e.table_id WHERE t.source_url=?1",
        );
        if level.is_some() {
            sql.push_str(" AND e.level=?2");
        }
        let mut stmt = self.conn.prepare(&sql)?;
        let hashes = stmt
            .query_map(rusqlite::params_from_iter(std::iter::once(source).chain(level)), |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let matches = self.match_table_charts(
            hashes.iter().map(|(md5, sha)| (md5.as_str(), sha.as_str())),
            &format!("{SCORE_COLUMNS}, c.md5"),
            |row| {
                Ok((
                    score_input(row, setting, rule_mode)?,
                    hex_to_hash(row.get_ref("md5")?.as_str()?)?,
                ))
            },
            |(_, md5)| *md5,
        )?;
        Ok(matches.into_iter().flatten().map(|(input, _)| input).collect())
    }

    fn map_charts_in_folders<T>(
        &self,
        folder_paths: &[&str],
        columns: &str,
        mut map: impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
    ) -> Result<Vec<T>> {
        if folder_paths.is_empty() {
            return Ok(Vec::new());
        }
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {columns}
            FROM charts
            WHERE folder_path = ?1
            ORDER BY title COLLATE NOCASE, artist COLLATE NOCASE, play_level COLLATE NOCASE"
        ))?;
        let mut out = Vec::new();
        for path in folder_paths {
            let key = to_folder_key(path);
            let rows = stmt.query_map(params![key], &mut map)?;
            for row in rows {
                out.push(row?);
            }
        }
        Ok(out)
    }

    /// Returns charts whose `chart_id` is one of the given ids.
    /// Order in the returned vector is unspecified.
    pub fn list_charts_by_ids(&self, ids: &[i64]) -> Result<Vec<ChartListItem>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut stmt = self
            .conn
            .prepare(&format!("SELECT {CHART_LIST_ITEM_COLUMNS} FROM charts WHERE id = ?1"))?;
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            let row = stmt.query_row(params![id], chart_list_item_from_row).ok();
            if let Some(row) = row {
                out.push(row);
            }
        }
        Ok(out)
    }

    /// Returns the duration recorded by the library scan for a chart.
    pub fn chart_length_ms_by_id(&self, chart_id: i64) -> Result<Option<i64>> {
        self.conn
            .query_row("SELECT length_ms FROM charts WHERE id = ?1", params![chart_id], |row| {
                row.get(0)
            })
            .optional()
            .map_err(Into::into)
    }

    pub fn chart_analysis_by_chart_id(&self, chart_id: i64) -> Result<Option<ChartAnalysis>> {
        self.conn
            .query_row(
                "SELECT normal_notes, long_notes, scratch_notes, long_scratch_notes,
                    density, peak_density, end_density, total_gauge, main_bpm,
                    distribution_json, speed_changes_json, lane_notes_json
                 FROM chart_analysis
                 WHERE chart_id = ?1",
                params![chart_id],
                chart_analysis_from_row,
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn chart_normalization_analysis_by_chart_id(
        &self,
        chart_id: i64,
    ) -> Result<Option<ChartNormalizationAnalysis>> {
        self.chart_normalization_analysis_with_legacy(chart_id, false)
    }

    pub(crate) fn chart_normalization_analysis_with_legacy(
        &self,
        chart_id: i64,
        allow_preconverted_analysis: bool,
    ) -> Result<Option<ChartNormalizationAnalysis>> {
        self.conn
            .query_row(
                "SELECT loudness_lufs, short_term_lufs, sample_peak
                 FROM chart_analysis
                 WHERE chart_id = ?1
                    AND (loudness_analysis_version = ?2
                        OR (?3 AND loudness_analysis_version = 7))
                    AND loudness_lufs IS NOT NULL
                    AND short_term_lufs IS NOT NULL
                    AND sample_peak IS NOT NULL",
                params![chart_id, CHART_LOUDNESS_ANALYSIS_VERSION, allow_preconverted_analysis],
                |row| {
                    let loudness_lufs: f32 = row.get(0)?;
                    let short_term_lufs: f32 = row.get(1)?;
                    let sample_peak: f32 = row.get(2)?;
                    Ok(ChartNormalizationAnalysis { loudness_lufs, short_term_lufs, sample_peak })
                },
            )
            .optional()
            .map(|value| {
                value.filter(|analysis| {
                    analysis.loudness_lufs.is_finite()
                        && analysis.short_term_lufs.is_finite()
                        && analysis.sample_peak.is_finite()
                        && analysis.sample_peak > 0.0
                })
            })
            .map_err(Into::into)
    }

    pub fn write_chart_normalization_analysis(
        &self,
        chart_id: i64,
        analysis: ChartNormalizationAnalysis,
    ) -> Result<()> {
        self.conn
            .prepare_cached(
                "UPDATE chart_analysis
             SET loudness_lufs = ?2,
                 short_term_lufs = ?3,
                 sample_peak = ?4,
                 loudness_analysis_version = ?5
             WHERE chart_id = ?1",
            )?
            .execute(params![
                chart_id,
                analysis.loudness_lufs,
                analysis.short_term_lufs,
                analysis.sample_peak,
                CHART_LOUDNESS_ANALYSIS_VERSION,
            ])?;
        Ok(())
    }

    pub fn chart_analyses_by_chart_ids(&self, ids: &[i64]) -> Result<HashMap<i64, ChartAnalysis>> {
        if ids.is_empty() {
            return Ok(HashMap::new());
        }
        let mut stmt = self.conn.prepare(
            "SELECT chart_id, normal_notes, long_notes, scratch_notes, long_scratch_notes,
                density, peak_density, end_density, total_gauge, main_bpm,
                distribution_json, speed_changes_json, lane_notes_json
             FROM chart_analysis
             WHERE chart_id = ?1",
        )?;
        let mut out = HashMap::with_capacity(ids.len());
        for id in ids {
            if let Some((chart_id, analysis)) = stmt
                .query_row(params![id], |row| {
                    Ok((row.get(0)?, chart_analysis_from_row_with_offset(row, 1)?))
                })
                .optional()?
            {
                out.insert(chart_id, analysis);
            }
        }
        Ok(out)
    }

    pub(crate) fn matching_level_ids(
        &self,
        matches: impl Fn(&str, &str) -> bool,
    ) -> Result<Vec<i64>> {
        let mut stmt = self.conn.prepare_cached("SELECT id, mode, play_level FROM charts")?;
        let mut ids = Vec::new();
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            if matches(row.get_ref(1)?.as_str()?, row.get_ref(2)?.as_str()?) {
                ids.push(row.get(0)?);
            }
        }
        Ok(ids)
    }

    pub(crate) fn matching_analysis_ids(
        &self,
        matches: impl Fn(&ChartAnalysisSummary) -> bool,
    ) -> Result<Vec<i64>> {
        let mut stmt = self
            .conn
            .prepare_cached(&format!("SELECT {ANALYSIS_SUMMARY_COLUMNS} FROM chart_analysis"))?;
        let mut ids = Vec::new();
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            if matches(&chart_analysis_summary_from_row_with_offset(row, 1)?) {
                ids.push(row.get(0)?);
            }
        }
        Ok(ids)
    }

    pub fn chart_analysis_summaries_by_chart_ids(
        &self,
        ids: &[i64],
    ) -> Result<HashMap<i64, ChartAnalysisSummary>> {
        if ids.is_empty() {
            return Ok(HashMap::new());
        }

        let mut unique_ids = ids.to_vec();
        unique_ids.sort_unstable();
        unique_ids.dedup();
        let mut out = HashMap::with_capacity(ids.len());
        for chunk in unique_ids.chunks(CHART_ANALYSIS_LOOKUP_BATCH_SIZE) {
            let placeholders = std::iter::repeat_n("?", chunk.len()).collect::<Vec<_>>().join(", ");
            let sql = format!(
                "SELECT {ANALYSIS_SUMMARY_COLUMNS}
                 FROM chart_analysis
                 WHERE chart_id IN ({placeholders})"
            );
            let mut stmt = self.conn.prepare(&sql)?;
            let rows = stmt
                .query_map(rusqlite::params_from_iter(chunk.iter().copied()), |row| {
                    Ok((row.get(0)?, chart_analysis_summary_from_row_with_offset(row, 1)?))
                })?;
            for row in rows {
                let (chart_id, summary) = row?;
                out.insert(chart_id, summary);
            }
        }
        Ok(out)
    }

    pub fn chart_graphs_by_chart_ids(&self, ids: &[i64]) -> Result<HashMap<i64, ChartGraphData>> {
        if ids.is_empty() {
            return Ok(HashMap::new());
        }
        let mut stmt = self.conn.prepare(
            "SELECT chart_id, distribution_json, speed_changes_json, lane_notes_json
             FROM chart_analysis
             WHERE chart_id = ?1",
        )?;
        let mut out = HashMap::with_capacity(ids.len());
        for id in ids {
            if let Some((chart_id, graph)) = stmt
                .query_row(params![id], |row| {
                    let distribution = decode_distribution(&analysis_text(row, 1)?);
                    let speed_changes =
                        if matches!(row.get_ref(2)?, rusqlite::types::ValueRef::Null) {
                            Vec::new()
                        } else {
                            serde_json::from_str(&analysis_text(row, 2)?).unwrap_or_default()
                        };
                    let lane_notes = analysis_text(row, 3)
                        .ok()
                        .and_then(|text| serde_json::from_str(&text).ok())
                        .unwrap_or_default();
                    Ok((row.get(0)?, ChartGraphData { distribution, speed_changes, lane_notes }))
                })
                .optional()?
            {
                out.insert(chart_id, graph);
            }
        }
        Ok(out)
    }

    /// Returns charts whose `folder_path` exactly matches `folder_path`.
    pub fn list_charts_in_folder(&self, folder_path: &str) -> Result<Vec<ChartListItem>> {
        let folder_path = to_folder_key(folder_path);
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {CHART_LIST_ITEM_COLUMNS}
            FROM charts
            WHERE folder_path = ?1
            ORDER BY title COLLATE NOCASE, artist COLLATE NOCASE, play_level COLLATE NOCASE"
        ))?;
        let rows = stmt.query_map(params![folder_path], chart_list_item_from_row)?;
        rows.collect::<std::result::Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// Returns whether any chart has `folder_path` exactly as its folder.
    pub fn folder_has_charts(&self, folder_path: &str) -> Result<bool> {
        let folder_path = to_folder_key(folder_path);
        self.conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM charts WHERE folder_path = ?1)",
                params![folder_path],
                |row| row.get(0),
            )
            .map_err(Into::into)
    }

    /// Returns charts whose title / subtitle / artist / subartist / genre contain
    /// `query` as a case-insensitive substring. Equivalent to beatoraja
    /// `SQLiteSongDatabaseAccessor.getSongDatasByText`.
    pub fn search_charts(&self, query: &str) -> Result<Vec<ChartListItem>> {
        self.search_charts_with_limit(query, None, None)
    }

    pub fn search_charts_in_roots(
        &self,
        query: &str,
        roots: Option<&[String]>,
    ) -> Result<Vec<ChartListItem>> {
        self.search_charts_with_limit(query, None, roots)
    }

    /// Searches chart metadata while limiting the rows materialized by SQLite.
    /// UI callers should use this instead of collecting every match and truncating it.
    pub fn search_charts_limited(&self, query: &str, limit: u32) -> Result<Vec<ChartListItem>> {
        self.search_charts_with_limit(query, Some(limit), None)
    }

    fn search_charts_with_limit(
        &self,
        query: &str,
        limit: Option<u32>,
        roots: Option<&[String]>,
    ) -> Result<Vec<ChartListItem>> {
        let pattern = format!("%{}%", escape_like(query));
        let mut values = vec![rusqlite::types::Value::Text(pattern)];
        let root_clause = if let Some(roots) = roots {
            if roots.is_empty() {
                return Ok(Vec::new());
            }
            let predicates: Vec<_> = roots.iter().map(|root| {
                let root = library_path_key(Path::new(root));
                values.push(rusqlite::types::Value::Text(root.trim_end_matches('/').to_string()));
                let index = values.len();
                format!("(folder_path = ?{index} OR substr(folder_path, 1, length(?{index}) + 1) = ?{index} || '/')")
            }).collect();
            format!(" AND ({})", predicates.join(" OR "))
        } else {
            String::new()
        };
        let limit_clause = if let Some(limit) = limit {
            values.push(rusqlite::types::Value::Integer(i64::from(limit)));
            format!(" LIMIT ?{}", values.len())
        } else {
            String::new()
        };
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {CHART_LIST_ITEM_COLUMNS}
            FROM charts
            WHERE id IN (
            SELECT MIN(id) FROM charts
            WHERE (title LIKE ?1 ESCAPE '\\'
               OR subtitle LIKE ?1 ESCAPE '\\'
               OR artist LIKE ?1 ESCAPE '\\'
               OR subartist LIKE ?1 ESCAPE '\\'
               OR genre LIKE ?1 ESCAPE '\\')
            {root_clause}
            GROUP BY sha256)
            ORDER BY title COLLATE NOCASE, artist COLLATE NOCASE, play_level COLLATE NOCASE
            {limit_clause}"
        ))?;
        let rows = stmt.query_map(rusqlite::params_from_iter(values), chart_list_item_from_row)?;
        rows.collect::<std::result::Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn primary_chart_file_path(&self, chart_id: i64) -> Result<Option<String>> {
        self.conn
            .query_row(
                "SELECT chart_files.path
                FROM chart_file_links
                JOIN chart_files ON chart_files.id = chart_file_links.chart_file_id
                WHERE chart_file_links.chart_id = ?1
                ORDER BY chart_files.path COLLATE NOCASE
                LIMIT 1",
                params![chart_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn list_failed_chart_files(&self, limit: u32, offset: u32) -> Result<Vec<FailedChartFile>> {
        let mut stmt = self.conn.prepare(
            "SELECT
                chart_files.id,
                chart_files.path,
                COALESCE(chart_import_warnings.message, ''),
                chart_files.scanned_at
            FROM chart_files
            LEFT JOIN chart_import_warnings
                ON chart_import_warnings.chart_file_id = chart_files.id
            WHERE chart_files.parse_status = 'Failed'
            ORDER BY chart_files.scanned_at DESC, chart_files.path COLLATE NOCASE
            LIMIT ?1 OFFSET ?2",
        )?;
        let rows = stmt.query_map(params![limit, offset], |row| {
            Ok(FailedChartFile {
                chart_file_id: row.get(0)?,
                path: row.get(1)?,
                message: row.get(2)?,
                scanned_at: row.get(3)?,
            })
        })?;

        rows.collect::<std::result::Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn chart_file_fingerprint(&self, path: &Path) -> Result<Option<ChartFileFingerprint>> {
        self.conn
            .query_row(
                "SELECT chart_files.file_size, chart_files.modified_at,
                    CASE WHEN chart_files.parse_status = 'Failed'
                        THEN chart_files.failed_import_version
                        ELSE COALESCE(charts.import_version, 0) END
                FROM chart_files
                LEFT JOIN chart_file_links
                    ON chart_file_links.chart_file_id = chart_files.id
                LEFT JOIN charts
                    ON charts.id = chart_file_links.chart_id
                WHERE chart_files.path = ?1
                LIMIT 1",
                params![path_key(path)],
                |row| {
                    let file_size: i64 = row.get(0)?;
                    Ok(ChartFileFingerprint {
                        file_size: file_size.max(0) as u64,
                        modified_at: row.get(1)?,
                        import_version: row.get(2)?,
                    })
                },
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn load_fingerprints_for_root(
        &self,
        root_id: i64,
    ) -> Result<HashMap<String, ChartFileFingerprint>> {
        let mut stmt =
            self.conn.prepare_cached(&format!("{FINGERPRINT_QUERY} WHERE cf.root_id = ?1"))?;
        let mut map = HashMap::new();
        for row in stmt.query_map([root_id], chart_file_fingerprint)? {
            let (path, value) = row?;
            map.insert(path, value);
        }
        Ok(map)
    }

    /// A partial scan can share registered files with its enclosing library.
    pub(crate) fn extend_scan_fingerprints(
        &self,
        map: &mut HashMap<String, ChartFileFingerprint>,
        missing: &[&str],
    ) -> Result<()> {
        if !missing.is_empty() {
            let mut stmt = self.conn.prepare_cached(&format!(
                "{FINGERPRINT_QUERY} WHERE cf.path IN (SELECT value FROM json_each(?1))
                 AND cf.root_id IS NOT NULL"
            ))?;
            for chunk in missing.chunks(1024) {
                for row in
                    stmt.query_map([serde_json::to_string(chunk)?], chart_file_fingerprint)?
                {
                    let (path, value) = row?;
                    map.insert(path, value);
                }
            }
        }
        Ok(())
    }
}

const FINGERPRINT_QUERY: &str = "SELECT cf.path, cf.file_size, cf.modified_at,
    CASE WHEN cf.parse_status = 'Failed' THEN cf.failed_import_version
        ELSE COALESCE(c.import_version, 0) END
    FROM chart_files cf
    LEFT JOIN chart_file_links cfl ON cfl.chart_file_id = cf.id
    LEFT JOIN charts c ON c.id = cfl.chart_id";

fn chart_file_fingerprint(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<(String, ChartFileFingerprint)> {
    let file_size: i64 = row.get(1)?;
    Ok((
        row.get(0)?,
        ChartFileFingerprint {
            file_size: file_size.max(0) as u64,
            modified_at: row.get(2)?,
            import_version: row.get(3)?,
        },
    ))
}
