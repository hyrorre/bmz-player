use super::*;
use crate::datetime::local_date;
use bmz_render::snapshot::KeyPressCounts;

#[test]
fn keypress_import_replaces_external_days_and_preserves_local_presses() {
    let (library, mut db, sha, _) = open_test_databases();
    let source = Connection::open_in_memory().unwrap();
    create_beatoraja_source(&source, &sha, 1_700_000_000, 0);
    source
        .execute_batch(
            "CREATE TABLE keypress(date, side, skin_offset, [count]);
             INSERT INTO keypress VALUES (1797951600,0,1,2200), (1797951601,0,1,97), (1797951600,1,26,8),
                                         (1797778800,0,1,10);",
        )
        .unwrap();
    let day = local_date(1_797_951_600);
    let mut local = KeyPressCounts::default();
    local[0][1] = 5;
    db.add_key_presses(day, &local).unwrap();
    for kind in [ScoreImportKind::Beatoraja, ScoreImportKind::Lr2OrajaDx] {
        let report = import_beatoraja_scores(&source, kind, &library, &mut db, 100).unwrap();
        assert!(report.player_stats_imported);
        assert!(!report.has_errors());
        let counts = db.key_press_totals(day).unwrap();
        assert_eq!((counts.total[0][1], counts.today[0][1]), (2312, 2302));
        assert_eq!(counts.today[1][26], 8);
        assert_eq!(db.key_press_totals(local_date(1_797_778_800)).unwrap().today[0][1], 10);
    }
    db.add_key_presses(day, &local).unwrap();
    source
        .execute_batch("DELETE FROM keypress; INSERT INTO keypress VALUES (1797951600,0,1,2);")
        .unwrap();
    let kind = ScoreImportKind::Beatoraja;
    import_beatoraja_scores(&source, kind, &library, &mut db, 101).unwrap();
    let updated = db.key_press_totals(day).unwrap();
    assert_eq!(updated.total[1][26], 0);
    assert_eq!((updated.total[0][1], updated.today[0][1]), (12, 12));

    // An older score DB has no keypress table and cannot supply a replacement.
    source.execute_batch("DROP TABLE keypress;").unwrap();
    import_beatoraja_scores(&source, kind, &library, &mut db, 102).unwrap();
    assert_eq!(db.key_press_totals(day).unwrap(), updated);
}

#[test]
fn invalid_keypress_rolls_back_all_imported_profile_counters() {
    let (library, mut db, sha, _) = open_test_databases();
    let source = Connection::open_in_memory().unwrap();
    create_beatoraja_source(&source, &sha, 1_700_000_000, 0);
    player_stats::add_player_table(&source);
    source
        .execute_batch(
            "CREATE TABLE keypress(date, side, skin_offset, [count]);
             INSERT INTO keypress VALUES (1797951600,0,1,10);",
        )
        .unwrap();
    let kind = ScoreImportKind::Beatoraja;
    import_beatoraja_scores(&source, kind, &library, &mut db, 100).unwrap();
    let initial = db.player_stats().unwrap();
    let day = local_date(1_797_951_600);
    assert_eq!(db.key_press_totals(day).unwrap().today[0][1], 10);
    source.execute_batch("UPDATE player SET playcount = playcount + 1;").unwrap();
    for invalid in [
        "(-1,0,1,1)",
        "(1797951600,2,1,1)",
        "(1797951600,1,27,1)",
        "(1797951600,1,1,-1)",
        "(1797951600,1,1,NULL)",
        "(1797778800,0,1,9223372036854775807)",
        "(1797951601,0,1,9223372036854775807)",
    ] {
        source
            .execute_batch(&format!(
                "DELETE FROM keypress; INSERT INTO keypress VALUES (1797951600,0,1,9), {invalid};"
            ))
            .unwrap();
        let report = import_beatoraja_scores(&source, kind, &library, &mut db, 101).unwrap();
        assert!(report.player_stats_error.is_some(), "{invalid}");
        assert!(!report.player_stats_imported);
        assert_eq!(db.key_press_totals(day).unwrap().today[0][1], 10);
        assert_eq!(db.player_stats().unwrap(), initial);
    }
}
