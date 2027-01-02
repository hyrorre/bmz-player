use super::*;
use crate::bootstrap::profile_tests::ProfileTestDir;
use crate::storage::common::hash_to_hex;
use bmz_core::course::{CourseDefinition, CourseEntry, CourseKind};

pub(super) fn course_definition(chart_id: i64, sha256: [u8; 32]) -> CourseDefinition {
    CourseDefinition {
        key: "copy-fallback".to_string(),
        title: "Copy fallback".to_string(),
        kind: CourseKind::Course,
        entries: vec![
            CourseEntry {
                title_hint: String::new(),
                md5: None,
                sha256: Some(hash_to_hex(&sha256)),
                chart_id: Some(chart_id),
            };
            2
        ],
        constraints: Default::default(),
        trophies: Vec::new(),
        release: true,
    }
}

#[test]
fn ir_submission_requires_the_same_released_course_after_reimport() {
    use crate::app::course_flow_ir::course_still_released;
    use crate::ir::course_payload::course_identity_from_stored;
    use bmz_core::course::{CourseJudgeConstraint, CourseTrophy};

    let data = ProfileTestDir::new();
    let (mut boot, path, _) = super::boot_chart::registered_charts(&data);
    let db = &mut boot.library_db;
    let chart = db.chart_id_by_chart_file_path(&path).unwrap().unwrap();
    let sha = db.chart_sha256_by_chart_id(chart).unwrap().unwrap();
    let mut definition = course_definition(chart, sha);
    definition.trophies.push(CourseTrophy {
        name: "gold".into(),
        max_miss_rate: 1.0,
        min_score_rate: 90.0,
    });
    let id = db.upsert_course("test", &definition, 0, 1).unwrap();
    let started = db.course_by_id(id).unwrap().unwrap();
    let identity = course_identity_from_stored(db, &started).unwrap();
    assert!(course_still_released(db, &started, &identity));

    let mut private = definition.clone();
    private.release = false;
    let mut shorter = definition.clone();
    shorter.entries.pop();
    let mut changed = definition.clone();
    changed.constraints.judge = CourseJudgeConstraint::NoGood;
    let mut replaced = definition.clone();
    replaced.entries[1].sha256 = Some(hash_to_hex(&[42; 32]));
    replaced.entries[1].chart_id = None;
    let mut renamed = definition.clone();
    renamed.trophies[0].name = "platinum".into();
    let mut stricter = definition.clone();
    stricter.trophies[0].min_score_rate = 95.0;
    for edit in [shorter, changed, replaced, renamed, stricter, private] {
        assert_eq!(db.upsert_course("test", &edit, 0, 2).unwrap(), id);
        assert!(!course_still_released(db, &started, &identity), "{edit:?}");
    }
    let started_private = db.course_by_id(id).unwrap().unwrap();
    assert_eq!(db.upsert_course("test", &definition, 0, 3).unwrap(), id);
    assert!(course_still_released(db, &started, &identity));
    assert!(!course_still_released(db, &started_private, &identity));
}

#[test]
fn md5_course_repairs_a_reused_id_and_rejects_a_stale_launch() {
    use crate::storage::import::import_chart_file;

    let data = ProfileTestDir::new();
    let (mut boot, path, copy) = super::boot_chart::registered_charts(&data);
    let db = &mut boot.library_db;
    let id = db.chart_id_by_chart_file_path(&path).unwrap().unwrap();
    let copy_id = db.chart_id_by_chart_file_path(&copy).unwrap().unwrap();
    let chart = db.verified_chart_source(id).unwrap().chart;
    let mut definition = course_definition(id, chart.sha256);
    for entry in &mut definition.entries {
        entry.sha256 = None;
        entry.md5 = Some(hash_to_hex(&chart.md5));
    }
    let course = db.upsert_course("test", &definition, 0, 1).unwrap();
    let mut stale = db.course_by_id(course).unwrap().unwrap().definition;
    assert_eq!(stale.entries[0].chart_id, Some(id));
    std::fs::write(&path, "#TITLE Changed\n#BPM 180\n#00012:01\n").unwrap();
    let changed = import_chart_file(db, &path, None, None, 2).unwrap();
    assert_eq!(changed.chart_id, id);
    // A rescan can finish after the definition is read but before launch.
    assert!(resolve_course_chart_sources(db, &mut stale, None).is_err());
    db.repair_course_entry_chart_links_for_course(course).unwrap();
    let mut repaired = db.course_by_id(course).unwrap().unwrap().definition;
    assert!(repaired.entries.iter().all(|entry| entry.chart_id == Some(copy_id)));
    let verified = resolve_course_chart_sources(db, &mut repaired, None).unwrap();
    assert_eq!(verified[0].sha256, Some(hash_to_hex(&chart.sha256)));

    // If the last matching copy also changes, keep the course unresolved.
    std::fs::write(&copy, "#TITLE Replacement\n#BPM 160\n#00013:01\n").unwrap();
    assert_eq!(import_chart_file(db, &copy, None, None, 3).unwrap().chart_id, copy_id);
    let missing = db.course_by_id(course).unwrap().unwrap().definition;
    assert!(missing.entries.iter().all(|entry| entry.chart_id.is_none()));
}

#[test]
fn md5_course_links_left_stale_by_an_older_player_survive_only_until_rescan() {
    check_stale_course_links(false);
}

#[test]
fn sha256_course_links_left_stale_by_an_older_player_survive_only_until_rescan() {
    check_stale_course_links(true);
}

fn check_stale_course_links(with_sha256: bool) {
    use crate::storage::import::import_chart_file;

    let data = ProfileTestDir::new();
    let (mut boot, path, copy) = super::boot_chart::registered_charts(&data);
    let db = &mut boot.library_db;
    let id = db.chart_id_by_chart_file_path(&path).unwrap().unwrap();
    let copy_id = db.chart_id_by_chart_file_path(&copy).unwrap().unwrap();
    let chart = db.verified_chart_source(id).unwrap().chart;
    let mut definition = course_definition(id, chart.sha256);
    if !with_sha256 {
        for entry in &mut definition.entries {
            entry.sha256 = None;
            entry.md5 = Some(hash_to_hex(&chart.md5));
        }
    }
    let course = db.upsert_course("test", &definition, 0, 1).unwrap();
    std::fs::write(&path, "#TITLE Changed\n#BPM 180\n#00012:01\n").unwrap();
    assert_eq!(import_chart_file(db, &path, None, None, 2).unwrap().chart_id, id);
    let raw_link = |db: &LibraryDatabase| {
        db.conn()
            .query_row(
                "SELECT chart_id FROM course_entries WHERE course_id = ?1 AND position = 0",
                [course],
                |row| row.get::<_, Option<i64>>(0),
            )
            .unwrap()
    };
    for expected in [Some(copy_id), None] {
        if expected.is_none() {
            std::fs::write(&copy, "#TITLE Replacement\n#BPM 160\n#00013:01\n").unwrap();
            import_chart_file(db, &copy, None, None, 3).unwrap();
        }
        db.conn()
            .execute("UPDATE course_entries SET chart_id = ?1 WHERE course_id = ?2", [id, course])
            .unwrap();
        let (courses, titles) = db.courses_with_chart_titles().unwrap();
        let listed = courses[0].definition.entries[0].chart_id;
        // The editor's search results need not include this chart. Its title
        // must be available under the ID returned by the course list itself.
        assert_eq!(titles, db.course_chart_titles().unwrap());
        assert_eq!(titles.len(), usize::from(expected.is_some()));
        if let Some(resolved) = expected {
            assert_eq!(titles[&resolved].0, "Original");
        }
        assert!(!titles.contains_key(&id));
        assert_eq!(raw_link(db), Some(id), "listing must not write to the database");
        // The content is already different. Neither the previous nor the
        // current hash of the rescanned file matches the old course anymore.
        import_chart_file(db, &path, None, None, 4).unwrap();
        assert_eq!((listed, raw_link(db)), (expected, expected));
    }
}

#[test]
fn course_sources_resolve_changed_copies_before_metadata_and_preload() {
    let data = ProfileTestDir::new();
    let (mut boot, path, copy) = super::boot_chart::registered_charts(&data);
    let original_id = boot.library_db.chart_id_by_chart_file_path(&path).unwrap().unwrap();
    let copy_id = boot.library_db.chart_id_by_chart_file_path(&copy).unwrap().unwrap();
    let sha256 = boot.library_db.chart_sha256_by_chart_id(original_id).unwrap().unwrap();
    let definition = course_definition(original_id, sha256);
    let course_id = boot.library_db.upsert_course("test", &definition, 0, 1).unwrap();
    std::fs::write(&path, "#TITLE Changed\n#BPM 180\n#00012:01\n").unwrap();

    // The lightweight repair still sees a readable file; starting a course must
    // resolve its contents before choosing any stage's metadata or asset folder.
    boot.library_db.repair_course_entry_chart_links_for_course(course_id).unwrap();
    let mut definition = boot.library_db.course_by_id(course_id).unwrap().unwrap().definition;
    assert_eq!(definition.entries[0].chart_id, Some(original_id));
    assert!(
        crate::screens::play_session::scored_chart_metrics_for_chart(
            &boot.library_db,
            original_id,
            &Default::default(),
        )
        .is_err()
    );

    resolve_course_chart_sources(&boot.library_db, &mut definition, None).unwrap();
    assert!(definition.entries.iter().all(|entry| entry.chart_id == Some(copy_id)));
    let snapshot = course_play_metrics_from_library_metadata(
        &boot.library_db,
        &definition,
        boot.profile_config.play.ln_mode_policy,
        &[PlayStartOptions::default(), PlayStartOptions::default()],
    )
    .unwrap();
    assert_eq!(snapshot.first_chart.chart_id, copy_id);
    for entry in &definition.entries {
        let id = entry.chart_id.unwrap();
        assert_eq!(boot.library_db.chart_sha256_by_chart_id(id).unwrap(), Some(sha256));
        assert!(
            crate::screens::play_session::scored_chart_metrics_for_chart(
                &boot.library_db,
                id,
                &Default::default(),
            )
            .is_ok()
        );
    }
}

#[test]
fn course_sources_require_unavailable_stages_only_when_they_will_be_played() {
    check_unavailable_unplayed_stage(false);
}

#[test]
fn course_metadata_rejects_a_replaced_stage_even_when_its_id_is_unchanged() {
    check_course_metrics_after_rescan(false);
}

#[test]
fn course_background_metrics_reject_a_replaced_unplayed_stage() {
    check_course_metrics_after_rescan(true);
}

fn check_course_metrics_after_rescan(background: bool) {
    use crate::screens::play_session::scored_chart_metrics_for_chart;
    use crate::storage::import::import_chart_file;

    let data = ProfileTestDir::new();
    let (mut boot, first, second) = super::boot_chart::registered_charts(&data);
    let db = &mut boot.library_db;
    let first_id = db.chart_id_by_chart_file_path(&first).unwrap().unwrap();
    let second_id = db.chart_id_by_chart_file_path(&second).unwrap().unwrap();
    let song = db.verified_chart_source(first_id).unwrap().chart;
    let mut definition = course_definition(first_id, song.sha256);
    definition.entries[1].chart_id = Some(second_id);
    definition.entries[1].md5 = Some(hash_to_hex(&song.md5));
    definition.entries[1].sha256 = None;
    resolve_course_chart_sources(db, &mut definition, None).unwrap();
    let options = [PlayStartOptions::default(), PlayStartOptions::default()];
    let policy = boot.profile_config.play.ln_mode_policy;
    let initial =
        course_play_metrics_from_library_metadata(db, &definition, policy, &options).unwrap();
    assert_eq!(initial.metrics.total_notes, 2);
    let prepared = scored_chart_metrics_for_chart(db, first_id, &Default::default()).unwrap();
    let exact = |db: &LibraryDatabase, definition: &CourseDefinition| {
        course_play_metrics_for_definition_reusing_first(
            db,
            definition,
            &boot.app_config,
            policy,
            RuleMode::Beatoraja,
            &options,
            prepared.clone(),
        )
    };
    assert_eq!(exact(db, &definition).unwrap().total_notes, 2);
    std::fs::write(&second, "#TITLE Other\n#BPM 150\n#00011:01010101\n").unwrap();
    assert_eq!(import_chart_file(db, &second, None, None, 2).unwrap().chart_id, second_id);
    // The user fails on the first stage. The second stage will never be played
    // but still affects the course's maximum score, BP and LN policy.
    for sha in [None, Some(hash_to_hex(&song.sha256))] {
        definition.entries[1].sha256 = sha;
        if background {
            let result = exact(db, &definition);
            assert!(result.is_err(), "accepted replacement metrics: {result:?}");
        } else {
            assert!(
                course_play_metrics_from_library_metadata(db, &definition, policy, &options)
                    .is_err()
            );
        }
    }
}

#[test]
fn partial_course_replay_retains_metadata_when_unplayed_file_is_missing() {
    check_unavailable_unplayed_stage(true);
}

fn check_unavailable_unplayed_stage(remove_file: bool) {
    let data = ProfileTestDir::new();
    let (mut boot, path, copy) = super::boot_chart::registered_charts(&data);
    let copy_id = boot.library_db.chart_id_by_chart_file_path(&copy).unwrap().unwrap();
    let original_id = boot.library_db.chart_id_by_chart_file_path(&path).unwrap().unwrap();
    let sha256 = boot.library_db.chart_sha256_by_chart_id(original_id).unwrap().unwrap();
    let missing_path = path.with_file_name("missing.bms");
    std::fs::write(&missing_path, "#TITLE Missing\n#BPM 120\n#00011:01\n").unwrap();
    let missing_id = crate::storage::import::import_chart_file(
        &mut boot.library_db,
        &missing_path,
        None,
        None,
        1,
    )
    .unwrap()
    .chart_id;
    let mut definition = course_definition(original_id, sha256);
    definition.entries[1].chart_id = Some(missing_id);
    definition.entries[1].sha256 = boot
        .library_db
        .chart_sha256_by_chart_id(missing_id)
        .unwrap()
        .map(|hash| hash_to_hex(&hash));
    std::fs::write(&path, "#TITLE Changed\n#BPM 180\n#00012:01\n").unwrap();
    let course_id = boot.library_db.upsert_course("test", &definition, 0, 1).unwrap();
    if remove_file {
        std::fs::remove_file(&missing_path).unwrap();
    } else {
        std::fs::write(&missing_path, "#TITLE Changed later stage\n#BPM 180\n#00012:01\n").unwrap();
    }
    // Match the real replay launch: link repair must retain metadata even when
    // an unplayed stage is missing, then only played stages verify their files.
    boot.library_db.repair_course_entry_chart_links_for_course(course_id).unwrap();
    let mut definition = boot.library_db.course_by_id(course_id).unwrap().unwrap().definition;
    let before = definition.clone();
    assert!(resolve_course_chart_sources(&boot.library_db, &mut definition, None).is_err());
    assert_eq!(definition, before);

    // A replay that failed at stage 1 never loads stage 2, but still needs its
    // metadata for the course-wide score denominator and title list.
    resolve_course_chart_sources(&boot.library_db, &mut definition, Some(1)).unwrap();
    assert_eq!(definition.entries[0].chart_id, Some(copy_id));
    assert_eq!(definition.entries[1], before.entries[1]);
    let snapshot = course_play_metrics_from_library_metadata(
        &boot.library_db,
        &definition,
        boot.profile_config.play.ln_mode_policy,
        &[PlayStartOptions::default(), PlayStartOptions::default()],
    )
    .unwrap();
    assert_eq!(snapshot.first_chart.chart_id, copy_id);
    assert!(snapshot.titles.contains_key(&missing_id));
    assert_eq!(snapshot.metrics.total_notes, 2, "include the unplayed stage in the denominator");
    assert!(
        crate::screens::play_session::scored_chart_metrics_for_chart(
            &boot.library_db,
            copy_id,
            &Default::default(),
        )
        .is_ok()
    );
}
