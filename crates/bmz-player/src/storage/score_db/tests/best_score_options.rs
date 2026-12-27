use super::*;
use bmz_render::snapshot::SkinBestScoreOptions;

fn database() -> ScoreDatabase {
    let mut conn = Connection::open_in_memory().unwrap();
    run_migrations(&mut conn, SCORE_MIGRATIONS).unwrap();
    ScoreDatabase { conn }
}

#[test]
fn battle_ghost_uses_the_ex_representative_and_never_replaces_a_full_replay() {
    let mut db = database();
    let mut best = record(20, ClearType::Normal);
    best.arrange = "Random".into();
    best.random_seed = Some(42);
    best.seed_scheme = "beatoraja_24bit_v1".into();
    db.insert_score(&best).unwrap();
    let mut lamp = record(18, ClearType::Hard);
    lamp.gauge_type = Some(GaugeType::Hard);
    db.insert_score(&lamp).unwrap();
    let key = key(best.chart_sha256);
    let ghost = db.best_battle_ghost(key).unwrap().unwrap();
    assert_eq!(ghost.ex_score, 20);
    assert_eq!(ghost.total_notes, 10);
    assert_eq!(ghost.gauge, "Normal");
    assert_eq!(ghost.random_seed, Some(42));
    assert_eq!(ghost.arrange, crate::select_options::ArrangeOption::Random);
    assert_eq!(decode_battle_ghost(&ghost.encoded).unwrap(), vec![Judge::PGreat; 10]);
    let mut replay = record(22, ClearType::Normal);
    replay.replay_path = "best.toml".into();
    db.insert_score(&replay).unwrap();
    assert!(db.best_battle_ghost(key).unwrap().is_none());
}

/// O16-4: the ghost of a score without a full replay is found in every rule, LR2 included.
#[test]
fn battle_ghost_is_found_in_every_rule_mode() {
    for rule in [RuleMode::Beatoraja, RuleMode::Lr2Oraja, RuleMode::Dx, RuleMode::Lr2] {
        let mut db = database();
        let mut best = record(20, ClearType::Normal);
        best.rule_mode = rule.as_str().to_owned();
        db.insert_score(&best).unwrap();
        let key = ScoreKey::with_options(
            best.chart_sha256,
            LnScorePolicy::ForceLn,
            DoubleOptionScoreBucket::Off,
            rule,
        );
        let ghost = db.best_battle_ghost(key).unwrap();
        assert_eq!(ghost.map(|ghost| ghost.ex_score), Some(20), "{rule:?}");
    }
}

#[test]
fn pms_ghost_layout_tracks_only_the_ex_history_across_migration() {
    let mut conn = Connection::open_in_memory().unwrap();
    let old = SCORE_MIGRATIONS.partition_point(|migration| migration.version < 54);
    run_migrations(&mut conn, &SCORE_MIGRATIONS[..old]).unwrap();
    let mut db = ScoreDatabase { conn };
    let mut best = record(16, ClearType::Normal);
    best.rule_mode = RuleMode::Lr2.as_str().to_owned();
    db.insert_score(&best).unwrap();
    let key = ScoreKey::with_options(
        best.chart_sha256,
        LnScorePolicy::ForceLn,
        DoubleOptionScoreBucket::Off,
        RuleMode::Lr2,
    );
    assert!(db.best_battle_ghost(key).unwrap().unwrap().lr2_layout.is_none());
    let v54 = SCORE_MIGRATIONS.partition_point(|migration| migration.version <= 54);
    run_migrations(db.conn_mut(), &SCORE_MIGRATIONS[..v54]).unwrap();
    assert!(db.best_battle_ghost(key).unwrap().unwrap().lr2_layout.is_none());

    for (ex, clear, seed) in [(20, ClearType::Normal, 313), (18, ClearType::Hard, 16)] {
        let mut played = record(ex, clear);
        played.rule_mode = best.rule_mode.clone();
        db.insert_play_score(
            &played,
            ScoreInsertMode::Full,
            None,
            &Default::default(),
            Some(Lr2HistoryLayout::Pms(Lr2PmsLayout { seed, pattern: None })),
        )
        .unwrap();
    }
    let check = |db: &ScoreDatabase| {
        let ghost = db.best_battle_ghost(key).unwrap().unwrap();
        assert_eq!(ghost.ex_score, 20);
        assert!(matches!(
            ghost.lr2_layout,
            Some(Lr2HistoryLayout::Pms(Lr2PmsLayout { seed: 313, .. }))
        ));
    };
    check(&db);
    run_migrations(db.conn_mut(), SCORE_MIGRATIONS).unwrap();
    check(&db);
}

#[test]
fn best_score_options_follow_score_history_including_imports_and_flip() {
    let mut db = database();
    let mut best = record(20, ClearType::Normal);
    best.arrange = "Random".into();
    best.arrange_2p = "Mirror".into();
    best.applied_double_option = DoubleOption::Flip;
    best.source_kind = ScoreSourceKind::Beatoraja;
    db.insert_score(&best).unwrap();
    let expected = Some(SkinBestScoreOptions { arrange_1p: 2, arrange_2p: 1, double_option: 1 });
    assert_eq!(
        db.best_scores_for_charts(&[key(best.chart_sha256)]).unwrap()[0].play_options,
        expected
    );

    // A better lamp from a lower-scoring play must not supply the score's options.
    db.insert_score(&record(18, ClearType::Hard)).unwrap();
    let saved = db.best_scores_for_charts(&[key(best.chart_sha256)]).unwrap().remove(0);
    assert_eq!(saved.ex_score, 20);
    assert_eq!(saved.clear_type, "Hard");
    assert_eq!(saved.play_options, expected);

    // An exact tie retains the representative history. An accepted same-score
    // combo improvement changes it, following the existing score update policy.
    let mut equal = record(20, ClearType::Normal);
    db.insert_score(&equal).unwrap();
    assert_eq!(
        db.best_scores_for_charts(&[key(best.chart_sha256)]).unwrap()[0].play_options,
        expected
    );
    equal.score.max_combo += 1;
    equal.arrange = "FRandom".into();
    equal.arrange_2p = "MFRandom".into();
    db.insert_score(&equal).unwrap();
    assert_eq!(
        db.best_scores_for_charts(&[key(best.chart_sha256)]).unwrap()[0].play_options,
        Some(SkinBestScoreOptions { arrange_1p: 10, arrange_2p: 11, double_option: 0 })
    );
}

#[test]
fn best_score_options_respect_score_keys() {
    let mut db = database();
    let variants = [
        (LnScorePolicy::ForceLn, DoubleOptionScoreBucket::Off, RuleMode::Beatoraja),
        (LnScorePolicy::ForceCn, DoubleOptionScoreBucket::Off, RuleMode::Beatoraja),
        (LnScorePolicy::ForceLn, DoubleOptionScoreBucket::Battle, RuleMode::Beatoraja),
        (LnScorePolicy::ForceLn, DoubleOptionScoreBucket::Off, RuleMode::Dx),
    ];
    let mut keys = Vec::new();
    for (index, (ln, double, rule)) in variants.into_iter().enumerate() {
        let mut entry = record(20, ClearType::Normal);
        entry.ln_policy = ln;
        entry.double_option = double;
        entry.rule_mode = rule.as_str().into();
        entry.arrange =
            crate::select_options::ArrangeOption::VALUES[index].to_persistent_str().into();
        db.insert_score(&entry).unwrap();
        keys.push(ScoreKey::with_options(entry.chart_sha256, ln, double, rule));
    }
    for (index, best) in db.best_scores_for_charts(&keys).unwrap().into_iter().enumerate() {
        assert_eq!(best.play_options.unwrap().arrange_1p, index);
    }
}

#[test]
fn best_score_options_distinguish_zero_score_normal_from_missing_history() {
    let mut db = database();
    let key = key([7; 32]);
    assert!(db.best_scores_for_charts(&[key]).unwrap().is_empty());
    db.insert_score(&record(0, ClearType::Failed)).unwrap();
    assert_eq!(
        db.best_scores_for_charts(&[key]).unwrap()[0].play_options,
        Some(SkinBestScoreOptions { arrange_1p: 0, arrange_2p: 0, double_option: 0 })
    );
    db.conn.execute("UPDATE score_best SET best_score_history_id = NULL", []).unwrap();
    let best = db.best_scores_for_charts(&[key]).unwrap().remove(0);
    assert_eq!(best.ex_score, 0);
    assert_eq!(best.play_options, None);
    db.conn.execute("UPDATE score_best SET best_score_history_id = 99999", []).unwrap();
    assert_eq!(db.best_scores_for_charts(&[key]).unwrap()[0].play_options, None);
}
