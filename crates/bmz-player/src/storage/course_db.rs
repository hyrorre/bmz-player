use anyhow::Result;
use bmz_core::course::{CourseConstraints, CourseDefinition, CourseEntry, CourseTrophy};
use rusqlite::{Connection, OptionalExtension, params};

#[derive(Debug, Clone, PartialEq)]
pub struct StoredCourseEntry {
    pub position: usize,
    pub entry: CourseEntry,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StoredCourse {
    pub id: i64,
    pub source: String,
    pub definition: CourseDefinition,
}

/// Allocate new keys under the same write lock as the insert. Only an explicitly
/// selected local row may be updated, including copies made by older versions.
pub(super) fn save_local_course(
    conn: &mut Connection,
    local_id: Option<i64>,
    mut course: CourseDefinition,
    saved_at: i64,
) -> Result<(i64, String)> {
    use crate::course::{LOCAL_COURSE_SOURCE, next_local_course_key};

    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let position = if let Some(id) = local_id {
        tx.query_row(
            "SELECT source_position FROM courses WHERE id = ?1 AND source = ?2 AND course_key = ?3",
            params![id, LOCAL_COURSE_SOURCE, course.key],
            |row| row.get(0),
        )?
    } else {
        let mut stmt = tx.prepare("SELECT course_key FROM courses WHERE source = ?1")?;
        let keys = stmt
            .query_map([LOCAL_COURSE_SOURCE], |row| row.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        course.key = next_local_course_key(keys.iter().map(String::as_str));
        keys.len() as i64
    };
    let id = upsert_course_in_transaction(&tx, LOCAL_COURSE_SOURCE, &course, position, saved_at)?;
    tx.commit()?;
    Ok((id, course.key))
}

pub(super) fn upsert_course(
    conn: &mut Connection,
    source: &str,
    course: &CourseDefinition,
    source_position: i64,
    imported_at: i64,
) -> Result<i64> {
    let tx = conn.transaction()?;
    let course_id =
        upsert_course_in_transaction(&tx, source, course, source_position, imported_at)?;
    tx.commit()?;
    Ok(course_id)
}

pub(super) fn upsert_course_in_transaction(
    conn: &Connection,
    source: &str,
    course: &CourseDefinition,
    source_position: i64,
    imported_at: i64,
) -> Result<i64> {
    conn.execute(
        "INSERT INTO courses (
            source, course_key, title, kind, class_constraint, speed_constraint,
            judge_constraint, gauge_constraint, ln_constraint, source_constraints,
            trophies_json, release, imported_at, source_position
         )
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
         ON CONFLICT(source, course_key) DO UPDATE SET
            title = excluded.title,
            kind = excluded.kind,
            class_constraint = excluded.class_constraint,
            speed_constraint = excluded.speed_constraint,
            judge_constraint = excluded.judge_constraint,
            gauge_constraint = excluded.gauge_constraint,
            ln_constraint = excluded.ln_constraint,
            source_constraints = excluded.source_constraints,
            trophies_json = excluded.trophies_json,
            release = excluded.release,
            imported_at = excluded.imported_at,
            source_position = excluded.source_position",
        params![
            source,
            course.key,
            course.title,
            enum_name(course.kind)?,
            enum_name(course.constraints.class)?,
            enum_name(course.constraints.speed)?,
            enum_name(course.constraints.judge)?,
            enum_name(course.constraints.gauge)?,
            enum_name(course.constraints.ln)?,
            serde_json::to_string(&course.constraints.source_constraints)?,
            serde_json::to_string(&course.trophies)?,
            course.release,
            imported_at,
            source_position,
        ],
    )?;

    let course_id: i64 = conn.query_row(
        "SELECT id FROM courses WHERE source = ?1 AND course_key = ?2",
        params![source, course.key],
        |row| row.get(0),
    )?;
    conn.execute("DELETE FROM course_entries WHERE course_id = ?1", params![course_id])?;

    for (position, entry) in course.entries.iter().enumerate() {
        let chart_id = resolve_entry_chart_id(conn, entry)?;
        conn.execute(
            "INSERT INTO course_entries
             (course_id, position, md5, sha256, title_hint, chart_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                course_id,
                position as i64,
                entry.md5.as_deref().unwrap_or(""),
                entry.sha256.as_deref().unwrap_or(""),
                entry.title_hint,
                chart_id,
            ],
        )?;
    }

    Ok(course_id)
}

pub(super) fn list_courses(conn: &Connection) -> Result<Vec<StoredCourse>> {
    let mut stmt = conn.prepare(
        "SELECT id, source, course_key, title, kind, class_constraint, speed_constraint,
                judge_constraint, gauge_constraint, ln_constraint, source_constraints,
                trophies_json, release
         FROM courses
         ORDER BY title COLLATE NOCASE, id",
    )?;
    let rows = stmt.query_map([], stored_course_from_row)?;

    let mut courses = Vec::new();
    for row in rows {
        let mut course = row?;
        course.definition.entries =
            list_course_entries(conn, course.id)?.into_iter().map(|entry| entry.entry).collect();
        courses.push(course);
    }
    Ok(courses)
}

pub(super) fn course_by_id(conn: &Connection, course_id: i64) -> Result<Option<StoredCourse>> {
    let mut course = conn
        .query_row(
            "SELECT id, source, course_key, title, kind, class_constraint, speed_constraint,
                    judge_constraint, gauge_constraint, ln_constraint, source_constraints,
                    trophies_json, release
             FROM courses
             WHERE id = ?1",
            params![course_id],
            stored_course_from_row,
        )
        .optional()?;
    if let Some(course) = &mut course {
        course.definition.entries =
            list_course_entries(conn, course.id)?.into_iter().map(|entry| entry.entry).collect();
    }
    Ok(course)
}

pub(super) fn list_courses_by_source(conn: &Connection, source: &str) -> Result<Vec<StoredCourse>> {
    let mut stmt = conn.prepare(
        "SELECT id, source, course_key, title, kind, class_constraint, speed_constraint,
                judge_constraint, gauge_constraint, ln_constraint, source_constraints,
                trophies_json, release
         FROM courses
         WHERE source = ?1
         ORDER BY source_position, id",
    )?;
    let rows = stmt.query_map(rusqlite::params![source], stored_course_from_row)?;

    let mut courses = Vec::new();
    for row in rows {
        let mut course = row?;
        course.definition.entries =
            list_course_entries(conn, course.id)?.into_iter().map(|entry| entry.entry).collect();
        courses.push(course);
    }
    Ok(courses)
}

pub(super) fn delete_courses_by_source(conn: &Connection, source: &str) -> Result<usize> {
    Ok(conn.execute("DELETE FROM courses WHERE source = ?1", params![source])?)
}

pub(super) fn delete_course(conn: &Connection, course_id: i64) -> Result<bool> {
    Ok(conn.execute("DELETE FROM courses WHERE id = ?1", params![course_id])? != 0)
}

pub(super) fn delete_table_courses_by_source_prefix(
    conn: &Connection,
    source_prefix: &str,
) -> Result<usize> {
    let escaped = format!("table:{source_prefix}")
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    Ok(conn.execute(
        "DELETE FROM courses WHERE source LIKE ?1 ESCAPE '\\'",
        params![format!("{escaped}%")],
    )?)
}

pub(super) fn list_course_entries(
    conn: &Connection,
    course_id: i64,
) -> Result<Vec<StoredCourseEntry>> {
    let mut stmt = conn.prepare(
        "SELECT position, md5, sha256, title_hint, chart_id,
                chart_id IS NOT NULL AND (sha256 <> '' OR md5 <> '') AND NOT EXISTS (
                    SELECT 1 FROM charts c WHERE c.id = course_entries.chart_id
                    AND CASE WHEN course_entries.sha256 <> '' THEN c.sha256 = course_entries.sha256
                             ELSE c.md5 = course_entries.md5 END
                ) AS stale_link
         FROM course_entries
         WHERE course_id = ?1
         ORDER BY position",
    )?;
    let mut entries = Vec::new();
    let mut rows = stmt.query([course_id])?;
    while let Some(row) = rows.next()? {
        let position: i64 = row.get(0)?;
        let mut entry = CourseEntry {
            md5: non_empty(row.get(1)?),
            sha256: non_empty(row.get(2)?),
            title_hint: row.get(3)?,
            chart_id: row.get(4)?,
        };
        // Old players could leave a link pointing at a replacement chart.
        // Resolve it for display without writing from a read-only caller.
        if row.get::<_, bool>("stale_link")? {
            entry.chart_id = resolve_entry_chart_id(conn, &entry)?;
        }
        entries.push(StoredCourseEntry { position: position.max(0) as usize, entry });
    }
    Ok(entries)
}

/// Resolves course entries related to a chart that has just been imported.
///
/// Existing links remain stable while their file is available.  If the linked
/// file was moved or removed, the newest existing file with the same SHA-256
/// (or MD5 fallback) replaces it.
pub(super) fn refresh_course_entries_for_chart(
    conn: &Connection,
    chart_id: i64,
    sha256: &str,
    md5: &str,
) -> Result<usize> {
    // A link left stale by an earlier version can have neither hash of the
    // file now at this path. The link itself is also indexed.
    let entries = course_entries_for_link_repair(
        conn,
        "WHERE course_entries.sha256 = ?1 OR course_entries.md5 = ?2
            OR course_entries.chart_id = ?3",
        params![sha256, md5, chart_id],
    )?;
    repair_course_entry_rows(conn, entries)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct CourseLinkRepairStats {
    pub(super) scanned_entries: usize,
    pub(super) repaired_entries: usize,
}

pub(super) fn repair_course_entry_chart_links_with_stats(
    conn: &Connection,
) -> Result<CourseLinkRepairStats> {
    let entries = course_entries_for_link_repair(conn, "", [])?;
    let scanned_entries = entries.len();
    let repaired_entries = repair_course_entry_rows(conn, entries)?;
    Ok(CourseLinkRepairStats { scanned_entries, repaired_entries })
}

pub(super) fn repair_course_entry_chart_links_for_course(
    conn: &Connection,
    course_id: i64,
) -> Result<usize> {
    let entries = course_entries_for_link_repair(
        conn,
        "WHERE course_entries.course_id = ?1",
        params![course_id],
    )?;
    repair_course_entry_rows(conn, entries)
}

fn stored_course_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<StoredCourse> {
    let id = row.get(0)?;
    let source = row.get(1)?;
    let source_constraints_json: String = row.get(10)?;
    let trophies_json: String = row.get(11)?;
    let mut constraints = CourseConstraints {
        class: enum_from_name(row.get::<_, String>(5)?)?,
        speed: enum_from_name(row.get::<_, String>(6)?)?,
        judge: enum_from_name(row.get::<_, String>(7)?)?,
        gauge: enum_from_name(row.get::<_, String>(8)?)?,
        ln: enum_from_name(row.get::<_, String>(9)?)?,
        source_constraints: serde_json::from_str(&source_constraints_json).unwrap_or_default(),
    };
    constraints.source_constraints =
        constraints.canonical_names().into_iter().map(str::to_string).collect();
    let trophies: Vec<CourseTrophy> = serde_json::from_str(&trophies_json).unwrap_or_default();
    let kind = CourseDefinition::derive_kind_from_constraints(&constraints);
    Ok(StoredCourse {
        id,
        source,
        definition: CourseDefinition {
            key: row.get(2)?,
            title: row.get(3)?,
            kind,
            entries: Vec::new(),
            constraints,
            trophies,
            release: row.get(12)?,
        },
    })
}

fn resolve_entry_chart_id(conn: &Connection, entry: &CourseEntry) -> Result<Option<i64>> {
    // Prefer the same active/readable copy as playback, but retain metadata links
    // for partial replays whose unplayed stages no longer have usable files.
    // Legacy databases also preserve matching metadata if a file is missing.
    if super::library_db::configured_song_roots(conn)?.is_some() {
        // A rescan can reuse a chart ID for different contents. Use the
        // course's hash first, and derive one from the ID only for local links.
        if let Some(sha) = &entry.sha256 {
            return resolve_configured_entry_chart_id(conn, "sha256", sha, entry.chart_id);
        }
        if let Some(md5) = &entry.md5 {
            return resolve_configured_entry_chart_id(conn, "md5", md5, entry.chart_id);
        }
        if let Some(id) = entry.chart_id
            && let Some(sha) = conn
                .query_row("SELECT sha256 FROM charts WHERE id = ?1", [id], |row| {
                    row.get::<_, String>(0)
                })
                .optional()?
        {
            return resolve_configured_entry_chart_id(conn, "sha256", &sha, Some(id));
        }
        return Ok(None);
    }
    let (column, hash) = if let Some(hash) = &entry.sha256 {
        ("sha256", hash)
    } else if let Some(hash) = &entry.md5 {
        ("md5", hash)
    } else {
        return Ok(entry.chart_id);
    };
    let preferred = conn
        .query_row(
            &format!("SELECT id FROM charts WHERE id = ?1 AND {column} = ?2"),
            params![entry.chart_id, hash],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(id) = preferred
        && chart_id_has_existing_file(conn, id)?
    {
        return Ok(Some(id));
    }
    let candidates = chart_candidates_by_hash(conn, column, hash)?;
    // Legacy metadata-only libraries historically fall back to MD5 when
    // the supplied SHA-256 has no registered copy.
    if candidates.latest.is_none()
        && entry.sha256.is_some()
        && let Some(md5) = &entry.md5
    {
        let fallback = chart_candidates_by_hash(conn, "md5", md5)?;
        return Ok(fallback.existing.or(fallback.latest));
    }
    Ok(candidates.existing.or(preferred).or(candidates.latest))
}

fn resolve_configured_entry_chart_id(
    conn: &Connection,
    column: &str,
    hash: &str,
    preferred: Option<i64>,
) -> Result<Option<i64>> {
    if let Some(id) = super::library_db::available_chart_id_for_hash(conn, column, hash, preferred)?
    {
        return Ok(Some(id));
    }
    // A link describes chart identity, not permission to play its file. Launch
    // separately verifies every played stage. This also restores links cleared
    // by older repairs, without substituting metadata from a different hash.
    debug_assert!(matches!(column, "sha256" | "md5"));
    Ok(conn
        .query_row(
            &format!(
                "SELECT id FROM charts WHERE {column} = ?1
                 ORDER BY (id = ?2) DESC, import_version DESC, id DESC LIMIT 1"
            ),
            params![hash, preferred],
            |row| row.get(0),
        )
        .optional()?)
}

#[derive(Debug)]
struct CourseEntryLinkRow {
    course_id: i64,
    position: i64,
    entry: CourseEntry,
}

fn course_entries_for_link_repair<P>(
    conn: &Connection,
    filter: &str,
    params: P,
) -> Result<Vec<CourseEntryLinkRow>>
where
    P: rusqlite::Params,
{
    let sql = format!(
        "SELECT course_id, position, md5, sha256, title_hint, chart_id
         FROM course_entries
         {filter}"
    );
    let mut stmt = conn.prepare_cached(&sql)?;
    let rows = stmt.query_map(params, |row| {
        let md5: String = row.get(2)?;
        let sha256: String = row.get(3)?;
        Ok(CourseEntryLinkRow {
            course_id: row.get(0)?,
            position: row.get(1)?,
            entry: CourseEntry {
                md5: non_empty(md5),
                sha256: non_empty(sha256),
                title_hint: row.get(4)?,
                chart_id: row.get(5)?,
            },
        })
    })?;
    rows.collect::<rusqlite::Result<Vec<_>>>().map_err(Into::into)
}

fn repair_course_entry_rows(conn: &Connection, entries: Vec<CourseEntryLinkRow>) -> Result<usize> {
    if entries.is_empty() {
        return Ok(0);
    }
    let mut repaired = 0;
    let mut update = conn.prepare_cached(
        "UPDATE course_entries
         SET chart_id = ?1
         WHERE course_id = ?2 AND position = ?3 AND chart_id IS ?4 AND md5 = ?5 AND sha256 = ?6",
    )?;
    for row in entries {
        let chart_id = resolve_entry_chart_id(conn, &row.entry)?;
        if chart_id == row.entry.chart_id {
            continue;
        }
        repaired += update.execute(params![
            chart_id,
            row.course_id,
            row.position,
            row.entry.chart_id,
            row.entry.md5.as_deref().unwrap_or_default(),
            row.entry.sha256.as_deref().unwrap_or_default()
        ])?;
    }
    Ok(repaired)
}

#[derive(Debug, Default)]
struct ChartHashCandidates {
    existing: Option<i64>,
    latest: Option<i64>,
}

fn chart_candidates_by_hash(
    conn: &Connection,
    column: &'static str,
    hash: &str,
) -> Result<ChartHashCandidates> {
    debug_assert!(matches!(column, "sha256" | "md5"));
    if hash.is_empty() {
        return Ok(ChartHashCandidates::default());
    }
    let sql = format!(
        "SELECT charts.id, chart_files.path
         FROM charts
         LEFT JOIN chart_file_links ON chart_file_links.chart_id = charts.id
         LEFT JOIN chart_files ON chart_files.id = chart_file_links.chart_file_id
         WHERE charts.{column} = ?1
         ORDER BY charts.id DESC, chart_files.path COLLATE NOCASE"
    );
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query(params![hash])?;
    let mut candidates = ChartHashCandidates::default();
    while let Some(row) = rows.next()? {
        let chart_id: i64 = row.get(0)?;
        let path: Option<String> = row.get(1)?;
        candidates.latest.get_or_insert(chart_id);
        if candidates.existing.is_none()
            && path.as_deref().is_some_and(|path| {
                crate::chart_source::ChartLocator::parse(std::path::Path::new(path))
                    .is_ok_and(|locator| locator.readable())
            })
        {
            candidates.existing = Some(chart_id);
        }
    }
    Ok(candidates)
}

fn chart_id_has_existing_file(conn: &Connection, chart_id: i64) -> Result<bool> {
    let mut stmt = conn.prepare(
        "SELECT chart_files.path
         FROM chart_file_links
         JOIN chart_files ON chart_files.id = chart_file_links.chart_file_id
         WHERE chart_file_links.chart_id = ?1",
    )?;
    let paths = stmt
        .query_map(params![chart_id], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(paths.iter().any(|path| {
        crate::chart_source::ChartLocator::parse(std::path::Path::new(path))
            .is_ok_and(|locator| locator.readable())
    }))
}

fn non_empty(value: String) -> Option<String> {
    (!value.is_empty()).then_some(value)
}

fn enum_name<T: serde::Serialize>(value: T) -> Result<String> {
    Ok(serde_json::to_value(value)?.as_str().unwrap_or_default().to_string())
}

fn enum_from_name<T: for<'de> serde::Deserialize<'de>>(value: String) -> rusqlite::Result<T> {
    serde_json::from_value(serde_json::Value::String(value)).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(err))
    })
}

#[cfg(test)]
mod tests {
    use bmz_core::course::{
        CourseClassConstraint, CourseGaugeConstraint, CourseJudgeConstraint, CourseKind,
        CourseLnConstraint, CourseSpeedConstraint,
    };
    use rusqlite::Connection;

    use super::*;
    use crate::storage::common::configure_connection;
    use crate::storage::migration::{LIBRARY_MIGRATIONS, run_migrations};

    fn open_db() -> Connection {
        let mut conn = Connection::open_in_memory().unwrap();
        configure_connection(&conn).unwrap();
        run_migrations(&mut conn, LIBRARY_MIGRATIONS).unwrap();
        conn
    }

    fn course() -> CourseDefinition {
        CourseDefinition {
            key: "course.json#0".to_string(),
            title: "七段".to_string(),
            kind: CourseKind::Dan,
            constraints: CourseConstraints {
                class: CourseClassConstraint::GradeMirrorAllowed,
                speed: CourseSpeedConstraint::NoSpeed,
                judge: CourseJudgeConstraint::Normal,
                gauge: CourseGaugeConstraint::Keys7,
                ln: CourseLnConstraint::Default,
                source_constraints: vec![
                    "grade_mirror".to_string(),
                    "no_speed".to_string(),
                    "gauge_7k".to_string(),
                ],
            },
            entries: vec![CourseEntry {
                title_hint: "Song A".to_string(),
                md5: Some("00112233445566778899aabbccddeeff".to_string()),
                sha256: Some(
                    "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string(),
                ),
                chart_id: None,
            }],
            trophies: vec![CourseTrophy {
                name: "gold".to_string(),
                max_miss_rate: 2.5,
                min_score_rate: 88.0,
            }],
            release: true,
        }
    }

    #[test]
    fn repairing_a_stale_link_does_not_clear_a_concurrent_course_import() {
        use crate::storage::import::import_chart_file;
        use crate::storage::library_db::LibraryDatabase;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("library.db");
        let mut db = LibraryDatabase::open(&path).unwrap();
        run_migrations(db.conn_mut(), LIBRARY_MIGRATIONS).unwrap();
        db.conn().pragma_update(None, "journal_mode", "WAL").unwrap();
        let mut writer = LibraryDatabase::open(&path).unwrap();
        let song = dir.path().join("new.bms");
        std::fs::write(&song, "#TITLE New\n#BPM 120\n#00011:01\n").unwrap();
        let chart = import_chart_file(&mut db, &song, None, None, 1).unwrap().chart_id;
        let mut definition = course();
        definition.entries[0].sha256 = None;
        let id = db.upsert_course("test", &definition, 0, 1).unwrap();
        // An older scan left the missing song linked to the replacement.
        db.conn()
            .execute("UPDATE course_entries SET chart_id = ?1 WHERE course_id = ?2", [chart, id])
            .unwrap();
        let pending = course_entries_for_link_repair(db.conn(), "", []).unwrap();
        assert_eq!(resolve_entry_chart_id(db.conn(), &pending[0].entry).unwrap(), None);

        // The user intentionally selects the new song while maintenance runs.
        let hash = db.chart_sha256_by_chart_id(chart).unwrap().unwrap();
        definition.entries[0].sha256 = Some(crate::storage::common::hash_to_hex(&hash));
        definition.entries[0].md5 = None;
        definition.entries[0].chart_id = Some(chart);
        assert_eq!(writer.upsert_course("test", &definition, 0, 2).unwrap(), id);
        assert_eq!(repair_course_entry_rows(db.conn(), pending).unwrap(), 0);
        assert_eq!(writer.list_course_entries(id).unwrap()[0].entry, definition.entries[0]);
    }
    #[test]
    fn a_concurrent_reimport_cannot_combine_a_public_header_and_private_entries() {
        use crate::storage::library_db::LibraryDatabase;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("library.db");
        let mut db = LibraryDatabase::open(&path).unwrap();
        run_migrations(db.conn_mut(), LIBRARY_MIGRATIONS).unwrap();
        db.conn().pragma_update(None, "journal_mode", "WAL").unwrap();
        let mut writer = LibraryDatabase::open(&path).unwrap();
        let public = course();
        let id = writer.upsert_course("test", &public, 0, 1).unwrap();
        let mut private = course();
        private.release = false;
        private.entries[0].sha256 = Some("bb".repeat(32));
        private.entries[0].md5 = None;
        let tx = db.conn().unchecked_transaction().unwrap();
        assert_eq!(db.course_by_id(id).unwrap().unwrap().definition, public);
        assert_eq!(writer.upsert_course("test", &private, 0, 2).unwrap(), id);
        assert_eq!(db.course_by_id(id).unwrap().unwrap().definition, public);
        tx.commit().unwrap();
        assert_eq!(db.course_by_id(id).unwrap().unwrap().definition, private);
        assert!(db.course_by_id(i64::MAX).unwrap().is_none());
        assert!(db.conn().is_autocommit());
    }

    #[test]
    fn saving_an_imported_course_twice_preserves_both_local_copies_and_the_original() {
        let mut conn = open_db();
        let original = course();
        let original_id = upsert_course(&mut conn, "table:test", &original, 0, 1).unwrap();
        let (first_id, first_key) =
            save_local_course(&mut conn, None, original.clone(), 2).unwrap();
        let mut edited = original.clone();
        edited.key = first_key.clone();
        edited.title = "Edited".into();
        edited.entries[0].title_hint = "Changed chart".into();
        let saved = save_local_course(&mut conn, Some(first_id), edited.clone(), 3).unwrap();
        assert_eq!(saved, (first_id, first_key.clone()));

        let (second_id, second_key) =
            save_local_course(&mut conn, None, original.clone(), 4).unwrap();
        assert_ne!(first_key, second_key);
        assert_ne!(first_id, second_id);
        assert_eq!(
            course_by_id(&conn, first_id).unwrap().unwrap().definition.entries,
            edited.entries
        );
        for id in [original_id, second_id] {
            let stored = course_by_id(&conn, id).unwrap().unwrap();
            assert_eq!(stored.definition.title, original.title);
            assert_eq!(stored.definition.entries, original.entries);
        }
        assert!(save_local_course(&mut conn, Some(original_id), original, 5).is_err());
    }

    #[test]
    fn upsert_and_list_course() {
        let mut conn = open_db();
        let course = course();

        let id =
            upsert_course(&mut conn, "course/default.json", &course, 0, 1_700_000_000).unwrap();
        assert!(id > 0);

        let courses = list_courses(&conn).unwrap();
        assert_eq!(courses.len(), 1);
        assert_eq!(courses[0].source, "course/default.json");
        assert_eq!(courses[0].definition.title, "七段");
        assert_eq!(
            courses[0].definition.constraints.class,
            CourseClassConstraint::GradeMirrorAllowed
        );
        assert_eq!(courses[0].definition.constraints.source_constraints[1], "no_speed");
        assert_eq!(courses[0].definition.entries[0].title_hint, "Song A");
        assert_eq!(courses[0].definition.trophies[0].name, "gold");
    }

    #[test]
    fn class_constraint_is_the_source_of_truth_for_course_kind() {
        let mut conn = open_db();
        let course = course();
        upsert_course(&mut conn, "course/default.json", &course, 0, 1_700_000_000).unwrap();
        conn.execute("UPDATE courses SET kind = 'course'", []).unwrap();

        let courses = list_courses(&conn).unwrap();

        assert_eq!(courses[0].definition.kind, CourseKind::Dan);
    }

    #[test]
    fn upsert_replaces_entries() {
        let mut conn = open_db();
        let mut course = course();
        upsert_course(&mut conn, "course/default.json", &course, 0, 1).unwrap();

        course.entries.push(CourseEntry {
            title_hint: "Song B".to_string(),
            md5: None,
            sha256: Some(
                "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".to_string(),
            ),
            chart_id: None,
        });
        upsert_course(&mut conn, "course/default.json", &course, 0, 2).unwrap();

        let courses = list_courses(&conn).unwrap();
        assert_eq!(courses[0].definition.entries.len(), 2);
        assert_eq!(courses[0].definition.entries[1].title_hint, "Song B");
    }

    #[test]
    fn library_migrations_drop_legacy_course_score_tables() {
        let conn = open_db();
        for table in [
            "course_scores",
            "course_score_charts",
            "course_replays",
            "course_replay_slots",
            "course_trophy_achievements",
        ] {
            let count: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
                    params![table],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(count, 0, "{table} should not remain in library.db");
        }
    }

    #[test]
    fn list_courses_by_source_orders_by_source_position() {
        let mut conn = open_db();

        // Insert in title-alphabetical order that does NOT match position order.
        let mut zebra = course();
        zebra.key = "z.json#0".to_string();
        zebra.title = "Alpha (pos 5)".to_string();
        upsert_course(&mut conn, "table:url", &zebra, 5, 1).unwrap();

        let mut bravo = course();
        bravo.key = "z.json#1".to_string();
        bravo.title = "Zulu (pos 0)".to_string();
        upsert_course(&mut conn, "table:url", &bravo, 0, 1).unwrap();

        let mut charlie = course();
        charlie.key = "z.json#2".to_string();
        charlie.title = "Mike (pos 2)".to_string();
        upsert_course(&mut conn, "table:url", &charlie, 2, 1).unwrap();

        let courses = list_courses_by_source(&conn, "table:url").unwrap();
        assert_eq!(courses.len(), 3);
        // Order should follow source_position (0, 2, 5), not alphabetical title.
        assert_eq!(courses[0].definition.title, "Zulu (pos 0)");
        assert_eq!(courses[1].definition.title, "Mike (pos 2)");
        assert_eq!(courses[2].definition.title, "Alpha (pos 5)");
    }
}
