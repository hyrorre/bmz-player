use std::path::Path;

use anyhow::{Context, Result};
use rusqlite::{Connection, TransactionBehavior, params};

use super::common::configure_connection;

pub struct Migration {
    pub version: i32,
    pub statements: &'static [&'static str],
}

pub fn migrate_library_db(path: &Path) -> Result<()> {
    prepare_library_db(path, LIBRARY_MIGRATIONS)
}

pub(crate) fn migrate_library_db_for_select(path: &Path) -> Result<()> {
    // The first-frame maintenance worker applies the full list. Only a trailing
    // index-only migration can wait: later schema changes must run before Select.
    let migrations = match LIBRARY_MIGRATIONS.split_last() {
        Some((last, required))
            if matches!(
                last.version,
                library::DOCUMENT_INDEX_VERSION | library::VIRTUAL_FOLDER_INDEX_VERSION
            ) =>
        {
            required
        }
        _ => LIBRARY_MIGRATIONS,
    };
    prepare_library_db(path, migrations)
}

fn prepare_library_db(path: &Path, migrations: &[Migration]) -> Result<()> {
    let mut conn = Connection::open(path)?;
    configure_connection(&conn)?;
    run_migrations(&mut conn, migrations)?;
    backfill_unknown_chart_document_flags(&mut conn)?;
    // Process start: let play/preview checks reuse hashes of unchanged archives.
    super::library_db::prime_archive_generations(&conn)
}

const COURSE_LINK_REPAIR_TASK: &str = "course-link-repair-v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CourseLinkRepairRun {
    pub already_completed: bool,
    pub scanned_entries: usize,
    pub repaired_entries: usize,
}

/// 0.3.0以前のstaleなcourse linkを一度だけ修復する。
/// 通常起動のcritical pathへ入れず、最初の描画後のworkerから呼ぶ。
pub fn repair_course_entry_chart_links_once(path: &Path) -> Result<CourseLinkRepairRun> {
    let mut conn = Connection::open(path)?;
    configure_connection(&conn)?;
    run_migrations(&mut conn, LIBRARY_MIGRATIONS)?;
    let already_completed = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM library_maintenance WHERE task = ?1)",
        [COURSE_LINK_REPAIR_TASK],
        |row| row.get::<_, bool>(0),
    )?;
    if already_completed {
        return Ok(CourseLinkRepairRun {
            already_completed: true,
            scanned_entries: 0,
            repaired_entries: 0,
        });
    }

    let stats = super::course_db::repair_course_entry_chart_links_with_stats(&conn)?;
    conn.execute(
        "INSERT OR REPLACE INTO library_maintenance (task, completed_at)
         VALUES (?1, CAST(strftime('%s', 'now') AS INTEGER))",
        [COURSE_LINK_REPAIR_TASK],
    )?;
    Ok(CourseLinkRepairRun {
        already_completed: false,
        scanned_entries: stats.scanned_entries,
        repaired_entries: stats.repaired_entries,
    })
}

fn backfill_unknown_chart_document_flags(conn: &mut Connection) -> Result<()> {
    let mut stmt = conn.prepare(
        "SELECT DISTINCT folder_path
         FROM charts
         WHERE has_document IS NULL",
    )?;
    let folders =
        stmt.query_map([], |row| row.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    drop(stmt);

    if folders.is_empty() {
        return Ok(());
    }

    let tx = conn.transaction()?;
    {
        let mut update =
            tx.prepare_cached("UPDATE charts SET has_document = ?1 WHERE folder_path = ?2")?;
        for folder in folders {
            let has_document = super::scan::folder_has_document(Path::new(&folder));
            update.execute(params![has_document, folder])?;
        }
    }
    tx.commit()?;
    Ok(())
}

pub fn migrate_score_db(path: &Path) -> Result<()> {
    let mut conn = Connection::open(path)?;
    configure_connection(&conn)?;
    run_score_migrations(&mut conn)?;
    let network_db = path.with_file_name("network.db");
    reserve_history_ids_referenced_by_network_db(&conn, &network_db).with_context(|| {
        format!(
            "failed to reserve score history ids referenced by {}; \
             no new score is saved until it can be read",
            network_db.display()
        )
    })
}

/// network.db keeps IR state (deletion markers, jobs, the success ledger, submissions) by
/// `score_history.id`. Rows deleted before score.db v47, or by older releases, are not in
/// `score_history_id_floor`, so raise the floor to every id network.db still refers to
/// before any new history is stored. Course jobs use course score ids and are left out.
/// The floor only rises. A missing network.db refers to nothing; one that exists but
/// cannot be read fails the migration, so every caller stops before storing a history.
fn reserve_history_ids_referenced_by_network_db(
    score: &Connection,
    network_db: &Path,
) -> Result<()> {
    if !table_exists(score, "score_history_id_floor")? || !network_db.try_exists()? {
        return Ok(());
    }
    let Some(max_id) = max_history_id_referenced_by_network_db(network_db)? else {
        return Ok(());
    };
    score.execute(
        "UPDATE score_history_id_floor SET max_deleted_id = MAX(max_deleted_id, ?1) WHERE id = 1",
        [max_id],
    )?;
    Ok(())
}

fn max_history_id_referenced_by_network_db(network_db: &Path) -> Result<Option<i64>> {
    let conn = Connection::open_with_flags(
        network_db,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    let mut max_id: Option<i64> = None;
    for table in [
        "ir_deleted_local_scores",
        "ir_score_jobs",
        "ir_score_success_ledger",
        "ir_score_submissions",
    ] {
        if !table_exists(&conn, table)? || !column_exists(&conn, table, "local_score_id")? {
            continue;
        }
        let filter =
            if column_exists(&conn, table, "kind")? { " WHERE kind != 'course'" } else { "" };
        let id: Option<i64> = conn.query_row(
            &format!("SELECT MAX(local_score_id) FROM {table}{filter}"),
            [],
            |row| row.get(0),
        )?;
        max_id = max_id.max(id);
    }
    Ok(max_id)
}

pub fn migrate_network_db(path: &Path) -> Result<()> {
    let mut conn = Connection::open(path)?;
    configure_connection(&conn)?;
    run_migrations(&mut conn, NETWORK_MIGRATIONS)
}

pub fn migrate_collection_db(path: &Path) -> Result<()> {
    let mut conn = Connection::open(path)?;
    configure_connection(&conn)?;
    run_migrations(&mut conn, COLLECTION_MIGRATIONS)
}

pub fn run_migrations(conn: &mut Connection, migrations: &[Migration]) -> Result<()> {
    repair_kaleid_migration_collisions(conn, migrations)?;
    let current_version: i32 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;

    for migration in migrations {
        if migration.version > current_version {
            let tx = conn.transaction()?;
            for stmt in migration.statements {
                tx.execute_batch(stmt)?;
            }
            tx.pragma_update(None, "user_version", migration.version)?;
            tx.commit()?;
        }
    }

    Ok(())
}

/// PR #82 used library 37 / score 35 before main independently assigned them.
/// Recognize only those exact branch schemas, add main's missing fields and
/// advance past the already installed Kaleid migration in one transaction.
fn repair_kaleid_migration_collisions(
    conn: &mut Connection,
    migrations: &[Migration],
) -> Result<()> {
    let version: i32 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    let includes = |expected: &Migration| {
        migrations
            .iter()
            .any(|m| m.version == expected.version && m.statements == expected.statements)
    };
    let library = includes(LIBRARY_MIGRATIONS.iter().find(|m| m.version == 38).unwrap())
        && version == 37
        && column_exists(conn, "charts", "kaleid_json")?
        && column_exists(conn, "charts", "has_defined_hln")?
        && column_exists(conn, "charts", "defined_hln_pairs")?;
    let score = includes(SCORE_MIGRATIONS.iter().find(|m| m.version == 36).unwrap())
        && version == 35
        && table_exists(conn, "score_kaleid_plays")?;
    let (main_migration, next_version) = if library {
        (LIBRARY_MIGRATIONS.iter().find(|m| m.version == 37).unwrap(), 38)
    } else if score {
        (SCORE_MIGRATIONS.iter().find(|m| m.version == 35).unwrap(), 36)
    } else {
        return Ok(());
    };
    let missing = if library {
        !column_exists(conn, "chart_files", "failed_import_version")?
    } else {
        !column_exists(conn, "score_history", "normal_best_eligible")?
    };
    let tx = conn.transaction()?;
    if missing {
        for statement in main_migration.statements {
            tx.execute_batch(statement)?;
        }
    }
    tx.pragma_update(None, "user_version", next_version)?;
    tx.commit()?;
    Ok(())
}

const BATTLE_AS_SCORE_MIGRATION_VERSION: i32 = 41;

// v40 was used by development builds, and v41 is the Rust migration below.
const _: () = {
    let mut index = 0;
    while index < SCORE_MIGRATIONS.len() {
        let version = SCORE_MIGRATIONS[index].version;
        assert!(version != 40 && version != BATTLE_AS_SCORE_MIGRATION_VERSION);
        index += 1;
    }
};

pub(crate) const SCORE_DB_VERSION: i32 = match SCORE_MIGRATIONS.last() {
    Some(migration) if migration.version > BATTLE_AS_SCORE_MIGRATION_VERSION => migration.version,
    _ => BATTLE_AS_SCORE_MIGRATION_VERSION,
};

pub(crate) fn run_score_migrations(conn: &mut Connection) -> Result<()> {
    repair_ir_score_migration_20_collision(conn)?;
    repair_player_stats_migration_37_collision(conn)?;
    let split = SCORE_MIGRATIONS.partition_point(|m| m.version < BATTLE_AS_SCORE_MIGRATION_VERSION);
    let (before, after) = SCORE_MIGRATIONS.split_at(split);
    run_migrations(conn, before)?;
    let version: i32 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version < BATTLE_AS_SCORE_MIGRATION_VERSION {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version: i32 = tx.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version < BATTLE_AS_SCORE_MIGRATION_VERSION {
            super::score_db::migrate_battle_as_bests(&tx, version == 40)?;
            tx.pragma_update(None, "user_version", BATTLE_AS_SCORE_MIGRATION_VERSION)?;
        }
        tx.commit()?;
    }
    run_migrations(conn, after)
}

/// The local v37 created `imported_player_stats` while main's v37 repaired BP/CB.
/// Catch up through v38 in one transaction before applying the remaining migrations.
fn repair_player_stats_migration_37_collision(conn: &mut Connection) -> Result<()> {
    let is_player_stats_v37 = |conn: &Connection| -> Result<bool> {
        let version: i32 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
        Ok(version == 37 && table_exists(conn, "imported_player_stats")?)
    };
    if !is_player_stats_v37(conn)? {
        return Ok(());
    }

    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if is_player_stats_v37(&tx)? {
        for migration in SCORE_MIGRATIONS.iter().filter(|m| matches!(m.version, 37 | 38)) {
            for statement in migration.statements {
                tx.execute_batch(statement)?;
            }
        }
        tx.pragma_update(None, "user_version", 38)?;
    }
    tx.commit()?;
    Ok(())
}

/// `codex/ir-score-import` originally used score DB migration version 20 for
/// `score_history_sources`, while main independently used the same version for
/// score provenance columns. Repair databases created by that branch before
/// applying main's later migrations, without changing `user_version`.
fn repair_ir_score_migration_20_collision(conn: &mut Connection) -> Result<()> {
    let current_version: i32 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if current_version != 20 || !table_exists(conn, "score_history_sources")? {
        return Ok(());
    }

    let needs_source_kind = !column_exists(conn, "score_history", "source_kind")?;
    let needs_arrange_2p = !column_exists(conn, "score_history", "arrange_2p")?;
    if !needs_source_kind && !needs_arrange_2p {
        return Ok(());
    }

    let tx = conn.transaction()?;
    if needs_source_kind {
        tx.execute_batch(
            "ALTER TABLE score_history
                ADD COLUMN source_kind TEXT NOT NULL DEFAULT 'Local';
             CREATE INDEX idx_score_history_source_kind_chart_sha256
                ON score_history(source_kind, chart_sha256);",
        )?;
    }
    if needs_arrange_2p {
        tx.execute_batch(
            "ALTER TABLE score_history
                ADD COLUMN arrange_2p TEXT NOT NULL DEFAULT 'Normal';",
        )?;
    }
    tx.commit()?;
    Ok(())
}

pub(super) fn table_exists(conn: &Connection, table: &str) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
        [table],
        |row| row.get(0),
    )?)
}

fn column_exists(conn: &Connection, table: &str, column: &str) -> Result<bool> {
    let sql = format!("SELECT EXISTS(SELECT 1 FROM pragma_table_info('{table}') WHERE name = ?1)");
    Ok(conn.query_row(&sql, [column], |row| row.get(0))?)
}

mod collection;
mod library;
mod network;
mod score;

pub use collection::COLLECTION_MIGRATIONS;
pub use library::LIBRARY_MIGRATIONS;
pub(super) use library::{NORMALIZED_TABLE_HASH_VERSION, TABLE_HASH_WHITESPACE};
pub use network::NETWORK_MIGRATIONS;
pub use score::SCORE_MIGRATIONS;

#[cfg(test)]
mod tests {
    use rusqlite::params;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    mod history_id_floor {
        use super::*;
        use crate::storage::score_db::{ScoreDatabase, fixture_score_record};
        use bmz_core::clear::ClearType;

        /// A score.db at v46 (before `score_history_id_floor`) and its network.db.
        fn v46_profile() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
            let dir = tempfile::tempdir().unwrap();
            let score = dir.path().join("score.db");
            let network = dir.path().join("network.db");
            let mut conn = Connection::open(&score).unwrap();
            configure_connection(&conn).unwrap();
            let v47 = SCORE_MIGRATIONS.iter().position(|m| m.version == 47).unwrap();
            run_migrations(&mut conn, &SCORE_MIGRATIONS[..v47]).unwrap();
            drop(conn);
            migrate_network_db(&network).unwrap();
            (dir, score, network)
        }

        fn insert_play(score: &Path) -> i64 {
            ScoreDatabase::open(score)
                .unwrap()
                .insert_score(&fixture_score_record(120, ClearType::Normal))
                .unwrap()
        }

        fn network(path: &Path, sql: &str, id: i64) {
            Connection::open(path).unwrap().execute(sql, [id]).unwrap();
        }

        const JOB: &str = "INSERT INTO ir_score_jobs (
                provider, account_id, kind, local_score_id, chart_sha256, ln_policy,
                payload_json, status, attempt_count, next_attempt_at, created_at, updated_at,
                submission_key
             ) VALUES ('bmz', 'acc', 'KIND', ?1, '', 'ForceLn', '{}', 'pending', 0, 0, 1, 1,
                'job-' || ?1)";

        #[test]
        fn a_tail_deleted_before_v47_with_only_a_network_marker_left_is_not_reused() {
            let (_dir, score, net) = v46_profile();
            let older = insert_play(&score);
            let tail = insert_play(&score);
            // v46 deleted the tail and acknowledged its outbox: only the marker remains.
            Connection::open(&score)
                .unwrap()
                .execute("DELETE FROM score_history WHERE id = ?1", [tail])
                .unwrap();
            network(
                &net,
                "INSERT INTO ir_deleted_local_scores (local_score_id, state, deleted_at)
                 VALUES (?1, 'confirmed', 1)",
                tail,
            );

            migrate_score_db(&score).unwrap();
            let next = insert_play(&score);
            assert!(next > tail, "reused {next} (kept {older}, deleted {tail})");
        }

        #[test]
        fn an_unreadable_network_db_fails_the_migration_until_it_can_be_read() {
            let (dir, score, net) = v46_profile();
            insert_play(&score);
            let tail = insert_play(&score);
            Connection::open(&score)
                .unwrap()
                .execute("DELETE FROM score_history WHERE id = ?1", [tail])
                .unwrap();
            network(
                &net,
                "INSERT INTO ir_deleted_local_scores (local_score_id, state, deleted_at)
                 VALUES (?1, 'confirmed', 1)",
                tail,
            );
            let saved = dir.path().join("network.db.saved");
            std::fs::rename(&net, &saved).unwrap();
            std::fs::write(&net, b"not a database, like a broken or unreadable file").unwrap();

            // v47 is applied, but its floor could not be checked against network.db.
            let error = migrate_score_db(&score).unwrap_err();
            assert!(format!("{error:#}").contains("network.db"), "{error:#}");

            std::fs::remove_file(&net).unwrap();
            std::fs::rename(&saved, &net).unwrap();
            migrate_score_db(&score).unwrap();
            let next = insert_play(&score);
            assert!(next > tail, "reused {next} (deleted {tail})");
        }

        #[test]
        fn a_profile_without_network_db_migrates() {
            let (_dir, score, net) = v46_profile();
            std::fs::remove_file(&net).unwrap();
            let first = insert_play(&score);
            migrate_score_db(&score).unwrap();
            assert_eq!(insert_play(&score), first + 1);
        }

        #[test]
        fn ids_left_in_old_ir_jobs_ledgers_and_submissions_are_reserved_but_course_ids_are_not() {
            let (_dir, score, net) = v46_profile();
            let kept = insert_play(&score);
            // Histories deleted by older releases, still referenced by IR records.
            network(&net, &JOB.replace("KIND", "replay"), kept + 3);
            network(
                &net,
                "INSERT INTO ir_score_success_ledger (
                    provider, account_id, kind, submission_key, local_score_id, submitted_at
                 ) VALUES ('bmz', 'acc', 'score', 'ledger', ?1, 1)",
                kept + 7,
            );
            network(
                &net,
                "INSERT INTO ir_score_submissions (
                    job_id, provider, account_id, kind, local_score_id, status, submitted_at
                 ) VALUES (
                    (SELECT MIN(id) FROM ir_score_jobs), 'bmz', 'acc', 'score', ?1, 'succeeded', 1
                 )",
                kept + 5,
            );
            // Course jobs count course score ids, a separate sequence.
            network(&net, &JOB.replace("KIND", "course"), kept + 1_000);

            migrate_score_db(&score).unwrap();
            assert_eq!(insert_play(&score), kept + 8);

            // Restarting after network.db forgot those ids never lowers the floor.
            for table in ["ir_score_jobs", "ir_score_success_ledger", "ir_score_submissions"] {
                Connection::open(&net)
                    .unwrap()
                    .execute(&format!("DELETE FROM {table}"), [])
                    .unwrap();
            }
            migrate_score_db(&score).unwrap();
            Connection::open(&score).unwrap().execute("DELETE FROM score_history", []).unwrap();
            assert_eq!(insert_play(&score), kept + 9);
        }
    }

    #[test]
    fn library_migration_versions_are_strictly_increasing() {
        let versions: Vec<_> =
            LIBRARY_MIGRATIONS.iter().map(|migration| migration.version).collect();
        assert!(versions.windows(2).all(|pair| pair[0] < pair[1]), "{versions:?}");
    }

    // The current scanner writes rank columns. Remove those columns after
    // seeding rows so migration tests reopen a genuine pre-v50 schema.
    fn restore_pre_rank_library(conn: &Connection, version: i32) {
        conn.execute_batch(
            "ALTER TABLE charts DROP COLUMN judge_rank_kind;
             ALTER TABLE charts DROP COLUMN lr2_rank;
             ALTER TABLE charts DROP COLUMN lr2_dsc;",
        )
        .unwrap();
        conn.pragma_update(None, "user_version", version).unwrap();
    }

    #[test]
    fn lnmode_migration_reimports_only_charts_with_stale_lnmode_diagnostics() {
        use crate::config::app_config::{PathEntry, ScanConfig};
        use crate::storage::library_db::{CHART_IMPORT_VERSION, LibraryDatabase};
        use bmz_chart::kaleid::KaleidProvenance;

        let folder = tempfile::tempdir().unwrap();
        let songs = folder.path().join("songs");
        std::fs::create_dir(&songs).unwrap();
        for (title, value) in [("padded", "01"), ("plain", "1"), ("invalid", "5")] {
            std::fs::write(
                songs.join(format!("{title}.bms")),
                format!(
                    "#TITLE {title}\n#BPM 120\n#WAV01 a.wav\n#WAV02 b.wav\n#LNOBJ 02\n\
                     #LNMODE {value}\n#00111:0102\n"
                ),
            )
            .unwrap();
        }
        let path = folder.path().join("library.db");
        migrate_library_db(&path).unwrap();
        let roots = [PathEntry {
            path: songs.to_string_lossy().into_owned(),
            enabled: true,
            recursive: true,
            disable_ir: false,
        }];
        let config = ScanConfig {
            follow_symlinks: false,
            use_everything: false,
            auto_rescan_on_startup: false,
            rescan_missing_files: true,
        };
        let scan = |db: &mut LibraryDatabase| {
            crate::storage::scan::scan_song_roots(db, &roots, &config, 1_700_000_045, false)
                .unwrap()
                .summary
        };
        let chart = |db: &LibraryDatabase, title: &str| -> (i64, KaleidProvenance) {
            db.conn()
                .query_row(
                    "SELECT import_version, kaleid_json FROM charts WHERE title = ?1",
                    [title],
                    |row| {
                        Ok((row.get(0)?, serde_json::from_str(&row.get::<_, String>(1)?).unwrap()))
                    },
                )
                .unwrap()
        };

        let mut db = LibraryDatabase::open(&path).unwrap();
        assert_eq!(scan(&mut db).imported, 3);
        assert!(!chart(&db, "padded").1.partial());
        assert!(chart(&db, "invalid").1.partial());
        // Reproduce the provenance the earlier importer saved for `#LNMODE 01`.
        let stale = KaleidProvenance {
            diagnostics: vec!["invalid #LNMODE 01; ignored".into()],
            ..chart(&db, "padded").1
        };
        db.conn()
            .execute(
                "UPDATE charts SET kaleid_json = ?1 WHERE title = 'padded'",
                [serde_json::to_string(&stale).unwrap()],
            )
            .unwrap();
        // An unchanged file keeps its saved provenance on an ordinary rescan.
        assert_eq!(scan(&mut db).skipped, 3);
        assert!(chart(&db, "padded").1.partial());
        restore_pre_rank_library(db.conn(), library::LNMODE_REIMPORT_VERSION - 1);
        drop(db);

        migrate_library_db(&path).unwrap();
        let mut db = LibraryDatabase::open(&path).unwrap();
        assert_eq!(chart(&db, "padded").0, -1);
        assert_eq!(chart(&db, "invalid").0, -1);
        assert_eq!(chart(&db, "plain").0, CHART_IMPORT_VERSION);
        let summary = scan(&mut db);
        assert_eq!((summary.imported, summary.skipped), (2, 1));
        let (version, padded) = chart(&db, "padded");
        assert_eq!(version, CHART_IMPORT_VERSION);
        assert!(!padded.partial());
        assert_eq!(padded, chart(&db, "plain").1);
        // A genuinely invalid value keeps its diagnostic and IR restriction.
        assert!(chart(&db, "invalid").1.partial());
        assert_eq!(scan(&mut db).skipped, 3);
    }

    #[test]
    fn conditional_lr2_rank_migration_reimports_only_dynamic_conditional_charts() {
        use crate::config::app_config::{PathEntry, ScanConfig};
        use crate::storage::library_db::{CHART_IMPORT_VERSION, LibraryDatabase};
        use bmz_gameplay::rule::RuleMode;

        let folder = tempfile::tempdir().unwrap();
        let songs = folder.path().join("songs");
        std::fs::create_dir(&songs).unwrap();
        let head = "#BPM 120\n#WAV01 a.wav\n#RANK 1\n#DEFEXRANK 150\n#00111:01\n";
        let branches =
            "#CONDITIONAL 1\n#WHEN SCORE>=1\n#00211:01\n#DEFAULT\n#00411:01\n#ENDCONDITIONAL\n";
        for (title, body) in [
            ("dynamic", format!("{head}{branches}")),
            ("static", format!("{head}#00411:01\n")),
            ("plain", "#BPM 120\n#WAV01 a.wav\n#00111:01\n".to_string()),
        ] {
            std::fs::write(songs.join(format!("{title}.bms")), format!("#TITLE {title}\n{body}"))
                .unwrap();
        }
        let path = folder.path().join("library.db");
        migrate_library_db(&path).unwrap();
        let roots = [PathEntry {
            path: songs.to_string_lossy().into_owned(),
            enabled: true,
            recursive: true,
            disable_ir: false,
        }];
        let config = ScanConfig {
            follow_symlinks: false,
            use_everything: false,
            auto_rescan_on_startup: false,
            rescan_missing_files: true,
        };
        let scan = |db: &mut LibraryDatabase| {
            crate::storage::scan::scan_song_roots(db, &roots, &config, 1_700_000_051, false)
                .unwrap()
                .summary
        };
        let row = |db: &LibraryDatabase, title: &str| -> (i64, i64, Option<i64>) {
            db.conn()
                .query_row(
                    "SELECT id, import_version, lr2_rank FROM charts WHERE title = ?1",
                    [title],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .unwrap()
        };

        let mut db = LibraryDatabase::open(&path).unwrap();
        assert_eq!(scan(&mut db).imported, 3);
        // The current importer stores the rank of a dynamic chart too.
        assert_eq!(row(&db, "dynamic").2, Some(1));
        assert_eq!(row(&db, "static").2, Some(1));
        assert_eq!(row(&db, "plain").2, Some(2));
        // Reproduce what the earlier importer saved, and its schema version.
        db.conn().execute("UPDATE charts SET lr2_rank = NULL WHERE title = 'dynamic'", []).unwrap();
        db.conn()
            .pragma_update(None, "user_version", library::CONDITIONAL_LR2_RANK_REIMPORT_VERSION - 1)
            .unwrap();
        // An unchanged file keeps what it has on an ordinary rescan.
        assert_eq!(scan(&mut db).skipped, 3);
        assert_eq!(row(&db, "dynamic").2, None);
        db.conn().execute("ALTER TABLE charts DROP COLUMN lr2_dsc", []).unwrap();
        drop(db);

        migrate_library_db(&path).unwrap();
        let mut db = LibraryDatabase::open(&path).unwrap();
        assert_eq!(row(&db, "dynamic").1, -1);
        assert_eq!(row(&db, "static").1, CHART_IMPORT_VERSION);
        assert_eq!(row(&db, "plain").1, CHART_IMPORT_VERSION);
        let summary = scan(&mut db);
        assert_eq!((summary.imported, summary.skipped), (1, 2));
        let (id, version, lr2_rank) = row(&db, "dynamic");
        assert_eq!(version, CHART_IMPORT_VERSION);
        assert_eq!(lr2_rank, Some(1));
        let item = db.list_charts_by_ids(&[id]).unwrap().pop().unwrap();
        assert_eq!(item.judge_percent(RuleMode::Lr2), 50);
        assert_eq!(item.judge_percent(RuleMode::Beatoraja), 112);
        assert_eq!(scan(&mut db).skipped, 3);
    }

    #[test]
    fn keyboard_migration_only_retries_failed_bmson_files_including_archives() {
        let mut conn = Connection::open_in_memory().unwrap();
        let before = LIBRARY_MIGRATIONS
            .partition_point(|m| m.version < library::KEYBOARD_BMSON_REIMPORT_VERSION);
        run_migrations(&mut conn, &LIBRARY_MIGRATIONS[..before]).unwrap();
        for (path, status) in [
            ("normal.bmson", "Failed"),
            ("set.zip!/folder/keys.BMSON", "Failed"),
            ("ok.bmson", "Parsed"),
            ("other.bms", "Failed"),
        ] {
            conn.execute("INSERT INTO chart_files (path, file_size, modified_at, md5, sha256, scanned_at, parse_status, failed_import_version) VALUES (?1, 100, 123, '', '', 1, ?2, 13)", (path,status)).unwrap();
        }
        run_migrations(&mut conn, LIBRARY_MIGRATIONS).unwrap();
        let versions: Vec<i32> = conn
            .prepare("SELECT failed_import_version FROM chart_files ORDER BY id")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(versions, [-1, -1, 13, 13]);
    }

    #[test]
    fn base62_migration_reimports_only_charts_with_base_warnings() {
        use crate::config::app_config::{PathEntry, ScanConfig};
        use crate::storage::library_db::{CHART_IMPORT_VERSION, LibraryDatabase};

        let folder = tempfile::tempdir().unwrap();
        let songs = folder.path().join("songs");
        std::fs::create_dir(&songs).unwrap();
        // `ZZ` is an ordinary note and `zz` ends the LN only when IDs are case-sensitive.
        for (title, base) in [("padded", "#BASE 062\n"), ("plain", "#BASE 62\n"), ("none", "")] {
            std::fs::write(
                songs.join(format!("{title}.bms")),
                format!(
                    "#TITLE {title}\n#BPM 120\n{base}#WAV01 a.wav\n#WAVZZ b.wav\n#WAVzz c.wav\n\
                     #LNOBJ zz\n#00111:0100zz00\n#00112:ZZ00\n"
                ),
            )
            .unwrap();
        }
        let path = folder.path().join("library.db");
        migrate_library_db(&path).unwrap();
        let roots = [PathEntry {
            path: songs.to_string_lossy().into_owned(),
            enabled: true,
            recursive: true,
            disable_ir: false,
        }];
        let config = ScanConfig {
            follow_symlinks: false,
            use_everything: false,
            auto_rescan_on_startup: false,
            rescan_missing_files: true,
        };
        let scan = |db: &mut LibraryDatabase| {
            crate::storage::scan::scan_song_roots(db, &roots, &config, 1_700_000_046, false)
                .unwrap()
                .summary
        };
        let chart = |db: &LibraryDatabase, title: &str| -> (i64, i64, i64) {
            db.conn()
                .query_row(
                    "SELECT import_version, total_notes, (
                         SELECT COUNT(*) FROM chart_file_links links
                         JOIN chart_import_warnings warnings
                             ON warnings.chart_file_id = links.chart_file_id
                         WHERE links.chart_id = charts.id AND warnings.code = 'ParseOutOfBase62'
                     ) FROM charts WHERE title = ?1",
                    [title],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .unwrap()
        };

        let mut db = LibraryDatabase::open(&path).unwrap();
        assert_eq!(scan(&mut db).imported, 3);
        let plain = chart(&db, "plain");
        assert_eq!(chart(&db, "padded"), plain);
        assert_ne!(chart(&db, "none").1, plain.1);
        // Reproduce the row the earlier importer saved for `#BASE 062`: base36 notes
        // and bms-rs's warning about the value.
        let none_notes = chart(&db, "none").1;
        db.conn()
            .execute_batch(&format!(
                "UPDATE charts SET total_notes = {none_notes} WHERE title = 'padded';
                 INSERT INTO chart_import_warnings (chart_file_id, code, message, created_at)
                 SELECT links.chart_file_id, 'ParseOutOfBase62',
                     'expected id format is base 62 (`0-9A-Za-z`)', 0
                 FROM chart_file_links links JOIN charts ON charts.id = links.chart_id
                 WHERE charts.title = 'padded';"
            ))
            .unwrap();
        assert_eq!(scan(&mut db).skipped, 3);
        restore_pre_rank_library(db.conn(), library::BASE62_REIMPORT_VERSION - 1);
        drop(db);

        migrate_library_db(&path).unwrap();
        let mut db = LibraryDatabase::open(&path).unwrap();
        assert_eq!(chart(&db, "padded").0, -1);
        assert_eq!(chart(&db, "plain").0, CHART_IMPORT_VERSION);
        assert_eq!(chart(&db, "none").0, CHART_IMPORT_VERSION);
        let summary = scan(&mut db);
        assert_eq!((summary.imported, summary.skipped), (1, 2));
        assert_eq!(chart(&db, "padded"), plain);
        assert_eq!(scan(&mut db).skipped, 3);
    }

    #[test]
    fn bmson_sound_migration_reimports_only_charts_with_exhausted_wav_ids() {
        check_bmson_sound_migration(library::BASE62_REIMPORT_VERSION);
    }

    #[test]
    fn bmson_sound_migration_reaches_databases_updated_by_early_keyboard_builds() {
        check_bmson_sound_migration(library::KEYBOARD_BMSON_REIMPORT_VERSION);
    }

    fn check_bmson_sound_migration(old_version: i32) {
        use crate::config::app_config::{AppConfig, PathEntry};
        use crate::storage::library_db::LibraryDatabase;
        let folder = tempfile::tempdir().unwrap();
        let songs = folder.path().join("songs");
        std::fs::create_dir(&songs).unwrap();
        for title in ["affected", "other"] {
            let json = r#"{"version":"1.0.0","info":{"title":"TITLE","artist":"a","genre":"g",
                "level":1,"init_bpm":120,"resolution":240,"mode_hint":"beat-7k"},
                "sound_channels":[{"name":"a.wav","notes":[{"x":1,"y":0,"l":0,"c":false}]}]}"#;
            std::fs::write(songs.join(format!("{title}.bmson")), json.replace("TITLE", title))
                .unwrap();
        }
        let path = folder.path().join("library.db");
        migrate_library_db(&path).unwrap();
        let roots = [PathEntry {
            path: songs.to_string_lossy().into_owned(),
            enabled: true,
            recursive: true,
            disable_ir: false,
        }];
        let scan = |db: &mut LibraryDatabase| {
            crate::storage::scan::scan_song_roots(
                db,
                &roots,
                &AppConfig::default().scan,
                1_700_000_047,
                false,
            )
            .unwrap()
            .summary
        };
        let mut db = LibraryDatabase::open(&path).unwrap();
        assert_eq!(scan(&mut db).imported, 2);
        db.conn().execute_batch("INSERT INTO chart_import_warnings (chart_file_id, code, message, created_at)
            SELECT links.chart_file_id, CASE charts.title WHEN 'affected' THEN 'BmsonToBmsWavObjIdOutOfRange'
                ELSE 'BmsonToBmsBgaEventObjIdOutOfRange' END, 'legacy warning', 0
            FROM chart_file_links links JOIN charts ON charts.id = links.chart_id;").unwrap();
        assert_eq!(scan(&mut db).skipped, 2);
        restore_pre_rank_library(db.conn(), old_version);
        drop(db);

        migrate_library_db(&path).unwrap();
        let mut db = LibraryDatabase::open(&path).unwrap();
        let summary = scan(&mut db);
        assert_eq!((summary.imported, summary.skipped), (1, 1));
        let remaining: String = db
            .conn()
            .query_row(
                "SELECT code FROM chart_import_warnings WHERE message = 'legacy warning'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(remaining, "BmsonToBmsBgaEventObjIdOutOfRange");
        assert_eq!(scan(&mut db).skipped, 2);
    }

    #[test]
    fn pre_merge_kaleid_databases_keep_data_and_gain_main_columns() {
        for (migrations, before, old_version, kaleid_version, table, column) in [
            (LIBRARY_MIGRATIONS, 36, 37, 38, "chart_files", "failed_import_version"),
            (SCORE_MIGRATIONS, 34, 35, 36, "score_history", "normal_best_eligible"),
        ] {
            let mut conn = Connection::open_in_memory().unwrap();
            run_migrations(&mut conn, &migrations[..before]).unwrap();
            let kaleid = migrations.iter().find(|m| m.version == kaleid_version).unwrap();
            run_migrations(
                &mut conn,
                &[Migration { version: old_version, statements: kaleid.statements }],
            )
            .unwrap();
            assert!(!column_exists(&conn, table, column).unwrap());
            if old_version == 37 {
                conn.execute("INSERT INTO charts (sha256,md5,title,subtitle,artist,subartist,genre,difficulty_name,play_level,mode,total_notes,initial_bpm,ln_type,folder_path,stage_file,preview_file,import_version,kaleid_json) VALUES ('sha','md5','HLN','','','','','','1','7K',1,120,'hln','/song','','',10,'{\"version\":1}')", []).unwrap();
            }
            run_migrations(&mut conn, migrations).unwrap();
            run_migrations(&mut conn, migrations).unwrap();
            assert!(column_exists(&conn, table, column).unwrap());
            assert_eq!(
                conn.pragma_query_value(None, "user_version", |r| r.get::<_, i32>(0)).unwrap(),
                migrations.last().unwrap().version
            );
            if old_version == 37 {
                assert_eq!(
                    conn.query_row("SELECT kaleid_json FROM charts WHERE title='HLN'", [], |r| {
                        r.get::<_, String>(0)
                    })
                    .unwrap(),
                    "{\"version\":1}"
                );
            } else {
                assert!(table_exists(&conn, "score_kaleid_plays").unwrap());
            }
        }
    }

    #[test]
    fn score_migration_repairs_local_v37_and_preserves_imported_player_stats() {
        let mut conn = Connection::open_in_memory().unwrap();
        let before_v37 = SCORE_MIGRATIONS.iter().position(|m| m.version == 37).unwrap();
        run_migrations(&mut conn, &SCORE_MIGRATIONS[..before_v37]).unwrap();
        let player_stats_v39 = SCORE_MIGRATIONS.iter().find(|m| m.version == 39).unwrap();
        run_migrations(
            &mut conn,
            &[Migration { version: 37, statements: player_stats_v39.statements }],
        )
        .unwrap();
        conn.execute_batch(
            "INSERT INTO imported_player_stats VALUES (1, 42, 5, 1000, 50, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1);
             INSERT INTO score_history (
                chart_sha256, played_at, clear_type, gauge_type, gauge_value,
                total_notes, ex_score, bp, cb, max_combo,
                fast_pgreat, slow_pgreat, fast_great, slow_great,
                fast_good, slow_good, fast_bad, slow_bad,
                fast_poor, slow_poor, fast_empty_poor, slow_empty_poor,
                gauge_option, replay_path, source_kind
             ) VALUES (
                'chart', 1, 'Failed', '', NULL,
                10, 1, 2, 2, 1,
                0, 0, 1, 0,
                0, 0, 0, 0,
                2, 0, 0, 0,
                '', '', 'Beatoraja'
             );",
        )
        .unwrap();

        for _ in 0..2 {
            run_score_migrations(&mut conn).unwrap();
            let version: i32 = conn.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
            assert_eq!(version, SCORE_DB_VERSION);
            let play_count: i32 = conn
                .query_row("SELECT play_count FROM imported_player_stats", [], |r| r.get(0))
                .unwrap();
            assert_eq!(play_count, 42);
            let (bp, cb): (i32, i32) = conn
                .query_row("SELECT bp, cb FROM score_history", [], |r| Ok((r.get(0)?, r.get(1)?)))
                .unwrap();
            assert_eq!((bp, cb), (9, 9));
        }
    }

    #[test]
    fn library_migration_adds_long_note_pair_counts() {
        let mut conn = Connection::open_in_memory().unwrap();
        run_migrations(&mut conn, LIBRARY_MIGRATIONS).unwrap();

        let version: i32 = conn.pragma_query_value(None, "user_version", |row| row.get(0)).unwrap();
        assert_eq!(version, LIBRARY_MIGRATIONS.last().unwrap().version);

        let mut stmt = conn.prepare("PRAGMA table_info(charts)").unwrap();
        let columns = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        for column in
            ["undefined_ln_pairs", "defined_ln_pairs", "defined_cn_pairs", "defined_hcn_pairs"]
        {
            assert!(columns.iter().any(|candidate| candidate == column));
        }
        assert!(columns.iter().any(|candidate| candidate == "has_document"));

        let chart_file_columns = conn
            .prepare("PRAGMA table_info(chart_files)")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert!(chart_file_columns.iter().any(|column| column == "first_seen_at"));

        let analysis_columns = conn
            .prepare("PRAGMA table_info(chart_analysis)")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert!(analysis_columns.iter().any(|column| column == "loudness_lufs"));
        assert!(analysis_columns.iter().any(|column| column == "short_term_lufs"));
        assert!(analysis_columns.iter().any(|column| column == "sample_peak"));
        assert!(!analysis_columns.iter().any(|column| column == "normalization_gain"));
    }

    #[test]
    fn select_upgrade_keeps_document_flags_ready_and_indexes_during_maintenance() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("library.db");
        std::fs::write(folder.path().join("README.TXT"), b"document").unwrap();
        let mut conn = Connection::open(&path).unwrap();
        let before_index =
            LIBRARY_MIGRATIONS.partition_point(|m| m.version < library::DOCUMENT_INDEX_VERSION);
        run_migrations(&mut conn, &LIBRARY_MIGRATIONS[..before_index]).unwrap();
        conn.execute(
            "INSERT INTO charts (sha256,md5,title,subtitle,artist,subartist,genre,difficulty_name,
             play_level,mode,total_notes,initial_bpm,ln_type,folder_path,stage_file,preview_file,
             import_version) VALUES ('sha','md5','title','','','','','','1','7K',1,120,'ln',?1,'','',1)",
            [folder.path().to_string_lossy()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO library_maintenance (task, completed_at) VALUES (?1, 0)",
            [COURSE_LINK_REPAIR_TASK],
        )
        .unwrap();
        let has_index = |name: &str| {
            conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='index' AND name=?1)",
                [name],
                |r| r.get::<_, bool>(0),
            )
            .unwrap()
        };
        migrate_library_db_for_select(&path).unwrap();
        let flag: bool =
            conn.query_row("SELECT has_document FROM charts", [], |r| r.get(0)).unwrap();
        assert!(flag);
        if LIBRARY_MIGRATIONS.last().unwrap().version == library::DOCUMENT_INDEX_VERSION {
            assert!(!has_index("idx_charts_missing_document"));
        }
        if LIBRARY_MIGRATIONS.last().unwrap().version == library::VIRTUAL_FOLDER_INDEX_VERSION {
            assert!(!has_index("idx_chart_analysis_summary"));
        }
        assert!(repair_course_entry_chart_links_once(&path).unwrap().already_completed);
        assert!(has_index("idx_charts_missing_document"));
        assert!(has_index("idx_chart_analysis_summary"));
        assert!(has_index("idx_charts_mode_level"));
        assert!(has_index("idx_charts_select_folder"));
        migrate_library_db_for_select(&path).unwrap();
        let version: i32 = conn.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
        assert_eq!(version, LIBRARY_MIGRATIONS.last().unwrap().version);
    }

    #[test]
    fn course_link_repair_maintenance_runs_only_once() {
        let unique = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir()
            .join(format!("bmz-course-link-repair-{}-{unique}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("library.db");

        migrate_library_db(&path).unwrap();
        let first = repair_course_entry_chart_links_once(&path).unwrap();
        assert_eq!(
            first,
            CourseLinkRepairRun {
                already_completed: false,
                scanned_entries: 0,
                repaired_entries: 0,
            }
        );
        let second = repair_course_entry_chart_links_once(&path).unwrap();
        assert_eq!(
            second,
            CourseLinkRepairRun {
                already_completed: true,
                scanned_entries: 0,
                repaired_entries: 0,
            }
        );

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn library_migration_keeps_loudness_while_removing_derived_gain() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE chart_analysis (
                density REAL, peak_density REAL, end_density REAL, main_bpm REAL,
                normal_notes INTEGER, long_notes INTEGER, scratch_notes INTEGER, long_scratch_notes INTEGER,
                loudness_lufs REAL,
                normalization_gain REAL,
                loudness_analysis_version INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE roots (
                id INTEGER PRIMARY KEY,
                path TEXT NOT NULL UNIQUE,
                last_scan_at INTEGER
            );
            CREATE TABLE chart_files (
                id INTEGER PRIMARY KEY,
                root_id INTEGER,
                path TEXT NOT NULL UNIQUE,
                parse_status TEXT NOT NULL DEFAULT 'Parsed',
                scanned_at INTEGER NOT NULL
            );
            CREATE TABLE charts (
                mode TEXT, play_level TEXT,
                id INTEGER PRIMARY KEY,
                import_version INTEGER NOT NULL DEFAULT 0,
                folder_path TEXT NOT NULL DEFAULT '',
                has_document INTEGER
            );
            CREATE TABLE chart_file_links (chart_id INTEGER, chart_file_id INTEGER);
            CREATE TABLE chart_import_warnings (chart_file_id INTEGER, code TEXT);
            CREATE TABLE course_entries (chart_id INTEGER);
            CREATE TABLE difficulty_table_entries (
                id INTEGER PRIMARY KEY, md5 TEXT NOT NULL, sha256 TEXT NOT NULL
            );
            INSERT INTO chart_analysis (
                loudness_lufs, normalization_gain, loudness_analysis_version
            ) VALUES (-10.5, 0.75, 1);
            PRAGMA user_version = 27;",
        )
        .unwrap();

        run_migrations(&mut conn, LIBRARY_MIGRATIONS).unwrap();

        let loudness: f32 = conn
            .query_row("SELECT loudness_lufs FROM chart_analysis", [], |row| row.get(0))
            .unwrap();
        let columns = conn
            .prepare("PRAGMA table_info(chart_analysis)")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(loudness, -10.5);
        assert!(!columns.iter().any(|column| column == "normalization_gain"));
    }

    #[test]
    fn library_document_backfill_reads_existing_song_folders_once() {
        let folder = std::env::temp_dir().join(format!(
            "bmz-library-document-backfill-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("README.TXT"), b"document").unwrap();

        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE charts (
                folder_path TEXT NOT NULL,
                has_document INTEGER
            );",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO charts (folder_path, has_document) VALUES (?1, NULL)",
            params![folder.to_string_lossy()],
        )
        .unwrap();

        backfill_unknown_chart_document_flags(&mut conn).unwrap();

        let has_document: bool =
            conn.query_row("SELECT has_document FROM charts", [], |row| row.get(0)).unwrap();
        assert!(has_document);

        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn library_migration_indexes_difficulty_table_levels() {
        let mut conn = Connection::open_in_memory().unwrap();
        run_migrations(&mut conn, LIBRARY_MIGRATIONS).unwrap();

        let columns = conn
            .prepare("PRAGMA index_info(idx_dte_table_id_level)")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(2))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();

        assert_eq!(columns, ["table_id", "level"]);
    }

    #[test]
    fn library_migration_adds_difficulty_table_download_metadata() {
        let mut conn = Connection::open_in_memory().unwrap();
        run_migrations(&mut conn, LIBRARY_MIGRATIONS).unwrap();

        let columns = conn
            .prepare("PRAGMA table_info(difficulty_table_entries)")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();

        for column in ["url", "append_url", "ipfs", "append_ipfs"] {
            assert!(columns.iter().any(|candidate| candidate == column));
        }

        let table_columns = conn
            .prepare("PRAGMA table_info(difficulty_tables)")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert!(table_columns.iter().any(|column| column == "download_metadata_version"));

        conn.execute(
            "INSERT INTO difficulty_tables
             (source_url, head_url, name, symbol, level_order, fetched_at)
             VALUES ('https://example.com/', 'https://example.com/header.json',
                     'Example', '★', '[]', 0)",
            [],
        )
        .unwrap();
        let version: i64 = conn
            .query_row(
                "SELECT download_metadata_version FROM difficulty_tables
                 WHERE source_url = 'https://example.com/'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(version, 0);
    }

    #[test]
    fn library_migration_clears_persisted_raw_headers() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE charts (
                mode TEXT, play_level TEXT,
                id INTEGER PRIMARY KEY,
                import_version INTEGER NOT NULL DEFAULT 0,
                headers_json TEXT NOT NULL,
                sha256 TEXT NOT NULL DEFAULT '',
                md5 TEXT NOT NULL DEFAULT '',
                folder_path TEXT NOT NULL DEFAULT ''
             );
             CREATE TABLE course_entries (
                chart_id INTEGER,
                sha256 TEXT NOT NULL DEFAULT '',
                md5 TEXT NOT NULL DEFAULT ''
             );
             CREATE TABLE difficulty_table_entries (
                table_id INTEGER NOT NULL,
                level TEXT NOT NULL,
                md5 TEXT NOT NULL,
                sha256 TEXT NOT NULL
             );
             CREATE TABLE difficulty_tables (
                source_url TEXT NOT NULL
             );
             CREATE TABLE chart_analysis (
                density REAL, peak_density REAL, end_density REAL, main_bpm REAL,
                normal_notes INTEGER, long_notes INTEGER, scratch_notes INTEGER, long_scratch_notes INTEGER,
                loudness_lufs REAL,
                normalization_gain REAL,
                loudness_analysis_version INTEGER NOT NULL DEFAULT 0
             );
             CREATE TABLE chart_files (
                id INTEGER PRIMARY KEY,
                root_id INTEGER,
                path TEXT NOT NULL UNIQUE,
                parse_status TEXT NOT NULL DEFAULT 'Parsed',
                scanned_at INTEGER NOT NULL
             );
             CREATE TABLE roots (
                id INTEGER PRIMARY KEY,
                path TEXT NOT NULL UNIQUE,
                last_scan_at INTEGER
             );
             CREATE TABLE chart_file_links (chart_id INTEGER, chart_file_id INTEGER);
             CREATE TABLE chart_import_warnings (chart_file_id INTEGER, code TEXT);
             INSERT INTO charts (headers_json) VALUES ('{\"002D9\":\"note data\"}');
             PRAGMA user_version = 21;",
        )
        .unwrap();

        run_migrations(&mut conn, LIBRARY_MIGRATIONS).unwrap();

        let headers_json: String =
            conn.query_row("SELECT headers_json FROM charts", [], |row| row.get(0)).unwrap();
        let version: i32 = conn.pragma_query_value(None, "user_version", |row| row.get(0)).unwrap();
        assert_eq!(headers_json, "{}");
        assert_eq!(version, LIBRARY_MIGRATIONS.last().unwrap().version);
    }

    #[test]
    fn library_migration_backfills_unresolved_course_entries() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE charts (
                mode TEXT, play_level TEXT,
                id INTEGER PRIMARY KEY,
                import_version INTEGER NOT NULL DEFAULT 0,
                sha256 TEXT NOT NULL,
                md5 TEXT NOT NULL,
                folder_path TEXT NOT NULL DEFAULT ''
             );
             CREATE TABLE course_entries (
                position INTEGER PRIMARY KEY,
                chart_id INTEGER,
                sha256 TEXT NOT NULL,
                md5 TEXT NOT NULL
             );
             CREATE TABLE difficulty_table_entries (
                table_id INTEGER NOT NULL,
                level TEXT NOT NULL,
                md5 TEXT NOT NULL,
                sha256 TEXT NOT NULL
             );
             CREATE TABLE difficulty_tables (
                source_url TEXT NOT NULL
             );
             CREATE TABLE chart_analysis (
                density REAL, peak_density REAL, end_density REAL, main_bpm REAL,
                normal_notes INTEGER, long_notes INTEGER, scratch_notes INTEGER, long_scratch_notes INTEGER,
                loudness_lufs REAL,
                normalization_gain REAL,
                loudness_analysis_version INTEGER NOT NULL DEFAULT 0
             );
             CREATE TABLE chart_files (
                id INTEGER PRIMARY KEY,
                root_id INTEGER,
                path TEXT NOT NULL UNIQUE,
                parse_status TEXT NOT NULL DEFAULT 'Parsed',
                scanned_at INTEGER NOT NULL
             );
             CREATE TABLE roots (
                id INTEGER PRIMARY KEY,
                path TEXT NOT NULL UNIQUE,
                last_scan_at INTEGER
             );
             CREATE TABLE chart_file_links (chart_id INTEGER, chart_file_id INTEGER);
             CREATE TABLE chart_import_warnings (chart_file_id INTEGER, code TEXT);
             INSERT INTO charts (id, sha256, md5) VALUES
                (10, 'preferred-sha', 'other-md5'),
                (20, 'other-sha', 'fallback-md5');
             INSERT INTO course_entries (position, chart_id, sha256, md5) VALUES
                (0, NULL, 'preferred-sha', 'fallback-md5'),
                (1, NULL, 'missing-sha', 'fallback-md5'),
                (2, NULL, 'missing-sha', 'missing-md5'),
                (3, 99, 'preferred-sha', 'fallback-md5');
             PRAGMA user_version = 22;",
        )
        .unwrap();

        run_migrations(&mut conn, LIBRARY_MIGRATIONS).unwrap();

        let chart_ids = conn
            .prepare("SELECT chart_id FROM course_entries ORDER BY position")
            .unwrap()
            .query_map([], |row| row.get::<_, Option<i64>>(0))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        let version: i32 = conn.pragma_query_value(None, "user_version", |row| row.get(0)).unwrap();
        assert_eq!(chart_ids, vec![Some(10), Some(20), None, Some(99)]);
        assert_eq!(version, LIBRARY_MIGRATIONS.last().unwrap().version);
    }

    #[test]
    fn score_migration_backfills_best_score_history_reference() {
        let mut conn = Connection::open_in_memory().unwrap();
        run_migrations(&mut conn, &SCORE_MIGRATIONS[..21]).unwrap();
        conn.execute_batch(
            "INSERT INTO score_history (
                chart_sha256, played_at, clear_type, gauge_type, gauge_value,
                total_notes, ex_score, bp, cb, max_combo,
                fast_pgreat, slow_pgreat, fast_great, slow_great,
                fast_good, slow_good, fast_bad, slow_bad,
                fast_poor, slow_poor, fast_empty_poor, slow_empty_poor,
                gauge_option, replay_path
            ) VALUES (
                'chart', 1, 'NoPlay', '', 0.0,
                0, 0, 0, 0, 0,
                0, 0, 0, 0,
                0, 0, 0, 0,
                0, 0, 0, 0,
                '', ''
            );",
        )
        .unwrap();
        let history_id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO score_best (
                chart_sha256, ln_policy, double_option, rule_mode,
                clear_type, gauge_type, gauge_value,
                ex_score, bp, cb, max_combo,
                fast_pgreat, slow_pgreat, fast_great, slow_great,
                fast_good, slow_good, fast_bad, slow_bad,
                fast_poor, slow_poor, fast_empty_poor, slow_empty_poor,
                played_at, replay_path, ghost, play_count, clear_count, device_type
            )
            SELECT
                chart_sha256, ln_policy, double_option, rule_mode,
                clear_type, gauge_type, gauge_value,
                ex_score, bp, cb, max_combo,
                fast_pgreat, slow_pgreat, fast_great, slow_great,
                fast_good, slow_good, fast_bad, slow_bad,
                fast_poor, slow_poor, fast_empty_poor, slow_empty_poor,
                played_at, replay_path, '', 1, 0, device_type
            FROM score_history
            WHERE id = ?1",
            params![history_id],
        )
        .unwrap();
        let version_26 =
            SCORE_MIGRATIONS.iter().position(|migration| migration.version == 26).unwrap();
        run_migrations(&mut conn, &SCORE_MIGRATIONS[..version_26]).unwrap();
        conn.execute(
            "INSERT INTO score_history_sources (
                score_history_id, source, provider, account_id, remote_score_id,
                verification, server_received_at, imported_at
            ) VALUES (?1, 'bmz_ir', 'provider', 'account', 'remote', '', 2, 3)",
            params![history_id],
        )
        .unwrap();
        run_migrations(&mut conn, SCORE_MIGRATIONS).unwrap();

        let version: i32 = conn.pragma_query_value(None, "user_version", |row| row.get(0)).unwrap();
        assert_eq!(version, SCORE_MIGRATIONS.last().unwrap().version);

        let mut stmt = conn.prepare("PRAGMA table_info(score_best)").unwrap();
        let columns = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert!(columns.iter().any(|column| column == "best_score_history_id"));

        let linked_history_id: i64 = conn
            .query_row("SELECT best_score_history_id FROM score_best", [], |row| row.get(0))
            .unwrap();
        assert_eq!(linked_history_id, history_id);

        let source_history_id: i64 = conn
            .query_row("SELECT score_history_id FROM score_history_sources", [], |row| row.get(0))
            .unwrap();
        assert_eq!(source_history_id, history_id);

        for table in ["score_history", "score_best"] {
            let sql = format!(
                "SELECT \"notnull\" FROM pragma_table_info('{table}') WHERE name = 'gauge_value'"
            );
            let not_null: i32 = conn.query_row(&sql, [], |row| row.get(0)).unwrap();
            assert_eq!(not_null, 0, "{table}.gauge_value should be nullable");
            conn.execute(&format!("UPDATE {table} SET gauge_value = NULL"), []).unwrap();
            let gauge_value: Option<f32> = conn
                .query_row(&format!("SELECT gauge_value FROM {table}"), [], |row| row.get(0))
                .unwrap();
            assert_eq!(gauge_value, None);
        }
    }

    #[test]
    fn score_migration_scopes_legacy_course_scores_and_replay_slots_to_force_ln() {
        let mut conn = Connection::open_in_memory().unwrap();
        let version_27 =
            SCORE_MIGRATIONS.iter().position(|migration| migration.version == 27).unwrap();
        run_migrations(&mut conn, &SCORE_MIGRATIONS[..version_27]).unwrap();
        conn.execute_batch(
            "INSERT INTO course_scores (
                course_hash, source, course_key, title, kind, constraints_json,
                chart_sha256s_json, ex_score, max_ex_score, clear_type,
                gauge_type, gauge_value, max_combo, bp, course_failed,
                course_clear, arrange, trophies_json, played_at, rule_mode
             ) VALUES (
                'course-a', '', '', 'Course A', 'dan', '{}', '[]',
                500, 1000, 'Normal', 'Class', 80.0, 200, 5, 0, 1,
                'Normal', '[]', 10, 'Beatoraja'
             );
             INSERT INTO course_replay_slots (
                course_hash, rule_mode, slot, rule, course_score_id,
                played_at, ex_score, bp, max_combo, clear_rank
             ) VALUES (
                'course-a', 'Beatoraja', 0, 'Always', 1,
                10, 500, 5, 200, 5
             );",
        )
        .unwrap();

        run_migrations(&mut conn, SCORE_MIGRATIONS).unwrap();

        let version: i32 = conn.pragma_query_value(None, "user_version", |row| row.get(0)).unwrap();
        assert_eq!(version, SCORE_MIGRATIONS.last().unwrap().version);
        let course_policy: String =
            conn.query_row("SELECT ln_policy FROM course_scores", [], |row| row.get(0)).unwrap();
        let slot_policy: String = conn
            .query_row("SELECT ln_policy FROM course_replay_slots", [], |row| row.get(0))
            .unwrap();
        assert_eq!(course_policy, "ForceLn");
        assert_eq!(slot_policy, "ForceLn");

        let primary_key_columns = conn
            .prepare(
                "SELECT name FROM pragma_table_info('course_replay_slots')
                 WHERE pk > 0 ORDER BY pk",
            )
            .unwrap()
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(primary_key_columns, ["course_hash", "ln_policy", "rule_mode", "slot"]);
    }

    #[test]
    fn score_migration_repairs_ir_branch_version_20_collision() {
        let mut conn = Connection::open_in_memory().unwrap();
        let main_version_20 =
            SCORE_MIGRATIONS.iter().position(|migration| migration.version == 20).unwrap();
        run_migrations(&mut conn, &SCORE_MIGRATIONS[..main_version_20]).unwrap();
        conn.execute_batch(
            "CREATE TABLE score_history_sources (
                id INTEGER PRIMARY KEY,
                score_history_id INTEGER NOT NULL
                    REFERENCES score_history(id) ON DELETE CASCADE,
                source TEXT NOT NULL,
                provider TEXT NOT NULL,
                account_id TEXT NOT NULL,
                remote_score_id TEXT NOT NULL,
                verification TEXT NOT NULL DEFAULT '',
                server_received_at INTEGER NOT NULL DEFAULT 0,
                imported_at INTEGER NOT NULL,
                UNIQUE(source, provider, account_id, remote_score_id)
            );
            CREATE INDEX idx_score_history_sources_history
                ON score_history_sources(score_history_id);
            PRAGMA user_version = 20;",
        )
        .unwrap();

        run_score_migrations(&mut conn).unwrap();

        let version: i32 = conn.pragma_query_value(None, "user_version", |row| row.get(0)).unwrap();
        assert_eq!(version, SCORE_DB_VERSION);
        assert!(column_exists(&conn, "score_history", "source_kind").unwrap());
        assert!(column_exists(&conn, "score_history", "arrange_2p").unwrap());
        assert!(column_exists(&conn, "score_history", "applied_double_option").unwrap());
        assert!(column_exists(&conn, "score_history", "seed_scheme").unwrap());
        assert!(column_exists(&conn, "course_scores", "ln_policy").unwrap());
        assert!(column_exists(&conn, "course_scores", "replay_only").unwrap());
        assert!(column_exists(&conn, "course_scores", "replay_source_fingerprint").unwrap());
        assert!(column_exists(&conn, "replay_slots", "source_fingerprint").unwrap());
        assert!(table_exists(&conn, "score_history_sources").unwrap());
    }

    #[test]
    fn network_migration_stops_unsent_old_battle_as_jobs() {
        let mut conn = Connection::open_in_memory().unwrap();
        let before = NETWORK_MIGRATIONS.iter().position(|m| m.version == 9).unwrap();
        run_migrations(&mut conn, &NETWORK_MIGRATIONS[..before]).unwrap();
        let jobs = [
            (1, "pending", "battle_auto_scratch", None),
            (2, "failed", "battle_auto_scratch", None),
            (3, "succeeded", "battle_auto_scratch", None),
            (4, "pending", "battle", None),
            (5, "pending", "off", None),
            (6, "sending", "battle_assist", None),
            (7, "sending", "battle_auto_scratch", Some("unscored")),
        ];
        for (id, status, double_option, scoring) in jobs {
            conn.execute(
                "INSERT INTO ir_score_jobs (
                    id, provider, account_id, kind, local_score_id, chart_sha256, ln_policy,
                    payload_json, status, created_at, updated_at, submission_key
                 ) VALUES (?1, 'bmz', 'player', 'score', ?1, ?4, 'ForceLn', ?2, ?3, 1, 1, ?1)",
                params![
                    id,
                    serde_json::json!({"play_options": {
                        "double_option": double_option,
                        "auto_scratch_scoring": scoring,
                    }})
                    .to_string(),
                    status,
                    "00".repeat(32),
                ],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO ir_score_jobs (
                id, provider, account_id, kind, local_score_id, chart_sha256, ln_policy,
                payload_json, status, last_error, created_at, updated_at, submission_key
             ) VALUES (8, 'bmz', 'player', 'score', 8, ?1, 'ForceLn', ?2,
                'ineligible', ?3, 1, 1, '8')",
            params![
                "00".repeat(32),
                r#"{"play_options":{"double_option":"battle_auto_scratch","source_kind":"beatoraja"}}"#,
                crate::ir::payload::LEGACY_BATTLE_AS_MESSAGE,
            ],
        )
        .unwrap();

        // Simulate databases whose earlier v9 left abandoned sending jobs behind.
        conn.pragma_update(None, "user_version", 9).unwrap();
        run_migrations(&mut conn, NETWORK_MIGRATIONS).unwrap();

        let statuses: Vec<(i64, String, i64)> = conn
            .prepare("SELECT id, status, next_attempt_at FROM ir_score_jobs ORDER BY id")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .collect::<std::result::Result<_, _>>()
            .unwrap();
        let no_retry = crate::storage::network_db::IR_JOB_NO_AUTO_RETRY_AT;
        assert_eq!(
            statuses,
            [
                (1, "ineligible".to_string(), no_retry),
                (2, "ineligible".to_string(), no_retry),
                (3, "succeeded".to_string(), 0),
                (4, "pending".to_string(), 0),
                (5, "pending".to_string(), 0),
                (6, "ineligible".to_string(), no_retry),
                (7, "sending".to_string(), 0),
                (8, "pending".to_string(), 0),
            ]
        );
        let mut db = crate::storage::network_db::NetworkDatabase::from_connection(conn);
        let claimed = db.claim_pending_ir_score_jobs(600, 100, false).unwrap();
        assert_eq!(claimed.iter().map(|job| job.id).collect::<Vec<_>>(), [4, 5, 7, 8]);
    }
}
