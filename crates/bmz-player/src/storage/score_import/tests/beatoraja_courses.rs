use super::*;
use bmz_core::course::{CourseConstraints, CourseDefinition, CourseEntry, CourseKind};

fn register(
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
            ("CN".into(), "Random".into(), "ForceCn".into()),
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
    assert_eq!(best.last_played_at, Some(1_700_000_001));
    assert_eq!(
        scores.best_course_clear(&hash, LnScorePolicy::ForceLn, RuleMode::Beatoraja).unwrap(),
        Some(ClearType::ExHard)
    );
    assert_eq!(import(&library, &mut scores).imported, 0);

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
}
