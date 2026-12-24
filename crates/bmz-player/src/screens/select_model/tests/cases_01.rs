use super::*;

#[test]
fn mixed_folder_uses_each_charts_rule_independent_of_selection() {
    use bmz_core::key_mode::{InputKeyMode, PlayKeyModes};
    let (mut library, mut scores) = open_in_memory_dbs();
    let mut profile = crate::config::profile_config::ProfileConfig::new_default("test", "Test", 1);
    profile.normalize_play_mode_configs();
    profile.activate_play_mode(InputKeyMode::K9);
    profile.play.rule_mode = RuleMode::Dx;
    for (title, mode, rule) in [
        ("Alpha", KeyMode::K7, RuleMode::Beatoraja),
        ("Beta", KeyMode::K9, RuleMode::Dx),
        ("Other", KeyMode::K9, RuleMode::Beatoraja),
    ] {
        let mut chart = chart(title);
        chart.metadata.key_modes = PlayKeyModes::from_import(mode);
        library
            .upsert_chart_import(&record_for_chart(&format!("/songs/{title}.bms"), &chart))
            .unwrap();
        let mut score = score_for_chart(chart.identity.file_sha256);
        score.rule_mode = rule.as_str().into();
        scores.insert_score(&score).unwrap();
    }
    for active in [InputKeyMode::K9, InputKeyMode::K7] {
        profile.activate_play_mode(active);
        let rows = load_select_items_in_folder_for_rule_mode(
            &library,
            &scores,
            "/songs",
            profile.play.ln_mode_policy,
            profile.score_modes(),
        )
        .unwrap();
        let best = rows
            .iter()
            .filter_map(|item| match item {
                SelectItem::Chart(row) if row.best_score.is_some() => Some(row.display_title()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(best, ["Alpha", "Beta"]);
        let summary = select_folder_summary_for_rule_mode(
            &library,
            &scores,
            "/songs",
            SelectRowKind::Folder,
            profile.play.ln_mode_policy,
            profile.score_modes(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(summary.lamp_counts.iter().sum::<u32>(), 3);
        assert_eq!(summary.lamp_counts[0], 1);
    }
}

#[test]
fn load_select_items_in_folder_attaches_best_scores_by_hash() {
    let (mut library_db, mut score_db) = open_in_memory_dbs();
    let alpha = chart("Alpha");
    let beta = chart("Beta");

    library_db.upsert_chart_import(&record_for_chart("/songs/alpha.bms", &alpha)).unwrap();
    library_db.upsert_chart_import(&record_for_chart("/songs/beta.bms", &beta)).unwrap();
    score_db.insert_score(&score_for_chart(alpha.identity.file_sha256)).unwrap();

    let items =
        load_select_items_in_folder(&library_db, &score_db, "/songs", LnPolicySetting::AutoLn)
            .unwrap();

    let charts: Vec<_> = items
        .iter()
        .filter_map(|i| if let SelectItem::Chart(r) = i { Some(r) } else { None })
        .collect();
    assert_eq!(charts.len(), 2);
    assert_eq!(charts[0].display_title(), "Alpha");
    assert!(charts[0].best_score.is_some());
    assert_eq!(charts[1].display_title(), "Beta");
    assert!(charts[1].best_score.is_none());
}

#[test]
fn virtual_folder_root_filter_matches_in_memory_selection_and_tie_order() {
    let (mut library, _) = open_in_memory_dbs();
    // Alternate roots and reuse a single chart to exercise duplicate sort keys.
    let duplicate = chart("Same");
    for path in [
        "/a%b_/z/song.bms",
        "/outside/song.bms",
        "/a%b_/a/song.bms",
        "/A%b_/song.bms",
        "/a%b_suffix/song.bms",
        "/a%b_/pack.zip!/曲/song.bms",
    ] {
        library.upsert_chart_import(&record_for_chart(path, &duplicate)).unwrap();
    }
    library
        .conn()
        .execute(
            "UPDATE charts SET folder_path = replace(folder_path, '/', char(92))
         WHERE folder_path = '/a%b_/z'",
            [],
        )
        .unwrap();
    let all = library.list_all_charts().unwrap();
    assert_eq!(all.len(), 6);
    for roots in [vec![], vec!["/".to_string()], vec![r"\a%b_\".to_string(), "/a%b_/a".into()]] {
        let expected: Vec<_> = all
            .iter()
            .filter(|c| chart_is_in_active_song_roots(c, Some(&roots)))
            .map(|c| c.chart_id)
            .collect();
        let actual: Vec<_> = library
            .list_charts_in_song_roots(&roots, None)
            .unwrap()
            .into_iter()
            .map(|c| c.chart_id)
            .collect();
        assert_eq!(actual, expected, "{roots:?}");
        let small = library.small_song_root_charts(&roots, 32).unwrap().unwrap();
        assert_eq!(small.iter().map(|c| c.chart_id).collect::<Vec<_>>(), expected, "{roots:?}");
    }
}

#[test]
fn virtual_folder_profile_query_filters_library_charts() {
    let (mut library_db, score_db) = open_in_memory_dbs();
    let mut low = chart("Low");
    low.metadata.play_level = "5".to_string();
    let mut high = chart("High");
    high.metadata.play_level = "12".to_string();
    library_db.upsert_chart_import(&record_for_chart("/songs/low.bms", &low)).unwrap();
    library_db.upsert_chart_import(&record_for_chart("/songs/high.bms", &high)).unwrap();

    let profile_root = std::env::temp_dir().join(format!(
        "bmz-virtual-query-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    std::fs::create_dir_all(&profile_root).unwrap();
    std::fs::write(
        profile_root.join(VIRTUAL_FOLDER_CONFIG_FILE),
        r#"
version = 1

[[folders]]
id = "custom"
name = "CUSTOM"
query = "mode == '7K' && level >= 10"
"#,
    )
    .unwrap();

    let items = load_select_items_in_virtual_folder(
        &library_db,
        &score_db,
        &profile_root,
        "bmz-filter:custom",
        LnPolicySetting::AutoLn,
        RuleMode::Beatoraja,
        None,
    )
    .unwrap();
    let titles = items
        .iter()
        .filter_map(|item| match item {
            SelectItem::Chart(row) => Some(row.display_title()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(titles, ["High"]);
    let summary = virtual_folder_summary(
        &library_db,
        &score_db,
        &profile_root,
        "bmz-filter:custom",
        LnPolicySetting::AutoLn,
        RuleMode::Beatoraja,
        &["/songs".to_string()],
    )
    .unwrap();
    assert_eq!(summary.lamp_counts[0], 1);
    assert_eq!(summary.lamp_counts.iter().sum::<u32>(), 1);
    let inactive = virtual_folder_summary(
        &library_db,
        &score_db,
        &profile_root,
        "bmz-filter:custom",
        LnPolicySetting::AutoLn,
        RuleMode::Beatoraja,
        &["/other".to_string()],
    )
    .unwrap();
    assert_eq!(inactive.lamp_counts.iter().sum::<u32>(), 0);
    std::fs::remove_dir_all(profile_root).unwrap();
}

#[test]
fn virtual_folder_candidate_filters_match_full_evaluation() {
    let (mut library, mut scores) = open_in_memory_dbs();
    // Exercise the per-query paths even with a tiny fixture, as before index maintenance.
    library.conn().execute("DROP INDEX idx_charts_select_folder", []).unwrap();
    let profile = tempfile::tempdir().unwrap();
    let today = scores.recent_local_day_ranges(1).unwrap()[0].0;
    for (name, level) in [("Recent", "1e1"), ("Older", "10?"), ("No analysis", "0")] {
        let mut chart = chart(name);
        chart.metadata.play_level = level.into();
        chart.total_notes = 1;
        library
            .upsert_chart_import(&record_for_chart(&format!("/songs/{name}.bms"), &chart))
            .unwrap();
        if name == "Recent" {
            let mut score = score_for_chart(chart.identity.file_sha256);
            score.played_at = today;
            scores.insert_score(&score).unwrap();
            // A stored best can have a clear even with no imported play count.
            scores.conn().execute("UPDATE score_best SET play_count = 0", []).unwrap();
        }
    }
    library.conn().execute_batch(
        "UPDATE chart_analysis SET normal_notes = 8, scratch_notes = 2, long_notes = 2, long_scratch_notes = 0, density = 3;
         DELETE FROM chart_analysis WHERE chart_id = (SELECT id FROM charts WHERE title = 'No analysis');
         UPDATE chart_file_links SET chart_id = (SELECT id FROM charts WHERE title = 'Older')
         WHERE chart_id = (SELECT id FROM charts WHERE title = 'No analysis');"
    ).unwrap();
    library.conn().execute("UPDATE chart_files SET first_seen_at = ?1", [today]).unwrap();
    library
        .conn()
        .execute(
            "UPDATE chart_files SET first_seen_at = ?1 WHERE path LIKE '%Older.bms'",
            [today - 1],
        )
        .unwrap();
    let roots = ["/songs".to_owned()];
    for (filter, count) in [
        ("mode == '7K' && level == 10", 1),
        ("density >= 3 && density < 4", 2),
        ("scratch_rate >= 0.2 && long_note_rate == 0.2", 2),
        ("!(density < 3)", 3),
        ("clear == 5", 1),
        ("clear == 0", 2),
        ("clear > 0 && score_rate >= 88.88", 1),
        ("lamp_updated_at in local_day(0)", 1),
        ("score_updated_at in local_day(0)", 1),
        ("added_at in local_day(0)", 1),
    ] {
        // The tautologies use additional fields, forcing the general query evaluator.
        let reference = format!("({filter}) && (mode == '7K' || mode != '7K') && play_count >= 0");
        std::fs::write(profile.path().join(VIRTUAL_FOLDER_CONFIG_FILE), format!(
            "version = 1\n[[folders]]\nid = 'fast'\nname = 'Fast'\nquery = \"{filter}\"\n[[folders]]\nid = 'full'\nname = 'Full'\nquery = \"{reference}\"\n"
        )).unwrap();
        let result = |id| {
            let path = format!("bmz-filter:{id}");
            let items = load_select_items_in_virtual_folder(
                &library,
                &scores,
                profile.path(),
                &path,
                LnPolicySetting::AutoLn,
                RuleMode::Beatoraja,
                Some(&roots),
            )
            .unwrap();
            let summary = virtual_folder_summary(
                &library,
                &scores,
                profile.path(),
                &path,
                LnPolicySetting::AutoLn,
                RuleMode::Beatoraja,
                &roots,
            )
            .unwrap();
            (items.into_iter().map(|i| i.display_name().to_string()).collect::<Vec<_>>(), summary)
        };
        let actual = result("fast");
        assert_eq!(actual.0.len(), count, "{filter}");
        assert_eq!(actual, result("full"), "{filter}");
    }
}

#[test]
fn virtual_folder_skips_difficulty_table_enrichment() {
    let (mut library_db, score_db) = open_in_memory_dbs();
    let mut mirrorworld = chart("War in the Mirrorworld[ANOTHER]");
    mirrorworld.metadata.play_level = "11".to_string();
    library_db
        .upsert_chart_import(&record_for_chart("/songs/mirrorworld.bms", &mirrorworld))
        .unwrap();
    library_db
        .upsert_difficulty_table(&difficulty_table_for_md5(
            &mirrorworld.identity.file_md5,
            "sl",
            "0",
        ))
        .unwrap();

    let profile_root = std::env::temp_dir().join(format!(
        "bmz-virtual-no-table-enrichment-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    std::fs::create_dir_all(&profile_root).unwrap();
    std::fs::write(
        profile_root.join(VIRTUAL_FOLDER_CONFIG_FILE),
        r#"
version = 1

[[folders]]
id = "custom"
name = "CUSTOM"
query = "level == 11"
"#,
    )
    .unwrap();

    let items = load_select_items_in_virtual_folder(
        &library_db,
        &score_db,
        &profile_root,
        "bmz-filter:custom",
        LnPolicySetting::AutoLn,
        RuleMode::Beatoraja,
        None,
    )
    .unwrap();
    let row = items
        .iter()
        .find_map(|item| match item {
            SelectItem::Chart(row) => Some(row),
            _ => None,
        })
        .unwrap();

    assert_eq!(row.chart.as_ref().unwrap().play_level, "11");
    assert!(row.table_level.is_empty());
    assert_eq!(row.table_text, DifficultyTableText::default());
    std::fs::remove_dir_all(profile_root).unwrap();
}

#[test]
fn folder_enrichment_keeps_hash_metadata_for_duplicate_hashes() {
    let (mut library_db, mut score_db) = open_in_memory_dbs();
    let duplicate = chart("Duplicate");
    library_db
        .upsert_chart_import(&record_for_chart("/songs/first/duplicate.bms", &duplicate))
        .unwrap();
    library_db
        .upsert_chart_import(&record_for_chart("/songs/second/duplicate.bms", &duplicate))
        .unwrap();
    library_db
        .upsert_difficulty_table(&difficulty_table_for_md5(&duplicate.identity.file_md5, "★", "3"))
        .unwrap();
    score_db.insert_score(&score_for_chart(duplicate.identity.file_sha256)).unwrap();
    score_db
        .upsert_replay_slot(&crate::storage::score_db::ReplaySlotRecord {
            chart_sha256: duplicate.identity.file_sha256,
            ln_policy: LnScorePolicy::ForceLn,
            double_option: crate::select_options::DoubleOptionScoreBucket::Off,
            rule_mode: RuleMode::Beatoraja,
            slot: 0,
            rule: crate::config::profile_config::ReplaySlotRule::Always,
            replay_path: "replay/duplicate.toml".to_string(),
            played_at: 1_700_000_030,
            ex_score: Some(2),
            bp: Some(0),
            cb: Some(0),
            max_combo: Some(1),
            clear_rank: Some(ClearType::Normal as u8),
            source_kind: crate::storage::score_db::ScoreSourceKind::Local,
            source_path: String::new(),
            source_fingerprint: String::new(),
        })
        .unwrap();

    let items =
        load_select_items_in_folder(&library_db, &score_db, "/songs", LnPolicySetting::AutoLn)
            .unwrap();
    let rows = items
        .iter()
        .filter_map(|item| match item {
            SelectItem::Chart(row) => Some(row),
            _ => None,
        })
        .collect::<Vec<_>>();

    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|row| row.best_score.is_some()));
    assert!(rows.iter().all(|row| row.replay_slots == [true, false, false, false]));
    assert_eq!(rows.iter().map(|row| row.table_level.as_str()).collect::<Vec<_>>(), ["★3", "★3"]);
    assert_eq!(
        rows.iter().map(|row| row.table_text.table_level.as_str()).collect::<Vec<_>>(),
        ["★3", "★3"]
    );
}

#[test]
fn virtual_folder_deduplicates_sha256_before_limit() {
    let (mut library_db, mut score_db) = open_in_memory_dbs();
    let duplicate = chart("Duplicate");
    let unique = chart("A Unique");
    library_db
        .upsert_chart_import(&record_for_chart("/songs/first/duplicate.bms", &duplicate))
        .unwrap();
    library_db
        .upsert_chart_import(&record_for_chart("/songs/second/duplicate.bms", &duplicate))
        .unwrap();
    library_db.upsert_chart_import(&record_for_chart("/songs/unique.bms", &unique)).unwrap();
    score_db.insert_score(&score_for_chart(duplicate.identity.file_sha256)).unwrap();
    score_db.insert_score(&score_for_chart(duplicate.identity.file_sha256)).unwrap();
    score_db.insert_score(&score_for_chart(unique.identity.file_sha256)).unwrap();

    let profile_root = std::env::temp_dir().join(format!(
        "bmz-virtual-deduplicate-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    std::fs::create_dir_all(&profile_root).unwrap();
    std::fs::write(
        profile_root.join(VIRTUAL_FOLDER_CONFIG_FILE),
        r#"
version = 1

[[folders]]
id = "limited"
name = "LIMITED"
[folders.query]
filter = "mode == '7K'"
order_by = "play_count desc"
limit = 2
"#,
    )
    .unwrap();

    let items = load_select_items_in_virtual_folder(
        &library_db,
        &score_db,
        &profile_root,
        "bmz-filter:limited",
        LnPolicySetting::AutoLn,
        RuleMode::Beatoraja,
        None,
    )
    .unwrap();
    let titles = items
        .iter()
        .filter_map(|item| match item {
            SelectItem::Chart(row) => Some(row.display_title()),
            _ => None,
        })
        .collect::<Vec<_>>();

    assert_eq!(titles, ["Duplicate", "A Unique"]);
    std::fs::remove_dir_all(profile_root).unwrap();
}

#[test]
fn built_in_score_folders_exclude_no_play_scores() {
    let (mut library_db, mut score_db) = open_in_memory_dbs();
    let mut played = chart("Played");
    played.total_notes = 1;
    let mut no_play = chart("No Play");
    no_play.total_notes = 1;
    library_db.upsert_chart_import(&record_for_chart("/songs/played.bms", &played)).unwrap();
    library_db.upsert_chart_import(&record_for_chart("/songs/no-play.bms", &no_play)).unwrap();
    score_db.insert_score(&score_for_chart(played.identity.file_sha256)).unwrap();
    let mut no_play_score = score_for_chart(no_play.identity.file_sha256);
    no_play_score.clear_type = ClearType::NoPlay;
    score_db.insert_score(&no_play_score).unwrap();

    let profile_root = std::env::temp_dir().join(format!(
        "bmz-virtual-no-play-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    for path in ["bmz-filter:score-rank/aaa", "bmz-filter:my-best"] {
        let items = load_select_items_in_virtual_folder(
            &library_db,
            &score_db,
            &profile_root,
            path,
            LnPolicySetting::AutoLn,
            RuleMode::Beatoraja,
            None,
        )
        .unwrap();
        let titles = items
            .iter()
            .filter_map(|item| match item {
                SelectItem::Chart(row) => Some(row.display_title()),
                _ => None,
            })
            .collect::<Vec<_>>();

        assert_eq!(titles, ["Played"], "unexpected items in {path}");
    }
}

#[test]
fn built_in_rank_f_includes_failed_zero_and_excludes_no_play_and_rank_e() {
    let (mut library, mut scores) = open_in_memory_dbs();
    let profile = tempfile::tempdir().unwrap();
    for (title, result) in [
        ("Failed zero", Some((ClearType::Failed, 0))),
        ("Below boundary", Some((ClearType::Failed, 1110))),
        ("Cleared below boundary", Some((ClearType::Normal, 1000))),
        ("At boundary", Some((ClearType::Failed, 1111))),
        ("Above boundary", Some((ClearType::Normal, 1112))),
        ("No play zero", Some((ClearType::NoPlay, 0))),
        ("No record", None),
    ] {
        let mut chart = chart(title);
        // 1111 EX / 5000 max EX = exactly 22.22%.
        chart.total_notes = 2500;
        library
            .upsert_chart_import(&record_for_chart(&format!("/songs/{title}.bms"), &chart))
            .unwrap();
        if let Some((clear, ex)) = result {
            let mut record = score_for_chart(chart.identity.file_sha256);
            record.clear_type = clear;
            record.total_notes = chart.total_notes;
            record.score = ScoreState::default();
            record.score.judges.fast_great = ex;
            scores.insert_score(&record).unwrap();
        }
    }
    let load = |path: &str, roots: Option<&[String]>| {
        load_select_items_in_virtual_folder(
            &library,
            &scores,
            profile.path(),
            path,
            LnPolicySetting::AutoLn,
            RuleMode::Beatoraja,
            roots,
        )
        .unwrap()
        .iter()
        .map(|item| item.display_name().to_string())
        .collect::<Vec<_>>()
    };
    let roots = ["/songs".to_owned()];
    for scope in [None, Some(roots.as_slice())] {
        assert_eq!(
            load("bmz-filter:score-rank/f", scope),
            ["Below boundary", "Cleared below boundary", "Failed zero"]
        );
        assert_eq!(load("bmz-filter:score-rank/e", scope), ["Above boundary", "At boundary"]);
    }
    assert_eq!(
        load("bmz-filter:score-rank", None),
        ["RANK AAA", "RANK AA", "RANK A", "RANK B", "RANK C", "RANK D", "RANK E", "RANK F"]
    );
    let summary = virtual_folder_summary(
        &library,
        &scores,
        profile.path(),
        "bmz-filter:score-rank/f",
        LnPolicySetting::AutoLn,
        RuleMode::Beatoraja,
        &roots,
    )
    .unwrap();
    assert_eq!(summary.lamp_counts[0], 0);
    assert_eq!(summary.lamp_counts[1], 2);
    assert_eq!(summary.lamp_counts[5], 1);
    assert_eq!(summary.lamp_counts.iter().sum::<u32>(), 3);
}

#[test]
fn my_best_score_prefilter_preserves_selection_and_summary() {
    let (mut library, mut scores) = open_in_memory_dbs();
    let roots = [r"\songs\".to_string()];
    for i in (0..11).rev() {
        let played = chart(&format!("Chart {i:02}"));
        let path = format!("/songs/pack.zip!/chart-{i}/song.bms");
        library.upsert_chart_import(&record_for_chart(&path, &played)).unwrap();
        if i == 0 {
            library
                .upsert_chart_import(&record_for_chart("/songs/copy/song.bms", &played))
                .unwrap();
        }
        let mut score = score_for_chart(played.identity.file_sha256);
        if i == 0 {
            score.clear_type = ClearType::Failed;
        }
        scores.insert_score(&score).unwrap();
    }
    for (title, path) in [
        ("A Disabled root", "/songs-disabled/song.bms"),
        ("B Other LN policy", "/songs/other-ln/song.bms"),
        ("C Other rule", "/songs/other-rule/song.bms"),
        ("D Other DP bucket", "/songs/other-dp/song.bms"),
        ("E Unplayed", "/songs/unplayed/song.bms"),
    ] {
        let chart = chart(title);
        library.upsert_chart_import(&record_for_chart(path, &chart)).unwrap();
        let mut score = score_for_chart(chart.identity.file_sha256);
        match title.as_bytes()[0] {
            b'B' => score.ln_policy = LnScorePolicy::ForceCn,
            b'C' => score.rule_mode = RuleMode::Dx.as_str().into(),
            b'D' => score.double_option = crate::select_options::DoubleOptionScoreBucket::Battle,
            b'E' => continue,
            _ => {}
        }
        scores.insert_score(&score).unwrap();
    }

    let profile = tempfile::tempdir().unwrap();
    let path = "bmz-filter:my-best";
    let load = || {
        let items = load_select_items_in_virtual_folder(
            &library,
            &scores,
            profile.path(),
            path,
            LnPolicySetting::AutoLn,
            RuleMode::Beatoraja,
            Some(&roots),
        )
        .unwrap();
        let charts: Vec<_> = items
            .into_iter()
            .filter_map(|item| match item {
                SelectItem::Chart(row) => row.chart.map(|chart| (chart.chart_id, chart.title)),
                _ => None,
            })
            .collect();
        let summary = virtual_folder_summary(
            &library,
            &scores,
            profile.path(),
            path,
            LnPolicySetting::AutoLn,
            RuleMode::Beatoraja,
            &roots,
        )
        .unwrap();
        (charts, summary)
    };
    let outer = scores.conn().unchecked_transaction().unwrap();
    let optimized = load();
    assert!(!scores.conn().is_autocommit());
    outer.rollback().unwrap();
    std::fs::write(
        profile.path().join(VIRTUAL_FOLDER_CONFIG_FILE),
        r#"
version = 1
[[folders]]
id = "my-best"
name = "MY BEST"
[folders.query]
filter = "clear > 0 && !(play_count == 0)"
order_by = "play_count desc"
limit = 10
"#,
    )
    .unwrap();
    assert_eq!(optimized, load());
    assert_eq!(
        optimized.0.into_iter().map(|(_, title)| title).collect::<Vec<_>>(),
        (0..10).map(|i| format!("Chart {i:02}")).collect::<Vec<_>>()
    );
    assert_eq!(optimized.1.lamp_counts[1], 1);
}

#[test]
fn my_best_empty_roots_do_not_query_either_database() {
    let library = LibraryDatabase::from_connection(Connection::open_in_memory().unwrap());
    let scores = ScoreDatabase::from_connection(Connection::open_in_memory().unwrap());
    let profile = tempfile::tempdir().unwrap();
    let items = load_select_items_in_virtual_folder(
        &library,
        &scores,
        profile.path(),
        "bmz-filter:my-best",
        LnPolicySetting::AutoLn,
        RuleMode::Beatoraja,
        Some(&[]),
    )
    .unwrap();
    assert!(items.is_empty());
    let summary = virtual_folder_summary(
        &library,
        &scores,
        profile.path(),
        "bmz-filter:my-best",
        LnPolicySetting::AutoLn,
        RuleMode::Beatoraja,
        &[],
    )
    .unwrap();
    assert_eq!(summary, SelectFolderSummary::default());
}

#[test]
fn my_best_includes_ties_and_qualifying_charts_outside_the_initial_window() {
    let (mut library, mut scores) = open_in_memory_dbs();
    let profile = tempfile::tempdir().unwrap();
    for i in (0..48).rev() {
        let chart = chart(&format!("Chart {i:02}"));
        let path = format!("/wide/{i}/song.bms");
        library.upsert_chart_import(&record_for_chart(&path, &chart)).unwrap();
        scores.insert_score(&score_for_chart(chart.identity.file_sha256)).unwrap();
    }
    scores.conn().execute("UPDATE score_best SET play_count = 2", []).unwrap();
    let low = chart("Only local chart");
    library.upsert_chart_import(&record_for_chart("/small/song.bms", &low)).unwrap();
    scores.insert_score(&score_for_chart(low.identity.file_sha256)).unwrap();

    // Put an unprobed tie first in title order, regardless of SQLite's tie order.
    let (window, _) = scores.top_played_chart_hashes(RuleMode::Beatoraja, 32).unwrap();
    let outside = (0..48)
        .map(|i| chart(&format!("Chart {i:02}")))
        .find(|c| !window.contains(&hash_to_hex(&c.identity.file_sha256)))
        .unwrap();
    library
        .conn()
        .execute(
            "UPDATE charts SET title = 'A tie winner' WHERE sha256 = ?1",
            [hash_to_hex(&outside.identity.file_sha256)],
        )
        .unwrap();
    let load = |roots| {
        load_select_items_in_virtual_folder(
            &library,
            &scores,
            profile.path(),
            "bmz-filter:my-best",
            LnPolicySetting::AutoLn,
            RuleMode::Beatoraja,
            roots,
        )
        .unwrap()
    };
    let all = load(None);
    assert_eq!(all.len(), 10);
    assert_eq!(all[0].display_name(), "A tie winner");
    let small_roots = ["/small".to_string()];
    let small = load(Some(&small_roots));
    assert_eq!(small.len(), 1);
    assert_eq!(small[0].display_name(), "Only local chart");
}

#[test]
fn my_best_override_can_include_unplayed_charts() {
    let (mut library, scores) = open_in_memory_dbs();
    let unplayed = chart("Unplayed");
    library.upsert_chart_import(&record_for_chart("/songs/unplayed.bms", &unplayed)).unwrap();
    let profile = tempfile::tempdir().unwrap();
    std::fs::write(
        profile.path().join(VIRTUAL_FOLDER_CONFIG_FILE),
        r#"
version = 1
[[folders]]
id = "my-best"
name = "MY BEST"
query = "play_count > 0 || play_count == 0"
"#,
    )
    .unwrap();
    let items = load_select_items_in_virtual_folder(
        &library,
        &scores,
        profile.path(),
        "bmz-filter:my-best",
        LnPolicySetting::AutoLn,
        RuleMode::Beatoraja,
        None,
    )
    .unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].display_name(), "Unplayed");
}

#[test]
fn load_select_items_in_folder_attaches_replay_slots_from_replay_slots_table() {
    let (mut library_db, mut score_db) = open_in_memory_dbs();
    let alpha = chart("Alpha");

    library_db.upsert_chart_import(&record_for_chart("/songs/alpha.bms", &alpha)).unwrap();
    for slot in 0..4_u8 {
        score_db
            .upsert_replay_slot(&crate::storage::score_db::ReplaySlotRecord {
                chart_sha256: alpha.identity.file_sha256,
                ln_policy: LnScorePolicy::ForceLn,
                double_option: crate::select_options::DoubleOptionScoreBucket::Off,
                rule_mode: RuleMode::Beatoraja,
                slot,
                rule: crate::config::profile_config::ReplaySlotRule::Always,
                replay_path: format!("replay/{slot}.toml"),
                played_at: 1_700_000_030 + slot as i64,
                ex_score: Some(10 * slot as u32),
                bp: Some(0),
                cb: Some(0),
                max_combo: Some(10),
                clear_rank: Some(ClearType::Normal as u8),
                source_kind: crate::storage::score_db::ScoreSourceKind::Local,
                source_path: String::new(),
                source_fingerprint: String::new(),
            })
            .unwrap();
    }

    let items =
        load_select_items_in_folder(&library_db, &score_db, "/songs", LnPolicySetting::AutoLn)
            .unwrap();

    let row = items
        .iter()
        .find_map(|i| if let SelectItem::Chart(r) = i { Some(r) } else { None })
        .unwrap();
    assert_eq!(row.replay_slots, [true, true, true, true]);
}

#[test]
fn load_select_items_uses_profile_ln_policy_for_score_lookup() {
    let (mut library_db, mut score_db) = open_in_memory_dbs();
    let mut alpha = chart("Alpha");
    alpha.long_notes.push(undefined_ln_pair());
    library_db.upsert_chart_import(&record_for_chart("/songs/alpha.bms", &alpha)).unwrap();
    let mut force_ln_score = score_for_chart(alpha.identity.file_sha256);
    force_ln_score.ln_policy = LnScorePolicy::ForceLn;
    force_ln_score.score.judges.fast_pgreat = 50;
    let mut force_cn_score = score_for_chart(alpha.identity.file_sha256);
    force_cn_score.ln_policy = LnScorePolicy::ForceCn;
    force_cn_score.score.judges.fast_pgreat = 100;
    score_db.insert_score(&force_ln_score).unwrap();
    score_db.insert_score(&force_cn_score).unwrap();

    let items =
        load_select_items_in_folder(&library_db, &score_db, "/songs", LnPolicySetting::AutoCn)
            .unwrap();

    let row = items
        .iter()
        .find_map(|i| if let SelectItem::Chart(r) = i { Some(r) } else { None })
        .unwrap();
    assert_eq!(row.best_score.as_ref().map(|s| s.ln_policy), Some(LnScorePolicy::ForceCn));
    assert_eq!(row.best_score.as_ref().map(|s| s.ex_score), Some(200));
    let chart = row.chart.as_ref().unwrap();
    for setting in [LnPolicySetting::AutoLn, LnPolicySetting::AutoCn, LnPolicySetting::AutoHcn] {
        for rule in [RuleMode::Beatoraja, RuleMode::Dx] {
            let inputs = library_db.folder_score_inputs(&["/songs"], setting, rule).unwrap();
            assert_eq!(
                inputs,
                [(
                    score_key_for_chart(chart, setting, rule),
                    chart.scored_total_notes_for_setting(setting)
                )]
            );
        }
    }
}

#[test]
fn load_select_items_in_folder_flattens_song_subfolders() {
    let (mut library_db, score_db) = open_in_memory_dbs();
    let chart_a = chart("A");
    let chart_b = chart("B");

    library_db.upsert_chart_import(&record_for_chart("/bms/song_a/a.bms", &chart_a)).unwrap();
    library_db.upsert_chart_import(&record_for_chart("/bms/song_b/b.bms", &chart_b)).unwrap();

    let items =
        load_select_items_in_folder(&library_db, &score_db, "/bms", LnPolicySetting::AutoLn)
            .unwrap();

    // Song folders are not folder entries: their charts appear directly, as in beatoraja.
    let mut shape = listing_shape(&items);
    shape.sort();
    assert_eq!(shape, ["chart A", "chart B"]);
}

#[test]
fn folder_with_its_own_charts_lists_only_them() {
    // beatoraja does not scan below a folder that contains charts, so the sub-folder
    // charts stay out of the list. The same-folder view uses this listing too.
    let paths = ["/bms/song/a.bms", "/bms/song/sabun/b.bms", "/bms/song/extra.zip!/c.bms"];
    assert_eq!(listing_shape(&folder_listing(&paths, "/bms/song")), ["chart 0"]);
}

#[test]
fn song_folder_with_nested_charts_is_flattened_and_hides_the_nested_charts() {
    // The reported case: a song folder with a sabun archive or sub-folder was shown as a
    // folder entry. beatoraja lists its own charts in the parent and ignores the rest.
    let paths = [
        "/bms/event/song1/a.bms",
        "/bms/event/song1/sabun.zip!/b.bms",
        "/bms/event/song1/hidden/c.bms",
        "/bms/event/song2/d.bms",
    ];
    let mut shape = listing_shape(&folder_listing(&paths, "/bms/event"));
    shape.sort();
    assert_eq!(shape, ["chart 0", "chart 3"]);
}

#[test]
fn package_folders_show_only_when_no_song_folder_is_beside_them() {
    let packages = ["/bms/pack_a/song/a.bms", "/bms/pack_b/inner/song/b.bms"];
    assert_eq!(
        listing_shape(&folder_listing(&packages, "/bms")),
        ["folder pack_a /bms/pack_a", "folder pack_b /bms/pack_b"]
    );

    // One song folder beside them turns the level into a chart list, and beatoraja
    // has no row for the packages there, such as a doubly nested `song/song/` folder.
    let mixed = [packages[0], packages[1], "/bms/song_c/c.bms"];
    assert_eq!(listing_shape(&folder_listing(&mixed, "/bms")), ["chart 2"]);
}

fn folder_listing(paths: &[&str], folder: &str) -> Vec<SelectItem> {
    let (mut library_db, score_db) = open_in_memory_dbs();
    for (index, path) in paths.iter().enumerate() {
        let chart = chart(&format!("{index}"));
        library_db.upsert_chart_import(&record_for_chart(path, &chart)).unwrap();
    }
    load_select_items_in_folder(&library_db, &score_db, folder, LnPolicySetting::AutoLn).unwrap()
}

fn listing_shape(items: &[SelectItem]) -> Vec<String> {
    items
        .iter()
        .map(|item| match item {
            SelectItem::Folder { path, name, .. } => format!("folder {name} {path}"),
            SelectItem::Chart(chart) => format!("chart {}", chart.display_title()),
            _ => "other".to_string(),
        })
        .collect()
}

#[test]
fn archive_with_one_inner_folder_lists_like_the_extracted_folder() {
    // A song archive wrapping one folder shows its charts like a top-level archive.
    let wrapped = folder_listing(&["/bms/pack.zip!/song/a.bms"], "/bms");
    assert_eq!(listing_shape(&wrapped), ["chart 0"]);
    assert_eq!(
        listing_shape(&folder_listing(&["/bms/pack.zip!/a.bms"], "/bms")),
        listing_shape(&wrapped)
    );

    // A pack archive wrapping one folder of songs shows that folder, not `pack.rar!`.
    let pack =
        folder_listing(&["/bms/pack.RAR!/Pack/x/a.bms", "/bms/pack.RAR!/Pack/y/b.bms"], "/bms");
    assert_eq!(listing_shape(&pack), ["folder Pack /bms/pack.RAR!/Pack"]);
    let inside = folder_listing(
        &["/bms/pack.RAR!/Pack/x/a.bms", "/bms/pack.RAR!/Pack/y/b.bms"],
        "/bms/pack.RAR!/Pack",
    );
    assert_eq!(listing_shape(&inside), ["chart 0", "chart 1"]);
}

#[test]
fn archive_level_stays_when_it_has_several_folders() {
    let several = folder_listing(&["/bms/set.7z!/x/a.bms", "/bms/set.7z!/y/b.bms"], "/bms");
    // The archive level shows like the extracted folder, without the extension and `!`.
    assert_eq!(listing_shape(&several), ["folder set /bms/set.7z!"]);

    // Root charts stop browsing below the archive root, as for ordinary song folders.
    let own_charts = folder_listing(&["/bms/set.zip!/a.bms", "/bms/set.zip!/x/b.bms"], "/bms");
    assert_eq!(listing_shape(&own_charts), ["chart 0"]);
    let dotted = folder_listing(&["/bms/v1.2.RAR!/x/a.bms", "/bms/v1.2.RAR!/y/b.bms"], "/bms");
    assert_eq!(listing_shape(&dotted), ["folder v1.2 /bms/v1.2.RAR!"]);

    // An ordinary folder ending with `!` is not an archive.
    let folder = folder_listing(&["/bms/Wow!/song/a.bms"], "/bms");
    assert_eq!(listing_shape(&folder), ["folder Wow! /bms/Wow!"]);
}

#[test]
fn archive_contents_can_be_browsed_through_multiple_groups() {
    let paths = ["/bms/set.7z!/group_a/x/a.bms", "/bms/set.7z!/group_b/y/b.bms"];
    assert_eq!(listing_shape(&folder_listing(&paths, "/bms")), ["folder set /bms/set.7z!"]);
    assert_eq!(
        listing_shape(&folder_listing(&paths, "/bms/set.7z!")),
        ["folder group_a /bms/set.7z!/group_a", "folder group_b /bms/set.7z!/group_b"]
    );
    assert_eq!(listing_shape(&folder_listing(&paths, "/bms/set.7z!/group_a")), ["chart 0"]);
    assert_eq!(listing_shape(&folder_listing(&paths, "/bms/set.7z!/group_b")), ["chart 1"]);
}

#[test]
fn archive_song_folders_hide_their_descendants() {
    let paths = [
        "/bms/set.zip!/a.bms",
        "/bms/set.zip!/song/b.bms",
        "/bms/set.zip!/group/c.bms",
        "/bms/set.zip!/group/deep/song/d.bms",
        "/bms/set.zip!/group/deep/song/sabun/e.bms",
    ];
    assert_eq!(listing_shape(&folder_listing(&paths, "/bms/set.zip!")), ["chart 0"]);
    assert_eq!(listing_shape(&folder_listing(&paths, "/bms/set.zip!/group")), ["chart 2"]);
    assert_eq!(listing_shape(&folder_listing(&paths, "/bms/set.zip!/group/deep")), ["chart 3"]);
    assert_eq!(
        listing_shape(&folder_listing(&paths, "/bms/set.zip!/group/deep/song")),
        ["chart 3"]
    );
    // A shallow song also keeps a parallel deeper group out of the list.
    let mixed = ["/bms/set.zip!/song/a.bms", "/bms/set.zip!/group/song/b.bms"];
    assert_eq!(listing_shape(&folder_listing(&mixed, "/bms/set.zip!")), ["chart 0"]);
}

#[test]
fn archive_wrapper_with_own_charts_stops_at_the_song_in_every_format() {
    for extension in ["zip", "RAR", "7z", "7zip", "tar.gz", "tgz", "lzh", "lha"] {
        let archive = format!("/bms/set.{extension}!");
        let own = format!("{archive}/Pack/a.bms");
        let deep = format!("{archive}/Pack/group/song/b.bms");
        let paths = [own.as_str(), deep.as_str()];
        assert_eq!(listing_shape(&folder_listing(&paths, "/bms")), ["chart 0"], "{extension}");
        assert_eq!(listing_shape(&folder_listing(&paths, &format!("{archive}/Pack"))), ["chart 0"]);
        assert_eq!(
            listing_shape(&folder_listing(&paths, &format!("{archive}/Pack/group"))),
            ["chart 1"]
        );
    }
}

#[test]
fn archive_folder_summary_and_reachability_stop_below_song_folders() {
    let (mut library_db, mut score_db) = open_in_memory_dbs();
    let folders = [
        "/bms/set.zip!/group_a/song",
        "/bms/set.zip!/group_a/song/sabun",
        "/bms/set.zip!/group_b/deep/song",
        "/bms/set.zip!/group_c/song",
    ];
    for (index, folder) in folders.iter().enumerate() {
        let chart = chart(&format!("{index}"));
        library_db
            .upsert_chart_import(&record_for_chart(&format!("{folder}/chart.bms"), &chart))
            .unwrap();
        if index != 0 {
            score_db.insert_score(&score_for_chart(chart.identity.file_sha256)).unwrap();
        }
    }
    for root in ["/bms", "/bms/set.zip!"] {
        let mut reachable = reachable_chart_folders(&library_db, root).unwrap();
        reachable.sort();
        assert_eq!(reachable, [folders[0], folders[2], folders[3]]);
        let summary = select_folder_summary(
            &library_db,
            &score_db,
            root,
            SelectRowKind::Folder,
            LnPolicySetting::AutoLn,
        )
        .unwrap()
        .unwrap();
        assert_eq!(summary.lamp_counts[0], 1);
        assert_eq!(summary.lamp_counts[5], 2);
        assert_eq!(summary.lamp_counts.iter().sum::<u32>(), 3);
    }
}

#[test]
fn archive_deep_chain_reaches_the_leaf_song() {
    let (mut library_db, score_db) = open_in_memory_dbs();
    let mut folder = "/bms/set.zip!".to_string();
    let mut folders = Vec::new();
    for _ in 0..32 {
        folders.push(folder.clone());
        folder.push_str("/inner");
    }
    let leaf = folders.last().unwrap();
    library_db
        .upsert_chart_import(&record_for_chart(&format!("{leaf}/chart.bms"), &chart("Deep")))
        .unwrap();
    let reachable = reachable_chart_folders(&library_db, "/bms/set.zip!").unwrap();
    assert_eq!(reachable.as_slice(), std::slice::from_ref(leaf));
    for (index, folder) in folders.iter().enumerate() {
        let items =
            load_select_items_in_folder(&library_db, &score_db, folder, LnPolicySetting::AutoLn)
                .unwrap();
        if index < 30 {
            assert_eq!(items.len(), 1);
            assert!(matches!(&items[0], SelectItem::Folder { path, .. }
                if path == &folders[index + 1]));
        } else {
            assert_eq!(listing_shape(&items), ["chart Deep"]);
        }
    }
}

#[test]
fn archive_internal_directory_names_are_not_treated_as_containers() {
    let paths = ["/bms/set.zip!/group.7z!/inner/song/a.bms"];
    assert_eq!(
        listing_shape(&folder_listing(&paths, "/bms/set.zip!")),
        ["folder group.7z! /bms/set.zip!/group.7z!"]
    );
}

#[test]
fn load_select_items_in_folder_with_filters_hides_charts_outside_active_roots() {
    let (mut library_db, score_db) = open_in_memory_dbs();
    let active = chart("Active Song");
    let stale = chart("Stale Song");
    library_db
        .upsert_chart_import(&record_for_chart("/songs/enabled/active.bms", &active))
        .unwrap();
    library_db.upsert_chart_import(&record_for_chart("/songs/removed/stale.bms", &stale)).unwrap();

    let active_roots = vec!["/songs/enabled".to_string()];
    let items = load_select_items_in_folder_for_rule_mode_with_filters(
        &library_db,
        &score_db,
        "/songs",
        LnPolicySetting::AutoLn,
        RuleMode::Beatoraja,
        &[],
        Some(&active_roots),
        None,
    )
    .unwrap();

    let titles: Vec<_> = items
        .iter()
        .filter_map(|item| {
            if let SelectItem::Chart(row) = item { Some(row.display_title()) } else { None }
        })
        .collect();
    assert_eq!(titles, vec!["Active Song"]);
}

#[test]
fn select_folder_summary_counts_recursive_folder_lamps() {
    let (mut library_db, mut score_db) = open_in_memory_dbs();
    let normal = PlayableChart { total_notes: 1, ..chart("Normal") };
    let hard = PlayableChart { total_notes: 1, ..chart("Hard") };
    let clear_only = PlayableChart { total_notes: 1, ..chart("Clear only") };
    let unplayed = chart("Unplayed");
    let nested = chart("Nested");
    let outside = chart("Outside");
    // `/songs/folder` holds two packages; the summary follows them down to their songs.
    library_db
        .upsert_chart_import(&record_for_chart("/songs/folder/pack_a/song/normal.bms", &normal))
        .unwrap();
    library_db
        .upsert_chart_import(&record_for_chart("/songs/folder/pack_b/song/hard.bms", &hard))
        .unwrap();
    library_db
        .upsert_chart_import(&record_for_chart("/songs/folder/pack_b/song/unplayed.bms", &unplayed))
        .unwrap();
    library_db
        .upsert_chart_import(&record_for_chart("/songs/folder/pack_b/song/clear.bms", &clear_only))
        .unwrap();
    // Charts below a song folder cannot be opened from the folder, so they are not counted.
    library_db
        .upsert_chart_import(&record_for_chart(
            "/songs/folder/pack_b/song/sabun/nested.bms",
            &nested,
        ))
        .unwrap();
    library_db.upsert_chart_import(&record_for_chart("/songs/outside.bms", &outside)).unwrap();
    score_db.insert_score(&score_for_chart(normal.identity.file_sha256)).unwrap();
    let mut hard_score = score_for_chart(hard.identity.file_sha256);
    hard_score.clear_type = ClearType::Hard;
    hard_score.score = ScoreState::default();
    score_db.insert_score(&hard_score).unwrap();
    score_db.update_score_clear_only(&score_for_chart(clear_only.identity.file_sha256)).unwrap();
    score_db.insert_score(&score_for_chart(nested.identity.file_sha256)).unwrap();
    score_db.insert_score(&score_for_chart(outside.identity.file_sha256)).unwrap();

    let summary = select_folder_summary(
        &library_db,
        &score_db,
        "/songs/folder",
        SelectRowKind::Folder,
        LnPolicySetting::AutoLn,
    )
    .unwrap()
    .unwrap();

    assert_eq!(summary.lamp_counts[0], 1);
    assert_eq!(summary.lamp_counts[5], 2);
    assert_eq!(summary.lamp_counts[6], 1);
    assert_eq!(summary.lamp_counts.iter().sum::<u32>(), 4);
    assert_eq!(summary.score_rank_counts, [2, 1, 0, 0, 0, 0, 0, 0, 1]);
    assert_eq!(summary.clear_type(), "");
}

#[test]
fn root_folder_items_returns_folder_per_root() {
    let roots = vec!["/bms/a".to_string(), "/bms/b".to_string()];
    let items = root_folder_items(&roots);

    assert_eq!(items.len(), 2);
    assert!(matches!(&items[0], SelectItem::Folder { name, .. } if name == "a"));
    assert!(matches!(&items[1], SelectItem::Folder { name, .. } if name == "b"));
}

#[test]
fn collection_cache_tracks_local_changes_library_updates_and_profile_reset() {
    let (mut library_db, score_db) = open_in_memory_dbs();
    let mut collection_db = open_in_memory_collection_db();
    let shared = chart("Cached favorite");
    library_db.upsert_chart_import(&record_for_chart("/pack-a/song/shared.bms", &shared)).unwrap();
    let mut items = load_select_items_in_folder(
        &library_db,
        &score_db,
        "/pack-a/song",
        LnPolicySetting::AutoLn,
    )
    .unwrap();
    let mut cache = SelectCollectionCache::default();
    cache.apply(&library_db, &collection_db, &mut items).unwrap();
    let flags = |items: &[SelectItem]| match &items[0] {
        SelectItem::Chart(row) => (row.favorite_chart, row.favorite_song),
        _ => panic!("expected chart"),
    };
    assert_eq!(flags(&items), (false, false));
    let hints =
        crate::storage::collection_db::FavoriteHints::new("Cached favorite", "", "/pack-a/song");
    collection_db.toggle_favorite_chart(shared.identity.file_sha256, &hints, 1).unwrap();
    collection_db.upsert_favorite_song(shared.identity.file_sha256, &hints, 1).unwrap();
    cache.apply(&library_db, &collection_db, &mut items).unwrap();
    assert_eq!(flags(&items), (true, true));
    // New duplicate folders must join the cached song favorite after a scan/import.
    library_db.upsert_chart_import(&record_for_chart("/pack-b/song/shared.bms", &shared)).unwrap();
    let mut duplicate = load_select_items_in_folder(
        &library_db,
        &score_db,
        "/pack-b/song",
        LnPolicySetting::AutoLn,
    )
    .unwrap();
    cache.apply(&library_db, &collection_db, &mut duplicate).unwrap();
    assert_eq!(flags(&duplicate), (true, true));
    collection_db.toggle_favorite_chart(shared.identity.file_sha256, &hints, 2).unwrap();
    cache.apply(&library_db, &collection_db, &mut items).unwrap();
    assert_eq!(flags(&items), (false, true));
    cache.invalidate();
    cache.apply(&library_db, &open_in_memory_collection_db(), &mut items).unwrap();
    assert_eq!(flags(&items), (false, false));
}

#[test]
fn collection_cache_observes_other_connection_commits() {
    let (library_db, _) = open_in_memory_dbs();
    let stamp =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir =
        std::env::temp_dir().join(format!("bmz-collection-cache-{}-{stamp}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("collection.db");
    let mut connection = Connection::open(&path).unwrap();
    run_migrations(&mut connection, COLLECTION_MIGRATIONS).unwrap();
    drop(connection);
    let collection = CollectionDatabase::open(&path).unwrap();
    let mut writer = CollectionDatabase::open(&path).unwrap();
    let mut cache = SelectCollectionCache::default();
    let mut row = missing_favorite_chart_item_for_test();
    cache.apply(&library_db, &collection, std::slice::from_mut(&mut row)).unwrap();
    writer
        .toggle_favorite_chart(
            [7; 32],
            &crate::storage::collection_db::FavoriteHints::new("Favorite", "", ""),
            1,
        )
        .unwrap();
    cache.apply(&library_db, &collection, std::slice::from_mut(&mut row)).unwrap();
    assert!(matches!(&row, SelectItem::Chart(row) if row.favorite_chart));
    drop(writer);
    drop(collection);
    std::fs::remove_dir_all(dir).unwrap();
}

fn missing_favorite_chart_item_for_test() -> SelectItem {
    SelectItem::Chart(SelectChartRow {
        table_mode: None,
        last_played_at: None,
        lr2_added_at: None,
        chart: None,
        chart_analysis: None,
        has_document: false,
        fallback_title: "Favorite".into(),
        fallback_artist: String::new(),
        entry_sha256: Some([7; 32]),
        download_metadata: Default::default(),
        best_score: None,
        replay_slots: [false; 4],
        favorite_chart: false,
        favorite_song: false,
        table_level: String::new(),
        table_text: Default::default(),
    })
}

#[test]
fn favorite_song_resolves_all_duplicate_sha256_folders() {
    let (mut library_db, score_db) = open_in_memory_dbs();
    let mut collection_db = open_in_memory_collection_db();
    let shared = chart("Shared");
    library_db.upsert_chart_import(&record_for_chart("/pack-a/song/shared.bms", &shared)).unwrap();
    library_db.upsert_chart_import(&record_for_chart("/pack-b/song/shared.bms", &shared)).unwrap();
    collection_db
        .upsert_favorite_song(
            shared.identity.file_sha256,
            &crate::storage::collection_db::FavoriteHints::new("Shared", "artist", "/pack-a/song"),
            10,
        )
        .unwrap();

    assert_eq!(
        favorite_song_representatives_for_folder(&library_db, &collection_db, "/pack-a/song")
            .unwrap(),
        vec![shared.identity.file_sha256]
    );
    assert_eq!(
        favorite_song_representatives_for_folder(&library_db, &collection_db, "/pack-b/song")
            .unwrap(),
        vec![shared.identity.file_sha256]
    );

    let items = load_select_items_for_favorite_song(
        &library_db,
        &score_db,
        &collection_db,
        shared.identity.file_sha256,
        LnPolicySetting::AutoLn,
        RuleMode::Beatoraja,
        &[],
        None,
        None,
    )
    .unwrap();
    let folders: HashSet<String> = items
        .iter()
        .filter_map(|item| match item {
            SelectItem::Chart(row) => row.chart.as_ref().map(|chart| chart.folder_path.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(folders.len(), 2);
    assert!(folders.contains("/pack-a/song"));
    assert!(folders.contains("/pack-b/song"));
    assert!(items.iter().all(|item| match item {
        SelectItem::Chart(row) => row.favorite_song,
        _ => true,
    }));
}

#[test]
fn load_select_items_attaches_table_level_via_md5() {
    let (mut library_db, score_db) = open_in_memory_dbs();
    let alpha = chart("Alpha");
    library_db.upsert_chart_import(&record_for_chart("/songs/alpha.bms", &alpha)).unwrap();

    let table = difficulty_table_for_md5(&alpha.identity.file_md5, "★", "3");
    library_db.upsert_difficulty_table(&table).unwrap();

    let items =
        load_select_items_in_folder(&library_db, &score_db, "/songs", LnPolicySetting::AutoLn)
            .unwrap();

    let row = items
        .iter()
        .find_map(|i| if let SelectItem::Chart(r) = i { Some(r) } else { None })
        .unwrap();
    assert_eq!(row.table_level, "★3");
    assert_eq!(row.table_text.table_name, "Table");
    assert_eq!(row.table_text.table_level, "★3");
    assert_eq!(row.table_text.table_full, "★3Table");
}

#[test]
fn load_select_items_joins_multiple_table_levels_with_slash() {
    let (mut library_db, score_db) = open_in_memory_dbs();
    let alpha = chart("Alpha");
    library_db.upsert_chart_import(&record_for_chart("/songs/alpha.bms", &alpha)).unwrap();

    library_db
        .upsert_difficulty_table(&difficulty_table_for_md5(&alpha.identity.file_md5, "★", "3"))
        .unwrap();
    library_db
        .upsert_difficulty_table(&difficulty_table_for_md5(&alpha.identity.file_md5, "☆", "5"))
        .unwrap();

    let items =
        load_select_items_in_folder(&library_db, &score_db, "/songs", LnPolicySetting::AutoLn)
            .unwrap();

    let row = items
        .iter()
        .find_map(|i| if let SelectItem::Chart(r) = i { Some(r) } else { None })
        .unwrap();
    assert!(row.table_level.contains("★3"), "got: {}", row.table_level);
    assert!(row.table_level.contains("☆5"), "got: {}", row.table_level);
    assert!(row.table_level.contains('/'), "got: {}", row.table_level);
}

#[test]
fn load_select_items_falls_back_to_sha256_when_no_md5_match() {
    let (mut library_db, score_db) = open_in_memory_dbs();
    let alpha = chart("Alpha");
    library_db.upsert_chart_import(&record_for_chart("/songs/alpha.bms", &alpha)).unwrap();

    let table = difficulty_table_for_sha256(&alpha.identity.file_sha256, "◆", "7");
    library_db.upsert_difficulty_table(&table).unwrap();

    let items =
        load_select_items_in_folder(&library_db, &score_db, "/songs", LnPolicySetting::AutoLn)
            .unwrap();

    let row = items
        .iter()
        .find_map(|i| if let SelectItem::Chart(r) = i { Some(r) } else { None })
        .unwrap();
    assert_eq!(row.table_level, "◆7");
}

#[test]
fn table_folder_items_returns_one_folder_per_table() {
    let (mut library_db, _) = open_in_memory_dbs();
    let alpha = chart("Alpha");
    // Register table using md5 so there's at least one entry (content does not matter here)
    let table = difficulty_table_for_md5(&alpha.identity.file_md5, "★", "1");
    library_db.upsert_difficulty_table(&table).unwrap();

    let items = table_folder_items(&library_db, &[]).unwrap();

    assert_eq!(items.len(), 1);
    assert!(matches!(
        &items[0],
        SelectItem::Folder { path, name, kind, .. }
        if path.starts_with(TABLE_ROOT_PATH) && name == "Table" && *kind == SelectRowKind::TableFolder
    ));
}

#[test]
fn table_folder_items_follow_config_source_order() {
    let (mut library_db, _) = open_in_memory_dbs();
    let chart = chart("Table Song");
    let table_a = difficulty_table_for_md5(&chart.identity.file_md5, "A", "1");
    let table_b = difficulty_table_for_md5(&chart.identity.file_md5, "B", "1");
    library_db.upsert_difficulty_table(&table_a).unwrap();
    library_db.upsert_difficulty_table(&table_b).unwrap();

    let items = table_folder_items(
        &library_db,
        &["https://example.com/B/".to_string(), "https://example.com/A/".to_string()],
    )
    .unwrap();

    let folders: Vec<_> = items
        .iter()
        .filter_map(|item| {
            if let SelectItem::Folder { path, name, .. } = item {
                Some((path.as_str(), name.as_str()))
            } else {
                None
            }
        })
        .collect();
    assert_eq!(
        folders,
        vec![
            ("bmz-table:https://example.com/B/", "Table"),
            ("bmz-table:https://example.com/A/", "Table"),
        ]
    );
}

#[test]
fn table_folder_items_with_active_sources_hides_removed_tables() {
    let (mut library_db, _) = open_in_memory_dbs();
    let chart = chart("Table Song");
    let table_a = difficulty_table_for_md5(&chart.identity.file_md5, "A", "1");
    let table_b = difficulty_table_for_md5(&chart.identity.file_md5, "B", "1");
    library_db.upsert_difficulty_table(&table_a).unwrap();
    library_db.upsert_difficulty_table(&table_b).unwrap();

    let active_sources = vec!["https://example.com/B/".to_string()];
    let items =
        table_folder_items_for_active_sources(&library_db, &active_sources, Some(&active_sources))
            .unwrap();

    assert_eq!(items.len(), 1);
    assert!(matches!(
        &items[0],
        SelectItem::Folder { path, .. } if path == "bmz-table:https://example.com/B/"
    ));
}

#[test]
fn chart_enrichment_with_filters_hides_removed_table_levels() {
    let (mut library_db, score_db) = open_in_memory_dbs();
    let chart = chart("Table Song");
    library_db.upsert_chart_import(&record_for_chart("/songs/table.bms", &chart)).unwrap();
    library_db
        .upsert_difficulty_table(&difficulty_table_for_md5(&chart.identity.file_md5, "A", "1"))
        .unwrap();
    library_db
        .upsert_difficulty_table(&difficulty_table_for_md5(&chart.identity.file_md5, "B", "2"))
        .unwrap();

    let active_roots = vec!["/songs".to_string()];
    let active_sources = vec!["https://example.com/B/".to_string()];
    let items = load_select_items_in_folder_for_rule_mode_with_filters(
        &library_db,
        &score_db,
        "/songs",
        LnPolicySetting::AutoLn,
        RuleMode::Beatoraja,
        &active_sources,
        Some(&active_roots),
        Some(&active_sources),
    )
    .unwrap();

    let row = items
        .iter()
        .find_map(|item| if let SelectItem::Chart(row) = item { Some(row) } else { None })
        .unwrap();
    assert_eq!(row.table_level, "B2");
    assert_eq!(row.table_text.table_level, "B2");
}

#[test]
fn same_folder_difficulties_fold_charts_by_difficulty_with_best_clears() {
    let (mut library_db, mut score_db) = open_in_memory_dbs();
    let make = |title: &str, difficulty: &str, level: &str| {
        let mut c = chart(title);
        c.metadata.difficulty_name = difficulty.to_string();
        c.metadata.play_level = level.to_string();
        c
    };
    let hyper = make("Song [HYPER]", "HYPER", "9");
    let another = make("Song [ANOTHER]", "ANOTHER", "11");
    let another2 = make("Song [ANOTHER2]", "4", "12");
    let other = make("Song [EX]", "", "13");
    let elsewhere = make("Other [INSANE]", "INSANE", "12");
    for (path, c) in [
        ("/songs/a/h.bms", &hyper),
        ("/songs/a/a.bms", &another),
        ("/songs/a/a2.bms", &another2),
        ("/songs/a/x.bms", &other),
        ("/songs/b/i.bms", &elsewhere),
    ] {
        library_db.upsert_chart_import(&record_for_chart(path, c)).unwrap();
    }
    let mut score = score_for_chart(another.identity.file_sha256);
    score.ln_policy =
        crate::ln_policy::score_ln_policy(LnPolicySetting::AutoLn, Default::default());
    score_db.insert_score(&score).unwrap();

    let folder = library_db.list_charts_by_ids(&[1]).unwrap()[0].folder_path.clone();
    let slots = same_folder_difficulties(
        &library_db,
        &score_db,
        &folder,
        LnPolicySetting::AutoLn,
        RuleMode::Beatoraja,
    )
    .unwrap();
    let summary = slots.map(|slot| (slot.charts, slot.level, slot.clear_index));
    assert_eq!(
        summary,
        [(0, None, 0), (0, None, 0), (1, Some(9), 0), (2, Some(12), 5), (0, None, 0)]
    );
}

#[test]
fn lr2_clear_option_history_folds_stored_clears() {
    let (mut library_db, mut score_db) = open_in_memory_dbs();
    let song = chart("History");
    library_db.upsert_chart_import(&record_for_chart("/songs/history.bms", &song)).unwrap();
    let sha = song.identity.file_sha256;
    let policy = crate::ln_policy::score_ln_policy(LnPolicySetting::AutoLn, Default::default());
    let record = |clear: ClearType, gauge: GaugeType, arrange: &str, assist_mask: u32| {
        let mut score = score_for_chart(sha);
        score.ln_policy = policy;
        score.clear_type = clear;
        score.gauge_type = Some(gauge);
        score.arrange = arrange.to_string();
        score.assist_mask = assist_mask;
        score
    };
    for score in [
        record(ClearType::Normal, GaugeType::Normal, "Normal", 0),
        record(ClearType::Hard, GaugeType::ExHard, "Mirror", 0),
        record(ClearType::Easy, GaugeType::Easy, "Random", 0),
        record(ClearType::Failed, GaugeType::Hazard, "SRandom", 0),
        record(ClearType::AssistEasy, GaugeType::Normal, "HRandom", 1),
    ] {
        score_db.insert_score(&score).unwrap();
    }
    let chart = library_db.list_charts_by_ids(&[1]).unwrap().remove(0);
    let bits =
        lr2_clear_option_history(&score_db, &chart, LnPolicySetting::AutoLn, RuleMode::Beatoraja)
            .unwrap();
    // GROOVE + NORMAL, HARD (EX-HARD) + MIRROR, EASY gauge, assist; the failed play is ignored.
    assert_eq!(bits, 0x1 | 0x100 | 0x2 | 0x200 | 0x8 | 0x100_0000);
}

#[test]
fn favorite_song_folders_match_per_record_lookup_without_changing_revision() {
    use crate::storage::collection_db::FavoriteHints;
    let (mut library_db, _) = open_in_memory_dbs();
    let mut collection_db = open_in_memory_collection_db();
    let shared = chart("Shared favorite");
    let single = chart("Single favorite");
    let missing = chart("Missing favorite");
    let unhinted = chart("Missing without hint");
    for path in ["/pack-a/song/shared.bms", "/pack-b/song/shared.bms"] {
        library_db.upsert_chart_import(&record_for_chart(path, &shared)).unwrap();
    }
    library_db.upsert_chart_import(&record_for_chart("/pack-c/one/single.bms", &single)).unwrap();
    for (song, folder) in [
        (&shared, "/pack-a/song"),
        (&single, "/pack-c/one"),
        (&missing, r"D:\old\missing"),
        (&unhinted, ""),
    ] {
        let hints = FavoriteHints::new("", "", folder);
        collection_db.upsert_favorite_song(song.identity.file_sha256, &hints, 1).unwrap();
    }
    let revision =
        || library_db.conn().query_row("SELECT total_changes()", [], |row| row.get::<_, i64>(0));
    let before = revision().unwrap();
    let batched = favorites::favorite_song_folder_set(&library_db, &collection_db).unwrap();
    assert_eq!(revision().unwrap(), before, "lookup must not invalidate collection caches");
    let mut expected = HashSet::new();
    for record in collection_db.favorite_song_records().unwrap() {
        expected.extend(favorites::resolved_favorite_song_folders(&library_db, &record).unwrap());
    }
    assert_eq!(batched, expected);
    assert_eq!(
        batched,
        ["/pack-a/song", "/pack-b/song", "/pack-c/one", "D:/old/missing"]
            .map(str::to_owned)
            .into_iter()
            .collect()
    );
}
