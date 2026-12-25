use super::*;
use crate::storage::{
    migration::{migrate_network_db, migrate_score_db},
    network_db::NetworkDatabase,
    score_db::{
        ChartScoreDeleteScope, ScoreHistorySourceKey, ScoreHistorySourceRecord, ScoreInsertMode,
        delete_imports::ImportDeletion,
    },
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

fn failed(sha: [u8; 32]) -> ScoreRecord {
    imported_score_record(
        sha,
        10,
        ClearType::Failed,
        128,
        ScoreState {
            judges: JudgeCounts { fast_pgreat: 5, ..Default::default() },
            max_combo: 5,
            ghost: vec![1; 128],
            ..Default::default()
        },
        None,
        "Lr2",
        LnScorePolicy::ForceLn,
    )
}

#[test]
fn legacy_empty_rule_chart_deletion_matches_the_preview_and_preserves_other_rules() {
    let (_dir, mut db, _network) = profile();
    let mut record = failed([1; 32]);
    let key = ScoreKey::new(record.chart_sha256, record.ln_policy);
    let scope = ChartScoreDeleteScope::CurrentBucket(key);
    let lr2 = db.insert_score(&record).unwrap();
    record.rule_mode = "FutureRule".into();
    let unknown = db.insert_score(&record).unwrap();
    record.rule_mode.clear();
    record.score.max_combo = 80;
    record.replay_path = "legacy.rep".into();
    let legacy = db.insert_score(&record).unwrap();
    record.rule_mode = "Beatoraja".into();
    record.score.max_combo = 5;
    record.replay_path.clear();
    let current = db.insert_score(&record).unwrap();

    let preview = db.preview_chart_score_deletion(scope).unwrap();
    assert_eq!(preview.normal_history_ids, [legacy, current]);
    let result = db.delete_chart_scores(scope).unwrap();
    assert_eq!(result.deleted_history_ids, preview.normal_history_ids);
    assert_eq!(result.unreferenced_replay_paths, ["legacy.rep"]);
    assert_eq!(db.pending_deleted_score_history_ids().unwrap(), [legacy, current]);
    assert_eq!(number(&db, "SELECT max_combo FROM retained_player_max"), 80);
    assert_eq!(number(&db, "SELECT COUNT(*) FROM score_history"), 2);
    assert_eq!(db.existing_score_history_ids(&[lr2, unknown]).unwrap().len(), 2);
    assert!(!db.preview_chart_score_deletion(scope).unwrap().has_anything_to_delete());
}

#[test]
fn legacy_empty_rule_import_deletion_rebuilds_the_best_and_keeps_shared_ir_history() {
    let (_dir, mut db, mut network) = profile();
    let mut record = failed([1; 32]);
    record.rule_mode.clear();
    let key = ScoreKey::new(record.chart_sha256, record.ln_policy);
    let local = db.insert_score(&record).unwrap();
    record.source_kind = ScoreSourceKind::Beatoraja;
    record.score.judges.fast_pgreat = 30;
    let imported = db.insert_score(&record).unwrap();
    record.score.judges.fast_pgreat = 20;
    record.source_min_bp = Some(1);
    let shared = db.insert_score(&record).unwrap();
    db.attach_score_history_source(
        shared,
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
    record.rule_mode = "Dx".into();
    let dx = db.insert_score(&record).unwrap();
    let scope = Some(RuleMode::Beatoraja);
    let plan = preview(&db, scope);
    assert_eq!(plan.counts(), (2, 0));
    assert!(plan.execute(&mut network).unwrap().is_none());
    assert!(preview(&db, scope).is_empty());
    assert_eq!(db.existing_score_history_ids(&[local, shared, dx]).unwrap().len(), 3);
    assert_eq!(number(&db, "SELECT COUNT(*) FROM score_history WHERE rule_mode=''"), 2);
    assert_eq!(number(&db, "SELECT COUNT(source_min_bp) FROM score_history WHERE rule_mode=''"), 0);
    assert_eq!(db.best_ex_score(key).unwrap(), Some(40));
    assert!(network.is_local_score_deleted(imported).unwrap());
    assert!(!network.is_local_score_deleted(shared).unwrap());
    record.rule_mode = "Beatoraja".into();
    assert!(db.has_same_score_from_source(&record).unwrap());
}

#[test]
fn legacy_empty_rule_reimport_restores_the_original_ir_key() {
    let (_dir, mut db, mut network) = profile();
    let (library, _, sha, _) = open_test_databases();
    let source = Connection::open_in_memory().unwrap();
    create_beatoraja_source(&source, &sha, 100, 0);
    import_beatoraja_scores(&source, ScoreImportKind::Beatoraja, &library, &mut db, 42).unwrap();
    let old = number(&db, "SELECT id FROM score_history");
    let key = db.ir_submission_idempotency_key_for_history(old).unwrap();
    db.conn().execute("UPDATE score_history SET rule_mode=''", []).unwrap();
    preview(&db, Some(RuleMode::Beatoraja)).execute(&mut network).unwrap();
    import_beatoraja_scores(&source, ScoreImportKind::Beatoraja, &library, &mut db, 43).unwrap();
    let new = number(&db, "SELECT id FROM score_history WHERE rule_mode='Beatoraja'");
    assert_ne!(new, old);
    assert_eq!(db.ir_submission_idempotency_key_for_history(new).unwrap(), key);
}

#[test]
fn v53_infers_assists_from_counts_without_copying_recorded_lamps() {
    let mut conn = Connection::open_in_memory().unwrap();
    crate::storage::common::configure_connection(&conn).unwrap();
    let before = SCORE_MIGRATIONS.partition_point(|m| m.version < 53);
    run_migrations(&mut conn, &SCORE_MIGRATIONS[..before]).unwrap();
    let mut db = ScoreDatabase::from_connection(conn);
    let mut local = failed([1; 32]);
    local.clear_type = ClearType::Easy;
    local.rule_mode.clear();
    let id = db.insert_score(&local).unwrap();
    local.clear_type = ClearType::Failed;
    db.update_score_clear_only(&local).unwrap();
    local.chart_sha256 = [2; 32];
    local.clear_type = ClearType::LightAssistEasy;
    db.update_score_clear_only(&local).unwrap();
    db.conn().execute("DELETE FROM score_unrecorded_plays", []).unwrap();
    crate::storage::migration::run_score_migrations(db.conn_mut()).unwrap();
    db.purge_score_history_ids_and_rebuild(&[id]).unwrap();
    assert_eq!(
        number(&db, "SELECT COUNT(*) FROM score_best WHERE clear_type='Failed' AND clear_count=0"),
        1
    );
    assert_eq!(
        number(&db, "SELECT COUNT(*) FROM assisted_best WHERE clear_type='LightAssistEasy'"),
        1
    );
}

#[test]
fn assisted_metadata_and_legacy_rule_ghost_follow_their_own_bests() {
    let (_dir, mut db, mut network) = profile();
    let mut local = failed([1; 32]);
    local.rule_mode.clear();
    db.insert_score(&local).unwrap();
    local.rule_mode = "Beatoraja".into();
    local.score.ghost = vec![2; 128];
    db.insert_score(&local).unwrap();
    assert_eq!(number(&db, "SELECT COUNT(*) FROM surviving_ghost"), 1);
    let mut other = failed([2; 32]);
    db.update_score_clear_only(&other).unwrap();
    for record in [&local, &other] {
        let mut imported = record.clone();
        imported.source_kind = ScoreSourceKind::Lr2;
        imported.clear_type = ClearType::Hard;
        imported.score.judges.fast_pgreat = 20;
        db.insert_score(&imported).unwrap();
    }
    other.clear_type = ClearType::AssistEasy;
    other.played_at = 321;
    other.device_type = InputDeviceKind::Controller;
    db.update_score_clear_only(&other).unwrap();
    preview(&db, None).execute(&mut network).unwrap();
    let key = ScoreKey::new(local.chart_sha256, LnScorePolicy::ForceLn);
    assert_eq!(db.best_ghost(key, 128).unwrap(), Some(vec![1; 128]));
    assert_eq!(
        number(
            &db,
            "SELECT COUNT(*) FROM score_best WHERE clear_type='AssistEasy' AND played_at=321 AND device_type='controller'"
        ),
        1
    );
}

#[test]
fn v53_migrates_a_masked_assist_and_a_deleted_course_stage() {
    let mut conn = Connection::open_in_memory().unwrap();
    crate::storage::common::configure_connection(&conn).unwrap();
    let before = SCORE_MIGRATIONS.partition_point(|m| m.version < 53);
    run_migrations(&mut conn, &SCORE_MIGRATIONS[..before]).unwrap();
    let mut db = ScoreDatabase::from_connection(conn);
    let mut local = failed([1; 32]);
    db.insert_score(&local).unwrap();
    local.clear_type = ClearType::LightAssistEasy;
    db.update_score_clear_only(&local).unwrap();
    let mut ext = local.clone();
    ext.source_kind = ScoreSourceKind::Lr2;
    ext.clear_type = ClearType::Hard;
    let masked = db.insert_score(&ext).unwrap();

    db.conn().execute_batch("INSERT INTO course_scores (course_hash,title,ex_score,max_ex_score,clear_type,gauge_type,
        gauge_value,max_combo,bp,course_failed,course_clear,trophies_json,played_at)
        VALUES ('local','Course',500,600,'Normal','Normal',80.0,100,10,0,1,'[]',900)").unwrap();
    local.chart_sha256 = [2; 32];
    local.clear_type = ClearType::FullCombo;
    let stage = db.insert_score_with_mode(&local, ScoreInsertMode::CourseStage).unwrap();
    db.conn().execute("UPDATE score_history SET course_score_id=1 WHERE id=?1", [stage]).unwrap();
    db.conn()
        .execute("DELETE FROM score_best WHERE chart_sha256=?1", [hash_to_hex(&local.chart_sha256)])
        .unwrap();
    local.clear_type = ClearType::LightAssistEasy;
    db.update_score_clear_only(&local).unwrap();
    db.update_score_clear_only(&local).unwrap();
    ext.clear_type = ClearType::FullCombo;
    ext.chart_sha256 = local.chart_sha256;
    let hidden = db.insert_score(&ext).unwrap();
    crate::storage::migration::run_score_migrations(db.conn_mut()).unwrap();
    db.purge_score_history_ids_and_rebuild(&[masked, hidden]).unwrap();
    assert_eq!(number(&db, "SELECT COUNT(*) FROM score_best"), 2);
    assert_eq!(
        number(
            &db,
            "SELECT COUNT(*) FROM score_best WHERE clear_type='LightAssistEasy' AND play_count=2 AND clear_count=2 AND ex_score=0"
        ),
        1
    );
    assert_eq!(
        number(
            &db,
            "SELECT COUNT(*) FROM score_best WHERE clear_type='LightAssistEasy' AND play_count=2 AND clear_count=1"
        ),
        1
    );
}

#[test]
fn downloaded_copy_before_file_reimport_reuses_the_same_history() {
    let (_dir, mut db, mut network) = profile();
    let (library, _, sha, _) = open_test_databases();
    let source = Connection::open_in_memory().unwrap();
    create_beatoraja_source(&source, &sha, 100, 0);
    import_beatoraja_scores(&source, ScoreImportKind::Beatoraja, &library, &mut db, 42).unwrap();
    let old = number(&db, "SELECT id FROM score_history");
    let key = db.ir_submission_idempotency_key_for_history(old).unwrap();
    preview(&db, None).execute(&mut network).unwrap();
    let mut remote = imported_score_record(
        sha,
        100,
        beatoraja_clear_type(7),
        128,
        ScoreState {
            judges: JudgeCounts {
                fast_pgreat: 100,
                slow_pgreat: 10,
                fast_great: 5,
                slow_great: 3,
                fast_good: 2,
                slow_good: 1,
                fast_bad: 2,
                slow_bad: 1,
                fast_poor: 3,
                slow_poor: 1,
                fast_empty_poor: 3,
                slow_empty_poor: 1,
            },
            max_combo: 80,
            ..Default::default()
        },
        Some(456),
        "Beatoraja",
        LnScorePolicy::ForceLn,
    );
    remote.seed_scheme = crate::storage::replay::SEED_SCHEME_BEATORAJA_24BIT_V1.to_string();
    remote.source_kind = ScoreSourceKind::Beatoraja;
    remote.gauge_value = None;
    remote.gauge_option = "HARD".to_string();
    db.insert_downloaded_score(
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
        Some(&key),
    )
    .unwrap();
    let result =
        import_beatoraja_scores(&source, ScoreImportKind::Beatoraja, &library, &mut db, 43)
            .unwrap();
    assert_eq!((result.imported, result.corrected), (0, 1));
    assert_eq!(number(&db, "SELECT COUNT(*) FROM score_history"), 1);
    assert_eq!(preview(&db, None).counts(), (1, 0));
}

#[test]
fn v53_corrects_lr2_empty_poors_before_removing_imports() {
    let mut conn = Connection::open_in_memory().unwrap();
    crate::storage::common::configure_connection(&conn).unwrap();
    let before = SCORE_MIGRATIONS.partition_point(|m| m.version < 53);
    run_migrations(&mut conn, &SCORE_MIGRATIONS[..before]).unwrap();
    let mut db = ScoreDatabase::from_connection(conn);
    let mut local = failed([1; 32]);
    local.score.judges.fast_empty_poor = 5;
    local.double_option = DoubleOptionScoreBucket::BattleAutoScratch;
    db.insert_score(&local).unwrap();
    db.conn().execute("UPDATE score_history SET normal_best_eligible=0", []).unwrap();
    let mut external = failed([2; 32]);
    external.source_kind = ScoreSourceKind::Lr2;
    external.score.judges.fast_empty_poor = 3;
    let id = db.insert_score(&external).unwrap();
    db.conn().execute("UPDATE player_stats SET fast_poor=3,fast_empty_poor=5", []).unwrap();
    crate::storage::migration::run_score_migrations(db.conn_mut()).unwrap();
    db.purge_score_history_ids_and_rebuild(&[id]).unwrap();
    let stats = db.player_stats().unwrap();
    assert_eq!((stats.play_count, stats.fast_poor, stats.fast_empty_poor), (1, 0, 5));
}

#[test]
fn assisted_lamps_ghost_and_combo_survive_in_either_order() {
    for local_first in [true, false] {
        let (_dir, mut db, mut network) = profile();
        let (mut library, _, sha, md5) = open_test_databases();
        let source = Connection::open_in_memory().unwrap();
        create_lr2_source(&source, &md5);
        let key = ScoreKey::new(sha, LnScorePolicy::ForceLn).with_rule_mode(RuleMode::Lr2);
        let mut local = failed(sha);
        for local_step in [local_first, !local_first] {
            if local_step {
                db.insert_score(&local).unwrap();
                local.clear_type = ClearType::AssistEasy;
                local.score.max_combo = 7;
                local.gauge_value = None;
                db.update_score_clear_only(&local).unwrap();
            } else {
                import_lr2_scores(&source, ScoreImportKind::Lr2Native, &mut library, &mut db, 42)
                    .unwrap();
            }
        }
        assert_eq!(db.best_ghost(key, 128).unwrap(), None);
        preview(&db, None).execute(&mut network).unwrap();
        let best = db.best_scores_for_charts(&[key]).unwrap().remove(0);
        assert_eq!(
            (best.clear_type.as_str(), best.ex_score, best.play_count, best.clear_count),
            ("AssistEasy", 10, 2, 1)
        );
        assert_eq!(db.best_ghost(key, 128).unwrap(), Some(vec![1; 128]));
        let stats = db.player_stats().unwrap();
        assert_eq!(
            (stats.play_count, stats.clear_count, stats.max_combo, stats.fast_pgreat),
            (2, 1, 7, 10)
        );

        db.delete_chart_scores(ChartScoreDeleteScope::CurrentBucket(key)).unwrap();
        db.update_score_clear_only(&failed(sha)).unwrap();
        import_lr2_scores(&source, ScoreImportKind::Lr2Native, &mut library, &mut db, 43).unwrap();
        preview(&db, Some(RuleMode::Lr2)).execute(&mut network).unwrap();
        let best = db.best_scores_for_charts(&[key]).unwrap().remove(0);
        assert_eq!((best.clear_type.as_str(), best.play_count, best.clear_count), ("Failed", 1, 0));
        assert_eq!(db.player_stats().unwrap().max_combo, 7);
    }
}

#[test]
fn repeated_chart_deletion_and_rule_cleanup_do_not_inflate_totals() {
    for with_totals in [false, true] {
        let (_dir, mut db, mut network) = profile();
        let (mut library, _, sha, md5) = open_test_databases();
        let source = Connection::open_in_memory().unwrap();
        create_lr2_source(&source, &md5);
        if with_totals {
            source.execute_batch("CREATE TABLE player AS SELECT 20 playcount,10 clear,10 fail,60 playtime,99 maxcombo,100 perfect,20 great,1 good,2 bad,3 poor;").unwrap();
        }
        let key = ScoreKey::new(sha, LnScorePolicy::ForceLn).with_rule_mode(RuleMode::Lr2);
        db.insert_score(&failed(sha)).unwrap();
        let mut previous = None;
        for cycle in 0..3 {
            for kind in [ScoreImportKind::Lr2Native, ScoreImportKind::Lr2] {
                import_lr2_scores(&source, kind, &mut library, &mut db, 42 + cycle).unwrap();
                let stats = db.player_stats().unwrap();
                assert_eq!(stats.play_count, if with_totals { 21 } else { 2 });
                if let Some(ref prev) = previous {
                    assert_eq!(&stats, prev);
                }
                previous = Some(stats);
            }
            if cycle == 1 {
                // Downloaded LR2 records lack the synthesized file gauge value.
                db.conn().execute("UPDATE score_history SET gauge_value=NULL, gauge_option=gauge_type WHERE rule_mode='Lr2Oraja'",[]).unwrap();
                assert_eq!(&db.player_stats().unwrap(), previous.as_ref().unwrap());
            }
            preview(&db, Some(RuleMode::Lr2Oraja)).execute(&mut network).unwrap();
            assert_eq!(db.player_stats().unwrap(), previous.take().unwrap());
            db.delete_chart_scores(if cycle == 0 {
                ChartScoreDeleteScope::CurrentBucket(key)
            } else {
                ChartScoreDeleteScope::AllBuckets { chart_sha256: sha }
            })
            .unwrap();
            let stats = db.player_stats().unwrap();
            assert_eq!(
                (stats.play_count, stats.fast_pgreat),
                if with_totals { (21, 105) } else { (1, 5) }
            );
        }
    }
}

#[test]
fn hidden_course_stage_does_not_reappear_after_cleanup() {
    let (_dir, mut db, mut network) = profile();
    let (mut library, _, sha, md5) = open_test_databases();
    let mut local = failed(sha);
    local.clear_type = ClearType::FullCombo;
    let id = db.insert_score_with_mode(&local, ScoreInsertMode::CourseStage).unwrap();
    db.conn().execute_batch("INSERT INTO course_scores (course_hash,title,ex_score,max_ex_score,clear_type,gauge_type,
        gauge_value,max_combo,bp,course_failed,course_clear,trophies_json,played_at)
        VALUES ('local','Course',500,600,'Normal','Normal',80.0,100,10,0,1,'[]',900)").unwrap();
    db.conn().execute("UPDATE score_history SET course_score_id=1 WHERE id=?1", [id]).unwrap();
    db.delete_chart_scores(ChartScoreDeleteScope::AllBuckets { chart_sha256: sha }).unwrap();
    let source = Connection::open_in_memory().unwrap();
    create_lr2_source(&source, &md5);
    import_lr2_scores(&source, ScoreImportKind::Lr2Native, &mut library, &mut db, 42).unwrap();
    preview(&db, None).execute(&mut network).unwrap();
    assert_eq!(number(&db, "SELECT COUNT(*) FROM score_best"), 0);
    assert_eq!(number(&db, "SELECT COUNT(*) FROM score_history WHERE course_score_id=1"), 1);
    assert_eq!(db.player_stats().unwrap().play_count, 1);
}

#[test]
fn shared_ir_history_loses_only_the_file_snapshot() {
    let (_dir, mut db, mut network) = profile();
    let (library, _, sha, _) = open_test_databases();
    let source = Connection::open_in_memory().unwrap();
    create_beatoraja_source(&source, &sha, 100, 0);
    source
        .execute_batch(
            "ALTER TABLE score ADD COLUMN playcount INTEGER DEFAULT 55;
        ALTER TABLE score ADD COLUMN clearcount INTEGER DEFAULT 15",
        )
        .unwrap();
    let key = ScoreKey::new(sha, LnScorePolicy::ForceLn);
    for rule in [Some(RuleMode::Beatoraja), None] {
        import_beatoraja_scores(&source, ScoreImportKind::Beatoraja, &library, &mut db, 42)
            .unwrap();
        let id = number(&db, "SELECT id FROM score_history");
        db.attach_score_history_source(
            id,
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
        let counts = |db: &ScoreDatabase| {
            let best = db.best_scores_for_charts(&[key]).unwrap().remove(0);
            (best.play_count, best.clear_count)
        };
        assert_eq!(counts(&db), (55, 15));
        assert_eq!(number(&db, "SELECT bp FROM score_best"), 2);
        let plan = preview(&db, rule);
        assert_eq!(plan.counts(), (1, 0));
        plan.execute(&mut network).unwrap();
        assert_eq!(counts(&db), (1, 1));
        assert_eq!(
            number(&db, "SELECT bp FROM score_best"),
            number(&db, "SELECT bp FROM score_history")
        );
        assert_eq!(number(&db, "SELECT COUNT(source_min_bp) FROM score_history"), 0);
        assert_eq!(
            number(&db, "SELECT COUNT(*) FROM score_history_sources WHERE source='bmz_ir'"),
            1
        );
        assert!(!network.is_local_score_deleted(id).unwrap());
        assert!(preview(&db, rule).is_empty());
    }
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
