use super::*;
use std::collections::HashSet;

#[derive(Debug)]
pub(crate) struct RescanRequired(pub String);

impl std::fmt::Display for RescanRequired {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "outdated chart metadata for {}: rescan the library before importing scores",
            self.0
        )
    }
}

impl std::error::Error for RescanRequired {}

// scorelog lacks a note count. Only exclude a matching play, never the whole
// chart: a player can play both the original and a converted chart on one day.
pub(super) type RejectedPlays = HashSet<(String, i64, i64)>;

#[derive(Default)]
pub(super) struct Check {
    charts: HashMap<[u8; 32], ChartSource>,
    courses: Option<BeatorajaCourseIndex>,
    pub rejected: RejectedPlays,
    pub warnings: ScoreImportReport,
}

impl Check {
    fn chart(
        charts: &mut HashMap<[u8; 32], ChartSource>,
        library: &LibraryDatabase,
        hash: [u8; 32],
    ) -> Result<Option<ChartListItem>> {
        if let std::collections::hash_map::Entry::Vacant(slot) = charts.entry(hash) {
            let Some(source) = library.preferred_chart_metadata(hash)?.into_iter().next() else {
                return Ok(None);
            };
            if super::super::library_db::metadata_version(source.import_version)
                != CHART_IMPORT_VERSION
            {
                return Err(RescanRequired(crate::storage::common::hash_to_hex(&hash)).into());
            }
            slot.insert(source);
        }
        Ok(Some(charts[&hash].chart.clone()))
    }

    pub fn lr2(&mut self, source: &Connection, library: &LibraryDatabase) -> Result<()> {
        if !table_exists(source, "score")? {
            return Ok(());
        }
        let mut stmt = source.prepare("SELECT DISTINCT hash, op_best FROM score")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            if let Ok(key) = row.get::<_, String>(0)
                && let Ok(op) = row.get(1)
                && lr2_import_options(op).is_ok()
                && let Ok(md5) = hex_to_hash::<16>(&key)
                && let Some(hash) = library.chart_sha256_by_md5(md5)?
            {
                Self::chart(&mut self.charts, library, hash)?;
            }
        }
        Ok(())
    }

    // Optional companion files keep their per-file failure semantics. An
    // outdated chart, however, must stop the batch before the first write.
    pub fn sibling(
        &mut self,
        path: &Path,
        table: &str,
        library: &LibraryDatabase,
        evidence_only: bool,
    ) -> Result<Option<Connection>> {
        let result = open_source(path).and_then(|source| {
            self.inspect(&source, table, library, evidence_only)?;
            Ok(source)
        });
        match result {
            Ok(source) => Ok(Some(source)),
            Err(error) if error.is::<RescanRequired>() => Err(error),
            Err(error) => {
                self.warnings.failed += 1;
                self.warnings.issue(
                    ScoreImportIssueKind::ReadFailure,
                    format!("{}: {error:#}", path.display()),
                );
                Ok(None)
            }
        }
    }

    pub fn inspect(
        &mut self,
        source: &Connection,
        table: &str,
        library: &LibraryDatabase,
        evidence_only: bool,
    ) -> Result<()> {
        if !table_exists(source, table)?
            || table_exists(source, "native_score")?
            || source.column_exists(None, table, "native_score")?
        {
            return Ok(());
        }
        let optional = optional_columns(source, table, &["notes", "scoring_rule"])?;
        let mut mismatches = RejectedPlays::new();
        let mut stmt =
            source.prepare(&format!("SELECT sha256, mode, date, {optional} FROM {table}"))?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let (Ok(key), Ok(mode), Ok(rule)) =
                (row.get::<_, String>(0), row.get::<_, i64>(1), row.get::<_, Option<String>>(4))
            else {
                continue;
            };
            if !standard_rule(rule.as_deref()) {
                continue;
            }
            let date = row.get(2).ok().and_then(normalize_imported_played_at);
            let notes = row.get::<_, u32>(3).ok();
            if is_course_hash(&key, 64) || (key.len() == 64 && mode >= 10) {
                if table == "scoredatalog" {
                    continue;
                }
                let courses = match &self.courses {
                    Some(index) => index,
                    None if evidence_only => continue,
                    None => self.courses.insert(BeatorajaCourseIndex::load(library)?),
                };
                let Some(stages) = courses.stages(&key, mode) else { continue };
                if !evidence_only {
                    for &hash in stages {
                        Self::chart(&mut self.charts, library, hash)?;
                    }
                }
                if table == "score"
                    && let (Some(date), Some(notes)) = (date, notes)
                    && stages.iter().all(|hash| self.charts.contains_key(hash))
                    && let Some((_, _, _, expected)) = courses.resolve(
                        &key,
                        mode,
                        library,
                        &mut self.charts,
                        &mut ScoreImportReport::default(),
                    )?
                    && expected != u64::from(notes)
                {
                    self.rejected.insert((key.to_ascii_lowercase(), mode, date));
                }
                continue;
            }
            let Ok(hash) = hex_to_hash::<32>(&key) else { continue };
            // When only scorelog.db was selected, its siblings supply evidence
            // but must not require a rescan for unrelated scores.
            if evidence_only && !self.charts.contains_key(&hash) {
                continue;
            }
            let Some(chart) = Self::chart(&mut self.charts, library, hash)? else { continue };
            if table == "scorelog" {
                continue;
            }
            let (Some(date), Some(notes)) = (date, notes) else {
                continue;
            };
            let policy = score_ln_policy(beatoraja_mode_to_ln_setting(mode), chart.ln_profile);
            let play = (key.to_ascii_lowercase(), mode, date);
            if resolve_import_ln_policy(library, hash, policy, notes, &mut self.charts)?.is_none() {
                mismatches.insert(play);
            } else if table == "scoredatalog" {
                // score.date tracks the latest attempt even when score.notes
                // still describes an older best. The play log is authoritative.
                self.rejected.remove(&play);
            }
        }
        // Conflicting plays at the same second are ambiguous. Never attribute
        // their update based on the order in which SQLite returned the rows.
        self.rejected.extend(mismatches);
        Ok(())
    }
}
