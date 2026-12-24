use bmz_chart::hash::compute_chart_identity;
use bmz_chart::model::{ChartMetadata, LongNotePair, LongNoteStyle, PlayableChart};
use bmz_core::clear::{ClearType, GaugeType};
use bmz_core::ids::NoteId;
use bmz_core::judge::{Judge, TimingSide};
use bmz_core::lane::Lane;
use bmz_core::time::{ChartTick, TimeUs};
use bmz_gameplay::judge::model::JudgementEvent;
use bmz_gameplay::score::ScoreState;
use rusqlite::Connection;

use super::*;

use crate::storage::common::configure_connection;
use crate::storage::library_db::{ChartImportRecord, LibraryDatabase};
use crate::storage::migration::{
    COLLECTION_MIGRATIONS, LIBRARY_MIGRATIONS, SCORE_MIGRATIONS, run_migrations,
};
use crate::storage::score_db::{ScoreDatabase, ScoreRecord};

#[test]
fn downloaded_song_roots_restore_same_folder_and_search_after_config_reload() {
    use crate::config::app_config::AppConfig;
    use crate::songs_cmd::ensure_download_song_root;

    let (mut library_db, score_db) = open_in_memory_dbs();
    let mut config = AppConfig::default();
    for source in ["ipfs", "http"] {
        let root = format!("/data/songs/{source}");
        let folder = format!("{root}/downloaded");
        let imported = chart(&format!("Downloaded {source}"));
        library_db
            .upsert_chart_import(&record_for_chart(&format!("{folder}/chart.bms"), &imported))
            .unwrap();
        let load_folder = |roots: &[String]| {
            load_select_items_in_folder_for_rule_mode_with_filters(
                &library_db,
                &score_db,
                &folder,
                LnPolicySetting::AutoLn,
                RuleMode::Beatoraja,
                &[],
                Some(roots),
                None,
            )
            .unwrap()
        };
        assert!(load_folder(&[]).is_empty());
        assert!(ensure_download_song_root(&mut config.songs.roots, &root));
        // 再起動時と同様に設定を読み直しても表示対象に残る。
        let reloaded: AppConfig = toml::from_str(&toml::to_string(&config).unwrap()).unwrap();
        let roots: Vec<_> = reloaded
            .songs
            .roots
            .iter()
            .filter(|root| root.enabled)
            .map(|root| root.path.clone())
            .collect();
        let items = load_folder(&roots);
        assert_eq!(items.len(), 1);
        assert!(matches!(&items[0], SelectItem::Chart(row)
            if row.display_title() == format!("Downloaded {source}")));
        let search = load_select_items_for_search_for_rule_mode_with_filters(
            &library_db,
            &score_db,
            &format!("Downloaded {source}"),
            LnPolicySetting::AutoLn,
            RuleMode::Beatoraja,
            &[],
            Some(&roots),
            None,
        )
        .unwrap();
        assert_eq!(search.len(), 1);
    }
}

#[test]
fn search_keeps_active_duplicate_before_deduplication() {
    let (mut library_db, score_db) = open_in_memory_dbs();
    let duplicate = chart("Formula");
    for path in ["/old/song.bms", "/active/song.bms", "/active/copy.bms"] {
        library_db.upsert_chart_import(&record_for_chart(path, &duplicate)).unwrap();
    }
    let outside = chart("Formula outside");
    library_db.upsert_chart_import(&record_for_chart("/active-other/song.bms", &outside)).unwrap();
    for roots in [vec!["/active".to_string()], vec!["/active/".to_string()]] {
        let items = load_select_items_for_search_for_rule_mode_with_filters(
            &library_db,
            &score_db,
            "formula",
            LnPolicySetting::default(),
            RuleMode::Beatoraja,
            &[],
            Some(&roots),
            None,
        )
        .unwrap();
        assert_eq!(items.len(), 1);
        let SelectItem::Chart(row) = &items[0] else { panic!("expected chart") };
        assert_eq!(row.chart.as_ref().unwrap().folder_path, "/active");
    }
    assert!(library_db.search_charts_in_roots("formula", Some(&[])).unwrap().is_empty());
}

#[test]
fn new_course_action_is_available_without_chart_ids() {
    let item = new_course_item_for_locale(AppLocale::Ja);
    assert_eq!(item.display_name(), "新規コース");
    assert!(matches!(
        item,
        SelectItem::Executable(SelectExecutableRow {
            kind: SelectExecutableKind::NewCourse,
            chart_ids,
            ..
        }) if chart_ids.is_empty()
    ));
}

#[test]
fn random_mix_action_is_available_without_chart_ids() {
    let item = random_mix_item();
    assert_eq!(item.display_name(), "RANDOM MIX");
    assert!(matches!(
        item,
        SelectItem::Executable(SelectExecutableRow {
            kind: SelectExecutableKind::RandomMix,
            chart_ids,
            ..
        }) if chart_ids.is_empty()
    ));
}

#[test]
fn generated_random_mix_course_is_hidden_from_saved_course_rows() {
    let (mut library_db, score_db) = open_in_memory_dbs();
    let definition = |key: &str, title: &str| bmz_core::course::CourseDefinition {
        key: key.to_string(),
        title: title.to_string(),
        kind: bmz_core::course::CourseKind::Course,
        entries: Vec::new(),
        constraints: bmz_core::course::CourseConstraints::default(),
        trophies: Vec::new(),
        release: true,
    };
    library_db
        .upsert_course(RANDOM_MIX_COURSE_SOURCE, &definition("random-mix", "RANDOM MIX"), 0, 1)
        .unwrap();
    library_db.upsert_course("manual:test", &definition("saved", "Saved Course"), 0, 1).unwrap();

    let items = load_select_items_for_courses(
        &library_db,
        &score_db,
        LnPolicySetting::AutoLn,
        RuleMode::Beatoraja,
    )
    .unwrap();

    assert_eq!(items.len(), 1);
    assert_eq!(items[0].display_name(), "Saved Course");
}

fn open_in_memory_dbs() -> (LibraryDatabase, ScoreDatabase) {
    let mut library_conn = Connection::open_in_memory().unwrap();
    configure_connection(&library_conn).unwrap();
    run_migrations(&mut library_conn, LIBRARY_MIGRATIONS).unwrap();
    let mut score_conn = Connection::open_in_memory().unwrap();
    configure_connection(&score_conn).unwrap();
    run_migrations(&mut score_conn, SCORE_MIGRATIONS).unwrap();
    (LibraryDatabase::from_connection(library_conn), ScoreDatabase::from_connection(score_conn))
}

fn open_in_memory_collection_db() -> CollectionDatabase {
    let mut collection_conn = Connection::open_in_memory().unwrap();
    configure_connection(&collection_conn).unwrap();
    run_migrations(&mut collection_conn, COLLECTION_MIGRATIONS).unwrap();
    CollectionDatabase::from_connection(collection_conn)
}

fn chart(title: &str) -> PlayableChart {
    PlayableChart {
        identity: compute_chart_identity(title.as_bytes()),
        metadata: ChartMetadata {
            title: title.to_string(),
            artist: "artist".to_string(),
            initial_bpm: 128.0,
            ..Default::default()
        },
        lane_notes: std::array::from_fn(|_| Vec::new()),
        long_notes: Vec::new(),
        bgm_events: Vec::new(),
        bga_events: Vec::new(),
        timing_events: Vec::new(),

        scroll_events: Vec::new(),

        speed_events: Vec::new(),
        judge_rank_events: Vec::new(),
        bgm_volume_events: Vec::new(),
        key_volume_events: Vec::new(),
        text_events: Vec::new(),
        bga_opacity_events: Vec::new(),
        bga_argb_events: Vec::new(),
        swbga_definitions: Vec::new(),
        bga_keybound_events: Vec::new(),
        bga_asset_by_bmp_key: std::collections::HashMap::new(),
        bar_lines: Vec::new(),
        sounds: Vec::new(),
        bga_assets: Vec::new(),
        total_notes: 0,
        end_time: TimeUs(10_000_000),
    }
}

fn record_for_chart<'a>(path: &'a str, chart: &'a PlayableChart) -> ChartImportRecord<'a> {
    ChartImportRecord {
        root_id: None,
        file_path: std::path::Path::new(path),
        file_size: 1,
        modified_at: 1,
        scanned_at: 1,
        chart,
    }
}

fn undefined_ln_pair() -> LongNotePair {
    LongNotePair {
        lane: Lane::Key1,
        style: LongNoteStyle::ChannelPair,
        mode: None,
        start_note_id: NoteId(10),
        end_note_id: NoteId(11),
        start_tick: ChartTick(0),
        start_sub_tick: 0,
        end_tick: ChartTick(192),
        end_sub_tick: 0,
        start_time: TimeUs(0),
        end_time: TimeUs(1_000_000),
        sound: None,
    }
}

#[test]
fn course_note_preview_uses_auto_fallback_and_force_priority() {
    let (mut library_db, _) = open_in_memory_dbs();
    let mut source = chart("course ln preview");
    let mut pair = undefined_ln_pair();
    pair.mode = Some(bmz_chart::model::LongNoteMode::Ln);
    source.long_notes.push(pair);
    source.total_notes = 1;
    library_db
        .upsert_chart_import(&record_for_chart("/songs/course-ln-preview.bms", &source))
        .unwrap();
    let stored = library_db.list_all_charts().unwrap().pop().unwrap();

    assert_eq!(
        course_chart_total_notes(&stored, LnPolicySetting::AutoLn, CourseLnConstraint::Cn,),
        1,
        "AUTO must preserve the chart's explicitly typed LN",
    );
    assert_eq!(
        course_chart_total_notes(&stored, LnPolicySetting::ForceHcn, CourseLnConstraint::Ln,),
        2,
        "FORCE(HCN) must ignore the course LN constraint",
    );
}

#[test]
fn course_ln_policy_uses_same_library_profile_normalization_as_chart_scores() {
    let (mut library_db, _) = open_in_memory_dbs();
    let no_ln = chart("course no ln");
    let no_ln_id = library_db
        .upsert_chart_import(&record_for_chart("/songs/course-no-ln.bms", &no_ln))
        .unwrap();
    let mut defined_cn = chart("course defined cn");
    let mut pair = undefined_ln_pair();
    pair.mode = Some(bmz_chart::model::LongNoteMode::Cn);
    defined_cn.long_notes.push(pair);
    defined_cn.total_notes = 1;
    let defined_cn_id = library_db
        .upsert_chart_import(&record_for_chart("/songs/course-defined-cn.bms", &defined_cn))
        .unwrap();

    let definition = |chart_id| bmz_core::course::CourseDefinition {
        key: "normalize#0".to_string(),
        title: "Normalize".to_string(),
        kind: bmz_core::course::CourseKind::Course,
        entries: vec![bmz_core::course::CourseEntry {
            title_hint: String::new(),
            md5: None,
            sha256: None,
            chart_id: Some(chart_id),
        }],
        constraints: bmz_core::course::CourseConstraints::default(),
        trophies: Vec::new(),
        release: true,
    };

    assert_eq!(
        normalized_course_ln_policy_for_definition(
            &library_db,
            &definition(no_ln_id),
            LnPolicySetting::ForceHcn,
        )
        .unwrap(),
        LnScorePolicy::ForceLn,
    );
    assert_eq!(
        normalized_course_ln_policy_for_definition(
            &library_db,
            &definition(defined_cn_id),
            LnPolicySetting::AutoLn,
        )
        .unwrap(),
        LnScorePolicy::ForceCn,
    );
}

#[test]
fn course_source_requires_all_stage_metadata_but_accepts_repeated_charts() {
    use bmz_core::key_mode::{PlayKeyModes, SourceKeyMode};

    let (mut library, _) = open_in_memory_dbs();
    let mut nine = chart("9K");
    nine.metadata.key_modes = PlayKeyModes::from_import(KeyMode::K9);
    let id = library.upsert_chart_import(&record_for_chart("/songs/9.pms", &nine)).unwrap();
    let other =
        library.upsert_chart_import(&record_for_chart("/songs/7.bms", &chart("7K"))).unwrap();
    let charts = library.list_charts_by_ids(&[id, other]).unwrap();
    let by_id = charts.iter().map(|chart| (chart.chart_id, chart)).collect();
    let mut course = CourseDefinition {
        key: "mode".into(),
        title: "Mode".into(),
        kind: CourseKind::Course,
        entries: vec![
            bmz_core::course::CourseEntry {
                title_hint: String::new(),
                md5: None,
                sha256: None,
                chart_id: Some(id),
            };
            2
        ],
        constraints: Default::default(),
        trophies: Vec::new(),
        release: true,
    };
    assert_eq!(course_source_mode(&course, &by_id), Some(SourceKeyMode::K9));
    for second in [Some(other), Some(i64::MAX), None] {
        course.entries[1].chart_id = second;
        assert_eq!(course_source_mode(&course, &by_id), None);
    }
}

#[test]
fn course_row_looks_up_best_score_with_normalized_ln_policy() {
    use crate::storage::score_db::{
        CourseReplayRecord, CourseReplaySlotRecord, CourseScoreChartRecord,
    };
    use bmz_core::key_mode::{InputKeyMode, PlayKeyModes};

    let (mut library_db, mut score_db) = open_in_memory_dbs();
    let mut no_ln = chart("course normalized lookup");
    no_ln.metadata.key_modes = PlayKeyModes::from_import(KeyMode::K9);
    let mut profile = crate::config::profile_config::ProfileConfig::new_default("test", "Test", 1);
    profile.activate_play_mode(InputKeyMode::K9);
    profile.play.rule_mode = RuleMode::Dx;
    profile.play.ln_mode_policy = LnPolicySetting::ForceHcn;
    profile.activate_play_mode(InputKeyMode::K7);
    library_db
        .upsert_chart_import(&record_for_chart("/songs/course-normalized-lookup.bms", &no_ln))
        .unwrap();
    let definition = bmz_core::course::CourseDefinition {
        key: "normalize-lookup#0".to_string(),
        title: "Normalize Lookup".to_string(),
        kind: bmz_core::course::CourseKind::Course,
        entries: vec![bmz_core::course::CourseEntry {
            title_hint: no_ln.metadata.title.clone(),
            md5: None,
            sha256: Some(hash_to_hex(&no_ln.identity.file_sha256)),
            chart_id: None,
        }],
        constraints: bmz_core::course::CourseConstraints::default(),
        trophies: Vec::new(),
        release: true,
    };
    library_db.upsert_course("manual:test", &definition, 0, 1).unwrap();
    let stored = library_db.list_courses().unwrap().pop().unwrap();
    let identity =
        crate::ir::course_payload::course_identity_from_stored(&library_db, &stored).unwrap();
    assert_eq!(identity.bms_ir_course_key, None);
    let course_score_id = score_db
        .insert_course_score(&crate::storage::score_db::CourseScoreInsert {
            freq_semitones: None,
            course_hash: identity.course_hash.clone(),
            ln_policy: LnScorePolicy::ForceLn,
            rule_mode: RuleMode::Dx,
            source: stored.source,
            course_key: stored.definition.key,
            title: stored.definition.title,
            kind: "course".to_string(),
            constraints_json: identity.constraints_json,
            folder_ir_disabled: false,
            chart_sha256s_json: identity.chart_sha256s_json,
            ex_score: 100,
            max_ex_score: 200,
            clear_type: ClearType::Normal.as_str().to_string(),
            gauge_type: GaugeType::Normal.as_str().to_string(),
            gauge_value: 80.0,
            max_combo: 50,
            bp: 0,
            course_failed: false,
            course_clear: true,
            arrange: "Normal".to_string(),
            trophies_json: "[]".to_string(),
            played_at: 1,
            charts: vec![CourseScoreChartRecord {
                position: 0,
                chart_sha256: no_ln.identity.file_sha256,
                ex_score: 100,
                max_combo: 50,
                clear_type: ClearType::Normal.as_str().into(),
                gauge_value: 80.0,
            }],
            replays: vec![CourseReplayRecord {
                position: 0,
                chart_sha256: no_ln.identity.file_sha256,
                replay_path: "stage0".into(),
            }],
            achieved_trophies: Vec::new(),
        })
        .unwrap();
    score_db
        .upsert_course_replay_slot(&CourseReplaySlotRecord {
            course_hash: identity.course_hash,
            ln_policy: LnScorePolicy::ForceLn,
            rule_mode: RuleMode::Dx,
            slot: 0,
            rule: "Always".into(),
            course_score_id,
            played_at: 1,
            ex_score: 100,
            bp: 0,
            max_combo: 50,
            clear_rank: 4,
        })
        .unwrap();

    let items = load_select_items_for_courses(
        &library_db,
        &score_db,
        profile.play.ln_mode_policy,
        profile.score_modes(),
    )
    .unwrap();
    let SelectItem::Course(row) = &items[0] else {
        panic!("expected course row");
    };
    assert_eq!(row.ln_policy, LnScorePolicy::ForceLn);
    assert_eq!(row.common_key_mode, Some(KeyMode::K9));
    assert!(row.replay_slots[0]);
    assert_eq!(row.best_score.as_ref().map(|score| score.ex_score), Some(100));

    library_db
        .set_configured_song_roots(&[crate::config::app_config::PathEntry {
            disable_ir: false,
            path: "/songs".into(),
            enabled: false,
            recursive: true,
        }])
        .unwrap();
    library_db.repair_course_entry_chart_links_for_course(row.course_id).unwrap();
    let items = load_select_items_for_courses(
        &library_db,
        &score_db,
        profile.play.ln_mode_policy,
        profile.score_modes(),
    )
    .unwrap();
    let SelectItem::Course(disabled) = &items[0] else {
        panic!("expected course row");
    };
    assert!(!disabled.exists_all_songs());
    assert!(!disabled.entry_previews[0].resolved);
    assert_eq!(disabled.common_key_mode, Some(KeyMode::K9));
    assert!(disabled.replay_slots[0]);
    assert_eq!(disabled.best_score.as_ref().map(|score| score.ex_score), Some(100));
    let contents = load_select_items_for_course_contents(
        &library_db,
        &score_db,
        row.course_id,
        LnPolicySetting::ForceHcn,
        RuleMode::Beatoraja,
    )
    .unwrap();
    assert_eq!(contents.len(), 1);
    let SelectItem::Chart(stage) = &contents[0] else {
        panic!("expected stage row");
    };
    assert!(!stage.in_library());
}

#[test]
fn course_identity_preserves_bms_ir_table_course_key() {
    let (mut library_db, _score_db) = open_in_memory_dbs();
    let chart = chart("bms ir course key");
    library_db
        .upsert_chart_import(&record_for_chart("/songs/bms-ir-course-key.bms", &chart))
        .unwrap();
    let course_key = format!("{}{}", "f".repeat(32), hash_to_hex(&chart.identity.file_md5));
    let definition = bmz_core::course::CourseDefinition {
        key: course_key.clone(),
        title: "BMS-IR Course".to_string(),
        kind: bmz_core::course::CourseKind::Dan,
        entries: vec![bmz_core::course::CourseEntry {
            title_hint: chart.metadata.title.clone(),
            md5: Some(hash_to_hex(&chart.identity.file_md5)),
            sha256: Some(hash_to_hex(&chart.identity.file_sha256)),
            chart_id: None,
        }],
        constraints: bmz_core::course::CourseConstraints::default(),
        trophies: Vec::new(),
        release: true,
    };
    library_db
        .upsert_course(
            &format!("{}scope:table", crate::ir::table::BMS_IR_TABLE_SOURCE_PREFIX),
            &definition,
            0,
            1,
        )
        .unwrap();

    let stored = library_db.list_courses().unwrap().pop().unwrap();
    let identity =
        crate::ir::course_payload::course_identity_from_stored(&library_db, &stored).unwrap();

    assert_eq!(identity.bms_ir_course_key, Some(course_key));
}

#[test]
fn sha_only_course_keeps_canonical_identity_without_bms_ir_key() {
    use crate::select_options::{DoubleOption, DoubleOptionScoreBucket as Bucket};

    let (mut library_db, score_db) = open_in_memory_dbs();
    let definition = bmz_core::course::CourseDefinition {
        key: "sha-only".to_string(),
        title: "SHA-only Course".to_string(),
        kind: bmz_core::course::CourseKind::Course,
        entries: vec![bmz_core::course::CourseEntry {
            title_hint: "Unresolved SHA chart".to_string(),
            md5: None,
            sha256: Some("ab".repeat(32)),
            chart_id: None,
        }],
        constraints: bmz_core::course::CourseConstraints::default(),
        trophies: Vec::new(),
        release: true,
    };
    library_db.upsert_course("manual:test", &definition, 0, 1).unwrap();

    let stored = library_db.list_courses().unwrap().pop().unwrap();
    let identity =
        crate::ir::course_payload::course_identity_from_stored(&library_db, &stored).unwrap();

    assert_eq!(identity.definition.charts, vec!["ab".repeat(32)]);
    assert_eq!(identity.bms_ir_course_key, None);

    let course_row = |library: &LibraryDatabase| {
        let items = load_select_items_for_courses(
            library,
            &score_db,
            LnPolicySetting::AutoLn,
            RuleMode::Beatoraja,
        )
        .unwrap();
        let SelectItem::Course(row) = items.into_iter().next().unwrap() else {
            panic!("expected course row");
        };
        row
    };
    let row = course_row(&library_db);
    assert_eq!(row.resolved_count, 0);
    assert_eq!(row.course_hash, Some(identity.course_hash));
    assert_eq!(row.ir_double_option(DoubleOption::Battle, false), Bucket::Battle);
    assert_eq!(row.ir_double_option(DoubleOption::Battle, true), Bucket::BattleAutoScratch);

    let mut dp = chart("Resolved DP chart");
    dp.identity.file_sha256 = [0xab; 32];
    dp.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K14);
    library_db.upsert_chart_import(&record_for_chart("/songs/dp.bms", &dp)).unwrap();
    library_db.repair_course_entry_chart_links_for_course(row.course_id).unwrap();
    let resolved = course_row(&library_db);
    assert_eq!(resolved.common_key_mode, Some(KeyMode::K14));
    assert_eq!(resolved.ir_double_option(DoubleOption::Battle, true), Bucket::Off);
}

fn difficulty_table_for_md5(
    md5: &[u8; 16],
    symbol: &str,
    level: &str,
) -> crate::difficulty_table::FetchedDifficultyTable {
    use crate::difficulty_table::{FetchedDifficultyTable, FetchedTableEntry};
    FetchedDifficultyTable {
        source_url: format!("https://example.com/{symbol}/"),
        head_url: format!("https://example.com/{symbol}/header.json"),
        name: "Table".to_string(),
        symbol: symbol.to_string(),
        level_order: vec![level.to_string()],
        entries: vec![FetchedTableEntry {
            level: level.to_string(),
            md5: hash_to_hex(md5),
            sha256: String::new(),
            title: String::new(),
            artist: String::new(),
            comment: String::new(),
            ..FetchedTableEntry::default()
        }],
        courses: Vec::new(),
        fetched_at: 0,
    }
}

fn difficulty_table_for_sha256(
    sha256: &[u8; 32],
    symbol: &str,
    level: &str,
) -> crate::difficulty_table::FetchedDifficultyTable {
    use crate::difficulty_table::{FetchedDifficultyTable, FetchedTableEntry};
    FetchedDifficultyTable {
        source_url: format!("https://example.com/{symbol}-sha/"),
        head_url: format!("https://example.com/{symbol}-sha/header.json"),
        name: "Table SHA".to_string(),
        symbol: symbol.to_string(),
        level_order: vec![level.to_string()],
        entries: vec![FetchedTableEntry {
            level: level.to_string(),
            md5: String::new(),
            sha256: hash_to_hex(sha256),
            title: String::new(),
            artist: String::new(),
            comment: String::new(),
            ..FetchedTableEntry::default()
        }],
        courses: Vec::new(),
        fetched_at: 0,
    }
}

fn score_for_chart(chart_sha256: [u8; 32]) -> ScoreRecord {
    let mut score = ScoreState::default();
    score.apply(&JudgementEvent {
        note_id: Some(NoteId(1)),
        lane: bmz_core::lane::Lane::Key1,
        judge: Judge::PGreat,
        side: TimingSide::Slow,
        delta: TimeUs(0),
        time: TimeUs(0),
        affects_score: true,
        advances_score: true,
    });

    ScoreRecord {
        freq_semitones: None,
        source_min_bp: None,
        chart_sha256,
        ln_policy: LnScorePolicy::ForceLn,
        double_option: crate::select_options::DoubleOptionScoreBucket::Off,
        applied_double_option: crate::select_options::DoubleOption::Off,
        played_at: 1_700_000_030,
        clear_type: ClearType::Normal,
        gauge_type: Some(GaugeType::Normal),
        gauge_value: Some(80.0),
        total_notes: 1,
        playtime_seconds: 0,
        score,
        count_unprocessed_notes: false,
        random_seed: None,
        seed_scheme: String::new(),
        arrange: "Normal".to_string(),
        arrange_2p: "Normal".to_string(),
        gauge_option: String::new(),
        rule_mode: String::new(),
        assist_mask: 0,
        autoplay: false,
        device_type: bmz_core::input::InputDeviceKind::Keyboard,
        replay_path: String::new(),
        source_kind: crate::storage::score_db::ScoreSourceKind::Local,
    }
}

#[path = "tests/cases_01.rs"]
mod cases_01;
#[path = "tests/cases_02.rs"]
mod cases_02;
#[path = "tests/random_select.rs"]
mod random_select;
