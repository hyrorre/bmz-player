use rusqlite::Connection;

use super::*;
use crate::storage::migration::{
    SCORE_DB_VERSION, SCORE_MIGRATIONS, run_migrations, run_score_migrations,
};

const LN_POLICY: LnScorePolicy = LnScorePolicy::ForceLn;

#[test]
fn v50_leaves_legacy_freq_unknown_and_saves_new_course_freq() {
    use crate::storage::migration::migrate_score_db;
    use crate::storage::score_db::{ScoreDatabase, fixture_score_record};
    use bmz_core::clear::ClearType;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("score.db");
    let mut conn = Connection::open(&path).unwrap();
    super::super::common::configure_connection(&conn).unwrap();
    let before = SCORE_MIGRATIONS.partition_point(|m| m.version < 50);
    run_migrations(&mut conn, &SCORE_MIGRATIONS[..before]).unwrap();
    let mut db = ScoreDatabase::from_connection(conn);
    let score_id = db.insert_score(&fixture_score_record(50, ClearType::Normal)).unwrap();
    let old_course_id = db.insert_course_score(&sample_score("freq", 500, "Normal", 100)).unwrap();
    drop(db);

    migrate_score_db(&path).unwrap();
    let mut db = ScoreDatabase::open(&path).unwrap();
    let old = &db.recent_history(1, 0).unwrap()[0];
    assert_eq!((old.id, old.ex_score, old.freq_semitones), (score_id, 50, None));
    let old = db.course_score_entry_by_id(old_course_id).unwrap().unwrap();
    assert_eq!((old.ex_score, old.freq_semitones), (500, None));

    for (freq, played_at) in [(7, 200), (0, 300)] {
        let mut course = sample_score("freq", 700, "Normal", played_at);
        course.freq_semitones = Some(freq);
        db.insert_played_course_score(&course, &[], &[], true).unwrap();
    }
    drop(db);
    migrate_score_db(&path).unwrap();
    let db = ScoreDatabase::open(&path).unwrap();
    assert_eq!(
        db.conn().pragma_query_value(None, "user_version", |row| row.get::<_, i32>(0)).unwrap(),
        SCORE_DB_VERSION
    );
    let freq: Vec<_> = db
        .list_recent_course_scores_all_contexts("freq", 3, 0)
        .unwrap()
        .iter()
        .map(|row| row.freq_semitones)
        .collect();
    assert_eq!(freq, [Some(0), Some(7), None]);
}

#[test]
fn last_play_course_tracks_non_best_failed_attempts_and_excludes_replay_only() {
    let mut conn = open_conn();
    assert!(best_course_score(&conn, "date", LN_POLICY, RuleMode::Beatoraja).unwrap().is_none());
    insert_course_score(&mut conn, &sample_score("date", 500, "Normal", 100)).unwrap();
    insert_course_score(&mut conn, &sample_score("date", 100, "Failed", 200)).unwrap();
    let replay = insert_course_score(&mut conn, &sample_score("date", 900, "Normal", 300)).unwrap();
    conn.execute("UPDATE course_scores SET replay_only = 1 WHERE id = ?1", [replay]).unwrap();
    let mut other = sample_score("date", 800, "Normal", 400);
    other.ln_policy = LnScorePolicy::ForceCn;
    insert_course_score(&mut conn, &other).unwrap();
    other.ln_policy = LN_POLICY;
    other.rule_mode = RuleMode::Dx;
    insert_course_score(&mut conn, &other).unwrap();
    let best = best_course_score(&conn, "date", LN_POLICY, RuleMode::Beatoraja).unwrap().unwrap();
    assert_eq!(best.played_at, 100);
    assert_eq!(best.last_played_at, Some(200));
    let best = best_course_score_for_trophy(&conn, "date", LN_POLICY, RuleMode::Beatoraja, "gold")
        .unwrap()
        .unwrap();
    assert_eq!(best.last_played_at, Some(200));
}

fn open_conn() -> Connection {
    let mut conn = Connection::open_in_memory().unwrap();
    super::super::common::configure_connection(&conn).unwrap();
    run_migrations(&mut conn, SCORE_MIGRATIONS).unwrap();
    conn
}

#[test]
fn v42_recognizes_existing_lr2_imports_and_keeps_native_plays_separate() {
    let mut conn = Connection::open_in_memory().unwrap();
    let before = SCORE_MIGRATIONS.partition_point(|m| m.version < 41);
    run_migrations(&mut conn, &SCORE_MIGRATIONS[..before]).unwrap();
    crate::storage::score_db::migrate_battle_as_bests(&conn, false).unwrap();
    conn.pragma_update(None, "user_version", 41).unwrap();
    let mut score = sample_score("same", 900, "Normal", 100);
    score.rule_mode = RuleMode::Lr2Oraja;
    score.gauge_value = 100.0;
    score.trophies_json = "[]".into();
    score.achieved_trophies.clear();
    insert_course_score(&mut conn, &score).unwrap();
    score.charts.clear();
    score.replays.clear();
    let old_lr2 = insert_course_score(&mut conn, &score).unwrap();
    let mut interrupted = score.clone();
    interrupted.clear_type = "Failed".into();
    interrupted.course_failed = true;
    interrupted.course_clear = false;
    interrupted.ex_score = 0;
    interrupted.max_combo = 0;
    interrupted.gauge_value = 0.0;
    interrupted.course_hash = "unplayed".into();
    insert_course_score(&mut conn, &interrupted).unwrap();

    run_score_migrations(&mut conn).unwrap();
    let version: i32 = conn.pragma_query_value(None, "user_version", |row| row.get(0)).unwrap();
    assert_eq!(version, SCORE_DB_VERSION);
    let marked: Vec<i64> = conn
        .prepare("SELECT course_score_id FROM imported_course_aggregates")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(marked, [old_lr2]);
    score.played_at += 60;
    assert_eq!(
        insert_imported_course_score(&mut conn, &score, ScoreSourceKind::Lr2, None, None).unwrap(),
        CourseImportOutcome::Unchanged
    );
    let best = best_course_score(&conn, "same", LN_POLICY, RuleMode::Lr2Oraja).unwrap().unwrap();
    assert_eq!(best.play_count, 2);
    assert_eq!(best.last_played_at, Some(100));
    assert_eq!(
        insert_imported_course_score(&mut conn, &score, ScoreSourceKind::Lr2Oraja, None, None)
            .unwrap(),
        CourseImportOutcome::Inserted
    );
    assert_eq!(
        insert_imported_course_score(&mut conn, &score, ScoreSourceKind::Lr2Oraja, None, None)
            .unwrap(),
        CourseImportOutcome::Unchanged
    );
}

pub(crate) fn sample_score(
    course_hash: &str,
    ex_score: u32,
    clear: &str,
    played_at: i64,
) -> CourseScoreInsert {
    CourseScoreInsert {
        freq_semitones: None,
        course_hash: course_hash.to_string(),
        ln_policy: LN_POLICY,
        rule_mode: RuleMode::Beatoraja,
        source: "table:x".to_string(),
        course_key: "dan-1".to_string(),
        title: "Dan 1".to_string(),
        kind: "dan".to_string(),
        constraints_json: r#"{"gauge":"Lr2"}"#.to_string(),
        folder_ir_disabled: false,
        chart_sha256s_json: r#"["1111"]"#.to_string(),
        ex_score,
        max_ex_score: 1_000,
        clear_type: clear.to_string(),
        gauge_type: "Normal".to_string(),
        gauge_value: 82.5,
        max_combo: 123,
        bp: 7,
        course_failed: clear == "Failed",
        course_clear: clear != "Failed",
        arrange: "Normal".to_string(),
        trophies_json: r#"["gold"]"#.to_string(),
        played_at,
        charts: vec![CourseScoreChartRecord {
            position: 0,
            chart_sha256: [1; 32],
            ex_score,
            max_combo: 123,
            clear_type: clear.to_string(),
            gauge_value: 82.5,
        }],
        replays: vec![CourseReplayRecord {
            position: 0,
            chart_sha256: [1; 32],
            replay_path: "replay/course.toml".to_string(),
        }],
        achieved_trophies: vec!["gold".to_string()],
    }
}

fn sample_slot(
    course_hash: &str,
    slot: u8,
    course_score_id: i64,
    ex_score: u32,
) -> CourseReplaySlotRecord {
    CourseReplaySlotRecord {
        course_hash: course_hash.to_string(),
        ln_policy: LN_POLICY,
        rule_mode: RuleMode::Beatoraja,
        slot,
        rule: "score".to_string(),
        course_score_id,
        played_at: 1_700_000_000,
        ex_score,
        bp: 7,
        max_combo: 123,
        clear_rank: ClearType::Normal as u8,
    }
}

#[test]
fn insert_course_score_round_trips_score_children_and_trophies() {
    let mut conn = open_conn();
    let score_id =
        insert_course_score(&mut conn, &sample_score("course-a", 500, "Normal", 10)).unwrap();
    conn.execute(
        "INSERT INTO score_history (
            chart_sha256, played_at, clear_type, gauge_type, gauge_value,
            total_notes, ex_score, bp, cb, max_combo,
            fast_pgreat, slow_pgreat, fast_great, slow_great,
            fast_good, slow_good, fast_bad, slow_bad,
            fast_poor, slow_poor, fast_empty_poor, slow_empty_poor,
            random_seed, gauge_option, assist_mask, autoplay, replay_path, course_score_id
        ) VALUES (
            ?1, 10, 'Normal', 'Normal', 82.5,
            100, 500, 7, 4, 123,
            0, 0, 0, 0,
            0, 0, 0, 0,
            0, 0, 0, 0,
            NULL, '', 0, 0, '', ?2
        )",
        params![hash_to_hex(&[1; 32]), score_id],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO score_history (
            chart_sha256, played_at, clear_type, gauge_type, gauge_value,
            total_notes, ex_score, bp, cb, max_combo,
            fast_pgreat, slow_pgreat, fast_great, slow_great,
            fast_good, slow_good, fast_bad, slow_bad,
            fast_poor, slow_poor, fast_empty_poor, slow_empty_poor,
            random_seed, gauge_option, assist_mask, autoplay, replay_path, course_score_id
        ) VALUES (
            ?1, 10, 'Normal', 'Normal', 82.5,
            100, 500, 7, 6, 123,
            0, 0, 0, 0,
            0, 0, 0, 0,
            0, 0, 0, 0,
            NULL, '', 0, 0, '', ?2
        )",
        params![hash_to_hex(&[2; 32]), score_id],
    )
    .unwrap();

    conn.execute(
        "UPDATE score_history
         SET fast_pgreat = 3, slow_pgreat = 4,
             fast_great = 5, slow_great = 6,
             fast_good = 7, slow_good = 8,
             fast_bad = 9, slow_bad = 10,
             fast_poor = 11, slow_poor = 12,
             fast_empty_poor = 13, slow_empty_poor = 14
         WHERE course_score_id = ?1",
        params![score_id],
    )
    .unwrap();

    let best =
        best_course_score(&conn, "course-a", LN_POLICY, RuleMode::Beatoraja).unwrap().unwrap();
    assert_eq!(best.course_score_id, score_id);
    assert_eq!(best.course_hash, "course-a");
    assert_eq!(best.ex_score, 500);
    assert_eq!(best.bp, 7);
    assert_eq!(best.cb, 10);
    assert_eq!(best.play_count, 1);
    assert_eq!(best.clear_count, 1);
    assert_eq!(best.judge_counts.pgreat, 14);
    assert_eq!(best.judge_counts.great, 22);
    assert_eq!(best.judge_counts.good, 30);
    assert_eq!(best.judge_counts.bad, 38);
    assert_eq!(best.judge_counts.poor, 46);
    assert_eq!(best.judge_counts.empty_poor, 54);
    assert_eq!(best.fast_slow_counts.fast_pgreat, 6);
    assert_eq!(best.fast_slow_counts.slow_empty_poor, 28);

    let charts = list_course_score_charts(&conn, score_id).unwrap();
    assert_eq!(charts.len(), 1);
    assert_eq!(charts[0].chart_sha256, [1; 32]);

    let replays = list_course_replays(&conn, score_id).unwrap();
    assert_eq!(replays.len(), 1);
    assert_eq!(replays[0].replay_path, "replay/course.toml");

    assert_eq!(
        achieved_trophy_names_for_definition(
            &conn,
            "course-a",
            LN_POLICY,
            RuleMode::Beatoraja,
            &[CourseTrophy { name: "gold".to_string(), max_miss_rate: 2.0, min_score_rate: 50.0 }],
        )
        .unwrap(),
        vec!["gold".to_string()]
    );
    let entry = course_score_entry_by_id(&conn, score_id).unwrap().unwrap();
    assert_eq!(entry.title, "Dan 1");
    assert_eq!(entry.bp, 7);
    assert_eq!(entry.achieved_trophies, vec!["gold".to_string()]);
}

#[test]
fn failed_course_best_cb_includes_unplayed_stages_when_played_history_is_linked() {
    let mut conn = open_conn();
    let mut record = sample_score("partial", 2, "Failed", 10);
    // One PGREAT, one POOR, one empty POOR, 98 unprocessed and 400 unplayed.
    record.bp = 500;
    let id = insert_course_score(&mut conn, &record).unwrap();
    let best = |conn: &Connection| {
        best_course_score(conn, "partial", LN_POLICY, RuleMode::Beatoraja).unwrap().unwrap()
    };
    assert_eq!(best(&conn).cb, 0);
    insert_failed_stage_history(&conn, id, 10);
    let best = best(&conn);
    assert_eq!((best.bp, best.cb), (500, 499));
    assert_eq!(best.judge_counts.poor, 1);
}

#[test]
fn failed_course_best_cb_keeps_stage_cb_for_partial_or_legacy_history() {
    let mut conn = open_conn();
    let best = |conn: &Connection, course_hash: &str| {
        best_course_score(conn, course_hash, LN_POLICY, RuleMode::Beatoraja).unwrap().unwrap()
    };

    // Stage 2 has no linked history, so its empty POOR count is unknown.
    let mut partial = sample_score("two-stage", 2, "Failed", 10);
    partial.bp = 500;
    partial.charts.push(CourseScoreChartRecord {
        position: 1,
        chart_sha256: [2; 32],
        ex_score: 0,
        max_combo: 0,
        clear_type: "Failed".to_string(),
        gauge_value: 0.0,
    });
    let id = insert_course_score(&mut conn, &partial).unwrap();
    insert_failed_stage_history(&conn, id, 10);
    assert_eq!(best(&conn, "two-stage").cb, 99);

    // Attempts saved before 2026-07-16 stored BAD + POOR + empty POOR as BP,
    // while the linked stage CB already counts the 98 unprocessed notes.
    let mut legacy = sample_score("legacy", 2, "Failed", 20);
    legacy.bp = 2;
    let id = insert_course_score(&mut conn, &legacy).unwrap();
    insert_failed_stage_history(&conn, id, 20);
    let best = best(&conn, "legacy");
    assert_eq!((best.bp, best.cb), (2, 99));
}

/// One PGREAT, one POOR, one empty POOR and 98 unprocessed notes.
fn insert_failed_stage_history(conn: &Connection, course_score_id: i64, played_at: i64) {
    conn.execute(
        "INSERT INTO score_history (
            chart_sha256, played_at, clear_type, gauge_type, gauge_value,
            total_notes, ex_score, bp, cb, max_combo,
            fast_pgreat, slow_pgreat, fast_great, slow_great, fast_good, slow_good,
            fast_bad, slow_bad, fast_poor, slow_poor, fast_empty_poor, slow_empty_poor,
            gauge_option, replay_path, course_score_id
         ) VALUES (?1, ?2, 'NoPlay', 'Class', 0, 100, 2, 100, 99, 1,
                   1, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 0, '', '', ?3)",
        params![hash_to_hex(&[1; 32]), played_at, course_score_id],
    )
    .unwrap();
}

#[test]
fn best_and_latest_are_scoped_by_course_hash() {
    let mut conn = open_conn();
    insert_course_score(&mut conn, &sample_score("course-a", 400, "Hard", 10)).unwrap();
    let newer =
        insert_course_score(&mut conn, &sample_score("course-a", 300, "Normal", 20)).unwrap();
    insert_course_score(&mut conn, &sample_score("course-b", 900, "Normal", 30)).unwrap();

    let best =
        best_course_score(&conn, "course-a", LN_POLICY, RuleMode::Beatoraja).unwrap().unwrap();
    assert_eq!(best.ex_score, 400);
    assert_eq!(best.play_count, 2);
    assert_eq!(best.clear_count, 2);
    assert_eq!(
        latest_course_score_id(&conn, "course-a", LN_POLICY, RuleMode::Beatoraja).unwrap(),
        Some(newer)
    );
    assert_eq!(
        best_course_clear(&conn, "course-a", LN_POLICY, RuleMode::Beatoraja).unwrap(),
        Some(ClearType::Hard)
    );
}

#[test]
fn assist_course_record_updates_clear_without_overwriting_numeric_best() {
    let mut conn = open_conn();
    let mut baseline = sample_score("course-assist", 500, "Failed", 10);
    baseline.trophies_json = "[]".to_owned();
    baseline.achieved_trophies.clear();
    baseline.replays.clear();
    insert_course_score(&mut conn, &baseline).unwrap();

    let mut assist = sample_score("course-assist", 0, "LightAssistEasy", 20);
    assist.max_combo = 0;
    assist.bp = 0;
    assist.course_clear = false;
    assist.trophies_json = "[]".to_owned();
    assist.achieved_trophies.clear();
    assist.replays.clear();
    for chart in &mut assist.charts {
        chart.ex_score = 0;
        chart.max_combo = 0;
    }
    let assist_id = insert_course_score(&mut conn, &assist).unwrap();

    let best_score =
        best_course_score(&conn, "course-assist", LN_POLICY, RuleMode::Beatoraja).unwrap().unwrap();
    assert_eq!(best_score.ex_score, 500);
    assert_eq!(best_score.clear_type, "Failed");

    assert_eq!(
        best_course_clear(&conn, "course-assist", LN_POLICY, RuleMode::Beatoraja,).unwrap(),
        Some(ClearType::LightAssistEasy)
    );
    let assist_entry = course_score_entry_by_id(&conn, assist_id).unwrap().unwrap();
    assert_eq!(assist_entry.clear_type, "LightAssistEasy");
    assert_eq!(assist_entry.ex_score, 0);
    assert_eq!(assist_entry.max_combo, 0);
    assert_eq!(assist_entry.bp, 0);
    assert!(!assist_entry.course_clear);
    assert!(assist_entry.achieved_trophies.is_empty());

    let charts = list_course_score_charts(&conn, assist_id).unwrap();
    assert!(charts.iter().all(|chart| chart.ex_score == 0 && chart.max_combo == 0));
    assert!(list_course_replays(&conn, assist_id).unwrap().is_empty());
}

#[test]
fn manual_course_save_collects_only_the_last_reference_to_an_import() {
    check_local_course_replacement(true);
}

#[test]
fn automatic_course_save_collects_only_the_last_reference_to_an_import() {
    check_local_course_replacement(false);
}

fn check_local_course_replacement(manual: bool) {
    use crate::paths::{AppPaths, resolve_profile_paths};
    use crate::storage::{play_result, replay, score_db::ScoreDatabase};
    use std::fs;

    let root = tempfile::tempdir().unwrap();
    let app = AppPaths::from_dirs(
        Default::default(),
        root.path().into(),
        Default::default(),
        Default::default(),
    );
    let paths = resolve_profile_paths(&app, "default").unwrap();
    paths.ensure_dirs().unwrap();
    let mut db = ScoreDatabase::from_connection(open_conn());
    let hash = "ab".repeat(32);
    let mut old = sample_score(&hash, 0, "NoPlay", 100);
    let name =
        replay::imported_course_replay_file_name(&hash, LN_POLICY, RuleMode::Beatoraja, 0, 0);
    old.replays[0].replay_path = format!("replay/course-import-123456789abc/{name}");
    let old_path = paths.root_dir.join(&old.replays[0].replay_path);
    fs::create_dir(old_path.parent().unwrap()).unwrap();
    fs::write(&old_path, b"old stage").unwrap();
    let id = db.insert_imported_course_replay(&old, 0, "source.brd", "hash", None).unwrap();
    db.upsert_course_replay_slot(&sample_slot(&hash, 1, id, 0)).unwrap();

    let local = sample_score(&hash, 500, "Normal", 200);
    let local_file = paths.root_dir.join(&local.replays[0].replay_path);
    fs::write(&local_file, b"local stage").unwrap();
    let local_id = db.insert_course_score(&local).unwrap();
    let mut plays = vec![play_result::StoredPlayResult {
        replay_path: local.replays[0].replay_path.clone(),
        replay_sha256: Some(bmz_updater::manifest::hash_file(&local_file).unwrap()),
        ..Default::default()
    }];
    for slot in [0, 1] {
        let record = sample_slot(&hash, slot, local_id, 500);
        if manual {
            play_result::save_course_replay_to_slot(&mut db, &paths, &mut plays, &record).unwrap();
        } else {
            use crate::config::profile_config::ReplaySlotRule;
            assert!(
                !play_result::save_automatic_course_replay_slot(
                    &mut db,
                    &paths,
                    &record,
                    &plays,
                    ReplaySlotRule::BpUpdate,
                )
                .unwrap()
            );
            let unchanged = db
                .course_replay_slot(&hash, LN_POLICY, RuleMode::Beatoraja, slot)
                .unwrap()
                .unwrap();
            assert_eq!(unchanged.course_score_id, id);
            assert!(old_path.exists());
            assert!(
                play_result::save_automatic_course_replay_slot(
                    &mut db,
                    &paths,
                    &record,
                    &plays,
                    ReplaySlotRule::Always,
                )
                .unwrap()
            );
        }
        assert_eq!(old_path.exists(), slot == 0);
        assert_eq!(old_path.parent().unwrap().exists(), slot == 0);
        assert_eq!(db.list_course_replays(id).unwrap().len(), usize::from(slot == 0));
        assert_eq!(db.course_score_entry_by_id(id).unwrap().is_some(), slot == 0);
        assert_eq!(fs::read(&local_file).unwrap(), b"local stage");
        assert_eq!(db.list_course_replays(local_id).unwrap(), local.replays);
    }
}

#[test]
fn a_lost_stage_cannot_displace_an_imported_course_during_automatic_save() {
    use crate::config::profile_config::ReplaySlotRule;
    use crate::paths::ProfilePaths;
    use crate::storage::score_db::{
        ChartScoreDeleteScope, ScoreDatabase, ScoreInsertMode, fixture_score_record,
    };
    use crate::storage::{play_result, replay};
    use std::fs;

    for loss in ["deleted", "relinked", "missing file", "empty file", "changed file", "intact"] {
        let temp = tempfile::tempdir().unwrap();
        let paths = ProfilePaths::from_root(temp.path().to_owned());
        paths.ensure_dirs().unwrap();
        crate::storage::migration::migrate_score_db(&paths.score_db).unwrap();
        let mut db = ScoreDatabase::open(&paths.score_db).unwrap();
        let mut other = ScoreDatabase::open(&paths.score_db).unwrap();
        let hash = "ab".repeat(32);
        let mut old = sample_score(&hash, 0, "NoPlay", 100);
        old.charts.push(CourseScoreChartRecord {
            position: 1,
            chart_sha256: [2; 32],
            ..old.charts[0].clone()
        });
        old.replays.push(CourseReplayRecord {
            position: 1,
            chart_sha256: [2; 32],
            replay_path: String::new(),
        });
        let mut local = old.clone();
        local.ex_score = 500;
        let folder = "replay/course-import-123456789abc";
        fs::create_dir(paths.root_dir.join(folder)).unwrap();
        for (position, stage) in old.replays.iter_mut().enumerate() {
            let name = replay::imported_course_replay_file_name(
                &hash,
                LN_POLICY,
                RuleMode::Beatoraja,
                0,
                position,
            );
            stage.replay_path = format!("{folder}/{name}");
            fs::write(paths.root_dir.join(&stage.replay_path), b"old stage").unwrap();
        }
        let id = db.insert_imported_course_replay(&old, 0, "source.brd", "hash", None).unwrap();
        let mut history = vec![];
        let mut plays = vec![];
        for stage in &mut local.replays {
            stage.replay_path = format!("replay/local-{}.bmzreplay", stage.position);
            let file = paths.root_dir.join(&stage.replay_path);
            fs::write(&file, b"new stage").unwrap();
            let mut play = fixture_score_record(250, ClearType::Normal);
            play.chart_sha256 = stage.chart_sha256;
            play.replay_path = stage.replay_path.clone();
            let stage_id = db.insert_score_with_mode(&play, ScoreInsertMode::CourseStage).unwrap();
            history.push(stage_id);
            plays.push(play_result::StoredPlayResult {
                score_history_id: stage_id,
                replay_path: stage.replay_path.clone(),
                replay_sha256: Some(bmz_updater::manifest::hash_file(&file).unwrap()),
                ..Default::default()
            });
            if stage.position == 0 {
                match loss {
                    "deleted" => {
                        let result = other
                            .delete_chart_scores(ChartScoreDeleteScope::AllBuckets {
                                chart_sha256: stage.chart_sha256,
                            })
                            .unwrap();
                        assert!(result.unreferenced_replay_paths.contains(&stage.replay_path));
                        fs::remove_file(&file).unwrap();
                    }
                    "relinked" => {
                        other
                            .conn()
                            .execute(
                                "UPDATE score_history SET replay_path='' WHERE id=?1",
                                [stage_id],
                            )
                            .unwrap();
                    }
                    "missing file" => fs::remove_file(&file).unwrap(),
                    "empty file" => fs::write(&file, []).unwrap(),
                    "changed file" => fs::write(&file, b"bad stage").unwrap(),
                    _ => {}
                }
            }
        }
        let local_id = db.insert_played_course_score(&local, &[], &history, true).unwrap();
        assert_eq!(db.course_score_entry_by_id(local_id).unwrap().unwrap().ex_score, 500);
        if matches!(loss, "deleted" | "relinked") {
            assert!(!db.course_replay_attempt_is_complete(local_id).unwrap(), "{loss}");
            assert_eq!(db.list_course_replays(local_id).unwrap(), local.replays[1..]);
        } else {
            assert!(db.course_replay_attempt_is_complete(local_id).unwrap(), "{loss}");
            assert_eq!(db.list_course_replays(local_id).unwrap(), local.replays);
        }
        let replacement = sample_slot(&hash, 0, local_id, 500);
        let saved = play_result::save_automatic_course_replay_slot(
            &mut db,
            &paths,
            &replacement,
            &plays,
            ReplaySlotRule::Always,
        );
        let current =
            db.course_replay_slot(&hash, LN_POLICY, RuleMode::Beatoraja, 0).unwrap().unwrap();
        if loss == "intact" {
            assert!(saved.unwrap());
            assert_eq!(current.course_score_id, local_id);
            assert!(!paths.root_dir.join(folder).exists());
            continue;
        }
        assert!(!matches!(saved, Ok(true)), "{loss}");
        assert_eq!(current.course_score_id, id);
        for stage in old.replays {
            assert_eq!(fs::read(paths.root_dir.join(&stage.replay_path)).unwrap(), b"old stage");
        }
    }
}

#[test]
fn reimport_does_not_delete_an_import_referenced_by_another_course_slot() {
    use crate::storage::score_db::ScoreDatabase;
    let mut db = ScoreDatabase::from_connection(open_conn());
    let score = sample_score("course", 0, "NoPlay", 100);
    let id = db.insert_imported_course_replay(&score, 0, "source", "a", None).unwrap();
    db.upsert_course_replay_slot(&sample_slot("course", 1, id, 0)).unwrap();
    db.insert_imported_course_replay(&score, 0, "source", "b", Some(id)).unwrap();
    let other = db.course_replay_slot("course", LN_POLICY, RuleMode::Beatoraja, 1).unwrap();
    assert_eq!(other.unwrap().course_score_id, id);
    assert_eq!(db.list_course_replays(id).unwrap(), score.replays);
}

#[test]
fn course_replay_changes_wait_for_the_key_press_writer_before_reading_slots() {
    use crate::storage::score_db::ScoreDatabase;

    let dir = tempfile::tempdir().unwrap();
    let mut db = ScoreDatabase::open(&dir.path().join("score.db")).unwrap();
    run_score_migrations(db.conn_mut()).unwrap();
    let score = sample_score("course-a", 500, "Normal", 10);
    let id = db.insert_course_score(&score).unwrap();
    db.hold_key_press_writer_until_next_write();
    db.save_local_course_replay_slot(
        &sample_slot("course-a", 0, id, 500),
        &[],
        |_| true,
        |_| Ok(()),
        |_| {},
    )
    .unwrap();
    db.hold_key_press_writer_until_next_write();
    let imported = db.insert_imported_course_replay(&score, 1, "source", "hash", None).unwrap();
    for (slot, expected) in [(0, id), (1, imported)] {
        let saved = db.course_replay_slot("course-a", LN_POLICY, RuleMode::Beatoraja, slot);
        assert_eq!(saved.unwrap().unwrap().course_score_id, expected);
    }
    assert_eq!(db.key_press_totals(20261221).unwrap().today[0][1], 2);
}

#[test]
fn replay_slots_are_keyed_by_course_hash() {
    let mut conn = open_conn();
    let score_id =
        insert_course_score(&mut conn, &sample_score("course-a", 500, "Normal", 10)).unwrap();
    upsert_course_replay_slot(&conn, &sample_slot("course-a", 0, score_id, 500)).unwrap();
    upsert_course_replay_slot(&conn, &sample_slot("course-a", 3, score_id, 700)).unwrap();

    let slot =
        course_replay_slot(&conn, "course-a", LN_POLICY, RuleMode::Beatoraja, 3).unwrap().unwrap();
    assert_eq!(slot.ex_score, 700);
    assert_eq!(slot.bp, 7);
    assert_eq!(
        course_replay_slot_presence(&conn, "course-a", LN_POLICY, RuleMode::Beatoraja).unwrap(),
        [true, false, false, true]
    );
    assert_eq!(
        course_replay_slot_presence(&conn, "course-b", LN_POLICY, RuleMode::Beatoraja).unwrap(),
        [false; 4]
    );
}

#[test]
fn course_scores_are_separate_per_ln_policy() {
    let mut conn = open_conn();
    let force_ln_id =
        insert_course_score(&mut conn, &sample_score("course-a", 400, "Hard", 10)).unwrap();
    let mut force_cn = sample_score("course-a", 900, "Normal", 20);
    force_cn.ln_policy = LnScorePolicy::ForceCn;
    force_cn.trophies_json = r#"["silver"]"#.to_string();
    force_cn.achieved_trophies = vec!["silver".to_string()];
    let force_cn_id = insert_course_score(&mut conn, &force_cn).unwrap();

    let force_ln =
        best_course_score(&conn, "course-a", LnScorePolicy::ForceLn, RuleMode::Beatoraja)
            .unwrap()
            .unwrap();
    let force_cn =
        best_course_score(&conn, "course-a", LnScorePolicy::ForceCn, RuleMode::Beatoraja)
            .unwrap()
            .unwrap();

    assert_eq!(force_ln.course_score_id, force_ln_id);
    assert_eq!(force_ln.ex_score, 400);
    assert_eq!(force_ln.play_count, 1);
    assert_eq!(force_ln.clear_count, 1);
    assert_eq!(force_cn.course_score_id, force_cn_id);
    assert_eq!(force_cn.ex_score, 900);
    assert_eq!(force_cn.play_count, 1);
    assert_eq!(force_cn.clear_count, 1);
    assert_eq!(
        best_course_clear(&conn, "course-a", LnScorePolicy::ForceLn, RuleMode::Beatoraja,).unwrap(),
        Some(ClearType::Hard)
    );
    assert_eq!(
        achieved_trophy_names_for_definition(
            &conn,
            "course-a",
            LnScorePolicy::ForceLn,
            RuleMode::Beatoraja,
            &[CourseTrophy { name: "gold".to_string(), max_miss_rate: 2.0, min_score_rate: 40.0 }],
        )
        .unwrap(),
        vec!["gold".to_string()]
    );
    assert_eq!(
        achieved_trophy_names_for_definition(
            &conn,
            "course-a",
            LnScorePolicy::ForceCn,
            RuleMode::Beatoraja,
            &[CourseTrophy {
                name: "silver".to_string(),
                max_miss_rate: 2.0,
                min_score_rate: 90.0,
            }],
        )
        .unwrap(),
        vec!["silver".to_string()]
    );
    assert_eq!(
        latest_course_score_id(&conn, "course-a", LnScorePolicy::ForceLn, RuleMode::Beatoraja,)
            .unwrap(),
        Some(force_ln_id)
    );
    let history = list_recent_course_scores(
        &conn,
        "course-a",
        LnScorePolicy::ForceCn,
        RuleMode::Beatoraja,
        10,
        0,
    )
    .unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].course_score_id, force_cn_id);
    assert_eq!(history[0].ln_policy, LnScorePolicy::ForceCn);
}

#[test]
fn achieved_trophies_are_recalculated_from_current_definition() {
    let mut conn = open_conn();
    insert_course_score(&mut conn, &sample_score("course-a", 500, "Normal", 10)).unwrap();

    let strict =
        [CourseTrophy { name: "gold".to_string(), max_miss_rate: 2.0, min_score_rate: 60.0 }];
    assert!(
        achieved_trophy_names_for_definition(
            &conn,
            "course-a",
            LN_POLICY,
            RuleMode::Beatoraja,
            &strict,
        )
        .unwrap()
        .is_empty()
    );

    let renamed = [
        CourseTrophy { name: "bronze".to_string(), max_miss_rate: 2.0, min_score_rate: 50.0 },
        CourseTrophy { name: "bronze".to_string(), max_miss_rate: 100.0, min_score_rate: 0.0 },
    ];
    assert_eq!(
        achieved_trophy_names_for_definition(
            &conn,
            "course-a",
            LN_POLICY,
            RuleMode::Beatoraja,
            &renamed,
        )
        .unwrap(),
        vec!["bronze".to_string()]
    );
    assert!(
        achieved_trophy_names_for_definition(
            &conn,
            "course-a",
            LN_POLICY,
            RuleMode::Beatoraja,
            &[],
        )
        .unwrap()
        .is_empty()
    );
}

#[test]
fn all_context_course_history_includes_ln_and_rule_variants() {
    let mut conn = open_conn();
    let force_ln_id =
        insert_course_score(&mut conn, &sample_score("course-a", 400, "Hard", 10)).unwrap();
    let mut force_cn_dx = sample_score("course-a", 900, "Normal", 20);
    force_cn_dx.ln_policy = LnScorePolicy::ForceCn;
    force_cn_dx.rule_mode = RuleMode::Dx;
    let force_cn_dx_id = insert_course_score(&mut conn, &force_cn_dx).unwrap();
    insert_course_score(&mut conn, &sample_score("course-b", 700, "Normal", 30)).unwrap();

    let history = list_recent_course_scores_all_contexts(&conn, "course-a", 10, 0).unwrap();
    assert_eq!(
        history.iter().map(|entry| entry.course_score_id).collect::<Vec<_>>(),
        vec![force_cn_dx_id, force_ln_id]
    );
    assert_eq!(history[0].ln_policy, LnScorePolicy::ForceCn);
    assert_eq!(history[0].rule_mode, RuleMode::Dx);
    assert_eq!(history[1].ln_policy, LnScorePolicy::ForceLn);
    assert_eq!(history[1].rule_mode, RuleMode::Beatoraja);
}

#[test]
fn replay_slots_require_complete_matching_course_replays() {
    let mut conn = open_conn();
    let complete_id =
        insert_course_score(&mut conn, &sample_score("complete", 500, "Normal", 10)).unwrap();
    assert!(course_replay_attempt_is_complete(&conn, complete_id).unwrap());

    let mut missing = sample_score("missing", 500, "Normal", 20);
    missing.replays.clear();
    let missing_id = insert_course_score(&mut conn, &missing).unwrap();
    assert!(!course_replay_attempt_is_complete(&conn, missing_id).unwrap());
    assert!(upsert_course_replay_slot(&conn, &sample_slot("missing", 0, missing_id, 500)).is_err());

    let mut mismatched = sample_score("mismatched", 500, "Normal", 30);
    mismatched.replays[0].chart_sha256 = [2; 32];
    let mismatched_id = insert_course_score(&mut conn, &mismatched).unwrap();
    assert!(!course_replay_attempt_is_complete(&conn, mismatched_id).unwrap());

    conn.execute(
        "INSERT INTO course_replay_slots (
            course_hash, ln_policy, rule_mode, slot, rule, course_score_id,
            played_at, ex_score, bp, max_combo, clear_rank
         ) VALUES ('missing', 'ForceLn', 'Beatoraja', 0, 'Always', ?1, 20, 500, 7, 123, ?2)",
        params![missing_id, ClearType::Normal as u8],
    )
    .unwrap();
    assert!(
        course_replay_slot(&conn, "missing", LN_POLICY, RuleMode::Beatoraja, 0).unwrap().is_none()
    );
    assert_eq!(
        course_replay_slot_presence(&conn, "missing", LN_POLICY, RuleMode::Beatoraja).unwrap(),
        [false; 4]
    );
}

#[test]
fn course_replay_slots_are_separate_per_ln_policy() {
    let mut conn = open_conn();
    let force_ln_id =
        insert_course_score(&mut conn, &sample_score("course-a", 500, "Normal", 10)).unwrap();
    let mut force_cn = sample_score("course-a", 700, "Normal", 20);
    force_cn.ln_policy = LnScorePolicy::ForceCn;
    let force_cn_id = insert_course_score(&mut conn, &force_cn).unwrap();

    upsert_course_replay_slot(&conn, &sample_slot("course-a", 0, force_ln_id, 500)).unwrap();
    let mut force_cn_slot = sample_slot("course-a", 0, force_cn_id, 700);
    force_cn_slot.ln_policy = LnScorePolicy::ForceCn;
    upsert_course_replay_slot(&conn, &force_cn_slot).unwrap();

    let force_ln =
        course_replay_slot(&conn, "course-a", LnScorePolicy::ForceLn, RuleMode::Beatoraja, 0)
            .unwrap()
            .unwrap();
    let force_cn =
        course_replay_slot(&conn, "course-a", LnScorePolicy::ForceCn, RuleMode::Beatoraja, 0)
            .unwrap()
            .unwrap();

    assert_eq!(force_ln.course_score_id, force_ln_id);
    assert_eq!(force_cn.course_score_id, force_cn_id);
    assert_eq!(
        course_replay_slot_presence(
            &conn,
            "course-a",
            LnScorePolicy::ForceLn,
            RuleMode::Beatoraja,
        )
        .unwrap(),
        [true, false, false, false]
    );
    assert_eq!(
        course_replay_slot_presence(
            &conn,
            "course-a",
            LnScorePolicy::ForceCn,
            RuleMode::Beatoraja,
        )
        .unwrap(),
        [true, false, false, false]
    );
}

#[test]
fn course_scores_are_separate_per_rule_mode() {
    let mut conn = open_conn();
    let beatoraja_id =
        insert_course_score(&mut conn, &sample_score("course-a", 400, "Hard", 10)).unwrap();
    let mut dx = sample_score("course-a", 900, "Normal", 20);
    dx.rule_mode = RuleMode::Dx;
    let dx_id = insert_course_score(&mut conn, &dx).unwrap();

    let beatoraja =
        best_course_score(&conn, "course-a", LN_POLICY, RuleMode::Beatoraja).unwrap().unwrap();
    let dx = best_course_score(&conn, "course-a", LN_POLICY, RuleMode::Dx).unwrap().unwrap();

    assert_eq!(beatoraja.course_score_id, beatoraja_id);
    assert_eq!(beatoraja.ex_score, 400);
    assert_eq!(dx.course_score_id, dx_id);
    assert_eq!(dx.ex_score, 900);
    assert_eq!(
        latest_course_score_id(&conn, "course-a", LN_POLICY, RuleMode::Beatoraja).unwrap(),
        Some(beatoraja_id)
    );
    assert_eq!(
        latest_course_score_id(&conn, "course-a", LN_POLICY, RuleMode::Dx).unwrap(),
        Some(dx_id)
    );
}

#[test]
fn course_replay_slots_are_separate_per_rule_mode() {
    let mut conn = open_conn();
    let beatoraja_id =
        insert_course_score(&mut conn, &sample_score("course-a", 500, "Normal", 10)).unwrap();
    let mut dx = sample_score("course-a", 700, "Normal", 20);
    dx.rule_mode = RuleMode::Dx;
    let dx_id = insert_course_score(&mut conn, &dx).unwrap();
    upsert_course_replay_slot(&conn, &sample_slot("course-a", 0, beatoraja_id, 500)).unwrap();
    let mut dx_slot = sample_slot("course-a", 0, dx_id, 700);
    dx_slot.rule_mode = RuleMode::Dx;
    upsert_course_replay_slot(&conn, &dx_slot).unwrap();

    let beatoraja =
        course_replay_slot(&conn, "course-a", LN_POLICY, RuleMode::Beatoraja, 0).unwrap().unwrap();
    let dx = course_replay_slot(&conn, "course-a", LN_POLICY, RuleMode::Dx, 0).unwrap().unwrap();

    assert_eq!(beatoraja.course_score_id, beatoraja_id);
    assert_eq!(beatoraja.ex_score, 500);
    assert_eq!(dx.course_score_id, dx_id);
    assert_eq!(dx.ex_score, 700);
    assert_eq!(
        course_replay_slot_presence(&conn, "course-a", LN_POLICY, RuleMode::Beatoraja).unwrap(),
        [true, false, false, false]
    );
    assert_eq!(
        course_replay_slot_presence(&conn, "course-a", LN_POLICY, RuleMode::Dx).unwrap(),
        [true, false, false, false]
    );
}
