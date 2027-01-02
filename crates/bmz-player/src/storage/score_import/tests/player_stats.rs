use super::*;

pub(super) fn add_player_table(conn: &Connection) {
    conn.execute_batch(
        "CREATE TABLE player (
            date INTEGER PRIMARY KEY, playcount INTEGER, clear INTEGER,
            epg INTEGER, lpg INTEGER, egr INTEGER, lgr INTEGER, egd INTEGER, lgd INTEGER,
            ebd INTEGER, lbd INTEGER, epr INTEGER, lpr INTEGER, ems INTEGER, lms INTEGER,
            playtime INTEGER, maxcombo INTEGER
        );
        INSERT INTO player VALUES (100, 50, 25, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 500, 10),
                                  (200, 7948, 4458, 101, 202, 303, 404, 505, 606,
                                   707, 808, 909, 1010, 1111, 1212, 913342, 250);",
    )
    .unwrap();
}

fn imported_battle_snapshot_with_covered_log(logs_first: bool) -> (ScoreDatabase, [ScoreKey; 2]) {
    let (library, mut db, sha, _) = open_test_databases();
    let score = Connection::open_in_memory().unwrap();
    create_beatoraja_source(&score, &sha, 1_700_000_010, 0);
    score
        .execute_batch(
            "ALTER TABLE score ADD COLUMN playcount INTEGER DEFAULT 5;
        ALTER TABLE score ADD COLUMN clearcount INTEGER DEFAULT 4;
        UPDATE score SET option=200",
        )
        .unwrap();
    let log = Connection::open_in_memory().unwrap();
    create_beatoraja_source(&log, &sha, 1_700_000_000, 0);
    log.execute_batch("UPDATE score SET option=100; ALTER TABLE score RENAME TO scoredatalog")
        .unwrap();
    let import = |source: &Connection, db: &mut ScoreDatabase| {
        import_beatoraja_scores(source, ScoreImportKind::Beatoraja, &library, db, 42).unwrap()
    };
    for source in if logs_first { [&log, &score] } else { [&score, &log] } {
        assert_eq!(import(source, &mut db).imported, 1);
    }
    let keys = [DoubleOptionScoreBucket::Off, DoubleOptionScoreBucket::Battle].map(|bucket| {
        ScoreKey::with_options(sha, LnScorePolicy::ForceLn, bucket, RuleMode::Beatoraja)
    });
    (db, keys)
}

fn select_counts(db: &ScoreDatabase, keys: &[ScoreKey]) -> Vec<(u32, u32)> {
    db.best_scores_for_charts(keys)
        .unwrap()
        .into_iter()
        .map(|best| (best.play_count, best.clear_count))
        .collect()
}

#[test]
fn deletion_previews_use_the_reimported_play_count_and_real_history_size() {
    use crate::paths::ProfilePaths;
    use crate::storage::score_db::{ChartScoreDeleteScope, ChartScoreDeletion};

    let (library, _, sha, _) = open_test_databases();
    let temp = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::from_root(temp.path().to_owned());
    paths.ensure_dirs().unwrap();
    crate::storage::migration::migrate_score_db(&paths.score_db).unwrap();
    let mut db = ScoreDatabase::open(&paths.score_db).unwrap();
    let source = Connection::open_in_memory().unwrap();
    create_beatoraja_source(&source, &sha, 1_700_000_010, 0);
    source
        .execute_batch(
            "ALTER TABLE score ADD COLUMN playcount INTEGER;
         ALTER TABLE score ADD COLUMN clearcount INTEGER DEFAULT 4",
        )
        .unwrap();
    let key = ScoreKey::new(sha, LnScorePolicy::ForceLn);
    for plays in [5, 99] {
        source.execute("UPDATE score SET playcount=?1", [plays]).unwrap();
        import_beatoraja_scores(&source, ScoreImportKind::Beatoraja, &library, &mut db, 42)
            .unwrap();
        let plan = ChartScoreDeletion::preview(&paths, key).unwrap();
        assert_eq!(select_counts(&db, &[key]), [(plays, 4)]);
        for preview in [plan.current, plan.all] {
            assert_eq!(preview.total_play_count, plays);
            assert_eq!(preview.normal_history_count, 1);
        }
    }
    // A missing count must not hide the best or prevent its deletion.
    db.conn().execute_batch("DELETE FROM chart_select_counts").unwrap();
    let preview =
        db.preview_chart_score_deletion(ChartScoreDeleteScope::CurrentBucket(key)).unwrap();
    assert_eq!(preview.best_bucket_count, 1);
    assert_eq!(preview.total_play_count, 1);
    // A profile that predates the count cache can still be browsed.
    db.conn().execute_batch("DROP TABLE chart_select_counts").unwrap();
    for scope in [
        ChartScoreDeleteScope::CurrentBucket(key),
        ChartScoreDeleteScope::AllBuckets { chart_sha256: sha },
    ] {
        assert_eq!(db.preview_chart_score_deletion(scope).unwrap().total_play_count, 1);
    }
}

#[test]
fn deletion_previews_count_covered_plays_once_across_double_options() {
    use crate::storage::score_db::ChartScoreDeleteScope::{AllBuckets, CurrentBucket};

    for logs_first in [false, true] {
        let (db, [off, battle]) = imported_battle_snapshot_with_covered_log(logs_first);
        for (scope, plays, rows) in [
            (CurrentBucket(off), 1, 1),
            (CurrentBucket(battle), 4, 1),
            (AllBuckets { chart_sha256: off.chart_sha256 }, 5, 2),
        ] {
            let preview = db.preview_chart_score_deletion(scope).unwrap();
            assert_eq!(preview.total_play_count, plays);
            assert_eq!(preview.normal_history_count, rows);
        }
    }
}

#[test]
fn deleting_one_bucket_reassigns_covered_plays_to_the_remaining_snapshot() {
    use crate::storage::score_db::ChartScoreDeleteScope;

    for logs_first in [false, true] {
        let (mut db, [off, battle]) = imported_battle_snapshot_with_covered_log(logs_first);
        assert_eq!(select_counts(&db, &[battle]), [(4, 3)]);
        db.delete_chart_scores(ChartScoreDeleteScope::CurrentBucket(off)).unwrap();
        assert!(db.best_scores_for_charts(&[off]).unwrap().is_empty());
        assert_eq!(select_counts(&db, &[battle]), [(5, 4)]);
    }
}

#[test]
fn covered_dp_log_keeps_its_play_in_select_and_uses_one_play_from_the_snapshot() {
    for logs_first in [false, true] {
        let (mut db, keys) = imported_battle_snapshot_with_covered_log(logs_first);
        let sha = keys[0].chart_sha256;
        assert_eq!(select_counts(&db, &keys), [(1, 1), (4, 3)]);
        assert_eq!(
            db.top_played_chart_hashes(RuleMode::Beatoraja, 1).unwrap().0,
            [hash_to_hex(&sha)]
        );
        assert_eq!(
            db.scored_chart_hashes(RuleMode::Beatoraja, true, None::<fn(&str) -> bool>).unwrap(),
            [hash_to_hex(&sha)]
        );
        // Upgrade an existing v43 profile without reading the external DB again.
        db.conn_mut().execute_batch("DROP TRIGGER chart_counts_insert; DROP TRIGGER chart_counts_update;
            DROP TRIGGER chart_counts_delete; DROP TABLE chart_select_counts; PRAGMA user_version=43").unwrap();
        replay_legacy_score_migrations(db.conn_mut()).unwrap();
        let version: i32 =
            db.conn().pragma_query_value(None, "user_version", |row| row.get(0)).unwrap();
        assert_eq!(version, SCORE_DB_VERSION);
        assert_eq!(select_counts(&db, &keys), [(1, 1), (4, 3)]);
        let log_id: i64 = db
            .conn()
            .query_row("SELECT id FROM score_history WHERE double_option='Off'", [], |r| r.get(0))
            .unwrap();
        db.purge_score_history_ids_and_rebuild(&[log_id]).unwrap();
        assert_eq!(select_counts(&db, &keys), [(5, 4)]);
    }
}

#[test]
fn lr2_destinations_keep_independent_counts_and_share_one_player_total() {
    for first in [ScoreImportKind::Lr2Native, ScoreImportKind::Lr2] {
        let (mut library, mut db, sha, md5) = open_test_databases();
        let source = Connection::open_in_memory().unwrap();
        create_lr2_source(&source, &md5);
        source.execute_batch("CREATE TABLE player AS SELECT 20 playcount, 10 clear, 10 fail, 60 playtime, 99 maxcombo, 100 perfect, 20 great, 1 good, 2 bad, 3 poor;").unwrap();
        let second = if first == ScoreImportKind::Lr2 {
            ScoreImportKind::Lr2Native
        } else {
            ScoreImportKind::Lr2
        };
        for (kind, plays) in [(first, 5), (second, 8)] {
            source.execute("UPDATE score SET playcount=?1", [plays]).unwrap();
            for expected in [1, 0] {
                let report = import_lr2_scores(&source, kind, &mut library, &mut db, 42).unwrap();
                assert_eq!(report.imported, expected);
            }
        }
        assert_eq!(db.player_stats().unwrap().play_count, 20);
        for (kind, plays) in [(first, 5), (second, 8)] {
            let key =
                ScoreKey::new(sha, LnScorePolicy::ForceLn).with_rule_mode(kind.rule_mode_enum());
            let best = db.best_scores_for_charts(&[key]).unwrap().remove(0);
            assert_eq!((best.play_count, best.clear_count), (plays, 1));
        }
    }
}

#[test]
fn invalid_chart_counts_preserve_the_score_and_last_valid_snapshot() {
    for kind in [ScoreImportKind::Lr2, ScoreImportKind::Beatoraja] {
        let (mut library, mut db, sha, md5) = open_test_databases();
        let source = Connection::open_in_memory().unwrap();
        if kind == ScoreImportKind::Lr2 {
            create_lr2_source(&source, &md5);
        } else {
            create_beatoraja_source(&source, &sha, 1_700_000_000, 0);
            source
                .execute_batch(
                    "ALTER TABLE score ADD COLUMN playcount INTEGER;
                ALTER TABLE score ADD COLUMN clearcount INTEGER",
                )
                .unwrap();
        }
        for (plays, clears, expected) in [(2, 3, (1, 1)), (5, 4, (5, 4)), (1, 3, (5, 4))] {
            source
                .execute("UPDATE score SET playcount=?1, clearcount=?2", [plays, clears])
                .unwrap();
            let report = if kind == ScoreImportKind::Lr2 {
                import_lr2_scores(&source, kind, &mut library, &mut db, 42).unwrap()
            } else {
                import_beatoraja_scores(&source, kind, &library, &mut db, 42).unwrap()
            };
            assert_eq!(report.failed, 0);
            let key =
                ScoreKey::new(sha, LnScorePolicy::ForceLn).with_rule_mode(kind.rule_mode_enum());
            let best = db.best_scores_for_charts(&[key]).unwrap().remove(0);
            assert!(best.ex_score > 0);
            assert_eq!((best.play_count, best.clear_count), expected);
        }
    }
}

#[test]
fn chart_counts_replace_covered_logs_in_either_import_order_and_keep_local_plays() {
    for logs_first in [false, true] {
        let (library, mut db, sha, _) = open_test_databases();
        let score = Connection::open_in_memory().unwrap();
        create_beatoraja_source(&score, &sha, 1_700_000_010, 0);
        score
            .execute_batch(
                "ALTER TABLE score ADD COLUMN playcount INTEGER DEFAULT 6;
            ALTER TABLE score ADD COLUMN clearcount INTEGER DEFAULT 1",
            )
            .unwrap();
        let logs = Connection::open_in_memory().unwrap();
        create_beatoraja_source(&logs, &sha, 1_700_000_000, 0);
        create_beatoraja_source(&logs, &sha, 1_700_000_020, 0);
        create_beatoraja_source(&logs, &sha, 1_700_000_005, 1);
        logs.execute_batch(
            "UPDATE score SET combo=10 WHERE date=1700000000;
            UPDATE score SET combo=20 WHERE date=1700000020;
            UPDATE score SET combo=30 WHERE mode=1;
            ALTER TABLE score RENAME TO scoredatalog",
        )
        .unwrap();
        let kind = ScoreImportKind::Beatoraja;
        let local = imported_score_record(
            sha,
            1_700_000_030,
            ClearType::Hard,
            128,
            ScoreState::default(),
            None,
            "Beatoraja",
            LnScorePolicy::ForceLn,
        );
        db.insert_score(&local).unwrap();
        db.update_score_clear_only(&local).unwrap();
        let sources = if logs_first { [&logs, &score] } else { [&score, &logs] };
        for source in sources {
            assert_eq!(
                import_beatoraja_scores(source, kind, &library, &mut db, 42).unwrap().failed,
                0
            );
        }
        let counts = |db: &ScoreDatabase| {
            let key =
                ScoreKey::new(sha, LnScorePolicy::ForceLn).with_rule_mode(kind.rule_mode_enum());
            let best = db.best_scores_for_charts(&[key]).unwrap().remove(0);
            (best.play_count, best.clear_count)
        };
        // The older log for mode 1 resolves to the same BMZ key, but is not covered by mode 0.
        assert_eq!(counts(&db), (10, 5)); // six source plays, two uncovered logs, two local plays
        score.execute("UPDATE score SET playcount=8, clearcount=3, date=1700000025", []).unwrap();
        let report = import_beatoraja_scores(&score, kind, &library, &mut db, 43).unwrap();
        assert_eq!((report.imported, report.corrected), (0, 1));
        assert_eq!(counts(&db), (11, 6));
        let (_, top_count) = db.top_played_chart_hashes(kind.rule_mode_enum(), 0).unwrap();
        assert_eq!(top_count, Some(11));
        assert_eq!(
            import_beatoraja_scores(&score, kind, &library, &mut db, 44).unwrap().skipped,
            1
        );
        assert_eq!(counts(&db), (11, 6));
        assert_eq!(
            db.conn()
                .query_row("SELECT COUNT(*) FROM score_history", [], |r| r.get::<_, u32>(0))
                .unwrap(),
            5
        );
        let aggregate_id = db
            .conn()
            .query_row("SELECT chart_history_id FROM imported_play_counts", [], |r| r.get(0))
            .unwrap();
        let mut remote = local;
        remote.source_kind = ScoreSourceKind::Beatoraja;
        remote.played_at = 1_600_000_000;
        db.insert_score_with_source(
            &remote,
            &crate::storage::score_db::ScoreHistorySourceRecord {
                key: crate::storage::score_db::ScoreHistorySourceKey {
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
        assert_eq!(counts(&db), (12, 7));
        db.purge_score_history_ids_and_rebuild(&[aggregate_id]).unwrap();
        assert_eq!(counts(&db), (6, 6)); // three logs, two native plays and the IR import
    }
}

#[test]
fn profile_totals_replace_old_import_counts_and_keep_bmz_plays() {
    let (mut library, mut db, sha256, _) = open_test_databases();
    let temp = crate::test_dir::TestDir::new("external-score");
    let source = Connection::open(&*temp).unwrap();
    create_beatoraja_source(&source, &sha256, 1_700_000_000, 0);
    let mut request = ScoreImportRequest {
        path: temp.to_path_buf(),
        kind: ScoreImportKind::Beatoraja,
        device_type: InputDeviceKind::Keyboard,
        replace_device_kind: false,
    };
    let mut local = imported_score_record(
        sha256,
        300,
        ClearType::Hard,
        128,
        ScoreState {
            judges: JudgeCounts {
                fast_pgreat: 8,
                slow_great: 6,
                slow_bad: 2,
                ..Default::default()
            },
            max_combo: 16,
            ..Default::default()
        },
        None,
        "Beatoraja",
        LnScorePolicy::ForceLn,
    );
    local.playtime_seconds = 90;
    let local_history_id = db.insert_score(&local).unwrap();
    local.playtime_seconds = 60;
    local.clear_type = ClearType::Failed;
    db.update_score_clear_only(&local).unwrap();

    // A previous BMZ version counted the best snapshot as one play. Legacy
    // score-only sources still use that behavior until totals are available.
    let initial_import = import_scores(&request, &mut library, &mut db, 400).unwrap();
    assert_eq!(initial_import.imported, 1);
    assert!(!initial_import.player_stats_imported);
    let previous_stats = db.player_stats().unwrap();
    assert_eq!((previous_stats.play_count, previous_stats.clear_count), (3, 2));
    db.conn_mut()
        .execute_batch("DROP TABLE imported_player_stats; PRAGMA user_version = 36;")
        .unwrap();
    replay_legacy_score_migrations(db.conn_mut()).unwrap();
    assert_eq!(db.player_stats().unwrap(), previous_stats);

    add_player_table(&source);
    let report = import_scores(&request, &mut library, &mut db, 401).unwrap();
    assert!(report.player_stats_imported);
    assert!(!report.has_errors());
    assert_eq!(report.imported, 0);
    let expected = PlayerStats {
        play_count: 7950,
        clear_count: 4459,
        playtime_seconds: 913492,
        max_combo: 250,
        fast_pgreat: 117,
        slow_pgreat: 202,
        fast_great: 303,
        slow_great: 416,
        fast_good: 505,
        slow_good: 606,
        fast_bad: 707,
        slow_bad: 812,
        fast_poor: 909,
        slow_poor: 1010,
        fast_empty_poor: 1111,
        slow_empty_poor: 1212,
        updated_at: previous_stats.updated_at,
    };
    assert_eq!(db.player_stats().unwrap(), expected);

    // Switching the ruleset on the same source can add a per-chart score in
    // the other bucket, but it still represents the same cumulative baseline.
    request.kind = ScoreImportKind::Lr2Oraja;
    let report = import_scores(&request, &mut library, &mut db, 402).unwrap();
    assert_eq!(report.imported, 1);
    assert!(report.player_stats_imported);
    assert_eq!(db.player_stats().unwrap(), expected);

    // The same date is overwritten as the source records more plays that day.
    source.execute(
        "UPDATE player SET playcount = 7949, playtime = playtime + 30, epg = epg + 2 WHERE date = 200",
        [],
    ).unwrap();
    let report = import_scores(&request, &mut library, &mut db, 403).unwrap();
    assert!(report.player_stats_imported);
    let updated =
        PlayerStats { play_count: 7951, playtime_seconds: 913522, fast_pgreat: 119, ..expected };
    assert_eq!(db.player_stats().unwrap(), updated);
    import_scores(&request, &mut library, &mut db, 404).unwrap();
    assert_eq!(db.player_stats().unwrap(), updated);

    let imported_ids: Vec<_> = db
        .recent_history(10, 0)
        .unwrap()
        .into_iter()
        .filter(|row| row.source_kind != ScoreSourceKind::Local)
        .map(|row| row.id)
        .collect();
    assert_eq!(imported_ids.len(), 2);
    db.purge_score_history_ids_and_rebuild(&imported_ids).unwrap();
    let after_cleanup = db.player_stats().unwrap();
    assert_eq!(after_cleanup, updated);
    assert_eq!(db.recent_history(10, 0).unwrap()[0].id, local_history_id);

    local.played_at = 500;
    local.playtime_seconds = 45;
    local.clear_type = ClearType::Hard;
    db.insert_score(&local).unwrap();
    let after_play = db.player_stats().unwrap();
    assert_eq!((after_play.play_count, after_play.clear_count), (7952, 4460));
    assert_eq!(after_play.playtime_seconds, 913567);
    assert_eq!(after_play.fast_pgreat, 127);
}

#[test]
fn totals_import_even_without_a_matching_chart_and_invalid_source_keeps_previous_totals() {
    let (library, mut db, _, _) = open_test_databases();
    let source = Connection::open_in_memory().unwrap();
    create_beatoraja_source(&source, &[3; 32], 1_700_000_000, 0);
    add_player_table(&source);
    let report =
        import_beatoraja_scores(&source, ScoreImportKind::Lr2OrajaDx, &library, &mut db, 400)
            .unwrap();
    assert_eq!((report.imported, report.skipped), (0, 1));
    assert!(report.player_stats_imported);
    let totals = db.player_stats().unwrap();
    assert_eq!(
        (totals.play_count, totals.clear_count, totals.playtime_seconds),
        (7948, 4458, 913342)
    );

    source.execute("UPDATE player SET playcount = 1 WHERE date = 200", []).unwrap();
    let report =
        import_beatoraja_scores(&source, ScoreImportKind::Lr2OrajaDx, &library, &mut db, 401)
            .unwrap();
    assert!(!report.player_stats_imported);
    assert!(report.has_errors());
    assert_eq!(db.player_stats().unwrap(), totals);

    source.execute_batch("DROP TABLE player; ALTER TABLE score RENAME TO scoredatalog;").unwrap();
    let report =
        import_beatoraja_scores(&source, ScoreImportKind::Beatoraja, &library, &mut db, 402)
            .unwrap();
    assert!(!report.player_stats_imported);
    assert!(!report.has_errors());
    assert_eq!(db.player_stats().unwrap(), totals);
}
