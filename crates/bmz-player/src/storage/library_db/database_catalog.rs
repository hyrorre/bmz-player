use super::*;

impl LibraryDatabase {
    pub fn upsert_difficulty_table(
        &mut self,
        table: &crate::difficulty_table::FetchedDifficultyTable,
    ) -> Result<i64> {
        super::super::difficulty_table_db::upsert_difficulty_table(&mut self.conn, table)
    }

    /// Replaces one account-owned table snapshot atomically, including courses.
    ///
    /// Validation must happen before this call. If any table or course fails to
    /// store, SQLite rolls back both the new rows and stale-row deletions.
    pub fn replace_account_difficulty_tables(
        &mut self,
        source_prefix: &str,
        tables: &[crate::difficulty_table::FetchedDifficultyTable],
    ) -> Result<(usize, usize)> {
        let current_sources: std::collections::HashSet<&str> =
            tables.iter().map(|table| table.source_url.as_str()).collect();
        if tables.iter().any(|table| !table.source_url.starts_with(source_prefix)) {
            anyhow::bail!("difficulty-table snapshot contains a source outside its account scope");
        }

        let tx = self.conn.transaction()?;
        let stale_sources: Vec<String> =
            super::super::difficulty_table_db::list_difficulty_tables(&tx)?
                .into_iter()
                .filter(|table| {
                    table.source_url.starts_with(source_prefix)
                        && !current_sources.contains(table.source_url.as_str())
                })
                .map(|table| table.source_url)
                .collect();
        for source in stale_sources {
            super::super::difficulty_table_db::delete_difficulty_table(&tx, &source)?;
            super::super::course_db::delete_courses_by_source(&tx, &format!("table:{source}"))?;
        }

        let mut entries = 0;
        for table in tables {
            let course_source = format!("table:{}", table.source_url);
            super::super::course_db::delete_courses_by_source(&tx, &course_source)?;
            super::super::difficulty_table_db::upsert_difficulty_table_in_transaction(&tx, table)?;
            entries += table.entries.len();
        }
        tx.commit()?;
        Ok((tables.len(), entries))
    }

    pub fn list_difficulty_tables(&self) -> Result<Vec<DifficultyTableRecord>> {
        super::super::difficulty_table_db::list_difficulty_tables(&self.conn)
    }

    pub fn delete_difficulty_tables_by_source_prefix(&self, source_prefix: &str) -> Result<usize> {
        super::super::difficulty_table_db::delete_difficulty_tables_by_source_prefix(
            &self.conn,
            source_prefix,
        )
    }

    pub fn delete_difficulty_table(&self, source_url: &str) -> Result<bool> {
        super::super::difficulty_table_db::delete_difficulty_table(&self.conn, source_url)
    }

    pub fn delete_courses_by_source(&self, source: &str) -> Result<usize> {
        super::super::course_db::delete_courses_by_source(&self.conn, source)
    }

    pub fn delete_course(&self, course_id: i64) -> Result<bool> {
        super::super::course_db::delete_course(&self.conn, course_id)
    }

    pub fn delete_table_courses_by_source_prefix(&self, source_prefix: &str) -> Result<usize> {
        super::super::course_db::delete_table_courses_by_source_prefix(&self.conn, source_prefix)
    }

    pub fn list_difficulty_table_sources_with_current_metadata(&self) -> Result<Vec<String>> {
        super::super::difficulty_table_db::list_difficulty_table_sources_with_current_metadata(
            &self.conn,
        )
    }

    pub fn list_difficulty_table_entries_by_md5s(
        &self,
        md5s: &[&str],
    ) -> Result<Vec<DifficultyTableEntryRecord>> {
        super::super::difficulty_table_db::list_entries_by_md5s(&self.conn, md5s)
    }

    pub fn list_difficulty_table_entries_by_sha256s(
        &self,
        sha256s: &[&str],
    ) -> Result<Vec<DifficultyTableEntryRecord>> {
        super::super::difficulty_table_db::list_entries_by_sha256s(&self.conn, sha256s)
    }

    /// Returns the first matching entry per source and level in DB row order.
    /// Any two known hashes for a row and the chart must agree.
    pub fn list_difficulty_table_memberships(
        &self,
        sha256: Option<[u8; 32]>,
        md5: Option<[u8; 16]>,
        enabled_sources: &[String],
        account_source_prefix: Option<&str>,
    ) -> Result<Vec<DifficultyTableEntryRecord>> {
        super::super::difficulty_table_db::list_chart_memberships(
            &self.conn,
            sha256,
            md5,
            enabled_sources,
            account_source_prefix,
        )
    }

    /// Returns every entry of the given difficulty table, including entries that
    /// are not present in the local library.  Matched charts use SHA-256 first,
    /// then MD5, and every hash the table row provides must match the chart.
    pub fn list_table_entries_with_chart(
        &self,
        source_url: &str,
    ) -> Result<Vec<TableEntryListItem>> {
        self.list_table_entries_with_chart_at_level(source_url, None)
    }

    pub fn list_table_entries_with_chart_at_level(
        &self,
        source_url: &str,
        level: Option<&str>,
    ) -> Result<Vec<TableEntryListItem>> {
        let rows = match level {
            Some(level) => super::super::difficulty_table_db::list_table_entries_at_level(
                &self.conn, source_url, level,
            )?,
            None => super::super::difficulty_table_db::list_table_entries(&self.conn, source_url)?,
        };
        let charts = self.match_table_charts(
            rows.iter().map(|row| (row.md5.as_str(), row.sha256.as_str())),
            CHART_LIST_ITEM_COLUMNS_C,
            chart_list_item_from_row,
            |chart| chart.md5,
        )?;
        Ok(rows
            .into_iter()
            .zip(charts)
            .map(|(row, chart)| TableEntryListItem {
                level: row.level,
                mode: row.mode,
                md5: row.md5,
                sha256: row.sha256,
                title: row.title,
                artist: row.artist,
                comment: row.comment,
                url: row.url,
                append_url: row.append_url,
                ipfs: row.ipfs,
                append_ipfs: row.append_ipfs,
                org_md5: row.org_md5,
                chart,
            })
            .collect())
    }

    /// Returns levels that are defined by at least one table entry, regardless
    /// of whether the corresponding chart exists in the local library.
    pub fn list_table_entry_levels(&self, source_url: &str) -> Result<Vec<String>> {
        super::super::difficulty_table_db::list_table_entry_levels(&self.conn, source_url)
    }

    pub fn find_table_entry_by_hash(
        &self,
        source_url: &str,
        md5: Option<&str>,
        sha256: Option<&str>,
    ) -> Result<Option<TableEntryRow>> {
        super::super::difficulty_table_db::find_table_entry_by_hash(
            &self.conn, source_url, md5, sha256,
        )
    }

    // A valid SHA-256 is mandatory when supplied. An MD5 lookup cannot rescue a
    // missing SHA-256, and a second supplied hash must agree with the selected copy.
    pub(super) fn match_table_charts<'a, T: Clone>(
        &self,
        entries: impl Iterator<Item = (&'a str, &'a str)>,
        columns: &str,
        map: impl Fn(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
        md5_of: impl Fn(&T) -> [u8; 16],
    ) -> Result<Vec<Option<T>>> {
        let keys: Vec<_> = entries
            .map(|(md5, sha)| {
                let md5 = hex_to_hash::<16>(md5.trim()).ok();
                let sha = hex_to_hash::<32>(sha.trim()).ok();
                (md5, sha.map(|h| hash_to_hex(&h)).or_else(|| md5.map(|h| hash_to_hex(&h))))
            })
            .collect();
        let (sha, md5): (Vec<_>, Vec<_>) =
            keys.iter().filter_map(|(_, key)| key.as_deref()).partition(|k| k.len() == 64);
        let mut found = charts_by_hash_column(&self.conn, "sha256", &sha, columns, &map)?;
        found.extend(charts_by_hash_column(&self.conn, "md5", &md5, columns, map)?);
        Ok(keys
            .into_iter()
            .map(|(md5, key)| {
                let chart = found.get(key.as_ref()?)?;
                md5.is_none_or(|hash| md5_of(chart) == hash).then(|| chart.clone())
            })
            .collect())
    }

    #[cfg(test)]
    pub(super) fn charts_by_md5s(&self, md5s: &[&str]) -> Result<HashMap<String, ChartListItem>> {
        charts_by_hash_column(
            &self.conn,
            "md5",
            md5s,
            CHART_LIST_ITEM_COLUMNS_C,
            chart_list_item_from_row,
        )
    }

    pub fn upsert_course(
        &mut self,
        source: &str,
        course: &bmz_core::course::CourseDefinition,
        source_position: i64,
        imported_at: i64,
    ) -> Result<i64> {
        super::super::course_db::upsert_course(
            &mut self.conn,
            source,
            course,
            source_position,
            imported_at,
        )
    }

    pub(crate) fn save_local_course(
        &mut self,
        local_id: Option<i64>,
        course: bmz_core::course::CourseDefinition,
        saved_at: i64,
    ) -> Result<(i64, String)> {
        super::super::course_db::save_local_course(&mut self.conn, local_id, course, saved_at)
    }

    pub(crate) fn import_local_courses(
        &mut self,
        courses: &[bmz_core::course::CourseDefinition],
        imported_at: i64,
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        for (position, course) in courses.iter().enumerate() {
            super::super::course_db::upsert_course_in_transaction(
                &tx,
                crate::course::LOCAL_COURSE_SOURCE,
                course,
                position as i64,
                imported_at,
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn list_courses(&self) -> Result<Vec<StoredCourse>> {
        super::super::course_db::list_courses(&self.conn)
    }

    pub fn course_chart_titles(&self) -> Result<ChartTitles> {
        self.courses_with_chart_titles().map(|(_, titles)| titles)
    }

    pub(crate) fn courses_with_chart_titles(&self) -> Result<(Vec<StoredCourse>, ChartTitles)> {
        self.with_course_snapshot(|| {
            // Match the IDs resolved for the editor, even before a rescan
            // has repaired an obsolete link on disk.
            let courses = self.list_courses()?;
            let ids: HashSet<_> = courses
                .iter()
                .flat_map(|course| &course.definition.entries)
                .filter_map(|entry| entry.chart_id)
                .collect();
            let mut stmt = self.conn.prepare(
                "SELECT id, title, subtitle FROM charts
                 WHERE id IN (SELECT value FROM json_each(?1))",
            )?;
            let titles = stmt
                .query_map([serde_json::to_string(&ids)?], |row| {
                    Ok((row.get(0)?, (row.get(1)?, row.get(2)?)))
                })?
                .collect::<rusqlite::Result<_>>()?;
            Ok((courses, titles))
        })
    }

    pub fn course_by_id(&self, course_id: i64) -> Result<Option<StoredCourse>> {
        self.with_course_by_id(course_id, std::convert::identity)
    }

    /// Keep the header, entries and any chart lookups on the same version,
    /// including when a caller already has a transaction in progress.
    pub(crate) fn with_course_by_id<T>(
        &self,
        course_id: i64,
        select: impl FnOnce(StoredCourse) -> T,
    ) -> Result<Option<T>> {
        self.with_course_snapshot(|| {
            Ok(super::super::course_db::course_by_id(&self.conn, course_id)?.map(select))
        })
    }

    fn with_course_snapshot<T>(&self, select: impl FnOnce() -> Result<T>) -> Result<T> {
        let read =
            self.conn.is_autocommit().then(|| self.conn.unchecked_transaction()).transpose()?;
        let result = select()?;
        if let Some(read) = read {
            read.commit()?;
        }
        Ok(result)
    }

    pub fn repair_course_entry_chart_links_for_course(&self, course_id: i64) -> Result<usize> {
        super::super::course_db::repair_course_entry_chart_links_for_course(&self.conn, course_id)
    }

    pub fn list_courses_by_source(&self, source: &str) -> Result<Vec<StoredCourse>> {
        super::super::course_db::list_courses_by_source(&self.conn, source)
    }

    pub fn list_course_entries(&self, course_id: i64) -> Result<Vec<StoredCourseEntry>> {
        super::super::course_db::list_course_entries(&self.conn, course_id)
    }

    /// Returns `(ChartListItem, raw_level)` pairs for charts in the library that
    /// appear in the given difficulty table, matched first by MD5 then by SHA-256.
    /// Charts not present in the local library are omitted.
    ///
    /// Prefer [`Self::list_table_entries_with_chart`] when table entries without a
    /// local chart should be included.
    pub fn list_charts_with_level_in_table(
        &self,
        source_url: &str,
    ) -> Result<Vec<(ChartListItem, String)>> {
        // Use UNION (not UNION ALL) so that a chart matched by both MD5 and SHA-256
        // for the same entry only appears once.
        let sql = format!(
            "
            SELECT {CHART_LIST_ITEM_COLUMNS_C}, dte.level
            FROM difficulty_table_entries dte
            JOIN difficulty_tables dt ON dt.id = dte.table_id
            JOIN charts c ON c.md5 = dte.md5
            WHERE dt.source_url = ?1 AND length(dte.md5) >= 24
            UNION
            SELECT {CHART_LIST_ITEM_COLUMNS_C}, dte.level
            FROM difficulty_table_entries dte
            JOIN difficulty_tables dt ON dt.id = dte.table_id
            JOIN charts c ON c.sha256 = dte.sha256
            WHERE dt.source_url = ?1 AND length(dte.sha256) >= 24"
        );

        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params![source_url], |row| {
            let chart = chart_list_item_from_row(row)?;
            let level: String = row.get("level")?;
            Ok((chart, level))
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>().map_err(Into::into)
    }
}

#[cfg(test)]
mod tests {
    use bmz_core::course::{CourseConstraints, CourseDefinition, CourseEntry, CourseKind};
    use rusqlite::Connection;

    use super::*;
    use crate::difficulty_table::FetchedDifficultyTable;
    use crate::storage::common::configure_connection;
    use crate::storage::migration::{LIBRARY_MIGRATIONS, run_migrations};

    fn open_db() -> LibraryDatabase {
        let mut conn = Connection::open_in_memory().unwrap();
        configure_connection(&conn).unwrap();
        run_migrations(&mut conn, LIBRARY_MIGRATIONS).unwrap();
        LibraryDatabase::from_connection(conn)
    }

    fn table(source_url: &str) -> FetchedDifficultyTable {
        FetchedDifficultyTable {
            source_url: source_url.to_string(),
            head_url: "https://example.test/header.json".to_string(),
            name: source_url.to_string(),
            symbol: String::new(),
            level_order: Vec::new(),
            entries: Vec::new(),
            courses: Vec::new(),
            fetched_at: 1,
        }
    }

    #[test]
    fn failed_local_course_reimport_preserves_the_previous_definition() {
        let mut db = open_db();
        let mut first = crate::course::new_local_course("Original".into());
        first.key = "courses.json#0".into();
        db.import_local_courses(std::slice::from_ref(&first), 1).unwrap();

        first.title = "Replacement".into();
        let mut invalid = crate::course::new_local_course("Broken".into());
        invalid.key = "courses.json#1".into();
        invalid.entries.push(CourseEntry {
            title_hint: "Missing".into(),
            md5: None,
            sha256: None,
            chart_id: Some(123),
        });
        assert!(db.import_local_courses(&[first, invalid], 2).is_err());
        let stored = db.list_courses().unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].definition.title, "Original");
    }

    #[test]
    fn account_table_snapshot_rolls_back_stale_deletes_when_a_course_fails() {
        let prefix = "bmz-bms-ir-table:test:";
        let mut db = open_db();
        let old = table(&format!("{prefix}old"));
        db.replace_account_difficulty_tables(prefix, std::slice::from_ref(&old)).unwrap();

        let mut invalid = table(&format!("{prefix}new"));
        invalid.courses.push(CourseDefinition {
            key: "course".to_string(),
            title: "Broken course".to_string(),
            kind: CourseKind::Course,
            entries: vec![CourseEntry {
                title_hint: "Missing chart".to_string(),
                md5: None,
                sha256: None,
                chart_id: Some(i64::MAX),
            }],
            constraints: CourseConstraints::default(),
            trophies: Vec::new(),
            release: true,
        });

        assert!(db.replace_account_difficulty_tables(prefix, &[invalid]).is_err());
        let sources = db
            .list_difficulty_tables()
            .unwrap()
            .into_iter()
            .map(|table| table.source_url)
            .collect::<Vec<_>>();
        assert_eq!(sources, vec![old.source_url]);
    }
}
