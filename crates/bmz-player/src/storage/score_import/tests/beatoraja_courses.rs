use super::*;
use bmz_core::course::{CourseConstraints, CourseDefinition, CourseEntry, CourseKind};

pub(super) fn register(
    library: &mut LibraryDatabase,
    name: &str,
    entries: &[CourseEntry],
    constraints: &[&str],
) {
    let constraints = CourseConstraints::from_beatoraja_names(constraints.iter().copied());
    let course = CourseDefinition {
        key: name.into(),
        title: name.into(),
        kind: CourseKind::Dan,
        entries: entries.to_vec(),
        constraints,
        trophies: Vec::new(),
        release: true,
    };
    library.upsert_course("table:test", &course, 0, 1).unwrap();
}

#[test]
fn course_counts_sum_arrangement_modes_and_replace_each_source_row() {
    let (mut library, mut db, sha, _) = open_test_databases();
    let stage = CourseEntry {
        title_hint: String::new(),
        sha256: Some(hash_to_hex(&sha)),
        md5: None,
        chart_id: None,
    };
    register(&mut library, "grade", &[stage], &["grade_mirror", "gauge_lr2"]);
    let source = Connection::open_in_memory().unwrap();
    for mode in [10000, 10010] {
        create_beatoraja_source(&source, &sha, 42, mode);
    }
    source
        .execute_batch(
            "ALTER TABLE score ADD COLUMN playcount INTEGER DEFAULT 6;
        ALTER TABLE score ADD COLUMN clearcount INTEGER DEFAULT 1",
        )
        .unwrap();
    let import = |db: &mut ScoreDatabase| {
        import_beatoraja_scores(&source, ScoreImportKind::Beatoraja, &library, db, 42).unwrap()
    };
    assert_eq!(import(&mut db).imported, 2);
    let hash: String = db
        .conn()
        .query_row("SELECT course_hash FROM course_scores LIMIT 1", [], |r| r.get(0))
        .unwrap();
    let counts = |db: &ScoreDatabase| {
        let best = db
            .best_course_score(&hash, LnScorePolicy::ForceLn, RuleMode::Beatoraja)
            .unwrap()
            .unwrap();
        (best.play_count, best.clear_count)
    };
    assert_eq!(counts(&db), (12, 2));
    source.execute("UPDATE score SET playcount=8, clearcount=3 WHERE mode=10010", []).unwrap();
    let report = import(&mut db);
    assert_eq!((report.imported, report.corrected, report.skipped), (0, 1, 1));
    assert_eq!(counts(&db), (14, 4));
    assert_eq!(import(&mut db).skipped, 2);
    source.execute("UPDATE score SET playcount=1,clearcount=0 WHERE mode=10000", []).unwrap();
    assert_eq!(import(&mut db).corrected, 1);
    assert_eq!(counts(&db), (9, 3));
    source.execute("UPDATE score SET clearcount=9, combo=12 WHERE mode=10010", []).unwrap();
    let report = import(&mut db);
    assert_eq!((report.imported, report.failed), (1, 0));
    assert_eq!(counts(&db), (9, 3));
}

#[test]
fn imports_unique_ordered_stages_and_mode_and_skips_ambiguous_rows() {
    let (mut library, mut scores, first, md5) =
        open_test_databases_with_chart(undefined_ln_chart(32, 1));
    let mut other = chart();
    other.identity = compute_chart_identity(b"second course stage");
    other.total_notes = 32;
    library
        .upsert_chart_import(&ChartImportRecord {
            root_id: None,
            file_path: Path::new("/songs/second.bms"),
            file_size: 10,
            modified_at: 1,
            scanned_at: 1,
            chart: &other,
        })
        .unwrap();
    // Difficulty tables commonly supply MD5 only. The score key always contains SHA-256.
    let a = CourseEntry {
        title_hint: String::new(),
        md5: Some(hash_to_hex(&md5)),
        sha256: None,
        chart_id: None,
    };
    let b = CourseEntry {
        title_hint: String::new(),
        sha256: Some(hash_to_hex(&other.identity.file_sha256)),
        md5: None,
        chart_id: None,
    };
    let forward = [a.clone(), b.clone(), a.clone(), b.clone()];
    let reverse = [b.clone(), a.clone(), b, a];
    for (name, constraint) in
        [("normal", "gauge_lr2"), ("no good", "no_good"), ("no speed", "no_speed")]
    {
        register(&mut library, name, &forward, &["grade_mirror", constraint]);
    }
    register(&mut library, "reverse", &reverse, &["grade_mirror", "gauge_lr2"]);
    register(&mut library, "normal copy", &forward, &["grade_mirror", "gauge_lr2"]);
    register(&mut library, "CN", &forward, &["grade_random", "no_great", "cn", "gauge_7k"]);
    let key = (hash_to_hex(&first) + &hash_to_hex(&other.identity.file_sha256)).repeat(2);
    let source = Connection::open_in_memory().unwrap();
    for mode in [10000, 1010, 100, 32021, 32022, 10020, 100_000] {
        create_beatoraja_source_with_sha256(
            &source,
            &key.to_ascii_uppercase(),
            1_700_000_001_000,
            mode,
        );
    }
    // CN scores both ends of the undefined LN in each occurrence of the first chart.
    source.execute("UPDATE score SET notes = 130 WHERE mode = 32021", []).unwrap();
    let import = |library: &LibraryDatabase, scores: &mut ScoreDatabase| {
        import_beatoraja_scores(&source, ScoreImportKind::Beatoraja, library, scores, 42).unwrap()
    };
    let report = import(&library, &mut scores);
    assert_eq!((report.imported, report.skipped, report.failed), (4, 3, 0));
    let stored = |scores: &ScoreDatabase| {
        scores
            .conn()
            .prepare("SELECT title, arrange, ln_policy FROM course_scores ORDER BY id")
            .unwrap()
            .query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap()
    };
    assert_eq!(
        stored(&scores),
        [
            ("normal".into(), "Normal".into(), "ForceLn".into()),
            ("no good".into(), "Mirror".into(), "ForceLn".into()),
            ("no speed".into(), "Normal".into(), "ForceLn".into()),
            ("CN".into(), "Random (unspecified)".into(), "ForceCn".into()),
        ]
    );
    let hash: String = scores
        .conn()
        .query_row("SELECT course_hash FROM course_scores WHERE title = 'normal'", [], |r| r.get(0))
        .unwrap();
    let best = scores
        .best_course_score(&hash, LnScorePolicy::ForceLn, RuleMode::Beatoraja)
        .unwrap()
        .unwrap();
    assert_eq!((best.ex_score, best.max_ex_score, best.bp, best.max_combo), (228, 256, 2, 80));
    assert_eq!((best.judge_counts.pgreat, best.judge_counts.empty_poor), (110, 4));
    assert_eq!((best.fast_slow_counts.fast_pgreat, best.fast_slow_counts.slow_pgreat), (100, 10));
    assert_eq!(best.last_played_at, Some(1_700_000_001));
    assert_eq!(
        scores.best_course_clear(&hash, LnScorePolicy::ForceLn, RuleMode::Beatoraja).unwrap(),
        Some(ClearType::ExHard)
    );
    source.execute("UPDATE score SET date = date + 120000", []).unwrap();
    let repeat = import(&library, &mut scores);
    assert_eq!((repeat.imported, repeat.skipped, repeat.failed), (0, 7, 0));
    assert_eq!(stored(&scores).len(), 4);

    // The class restriction isn't recorded separately from the actual arrangement.
    register(&mut library, "normal only", &forward, &["grade", "gauge_lr2"]);
    let (_, mut fresh_scores, _, _) = open_test_databases();
    let ambiguous = import(&library, &mut fresh_scores);
    assert_eq!((ambiguous.imported, ambiguous.skipped), (3, 4));
    assert!(ambiguous.issues.iter().any(|issue| issue.example.contains("ambiguous course")));
    assert!(stored(&fresh_scores).iter().all(|r| !r.0.starts_with("normal")));
}

#[test]
fn no_undefined_ln_collapses_fixed_ln_modes_and_keeps_single_chart_scores_separate() {
    let (mut library, mut scores, sha, _) = open_test_databases();
    let entry = CourseEntry {
        title_hint: String::new(),
        sha256: Some(hash_to_hex(&sha)),
        md5: None,
        chart_id: None,
    };
    let entries = [entry.clone(), entry.clone()];
    register(&mut library, "LN", &entries, &["ln"]);
    register(&mut library, "HCN", &entries, &["hcn"]);
    register(&mut library, "single", &[entry], &["grade_mirror"]);
    let source = Connection::open_in_memory().unwrap();
    for mode in [0, 2] {
        create_beatoraja_source_with_sha256(&source, &hash_to_hex(&sha).repeat(2), 42, mode);
    }
    for mode in [0, 10] {
        create_beatoraja_source(&source, &sha, 42, mode);
    }
    let report =
        import_beatoraja_scores(&source, ScoreImportKind::Lr2OrajaDx, &library, &mut scores, 42)
            .unwrap();
    assert_eq!((report.imported, report.skipped, report.failed), (2, 2, 0));
    let rows: (i64, i64) = scores.conn().query_row("SELECT (SELECT COUNT(*) FROM score_history),
        (SELECT COUNT(*) FROM course_scores WHERE title='single' AND arrange='Mirror' AND rule_mode='Dx')",
        [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!(rows, (1, 1));

    source.execute_batch("ALTER TABLE score RENAME TO scoredatalog").unwrap();
    let (_, mut log_scores, _, _) = open_test_databases();
    let log = import_beatoraja_scores(
        &source,
        ScoreImportKind::Lr2OrajaDx,
        &library,
        &mut log_scores,
        42,
    )
    .unwrap();
    assert_eq!((log.imported, log.skipped, log.failed), (1, 3, 0));
}

#[test]
fn course_import_reports_note_count_and_metadata_failures() {
    let (mut library, mut scores, sha, _) =
        open_test_databases_with_chart(undefined_ln_chart(64, 2));
    let stage = CourseEntry {
        title_hint: String::new(),
        sha256: Some(hash_to_hex(&sha)),
        md5: None,
        chart_id: None,
    };
    register(&mut library, "CN", &[stage.clone(), stage], &["cn"]);
    let source = Connection::open_in_memory().unwrap();
    // 128 would fit LN, but mode=1 and the explicit CN constraint require 132.
    create_beatoraja_source_with_sha256(&source, &hash_to_hex(&sha).repeat(2), 42, 1);
    for reason in [ScoreImportIssueKind::NoteCountMismatch, ScoreImportIssueKind::Metadata] {
        let report =
            import_beatoraja_scores(&source, ScoreImportKind::Beatoraja, &library, &mut scores, 42)
                .unwrap();
        assert_eq!((report.imported, report.skipped, report.failed), (0, 0, 1));
        assert_eq!(report.issues[0].kind, reason);
        if reason == ScoreImportIssueKind::NoteCountMismatch {
            assert!(report.issues[0].example.contains("132"));
            library.conn().execute("UPDATE charts SET import_version = 0", []).unwrap();
        }
    }
}

#[test]
fn aggregate_lamps_are_preserved_without_awarding_trophies_or_assisted_passes() {
    let (mut library, mut scores, sha, _) = open_test_databases();
    let stage = CourseEntry {
        title_hint: String::new(),
        sha256: Some(hash_to_hex(&sha)),
        md5: None,
        chart_id: None,
    };
    register(&mut library, "grade", &[stage], &["grade_mirror", "gauge_lr2"]);
    let source = Connection::open_in_memory().unwrap();
    create_beatoraja_source(&source, &sha, 42, 10000);
    for (lamp, expected_clear) in [(2, false), (3, false), (5, true)] {
        source.execute("UPDATE score SET clear = ?1", [lamp]).unwrap();
        let report =
            import_beatoraja_scores(&source, ScoreImportKind::Beatoraja, &library, &mut scores, 42)
                .unwrap();
        assert_eq!(report.imported, 1);
        let (hash, stored_lamp, passed, failed): (String, String, bool, bool) = scores.conn().query_row(
            "SELECT course_hash, clear_type, course_clear, course_failed FROM course_scores ORDER BY id DESC LIMIT 1",
            [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap();
        assert_eq!(stored_lamp, beatoraja_clear_type(lamp).as_str());
        assert_eq!((passed, failed), (expected_clear, false));
        let trophy = bmz_core::course::CourseTrophy {
            name: "gold".into(),
            max_miss_rate: 2.5,
            min_score_rate: 88.0,
        };
        assert!(
            scores
                .achieved_trophy_names_for_definition(
                    &hash,
                    LnScorePolicy::ForceLn,
                    RuleMode::Beatoraja,
                    &[trophy]
                )
                .unwrap()
                .is_empty()
        );
    }
}
