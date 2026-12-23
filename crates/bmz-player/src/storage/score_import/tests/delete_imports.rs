use super::*;
use crate::storage::{
    migration::{migrate_network_db, migrate_score_db},
    network_db::NetworkDatabase,
    score_db::{ScoreHistorySourceKey, ScoreHistorySourceRecord, delete_imports::ImportDeletion},
};

fn profile() -> (tempfile::TempDir, ScoreDatabase, NetworkDatabase) {
    let dir = tempfile::tempdir().unwrap();
    let scores = dir.path().join("score.db");
    let network = dir.path().join("network.db");
    migrate_score_db(&scores).unwrap();
    migrate_network_db(&network).unwrap();
    (dir, ScoreDatabase::open(&scores).unwrap(), NetworkDatabase::open(&network).unwrap())
}

fn number(db: &ScoreDatabase, sql: &str) -> i64 {
    db.conn().query_row(sql, [], |row| row.get(0)).unwrap()
}

fn preview(db: &ScoreDatabase, rule: Option<RuleMode>) -> ImportDeletion {
    ImportDeletion::preview(ScoreDatabase::open(&db.file_path().unwrap()).unwrap(), rule).unwrap()
}

#[test]
fn every_scope_removes_only_external_rows_and_keeps_other_bests() {
    for scope in [
        None,
        Some(RuleMode::Beatoraja),
        Some(RuleMode::Lr2Oraja),
        Some(RuleMode::Dx),
        Some(RuleMode::Lr2),
    ] {
        let (_dir, mut db, mut network) = profile();
        let (mut library, _, sha, md5) = open_test_databases();
        let lr2 = Connection::open_in_memory().unwrap();
        create_lr2_source(&lr2, &md5);
        let raja = Connection::open_in_memory().unwrap();
        create_beatoraja_source(&raja, &sha, 100, 0);
        player_stats::add_player_table(&raja);
        for kind in [ScoreImportKind::Lr2, ScoreImportKind::Lr2Native] {
            assert_eq!(
                import_lr2_scores(&lr2, kind, &mut library, &mut db, 42).unwrap().imported,
                1
            );
        }
        for kind in
            [ScoreImportKind::Beatoraja, ScoreImportKind::Lr2Oraja, ScoreImportKind::Lr2OrajaDx]
        {
            assert_eq!(
                import_beatoraja_scores(&raja, kind, &library, &mut db, 42).unwrap().imported,
                1
            );
        }
        let local = imported_score_record(
            sha,
            123,
            ClearType::Easy,
            128,
            ScoreState::default(),
            None,
            "Lr2",
            LnScorePolicy::ForceLn,
        );
        let local_id = db.insert_score(&local).unwrap();
        db.update_score_clear_only(&local).unwrap();
        let mut remote = local.clone();
        remote.source_kind = ScoreSourceKind::Lr2;
        remote.rule_mode = "Dx".into();
        db.insert_score_with_source(
            &remote,
            &ScoreHistorySourceRecord {
                key: ScoreHistorySourceKey {
                    source: "bmz_ir".into(),
                    provider: "test".into(),
                    account_id: "1".into(),
                    remote_score_id: "2".into(),
                },
                verification: String::new(),
                server_received_at: 0,
                imported_at: 42,
            },
        )
        .unwrap();
        db.conn().execute_batch("INSERT INTO imported_key_press_counts VALUES(1,1,1,5);
            INSERT INTO imported_best_updates VALUES ('chart','target','Beatoraja',0,'ForceLn','Beatoraja',100,1,2,100,120,0,0,NULL,NULL,NULL,NULL);").unwrap();
        let plan = preview(&db, scope);
        let removed = match scope {
            None => 5,
            Some(RuleMode::Lr2Oraja) => 2,
            _ => 1,
        };
        assert_eq!(plan.counts(), (removed, 0));
        assert_eq!(plan.stats, scope.is_none());
        let deleted =
            number(&db, "SELECT id FROM score_history WHERE source_kind='Lr2' AND rule_mode='Lr2'");
        assert!(plan.execute(&mut network).unwrap().is_none());
        assert!(preview(&db, scope).is_empty());
        assert_eq!(number(&db, "SELECT COUNT(*) FROM score_history"), 7 - removed as i64);
        assert_eq!(
            number(&db, "SELECT COUNT(*) FROM score_history_sources WHERE source='bmz_ir'"),
            1
        );
        assert_eq!(
            number(&db, "SELECT COUNT(*) FROM imported_best_updates"),
            i64::from(scope.is_some_and(|r| r != RuleMode::Beatoraja))
        );
        for table in ["imported_player_stats", "imported_daily_stats", "imported_key_press_counts"]
        {
            assert_eq!(number(&db, &format!("SELECT COUNT(*) FROM {table}")) > 0, scope.is_some());
        }
        assert!(!network.is_local_score_deleted(local_id).unwrap());
        let removed_lr2 = scope.is_none_or(|r| r == RuleMode::Lr2);
        assert_eq!(network.is_local_score_deleted(deleted).unwrap(), removed_lr2);
        let key = ScoreKey::new(sha, LnScorePolicy::ForceLn).with_rule_mode(RuleMode::Lr2);
        let best = db.best_scores_for_charts(&[key]).unwrap().remove(0);
        if removed_lr2 {
            assert_eq!((best.ex_score, best.play_count, best.clear_count), (0, 2, 2));
            assert_eq!(best.clear_type, "Easy");
            assert_eq!(
                import_lr2_scores(&lr2, ScoreImportKind::Lr2Native, &mut library, &mut db, 99)
                    .unwrap()
                    .imported,
                1
            );
            assert_eq!(preview(&db, Some(RuleMode::Lr2)).counts(), (1, 0));
        } else {
            assert_eq!((best.ex_score, best.play_count, best.clear_count), (222, 4, 3));
        }
    }
}

#[test]
fn course_cleanup_preserves_local_results_replays_and_other_rules() {
    let (_dir, mut db, mut network) = profile();
    let (mut library, _, sha, _) = open_test_databases();
    let stage = bmz_core::course::CourseEntry {
        title_hint: String::new(),
        sha256: Some(hash_to_hex(&sha)),
        md5: None,
        chart_id: None,
    };
    beatoraja_courses::register(&mut library, "grade", &[stage], &["grade_mirror", "gauge_lr2"]);
    let source = Connection::open_in_memory().unwrap();
    create_beatoraja_source(&source, &sha, 42, 10000);
    source
        .execute_batch(
            "ALTER TABLE score ADD COLUMN playcount INTEGER DEFAULT 6;
        ALTER TABLE score ADD COLUMN clearcount INTEGER DEFAULT 1",
        )
        .unwrap();
    for kind in [ScoreImportKind::Beatoraja, ScoreImportKind::Lr2OrajaDx] {
        assert_eq!(
            import_beatoraja_scores(&source, kind, &library, &mut db, 42).unwrap().imported,
            1
        );
    }
    db.conn().execute_batch(
        "INSERT INTO course_scores (course_hash,title,ex_score,max_ex_score,clear_type,gauge_type,
        gauge_value,max_combo,bp,course_failed,course_clear,trophies_json,played_at,replay_only)
        VALUES ('local','Course',500,600,'Normal','Normal',80.0,100,10,0,1,'[]',900,0),
               ('replay','Course',500,600,'Normal','Normal',80.0,100,10,0,1,'[]',900,1);
        INSERT INTO course_replays (course_score_id,position,chart_sha256,replay_path)
        VALUES (last_insert_rowid(),0,'chart','replay/test.rep');"
    ).unwrap();
    let plan = preview(&db, Some(RuleMode::Dx));
    assert_eq!(plan.counts(), (0, 1));
    plan.execute(&mut network).unwrap();
    assert_eq!(number(&db, "SELECT COUNT(*) FROM course_scores WHERE rule_mode='Dx'"), 0);
    assert_eq!(number(&db, "SELECT SUM(play_count) FROM imported_play_counts"), 6);
    preview(&db, None).execute(&mut network).unwrap();
    assert_eq!(number(&db, "SELECT COUNT(*) FROM course_scores"), 2);
    assert_eq!(number(&db, "SELECT COUNT(*) FROM course_replays"), 1);
    assert_eq!(number(&db, "SELECT COUNT(*) FROM imported_play_counts"), 0);
}

#[test]
fn changed_preview_and_failed_purge_leave_history_and_queue_intact() {
    let (_dir, mut db, mut network) = profile();
    let (mut library, _, _, md5) = open_test_databases();
    let source = Connection::open_in_memory().unwrap();
    create_lr2_source(&source, &md5);
    import_lr2_scores(&source, ScoreImportKind::Lr2, &mut library, &mut db, 42).unwrap();
    let plan = preview(&db, None);
    db.conn()
        .execute_batch(
            "UPDATE score_history SET played_at=77;
          CREATE TRIGGER fail_import_cleanup BEFORE DELETE ON imported_key_press_counts
          BEGIN SELECT RAISE(ABORT,'rollback'); END;
          INSERT INTO imported_key_press_counts VALUES(1,1,1,2);",
        )
        .unwrap();
    let error = plan.execute(&mut network).unwrap_err();
    assert!(error.to_string().contains("changed"), "{error}");
    assert!(preview(&db, None).execute(&mut network).unwrap_err().to_string().contains("rollback"));
    assert!(network.pending_delete_local_score_ids().unwrap().is_empty());
    assert_eq!(number(&db, "SELECT COUNT(*) FROM score_history"), 1);
    assert_eq!(number(&db, "SELECT COUNT(*) FROM deleted_score_history_ids"), 0);
    assert_eq!(number(&db, "SELECT COUNT(*) FROM imported_play_counts"), 1);
    assert_eq!(number(&db, "SELECT ex_score FROM score_best"), 222);
}

#[test]
#[ignore = "requires BMZ_IMPORT_LIBRARY and BMZ_IMPORT_LR2, both opened read-only"]
fn real_lr2_rule_roundtrip() -> Result<()> {
    let registered =
        LibraryDatabase::open_read_only(Path::new(&std::env::var("BMZ_IMPORT_LIBRARY")?))?;
    let mut conn = Connection::open_in_memory()?;
    crate::storage::common::configure_connection(&conn)?;
    run_migrations(&mut conn, LIBRARY_MIGRATIONS)?;
    let mut library = LibraryDatabase::from_connection(conn);
    let (_dir, mut db, mut network) = profile();
    let mut request = ScoreImportRequest {
        path: std::env::var("BMZ_IMPORT_LR2")?.into(),
        kind: ScoreImportKind::Lr2,
        device_type: InputDeviceKind::Keyboard,
        replace_device_kind: false,
    };
    // Reparse only matching files, even if the registered library needs a rescan.
    let source = open_source(&request.path)?;
    let mut stmt = source.prepare("SELECT DISTINCT hash FROM score WHERE length(hash)=32")?;
    let mut parsed = 0;
    for key in stmt.query_map([], |r| r.get::<_, String>(0))? {
        let Some(sha) = registered.chart_sha256_by_md5(hex_to_hash(&key?)?)? else { continue };
        for chart in registered.list_charts_by_sha256(sha)? {
            if let Some(path) = registered.primary_chart_file_path(chart.chart_id)?
                && crate::storage::import::import_chart_file(
                    &mut library,
                    Path::new(&path),
                    None,
                    Some(0),
                    42,
                )
                .is_ok()
            {
                parsed += 1;
                break;
            }
        }
    }
    eprintln!("reparsed {parsed} matching charts");
    for kind in [ScoreImportKind::Lr2, ScoreImportKind::Lr2Native] {
        request.kind = kind;
        let report = import_scores(&request, &mut library, &mut db, 42)?;
        eprintln!("{kind:?} {}", report.summary());
        assert!(report.imported > 0);
    }
    let counts = preview(&db, Some(RuleMode::Lr2Oraja)).counts();
    assert_eq!(preview(&db, Some(RuleMode::Lr2)).counts(), counts);
    for rule in [Some(RuleMode::Lr2Oraja), None] {
        let start = std::time::Instant::now();
        let plan = preview(&db, rule);
        assert_eq!(plan.counts(), counts);
        assert!(plan.execute(&mut network)?.is_none());
        eprintln!("{rule:?} {counts:?} {:?}", start.elapsed());
        assert!(preview(&db, rule).is_empty());
    }
    for table in [
        "score_best",
        "score_history",
        "chart_select_counts",
        "imported_play_counts",
        "course_scores",
    ] {
        assert_eq!(number(&db, &format!("SELECT COUNT(*) FROM {table}")), 0);
    }
    assert_eq!(
        import_scores(&request, &mut library, &mut db, 43)?.imported as usize,
        counts.0 + counts.1
    );
    Ok(())
}
