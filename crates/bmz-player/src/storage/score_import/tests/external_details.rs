use super::*;
use crate::storage::{collection_db::CollectionDatabase, migration::COLLECTION_MIGRATIONS};

fn number(conn: &Connection, sql: &str) -> i64 {
    conn.query_row(sql, [], |row| row.get(0)).unwrap()
}

#[test]
fn lr2_reports_the_missing_score_table_before_reading_hashes() {
    let (mut library, mut scores, _, _) = open_test_databases();
    let dir = tempfile::tempdir().unwrap();
    let request = ScoreImportRequest {
        path: dir.path().join("scorelog.db"),
        kind: ScoreImportKind::Lr2,
        device_type: InputDeviceKind::Keyboard,
        replace_device_kind: false,
    };
    Connection::open(&request.path)
        .unwrap()
        .execute_batch("CREATE TABLE scorelog(sha256)")
        .unwrap();
    let before = number(scores.conn(), "SELECT total_changes()");
    let err = import_scores(&request, &mut library, &mut scores, 200).unwrap_err();
    assert_eq!(err.to_string(), "score database must contain score table");
    assert_eq!(number(scores.conn(), "SELECT total_changes()"), before);
}

#[test]
fn only_possible_course_modes_require_current_stage_metadata() {
    let (mut library, mut scores, sha, _) = open_test_databases();
    let stage = bmz_core::course::CourseEntry {
        title_hint: String::new(),
        sha256: Some(hash_to_hex(&sha)),
        md5: None,
        chart_id: None,
    };
    beatoraja_courses::register(&mut library, "grade", &[stage], &["grade_mirror", "gauge_lr2"]);
    library.conn().execute("UPDATE charts SET import_version=0", []).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let request = ScoreImportRequest {
        path: dir.path().join("score.db"),
        kind: ScoreImportKind::Beatoraja,
        device_type: InputDeviceKind::Keyboard,
        replace_device_kind: false,
    };
    let source = Connection::open(&request.path).unwrap();
    for mode in [20000, 10020, 10003] {
        create_beatoraja_source(&source, &sha, 123, mode);
    }
    let report = import_scores(&request, &mut library, &mut scores, 200).unwrap();
    assert_eq!((report.skipped, report.failed, report.imported), (3, 0, 0), "{report:?}");
    // An undefined LN could make mode 10001 valid after a rescan.
    for mode in [10001, 10010] {
        source.execute("DELETE FROM score", []).unwrap();
        create_beatoraja_source(&source, &sha, 123, mode);
        let err = import_scores(&request, &mut library, &mut scores, 200).unwrap_err();
        assert!(err.is::<RescanRequired>(), "{err:#}");
    }
}

#[test]
fn beatoraja_preserves_legacy_devices_and_uses_per_play_evidence() {
    let (mut library, mut scores, sha, _) = open_test_databases();
    let root = tempfile::tempdir().unwrap();
    let mut request = ScoreImportRequest {
        path: root.path().join("score.db"),
        kind: ScoreImportKind::Beatoraja,
        device_type: InputDeviceKind::Controller,
        replace_device_kind: false,
    };
    let best = Connection::open(&request.path).unwrap();
    create_beatoraja_source(&best, &sha, 100, 0);
    import_scores(&request, &mut library, &mut scores, 300).unwrap();
    let log = Connection::open(root.path().join("scoredatalog.db")).unwrap();
    for date in 100..=106 {
        create_beatoraja_source(&log, &sha, date, 0);
    }
    // The old aggregate and the first log row share a history id. The last
    // row has identical judgments at another time and must not relabel it.
    log.execute_batch(
        "ALTER TABLE score RENAME TO scoredatalog;
         ALTER TABLE scoredatalog ADD COLUMN device_type;
         UPDATE scoredatalog SET combo=combo-(date-100) WHERE date BETWEEN 101 AND 105;
         UPDATE scoredatalog SET device_type=CASE date
           WHEN 101 THEN 'KEYBOARD' WHEN 102 THEN 'BM_CONTROLLER' WHEN 103 THEN 'MIDI'
           WHEN 104 THEN 'UNKNOWN' WHEN 105 THEN 123 WHEN 106 THEN 'MIDI' END;",
    )
    .unwrap();
    let devices = |scores: &ScoreDatabase| {
        let mut stmt = scores
            .conn()
            .prepare("SELECT device_type FROM score_history ORDER BY played_at")
            .unwrap();
        stmt.query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap()
    };
    let best_device = |scores: &ScoreDatabase| {
        scores
            .conn()
            .query_row("SELECT device_type FROM score_best", [], |r| r.get::<_, String>(0))
            .unwrap()
    };
    request.device_type = InputDeviceKind::Keyboard;
    let first = import_scores(&request, &mut library, &mut scores, 301).unwrap();
    assert_eq!((first.imported, first.corrected, first.failed), (5, 0, 0));
    assert_eq!(
        devices(&scores),
        ["controller", "keyboard", "controller", "midi", "keyboard", "keyboard"]
    );
    assert_eq!(best_device(&scores), "controller");

    log.execute("UPDATE scoredatalog SET device_type='MIDI' WHERE date=100", []).unwrap();
    let corrected = import_scores(&request, &mut library, &mut scores, 302).unwrap();
    assert_eq!((corrected.imported, corrected.corrected), (0, 1));
    assert_eq!(best_device(&scores), "midi");
    request.device_type = InputDeviceKind::Controller;
    let repeat = import_scores(&request, &mut library, &mut scores, 303).unwrap();
    assert_eq!((repeat.imported, repeat.corrected, repeat.failed), (0, 0, 0));
    assert_eq!(
        devices(&scores),
        ["midi", "keyboard", "controller", "midi", "keyboard", "keyboard"]
    );

    request.replace_device_kind = true;
    let replaced = import_scores(&request, &mut library, &mut scores, 304).unwrap();
    assert_eq!((replaced.imported, replaced.corrected), (0, 5));
    assert_eq!(devices(&scores), ["controller"; 6]);
    assert_eq!(best_device(&scores), "controller");
}

#[test]
fn keeps_alternate_rule_databases_out_of_standard_scores_even_when_renamed() {
    let (mut library, mut scores, sha, _) = open_test_databases();
    let root = tempfile::tempdir().unwrap();
    let mut request = ScoreImportRequest {
        path: root.path().join("backup.db"),
        kind: ScoreImportKind::Beatoraja,
        device_type: InputDeviceKind::Keyboard,
        replace_device_kind: false,
    };
    let backup = Connection::open(&request.path).unwrap();
    create_beatoraja_source(&backup, &sha, 100, 0);
    backup
        .execute_batch("CREATE TABLE native_score(sha256, mode, native_score, native_max_score)")
        .unwrap();
    let mut reject = |request: &ScoreImportRequest| {
        let error = import_scores(request, &mut library, &mut scores, 200).unwrap_err();
        assert!(error.to_string().contains("scoring rule database"), "{error:#}");
    };
    reject(&request);
    backup
        .execute_batch(
            "DROP TABLE native_score;
        ALTER TABLE score RENAME TO scoredatalog;
        ALTER TABLE scoredatalog ADD COLUMN native_score INTEGER",
        )
        .unwrap();
    reject(&request);
    for file in [
        "score_lr2.db",
        "Scoredatalog_Bemuse.DB",
        "scorelog_raindrop.db",
        "score_angolmois.db",
        "score_pulsus.db",
        "score-lunaticrave2.db",
    ] {
        request.path = root.path().join(file);
        create_beatoraja_source(&Connection::open(&request.path).unwrap(), &sha, 100, 0);
        reject(&request);
    }
    assert_eq!(number(scores.conn(), "SELECT COUNT(*) FROM score_history"), 0);
    request.path = root.path().join("score_backup.db");
    create_beatoraja_source(&Connection::open(&request.path).unwrap(), &sha, 100, 0);
    assert_eq!(import_scores(&request, &mut library, &mut scores, 200).unwrap().imported, 1);
}

#[test]
fn stale_sibling_stops_import_before_any_writes_but_unrelated_charts_do_not() {
    let (mut library, mut scores, sha, _) = open_test_databases();
    let mut obsolete = chart();
    obsolete.identity = compute_chart_identity(b"stale");
    library
        .upsert_chart_import(&ChartImportRecord {
            root_id: None,
            file_path: Path::new("/songs/stale.bms"),
            file_size: 10,
            modified_at: 1,
            scanned_at: 1,
            chart: &obsolete,
        })
        .unwrap();
    library
        .conn()
        .execute(
            "UPDATE charts SET import_version=0 WHERE sha256=?1",
            [hash_to_hex(&obsolete.identity.file_sha256)],
        )
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let request = ScoreImportRequest {
        path: dir.path().join("score.db"),
        kind: ScoreImportKind::Beatoraja,
        device_type: InputDeviceKind::Keyboard,
        replace_device_kind: false,
    };
    let best = Connection::open(&request.path).unwrap();
    create_beatoraja_source(&best, &sha, 100, 0);
    best.execute_batch("CREATE TABLE keypress(date,side,skin_offset,[count]); INSERT INTO keypress VALUES (1797951600,0,1,123);").unwrap();
    let log = Connection::open(dir.path().join("scoredatalog.db")).unwrap();
    create_beatoraja_source(&log, &obsolete.identity.file_sha256, 101, 0);
    log.execute_batch("ALTER TABLE score RENAME TO scoredatalog; ALTER TABLE scoredatalog ADD COLUMN scoring_rule TEXT").unwrap();
    let err = import_scores(&request, &mut library, &mut scores, 200).unwrap_err();
    assert!(err.is::<RescanRequired>());
    assert_eq!(number(scores.conn(), "SELECT COUNT(*) FROM score_history"), 0);
    assert_eq!(number(scores.conn(), "SELECT COUNT(*) FROM imported_key_press_counts"), 0);
    log.execute_batch("UPDATE scoredatalog SET scoring_rule='Pulsus'").unwrap();
    create_beatoraja_source_with_sha256(
        &best,
        &format!("{}{}", hash_to_hex(&sha), hash_to_hex(&obsolete.identity.file_sha256)),
        100,
        10000,
    );
    let report = import_scores(&request, &mut library, &mut scores, 200).unwrap();
    assert_eq!(report.imported, 1);
    assert!(report.player_stats_imported);
}

#[test]
fn mismatched_play_does_not_leak_an_update_or_hide_another_play() {
    for selected in ["score.db", "scorelog.db"] {
        let (mut library, mut scores, sha, _) = open_test_databases();
        let dir = tempfile::tempdir().unwrap();
        let request = ScoreImportRequest {
            path: dir.path().join(selected),
            kind: ScoreImportKind::Beatoraja,
            device_type: InputDeviceKind::Keyboard,
            replace_device_kind: false,
        };
        let best = Connection::open(dir.path().join("score.db")).unwrap();
        create_beatoraja_source(&best, &sha, 123, 0);
        let stage = bmz_core::course::CourseEntry {
            title_hint: String::new(),
            sha256: Some(hash_to_hex(&sha)),
            md5: None,
            chart_id: None,
        };
        beatoraja_courses::register(
            &mut library,
            "grade",
            &[stage],
            &["grade_mirror", "gauge_lr2"],
        );
        create_beatoraja_source(&best, &sha, 123, 10000);
        best.execute_batch("UPDATE score SET notes=256").unwrap();
        let log = Connection::open(dir.path().join("scoredatalog.db")).unwrap();
        create_beatoraja_source(&log, &sha, 456, 0);
        log.execute_batch(
            "ALTER TABLE score RENAME TO scoredatalog; UPDATE scoredatalog SET notes=256",
        )
        .unwrap();
        let updates = Connection::open(dir.path().join("scorelog.db")).unwrap();
        updates.execute_batch("CREATE TABLE scorelog(sha256,mode,date,oldclear,clear,oldscore,score,oldcombo,combo,oldminbp,minbp)").unwrap();
        for (mode, date) in [(0, 123), (0, 456), (1, 123), (0, 789), (10000, 123)] {
            updates
                .execute(
                    "INSERT INTO scorelog VALUES(?1,?2,?3,0,1,0,0,0,0,0,0)",
                    params![hash_to_hex(&sha).to_uppercase(), mode, date],
                )
                .unwrap();
        }
        let report = import_scores(&request, &mut library, &mut scores, 200).unwrap();
        assert_eq!(report.imported, 2, "{report:?}");
        assert_eq!(report.skipped, 3);
        assert_eq!(
            number(
                scores.conn(),
                "SELECT COUNT(*) FROM imported_best_updates WHERE target_kind='course'"
            ),
            0
        );
        assert_eq!(
            number(
                scores.conn(),
                "SELECT COUNT(*) FROM imported_best_updates WHERE source_mode=0 AND played_at IN (123,456)"
            ),
            0
        );
        assert_eq!(number(scores.conn(), "SELECT COUNT(*) FROM score_best"), 0);
        // The aggregate can retain a prior converted best's note count even
        // though the latest actual play was on the original chart.
        log.execute_batch("UPDATE scoredatalog SET notes=128, date=123").unwrap();
        import_scores(&request, &mut library, &mut scores, 201).unwrap();
        assert_eq!(
            number(
                scores.conn(),
                "SELECT COUNT(*) FROM imported_best_updates WHERE source_mode=0 AND played_at=123"
            ),
            1
        );
        // Two attempts sharing a second make the corresponding update ambiguous.
        updates
            .execute("INSERT INTO scorelog VALUES(?1,0,987,0,1,0,0,0,0,0,0)", [hash_to_hex(&sha)])
            .unwrap();
        log.execute_batch(
            "UPDATE scoredatalog SET date=987, notes=256;
             INSERT INTO scoredatalog SELECT * FROM scoredatalog;
             UPDATE scoredatalog SET notes=128 WHERE rowid=2;",
        )
        .unwrap();
        import_scores(&request, &mut library, &mut scores, 202).unwrap();
        assert_eq!(
            number(
                scores.conn(),
                "SELECT COUNT(*) FROM imported_best_updates WHERE source_mode=0 AND played_at=987"
            ),
            0
        );
    }
}

#[test]
fn latest_aggregate_date_does_not_hide_the_device_of_an_earlier_best() {
    let (mut library, mut scores, sha, _) = open_test_databases();
    let dir = tempfile::tempdir().unwrap();
    let request = ScoreImportRequest {
        path: dir.path().join("score.db"),
        kind: ScoreImportKind::Beatoraja,
        device_type: InputDeviceKind::Keyboard,
        replace_device_kind: false,
    };
    create_beatoraja_source(&Connection::open(&request.path).unwrap(), &sha, 300, 0);
    let log = Connection::open(dir.path().join("scoredatalog.db")).unwrap();
    for date in [100, 200, 300] {
        create_beatoraja_source(&log, &sha, date, 0);
    }
    log.execute_batch("ALTER TABLE score RENAME TO scoredatalog;
        ALTER TABLE scoredatalog ADD COLUMN device_type TEXT;
        UPDATE scoredatalog SET device_type=CASE date WHEN 100 THEN 'BM_CONTROLLER' ELSE 'KEYBOARD' END;
        UPDATE scoredatalog SET combo=50, epg=epg-10, egr=egr+10 WHERE date=300;").unwrap();
    for now in [400, 401] {
        let report = import_scores(&request, &mut library, &mut scores, now).unwrap();
        assert_eq!(
            number(scores.conn(), "SELECT COUNT(*) FROM score_best WHERE device_type='controller'"),
            1
        );
        if now == 401 {
            assert_eq!(report.corrected, 0);
        }
    }
}

#[test]
fn unrelated_sibling_schema_does_not_abort_the_selected_import() {
    let (mut library, mut scores, sha, _) = open_test_databases();
    let dir = tempfile::tempdir().unwrap();
    let request = ScoreImportRequest {
        path: dir.path().join("score.db"),
        kind: ScoreImportKind::Beatoraja,
        device_type: InputDeviceKind::Keyboard,
        replace_device_kind: false,
    };
    create_beatoraja_source(&Connection::open(&request.path).unwrap(), &sha, 300, 0);
    Connection::open(dir.path().join("scoredatalog.db"))
        .unwrap()
        .execute_batch("CREATE TABLE scoredatalog(hash)")
        .unwrap();
    let report = import_scores(&request, &mut library, &mut scores, 400).unwrap();
    assert_eq!((report.imported, report.failed), (1, 1));
    assert_eq!(report.issues[0].kind, ScoreImportIssueKind::ReadFailure);
}

#[test]
fn mixed_scoring_rule_history_skips_nonstandard_and_unknown_rows_in_sibling_logs() {
    let (mut library, mut scores, sha, _) = open_test_databases();
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("score.db");
    let best = Connection::open(&path).unwrap();
    create_beatoraja_source(&best, &sha, 100, 0);
    best.execute("DELETE FROM score", []).unwrap();
    let log = Connection::open(root.path().join("scoredatalog.db")).unwrap();
    for date in 1..=4 {
        create_beatoraja_source(&log, &sha, date, 0);
    }
    // The importer deduplicates identical judgments even at different dates.
    log.execute_batch(
        "ALTER TABLE score RENAME TO scoredatalog;
         ALTER TABLE scoredatalog ADD COLUMN scoring_rule TEXT;
         UPDATE scoredatalog SET combo=combo+date;
         UPDATE scoredatalog SET scoring_rule='Beatoraja_7' WHERE date=2;
         UPDATE scoredatalog SET scoring_rule='LunaticRave2' WHERE date=3;
         UPDATE scoredatalog SET scoring_rule='FutureRule' WHERE date=4;",
    )
    .unwrap();
    let updates = Connection::open(root.path().join("scorelog.db")).unwrap();
    updates.execute_batch("CREATE TABLE scorelog(sha256,mode,date,oldclear,clear,oldscore,score,oldcombo,combo,oldminbp,minbp,scoring_rule)").unwrap();
    for (date, rule) in [(100, "Beatoraja_7"), (101, "Pulsus")] {
        updates
            .execute(
                "INSERT INTO scorelog VALUES(?1,0,?2,2,5,10,12,3,4,3,2,?3)",
                params![hash_to_hex(&sha), date, rule],
            )
            .unwrap();
    }
    let request = ScoreImportRequest {
        path,
        kind: ScoreImportKind::Beatoraja,
        device_type: InputDeviceKind::Keyboard,
        replace_device_kind: false,
    };
    let report = import_scores(&request, &mut library, &mut scores, 300).unwrap();
    assert_eq!(
        (report.scanned, report.imported, report.skipped, report.failed),
        (6, 3, 3, 0),
        "{report:?}"
    );
    assert_eq!(report.issues[0].kind, ScoreImportIssueKind::Unsupported);
    assert_eq!(number(scores.conn(), "SELECT COUNT(*) FROM score_history"), 2);
    assert_eq!(number(scores.conn(), "SELECT MAX(played_at) FROM score_history"), 2);
    assert_eq!(number(scores.conn(), "SELECT COUNT(*) FROM imported_best_updates"), 1);
}

#[test]
fn discovers_old_and_new_favorites_and_preserves_profile_overrides() {
    let (mut library, mut scores, sha, _) = open_test_databases();
    let root = tempfile::tempdir().unwrap();
    let profile = root.path().join("player").join("test");
    std::fs::create_dir_all(&profile).unwrap();
    let score_path = profile.join("score.db");
    create_beatoraja_source(&Connection::open(&score_path).unwrap(), &sha, 100, 0);
    let legacy = Connection::open(root.path().join("songdata.db")).unwrap();
    legacy
        .execute_batch("CREATE TABLE song(sha256 TEXT, favorite INTEGER, title TEXT, path TEXT)")
        .unwrap();
    let hash = |value| hash_to_hex(&[value; 32]);
    for (value, flags, folder) in [(1, 3, "a"), (2, 1, "b"), (3, 1, "a"), (4, 8, "c"), (5, 2, "d")]
    {
        legacy
            .execute(
                "INSERT INTO song VALUES(?1,?2,'song',?3)",
                params![hash(value), flags, format!("/legacy/{folder}/{value}.bms")],
            )
            .unwrap();
    }
    let new_collection = || {
        let mut conn = Connection::open_in_memory().unwrap();
        run_migrations(&mut conn, COLLECTION_MIGRATIONS).unwrap();
        CollectionDatabase::from_connection(conn)
    };
    let request = ScoreImportRequest {
        path: score_path,
        kind: ScoreImportKind::Beatoraja,
        device_type: InputDeviceKind::Keyboard,
        replace_device_kind: false,
    };
    let mut import = |collection: &CollectionDatabase| {
        import_profile_data(&request, &mut library, &mut scores, collection, 123).unwrap()
    };
    let counts = |collection: &CollectionDatabase| {
        (
            number(collection.conn(), "SELECT COUNT(*) FROM favorite_songs"),
            number(collection.conn(), "SELECT COUNT(*) FROM favorite_charts"),
        )
    };
    let old = new_collection();
    assert!(!import(&old).has_errors());
    assert_eq!(counts(&old), (2, 2));
    let review = Connection::open(profile.join("songreview.db")).unwrap();
    review.execute_batch("CREATE TABLE review(sha256 TEXT PRIMARY KEY,favorite INTEGER)").unwrap();
    for (value, flags) in [(1, 8), (2, 2), (5, 0), (6, 2)] {
        review
            .execute("INSERT INTO review VALUES(?1,?2)", params![hash(value).to_uppercase(), flags])
            .unwrap();
    }
    let current = new_collection();
    assert!(!import(&current).has_errors());
    assert_eq!(counts(&current), (1, 3));
    assert_eq!(import(&current).imported, 0);
    assert_eq!(counts(&current), (1, 3));
    // Selecting a standalone copy also works, independently of its filename.
    drop(review);
    let custom = root.path().join("backup.db");
    std::fs::copy(profile.join("songreview.db"), &custom).unwrap();
    let standalone = new_collection();
    let report = import_profile_data(
        &ScoreImportRequest { path: custom, ..request },
        &mut library,
        &mut scores,
        &standalone,
        456,
    )
    .unwrap();
    assert_eq!(report.imported, 2);
    assert_eq!(counts(&standalone), (0, 2));
}

#[test]
fn imports_best_updates_with_old_values_without_creating_plays() {
    let (mut library, mut scores, sha, _) = open_test_databases();
    use bmz_core::course::CourseEntry;
    super::beatoraja_courses::register(
        &mut library,
        "grade",
        &[CourseEntry {
            title_hint: String::new(),
            sha256: Some(hash_to_hex(&sha)),
            md5: None,
            chart_id: None,
        }],
        &["grade_mirror", "gauge_lr2"],
    );
    let log = Connection::open_in_memory().unwrap();
    log.execute_batch("CREATE TABLE scorelog(sha256,mode,date,oldclear,clear,oldscore,score,oldcombo,combo,oldminbp,minbp,oldavgjudge,avgjudge)").unwrap();
    for mode in [0, 10010] {
        log.execute("INSERT INTO scorelog VALUES(?1,?2,1700000000,2,5,10,12,3,4,2147483647,2,2147483647,7800)",params![hash_to_hex(&sha),mode]).unwrap();
    }
    let mut import = || {
        updates::import(
            &log,
            ScoreImportKind::Beatoraja,
            &library,
            &mut scores,
            &Default::default(),
        )
        .unwrap()
    };
    assert_eq!(import().imported, 2);
    assert_eq!(import().skipped, 2);
    assert_eq!(
        number(
            scores.conn(),
            "SELECT COUNT(*) FROM imported_best_updates WHERE old_bp IS NULL AND new_bp=2 AND old_avg_us IS NULL AND new_avg_us=7800"
        ),
        2
    );
    assert_eq!(number(scores.conn(), "SELECT COUNT(*) FROM score_history"), 0);
    assert_eq!(number(scores.conn(), "SELECT COUNT(*) FROM course_scores"), 0);
    let daily = scores.daily_player_stats_between(1699999999, 1700000001).unwrap();
    assert_eq!(
        (
            daily.play_count,
            daily.score_update_count,
            daily.clear_update_count,
            daily.miss_count_update_count
        ),
        (0, 1, 1, 1)
    );
    let key = ScoreKey::with_options(
        sha,
        LnScorePolicy::ForceLn,
        DoubleOptionScoreBucket::Off,
        RuleMode::Beatoraja,
    );
    assert_eq!(
        scores.chart_update_times_since(&[key], 1699999999).unwrap()[&key].score,
        [1700000000]
    );
}

#[test]
fn preserves_log_details_and_uses_latest_log_counts_until_aggregate_arrives() {
    let (library, mut db, sha, _) = open_test_databases();
    let log = Connection::open_in_memory().unwrap();
    for date in [200, 100] {
        create_beatoraja_source(&log, &sha, date, 0);
    }
    log.execute_batch(
        "ALTER TABLE score ADD COLUMN playcount INTEGER DEFAULT 5;
        ALTER TABLE score ADD COLUMN clearcount INTEGER DEFAULT 3;
        ALTER TABLE score ADD COLUMN trophy TEXT DEFAULT 'rg';
        ALTER TABLE score ADD COLUMN avgjudge INTEGER DEFAULT 8000;
        UPDATE score SET playcount=2,clearcount=1,avgjudge=2147483647 WHERE date=100;
        ALTER TABLE score RENAME TO scoredatalog",
    )
    .unwrap();
    let aggregate = Connection::open_in_memory().unwrap();
    create_beatoraja_source(&aggregate, &sha, 150, 0);
    aggregate
        .execute_batch(
            "ALTER TABLE score ADD COLUMN playcount INTEGER DEFAULT 4;
        ALTER TABLE score ADD COLUMN clearcount INTEGER DEFAULT 2;
        ALTER TABLE score ADD COLUMN trophy TEXT DEFAULT 'reh';
        ALTER TABLE score ADD COLUMN avgjudge INTEGER DEFAULT 6000",
        )
        .unwrap();
    let import = |source, db: &mut ScoreDatabase| {
        import_beatoraja_scores(source, ScoreImportKind::Beatoraja, &library, db, 400).unwrap()
    };
    assert!(!import(&log, &mut db).has_errors());
    assert_eq!(number(db.conn(), "SELECT play_count FROM imported_play_counts"), 5);
    assert_eq!(
        number(
            db.conn(),
            "SELECT count(*) FROM imported_chart_details WHERE aggregate_row=0 AND (date=200 AND avg_us=8000 OR date=100 AND avg_us IS NULL) AND trophy='rg'"
        ),
        2
    );
    assert!(!import(&aggregate, &mut db).has_errors());
    assert!(!import(&log, &mut db).has_errors());
    assert_eq!(number(db.conn(), "SELECT play_count FROM imported_play_counts"), 4);
    assert_eq!(
        number(
            db.conn(),
            "SELECT COUNT(*) FROM imported_chart_details WHERE aggregate_row=1 AND avg_us=6000 AND trophy='reh'"
        ),
        1
    );
}

#[test]
fn preserves_lr2_totals_options_and_daily_beatoraja_deltas() {
    let (mut library, mut db, sha, md5) = open_test_databases();
    let lr2 = Connection::open_in_memory().unwrap();
    create_lr2_source(&lr2, &md5);
    lr2.execute_batch(
        "CREATE TABLE player(playcount,clear,fail,playtime,maxcombo,perfect,great,good,bad,poor);
        INSERT INTO player VALUES(56,35,21,6142,3433,130,30,12,0,2);
        ALTER TABLE score ADD COLUMN op_history INTEGER DEFAULT 234;
        ALTER TABLE score ADD COLUMN clear_db INTEGER DEFAULT 2;
        ALTER TABLE score ADD COLUMN clear_sd INTEGER DEFAULT 3;
        ALTER TABLE score ADD COLUMN clear_ex INTEGER DEFAULT 4;
        UPDATE score SET op_best=3",
    )
    .unwrap();
    for _ in 0..2 {
        assert!(
            import_lr2_scores(&lr2, ScoreImportKind::Lr2, &mut library, &mut db, 300)
                .unwrap()
                .player_stats_imported
        );
    }
    let stats = db.player_stats().unwrap();
    assert_eq!(
        (stats.play_count, stats.clear_count, stats.playtime_seconds, stats.max_combo),
        (56, 35, 6142, 3433)
    );
    assert_eq!(number(db.conn(), "SELECT fails FROM imported_lr2_player"), 21);
    assert_eq!(
        number(
            db.conn(),
            "SELECT count(*) FROM imported_chart_details WHERE op_history=234 AND best_gauge=3 AND clear_db=2 AND clear_sd=3 AND clear_ex=4"
        ),
        1
    );
    let source = Connection::open_in_memory().unwrap();
    create_beatoraja_source(&source, &sha, 300, 0);
    super::player_stats::add_player_table(&source);
    source.execute_batch("UPDATE player SET date=0 WHERE date=100; UPDATE player SET date=unixepoch('2020-01-02','utc') WHERE date=200").unwrap();
    for _ in 0..2 {
        assert!(
            import_beatoraja_scores(&source, ScoreImportKind::Beatoraja, &library, &mut db, 300)
                .unwrap()
                .player_stats_imported
        );
    }
    let day = number(&source, "SELECT MAX(date) FROM player");
    let daily = db.daily_player_stats_between(day, day + 86400).unwrap();
    assert_eq!(
        (daily.play_count, daily.clear_count, daily.pgreat),
        (7948 - 50, 4458 - 25, 101 + 202 - 2)
    );
    assert_eq!(db.daily_player_stats_between(day + 1, day + 86400).unwrap().play_count, 0);
    assert_eq!(db.player_stats().unwrap().play_count, 56 + 7948);
}
