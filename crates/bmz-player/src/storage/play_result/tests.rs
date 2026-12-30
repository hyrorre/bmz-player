use bmz_core::clear::{ClearType, GaugeType};
use bmz_core::input::{InputDeviceKind, InputKind};
use bmz_core::lane::Lane;
use bmz_core::replay::ReplayEvent;
use bmz_core::time::TimeUs;
use bmz_gameplay::gauge::GaugeAutoShiftMode;
use bmz_gameplay::result::PlayResult;
use bmz_gameplay::score::ScoreState;
use rusqlite::Connection;

use super::*;
use crate::storage::common::configure_connection;
use crate::storage::migration::{SCORE_MIGRATIONS, run_migrations};

#[test]
fn store_play_result_writes_replay_and_score() {
    let decisions =
        vec![bmz_core::replay::BranchDecision { block: 0, branch: 1, time: TimeUs(10) }];
    let root = make_temp_dir("store-result");
    let paths = ProfilePaths {
        root_dir: root.clone(),
        profile_toml: root.join("profile.toml"),
        collection_db: root.join("collection.db"),
        score_db: root.join("score.db"),
        network_db: root.join("network.db"),
        replay_dir: root.join("replay"),
    };
    let mut conn = Connection::open_in_memory().unwrap();
    configure_connection(&conn).unwrap();
    run_migrations(&mut conn, SCORE_MIGRATIONS).unwrap();
    let mut score_db = ScoreDatabase::from_connection(conn);
    let config = ReplayConfig {
        auto_save: true,
        slot_rules: crate::config::profile_config::default_slot_rules(),
    };
    let result = play_result(false);
    let evidence = bmz_chart::kaleid::KaleidPlayEvidence {
        provenance: bmz_chart::kaleid::KaleidProvenance {
            diagnostics: vec!["unmatched free-zone marker ignored".into()],
            ..bmz_chart::kaleid::KaleidProvenance::imported()
        },
        reference_total: 12,
        actual_total: result.total_notes,
        branches: decisions.clone(),
        preplay_lamp: 5,
        ended_at: TimeUs(20),
        manually_stopped: true,
        ..Default::default()
    };

    let stored = store_play_result(
        &mut score_db,
        &paths,
        &config,
        &result,
        StorePlayResultRequest {
            ir_privacy: Default::default(),
            source_key_mode: None,
            judge_algorithm: JudgeAlgorithm::Duration,
            ln_policy: LnScorePolicy::ForceLn,
            double_option: DoubleOptionScoreBucket::Off,
            applied_double_option: DoubleOption::Flip,
            played_at: 1_700_000_060,
            playtime_seconds: 0,
            random_seed: Some(77),
            gauge_option: String::new(),
            // BEST CLEAR moved the ExHard start down to the Normal result gauge.
            start_gauge: GaugeType::ExHard,
            gauge_auto_shift: RecordedGaugeAutoShift {
                mode: GaugeAutoShiftMode::BestClear,
                bottom_shiftable_gauge: GaugeType::Easy,
            },
            assist_easy_equal_damage: true,
            bmz_chart_modifiers: None,
            rule_mode: String::new(),
            assist_mask: 0,
            kaleid: Some(evidence.clone()),
            judge_window_rates: None,
            configured_judge_window_rates: None,
            branch_decisions: Some(decisions.clone()),
            ready_holds: Vec::new(),
            late_batch_starts: Vec::new(),
            input_grace: Vec::new(),
            post_settlement_events: Vec::new(),
            replay_events: vec![ReplayEvent {
                applied_after: None,
                lane: Lane::Key1,
                kind: InputKind::Press,
                time: TimeUs(10),
                device_kind: InputDeviceKind::Keyboard,
                scratch_direction: None,
            }],
            arrange: ArrangeOption::Normal,
            arrange_2p: ArrangeOption::Normal,
            arrange_seed: None,
            arrange_seed_2p: None,
            lr2_seed: None,
            bms_random_choices: Vec::new(),
            bms_switch_choices: Vec::new(),
            seed_scheme: String::new(),
            s_random_scheme: crate::screens::play_session::SRandomScheme::Lm120HzV1,
            s_random_scheme_2p: None,
            h_random_threshold_ms: None,
            freq_semitones: 0,
            freq_audio_mode: Default::default(),
            arrange_pattern: None,
            update_score: true,
            mode: StorePlayResultMode::Normal,
        },
    )
    .unwrap();

    assert!(stored.score_history_id > 0);
    assert!(!stored.replay_path.is_empty());
    assert!(root.join(&stored.replay_path).exists());
    let replay = crate::storage::replay::load_replay(&root.join(&stored.replay_path)).unwrap();
    assert_eq!(replay.branch_decisions, Some(decisions));
    assert_eq!(replay.rule_mode, Some(bmz_gameplay::rule::RuleMode::Beatoraja));
    assert_eq!(replay.kaleid.as_ref(), Some(&evidence));
    assert_eq!(
        score_db.kaleid_evidence(stored.score_history_id).unwrap().as_ref(),
        Some(&evidence)
    );
    assert_eq!(
        replay.effective_s_random_scheme().unwrap(),
        crate::screens::play_session::SRandomScheme::Lm120HzV1
    );
    assert_eq!(replay.double_option(), DoubleOption::Flip);
    assert_eq!(result.gauge_type, GaugeType::Normal);
    assert_eq!(replay.recorded_gauge_type(), Some(GaugeType::ExHard));
    assert!(replay.assist_easy_equal_damage);
    assert!(replay.player().assist_easy_equal_damage);
    assert!(replay.supported_version());
    assert_eq!(
        replay.recorded_gauge_auto_shift(),
        Some(RecordedGaugeAutoShift {
            mode: GaugeAutoShiftMode::BestClear,
            bottom_shiftable_gauge: GaugeType::Easy,
        })
    );
    assert_eq!(replay.player().judge_algorithm, Some(JudgeAlgorithm::Duration));
    assert!(!replay.input_excludes_start_margin);
    let slot_path = stored.slot_paths[0].as_ref().unwrap();
    let slot = crate::storage::replay::load_replay(&root.join(slot_path)).unwrap();
    assert_eq!(slot.judge_algorithm, Some(JudgeAlgorithm::Duration));
    assert_eq!(score_db.recent_history(1, 0).unwrap()[0].applied_double_option, DoubleOption::Flip);
    assert_eq!(
        score_db
            .best_ex_score(super::super::score_db::ScoreKey::new([4; 32], LnScorePolicy::ForceLn))
            .unwrap(),
        Some(0)
    );

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn replay_uses_the_recorded_rule_before_the_slot_and_keeps_old_files_unchanged() {
    use crate::storage::replay::{load_replay, load_replay_slot, save_replay};
    use crate::storage::score_db::ScoreKey;
    use bmz_gameplay::rule::RuleMode;

    let temp = tempfile::tempdir().unwrap();
    let (paths, mut db) = manual_replay_fixture(temp.path());
    let config = ReplayConfig { auto_save: true, slot_rules: [ReplaySlotRule::Always; 4] };
    for rule in [RuleMode::Beatoraja, RuleMode::Lr2Oraja, RuleMode::Dx, RuleMode::Lr2] {
        let request = StorePlayResultRequest {
            rule_mode: rule.as_str().to_owned(),
            ..manual_replay_request(1700000070)
        };
        let result = play_result(false);
        let stored = store_play_result(&mut db, &paths, &config, &result, request).unwrap();
        let key = ScoreKey::new(result.chart_sha256, LnScorePolicy::ForceLn).with_rule_mode(rule);
        let mut slot = db.replay_slot(key, 0).unwrap().unwrap();
        let path = temp.path().join(stored.replay_path);
        let mut file = load_replay(&path).unwrap();
        assert_eq!(file.rule_mode, Some(rule));
        slot.rule_mode = RuleMode::Dx;
        assert_eq!(load_replay_slot(&path, &slot).unwrap().playback_rule(), Some(rule));
        let legacy = temp.path().join(format!("old-{}.bmzreplay", rule.as_str()));
        file.rule_mode = None;
        save_replay(&legacy, &file).unwrap();
        slot.rule_mode = rule;
        assert_eq!(load_replay_slot(&legacy, &slot).unwrap().playback_rule(), Some(rule));
        assert_eq!(load_replay(&legacy).unwrap().playback_rule(), None);
    }
}

#[test]
fn store_play_result_skips_autoplay_replay_by_default() {
    let root = make_temp_dir("store-autoplay-result");
    let paths = ProfilePaths {
        root_dir: root.clone(),
        profile_toml: root.join("profile.toml"),
        collection_db: root.join("collection.db"),
        score_db: root.join("score.db"),
        network_db: root.join("network.db"),
        replay_dir: root.join("replay"),
    };
    let mut conn = Connection::open_in_memory().unwrap();
    configure_connection(&conn).unwrap();
    run_migrations(&mut conn, SCORE_MIGRATIONS).unwrap();
    let mut score_db = ScoreDatabase::from_connection(conn);
    let config = ReplayConfig {
        auto_save: true,
        slot_rules: crate::config::profile_config::default_slot_rules(),
    };
    let result = play_result(true);

    let stored = store_play_result(
        &mut score_db,
        &paths,
        &config,
        &result,
        StorePlayResultRequest {
            ir_privacy: Default::default(),
            source_key_mode: None,
            judge_algorithm: JudgeAlgorithm::Combo,
            ln_policy: LnScorePolicy::ForceLn,
            double_option: DoubleOptionScoreBucket::Off,
            applied_double_option: DoubleOption::Off,
            played_at: 1_700_000_061,
            playtime_seconds: 0,
            random_seed: None,
            gauge_option: String::new(),
            start_gauge: GaugeType::Normal,
            gauge_auto_shift: Default::default(),
            assist_easy_equal_damage: false,
            bmz_chart_modifiers: None,
            rule_mode: String::new(),
            assist_mask: 0,
            kaleid: None,
            judge_window_rates: None,
            configured_judge_window_rates: None,
            branch_decisions: None,
            ready_holds: Vec::new(),
            late_batch_starts: Vec::new(),
            input_grace: Vec::new(),
            post_settlement_events: Vec::new(),
            replay_events: Vec::new(),
            arrange: ArrangeOption::Normal,
            arrange_2p: ArrangeOption::Normal,
            arrange_seed: None,
            arrange_seed_2p: None,
            lr2_seed: None,
            bms_random_choices: Vec::new(),
            bms_switch_choices: Vec::new(),
            seed_scheme: String::new(),
            s_random_scheme: crate::screens::play_session::SRandomScheme::Lm120HzV1,
            s_random_scheme_2p: None,
            h_random_threshold_ms: None,
            freq_semitones: 0,
            freq_audio_mode: Default::default(),
            arrange_pattern: None,
            update_score: true,
            mode: StorePlayResultMode::Normal,
        },
    )
    .unwrap();

    assert_eq!(stored.replay_path, "");
    assert!(!paths.replay_dir.exists());

    std::fs::remove_dir_all(root).unwrap();
}

fn manual_replay_fixture(root: &std::path::Path) -> (ProfilePaths, ScoreDatabase) {
    let paths = ProfilePaths {
        root_dir: root.to_owned(),
        profile_toml: root.join("profile.toml"),
        collection_db: root.join("collection.db"),
        score_db: root.join("score.db"),
        network_db: root.join("network.db"),
        replay_dir: root.join("replay"),
    };
    let mut conn = Connection::open_in_memory().unwrap();
    configure_connection(&conn).unwrap();
    run_migrations(&mut conn, SCORE_MIGRATIONS).unwrap();
    let score_db = ScoreDatabase::from_connection(conn);
    (paths, score_db)
}

fn manual_replay_request(played_at: i64) -> StorePlayResultRequest {
    StorePlayResultRequest {
        ir_privacy: Default::default(),
        source_key_mode: None,
        judge_algorithm: JudgeAlgorithm::Combo,
        ln_policy: LnScorePolicy::ForceLn,
        double_option: DoubleOptionScoreBucket::Off,
        applied_double_option: DoubleOption::Off,
        played_at,
        playtime_seconds: 0,
        random_seed: Some(7),
        gauge_option: String::new(),
        start_gauge: GaugeType::Normal,
        gauge_auto_shift: Default::default(),
        assist_easy_equal_damage: false,
        bmz_chart_modifiers: None,
        rule_mode: String::new(),
        assist_mask: 0,
        kaleid: None,
        judge_window_rates: None,
        configured_judge_window_rates: None,
        branch_decisions: None,
        ready_holds: Vec::new(),
        late_batch_starts: Vec::new(),
        input_grace: Vec::new(),
        post_settlement_events: Vec::new(),
        replay_events: vec![ReplayEvent {
            applied_after: None,
            lane: Lane::Key1,
            kind: InputKind::Press,
            time: TimeUs(10),
            device_kind: InputDeviceKind::Keyboard,
            scratch_direction: None,
        }],
        arrange: ArrangeOption::Normal,
        arrange_2p: ArrangeOption::Normal,
        arrange_seed: None,
        arrange_seed_2p: None,
        lr2_seed: None,
        bms_random_choices: Vec::new(),
        bms_switch_choices: Vec::new(),
        seed_scheme: String::new(),
        s_random_scheme: crate::screens::play_session::SRandomScheme::Lm120HzV1,
        s_random_scheme_2p: None,
        h_random_threshold_ms: None,
        freq_semitones: 0,
        freq_audio_mode: Default::default(),
        arrange_pattern: None,
        update_score: true,
        mode: StorePlayResultMode::Normal,
    }
}

#[test]
fn replay_keeps_late_batches_at_the_same_scoring_time() {
    let root = tempfile::tempdir().unwrap();
    let (paths, mut db) = manual_replay_fixture(root.path());
    let mut request = manual_replay_request(1);
    let first = request.replay_events[0];
    let late = |time| ReplayEvent { applied_after: Some(first.time), time: TimeUs(time), ..first };
    let events = vec![first, late(8), late(6), late(7), late(5)];
    request.replay_events = events.clone();
    let post = vec![late(4), late(3), late(2)];
    request.post_settlement_events = post.clone();
    request.late_batch_starts = vec![2, 4, 5, 7];
    let grace = vec![2, 5]
        .into_iter()
        .map(|input_count| bmz_core::replay::ReplayScorePosition {
            time: TimeUs(first.time.0 - 1),
            input_count,
        })
        .collect::<Vec<_>>();
    request.input_grace = grace.clone();
    let config = ReplayConfig {
        auto_save: true,
        slot_rules: crate::config::profile_config::default_slot_rules(),
    };
    let stored = store_play_result(&mut db, &paths, &config, &play_result(false), request).unwrap();
    let replay =
        crate::storage::replay::load_replay(&root.path().join(stored.replay_path)).unwrap();
    let player = replay.player();
    assert_eq!(player.events, events);
    assert_eq!(player.late_batch_starts, [2, 4, 5, 7]);
    assert_eq!(player.input_grace, grace);
    assert_eq!(player.post_settlement_events, post);
}

#[test]
fn post_settlement_inputs_keep_delivery_order_and_do_not_change_the_recorded_device() {
    let root = tempfile::tempdir().unwrap();
    let (paths, mut db) = manual_replay_fixture(root.path());
    let mut request = manual_replay_request(1);
    let primary = request.replay_events[0];
    let press = |lane, time| ReplayEvent {
        lane,
        time: TimeUs(time),
        device_kind: InputDeviceKind::Controller,
        ..primary
    };
    let late = ReplayEvent { applied_after: Some(TimeUs(40)), ..press(Lane::Key4, 20) };
    let first = press(Lane::Key3, 30);
    let second = press(Lane::Key2, 30);
    request.post_settlement_events = vec![late, first, second];
    let config = ReplayConfig {
        auto_save: true,
        slot_rules: crate::config::profile_config::default_slot_rules(),
    };
    let stored = store_play_result(&mut db, &paths, &config, &play_result(false), request).unwrap();
    let replay =
        crate::storage::replay::load_replay(&root.path().join(stored.replay_path)).unwrap();
    assert_eq!(replay.events, [primary]);
    assert_eq!(replay.post_settlement_events, [first, second, late]);
    assert_eq!(db.recent_history(1, 0).unwrap()[0].device_type, InputDeviceKind::Keyboard);
}

fn save_manual_slot(
    score_db: &mut ScoreDatabase,
    paths: &ProfilePaths,
    result: &PlayResult,
    stored: &mut StoredPlayResult,
    slot: u8,
) -> Result<Option<String>> {
    save_replay_to_slot(
        score_db,
        paths,
        result,
        stored,
        LnScorePolicy::ForceLn,
        DoubleOptionScoreBucket::Off,
        bmz_gameplay::rule::RuleMode::Beatoraja,
        slot,
    )
}

#[test]
fn lr2_battle_history_retains_each_attempt_independently_of_replay_saving() {
    use crate::config::profile_config::{AssistLongNoteMode, AssistOptionConfig};
    use crate::storage::replay::{RecordedBmzModifiers, SEED_SCHEME_BEATORAJA_24BIT_V1};
    use bmz_core::key_mode::SourceKeyMode;

    let temp = tempfile::tempdir().unwrap();
    let (paths, mut db) = manual_replay_fixture(temp.path());
    for (played_at, source, first, second, scheme, flip, auto_save) in [
        (
            1,
            SourceKeyMode::K5,
            ArrangeOption::SRandom,
            ArrangeOption::Random,
            SRandomScheme::OpenLr2V1,
            DoubleOption::Off,
            false,
        ),
        (
            2,
            SourceKeyMode::K14,
            ArrangeOption::Random,
            ArrangeOption::SRandom,
            SRandomScheme::Lm120HzV1,
            DoubleOption::Flip,
            true,
        ),
        (
            3,
            SourceKeyMode::K10,
            ArrangeOption::SRandom,
            ArrangeOption::SRandom,
            SRandomScheme::Legacy40MsV1,
            DoubleOption::Flip,
            false,
        ),
        (
            4,
            SourceKeyMode::K9,
            ArrangeOption::SRandom,
            ArrangeOption::Normal,
            SRandomScheme::OpenLr2V1,
            DoubleOption::Off,
            false,
        ),
        (
            5,
            SourceKeyMode::K14,
            ArrangeOption::Mirror,
            ArrangeOption::Random,
            SRandomScheme::NoThresholdV1,
            DoubleOption::Flip,
            false,
        ),
    ] {
        let modifiers = (source == SourceKeyMode::K9).then(|| {
            RecordedBmzModifiers::capture(
                AssistOptionConfig {
                    long_note_mode: AssistLongNoteMode::AddLn,
                    long_note_rate: 1.0,
                    ..Default::default()
                },
                1024,
            )
        });
        let request = StorePlayResultRequest {
            source_key_mode: Some(source),
            rule_mode: "Lr2".into(),
            arrange: first,
            arrange_2p: second,
            applied_double_option: flip,
            lr2_seed: Some(0),
            seed_scheme: SEED_SCHEME_BEATORAJA_24BIT_V1.into(),
            arrange_seed: Some(31),
            arrange_seed_2p: source.is_double().then_some(79),
            s_random_scheme: scheme,
            s_random_scheme_2p: source.is_double().then_some(SRandomScheme::NoThresholdV1),
            bms_random_choices: vec![1, 2],
            bms_switch_choices: vec![3],
            bmz_chart_modifiers: modifiers,
            ..manual_replay_request(played_at)
        };
        let stored = store_play_result(
            &mut db,
            &paths,
            &ReplayConfig { auto_save, slot_rules: [ReplaySlotRule::Always; 4] },
            &play_result(false),
            request,
        )
        .unwrap();
        assert_eq!(!stored.replay_path.is_empty(), auto_save);
        let (json, p1, p2, applied, bucket): (String, String, String, String, String) =
            db.conn().query_row(
                "SELECT l.layout_json, h.arrange, h.arrange_2p, h.applied_double_option, h.double_option
                 FROM score_history h JOIN score_history_lr2_s_random l ON l.score_history_id=h.id
                 WHERE h.id=?1",
                [stored.score_history_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            ).unwrap();
        let layout: Lr2BattleLayout = serde_json::from_str(&json).unwrap();
        assert_eq!(layout.source_key_mode, source.raw());
        assert_eq!(layout.lr2_seed, Some(0));
        assert_eq!(layout.arrange_seed, Some(31));
        assert_eq!(layout.arrange_seed_2p, source.is_double().then_some(79));
        assert_eq!(layout.s_random_scheme, scheme.as_str());
        assert_eq!(
            layout.s_random_scheme_2p.as_deref(),
            source.is_double().then_some("no_threshold_v1")
        );
        assert_eq!(layout.bms_random_choices, [1, 2]);
        assert_eq!(layout.bms_switch_choices, [3]);
        assert_eq!(layout.bmz_chart_modifiers, modifiers);
        assert_eq!(p1, first.to_persistent_str());
        assert_eq!(p2, second.to_persistent_str());
        assert_eq!(applied, flip.to_persistent_str());
        assert_eq!(bucket, DoubleOptionScoreBucket::Off.as_str());
    }
}

#[test]
fn fixed_lr2_history_requires_a_native_dp_flip() {
    use bmz_core::key_mode::SourceKeyMode;

    let mut request = StorePlayResultRequest {
        source_key_mode: Some(SourceKeyMode::K10),
        arrange: ArrangeOption::Normal,
        arrange_2p: ArrangeOption::Mirror,
        applied_double_option: DoubleOption::Flip,
        ..manual_replay_request(1)
    };
    assert!(matches!(request.lr2_history_layout(), Some(Lr2HistoryLayout::Placement(_))));
    request.applied_double_option = DoubleOption::Off;
    assert!(request.lr2_history_layout().is_none());
    request.applied_double_option = DoubleOption::Flip;
    request.source_key_mode = Some(SourceKeyMode::K7);
    assert!(request.lr2_history_layout().is_none());
    request.source_key_mode = Some(SourceKeyMode::K14);
    request.arrange_2p = ArrangeOption::RRandom;
    assert!(request.lr2_history_layout().is_none());
}

#[test]
fn lr2_s_random_history_is_atomic_and_does_not_backfill_old_scores() {
    let mut conn = Connection::open_in_memory().unwrap();
    configure_connection(&conn).unwrap();
    let before = SCORE_MIGRATIONS.partition_point(|m| m.version < 55);
    run_migrations(&mut conn, &SCORE_MIGRATIONS[..before]).unwrap();
    let mut db = ScoreDatabase::from_connection(conn);
    let mut old = crate::storage::score_db::fixture_score_record(4, ClearType::Normal);
    old.rule_mode = "Lr2".into();
    old.arrange = "SRandom".into();
    old.random_seed = Some(1);
    let id = db.insert_score(&old).unwrap();
    db.conn()
        .execute(
            "INSERT INTO score_history_lr2_pms (score_history_id, lr2_seed) VALUES (?1, 313)",
            [id],
        )
        .unwrap();
    run_migrations(db.conn_mut(), SCORE_MIGRATIONS).unwrap();
    let counts = |db: &ScoreDatabase| -> (i64, i64, i64) {
        db.conn()
            .query_row(
                "SELECT (SELECT COUNT(*) FROM score_history),
                    (SELECT COUNT(*) FROM score_history_lr2_pms WHERE lr2_seed=313),
                    (SELECT COUNT(*) FROM score_history_lr2_s_random)",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap()
    };
    assert_eq!(counts(&db), (1, 1, 0));
    db.conn()
        .execute_batch(
            "CREATE TRIGGER broken_layout BEFORE INSERT ON score_history_lr2_s_random
         BEGIN SELECT RAISE(ABORT, 'simulated layout failure'); END;",
        )
        .unwrap();
    let request = StorePlayResultRequest {
        source_key_mode: Some(bmz_core::key_mode::SourceKeyMode::K7),
        rule_mode: "Lr2".into(),
        arrange: ArrangeOption::SRandom,
        lr2_seed: Some(1),
        ..manual_replay_request(2)
    };
    let temp = tempfile::tempdir().unwrap();
    let (paths, _) = manual_replay_fixture(temp.path());
    let err = store_play_result(
        &mut db,
        &paths,
        &ReplayConfig { auto_save: false, slot_rules: [ReplaySlotRule::Always; 4] },
        &play_result(false),
        request,
    )
    .unwrap_err();
    assert!(err.to_string().contains("simulated layout failure"), "{err:#}");
    assert_eq!(counts(&db), (1, 1, 0));
}

#[test]
fn freq_is_saved_with_scores_without_a_replay_file() {
    let temp = tempfile::tempdir().unwrap();
    let (paths, mut db) = manual_replay_fixture(temp.path());
    let config = ReplayConfig { auto_save: false, slot_rules: [ReplaySlotRule::Always; 4] };
    let result = play_result(false);
    for (played_at, freq_semitones, mode, expected) in [
        (1, 7, StorePlayResultMode::Normal, Some(7)),
        (2, 0, StorePlayResultMode::Normal, Some(0)),
        (3, 7, StorePlayResultMode::CourseStage, Some(7)),
        (4, 7, StorePlayResultMode::Normal, None),
        (5, i8::MAX, StorePlayResultMode::Normal, Some(12)),
    ] {
        let stored = store_play_result(
            &mut db,
            &paths,
            &config,
            &result,
            StorePlayResultRequest {
                freq_semitones,
                mode,
                update_score: expected.is_some(),
                ..manual_replay_request(played_at)
            },
        )
        .unwrap();
        assert_eq!(stored.score_history_id > 0, expected.is_some());
        assert!(stored.replay_path.is_empty());
        assert_eq!(
            stored.pending_replay.map(|replay| replay.freq_semitones.unwrap_or(0)),
            expected
        );
    }
    assert!(!paths.replay_dir.exists());
    let history = db.recent_history(10, 0).unwrap();
    let freq: Vec<_> = history.iter().map(|row| (row.played_at, row.freq_semitones)).collect();
    assert_eq!(freq, [(5, Some(12)), (3, Some(7)), (2, Some(0)), (1, Some(7))]);
}

#[test]
fn manual_save_cannot_relink_an_existing_replay_after_history_changes() {
    use crate::storage::score_db::{ChartScoreDeleteScope, ScoreKey};
    let temp = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::from_root(temp.path().to_owned());
    crate::storage::migration::migrate_score_db(&paths.score_db).unwrap();
    let mut scores = ScoreDatabase::open(&paths.score_db).unwrap();
    let mut other = ScoreDatabase::open(&paths.score_db).unwrap();
    let config = ReplayConfig { auto_save: true, slot_rules: [ReplaySlotRule::Always; 4] };
    let result = play_result(false);
    let mut stored = store_play_result(
        &mut scores,
        &paths,
        &config,
        &result,
        manual_replay_request(1_700_000_070),
    )
    .unwrap();
    let key = ScoreKey::new(result.chart_sha256, LnScorePolicy::ForceLn);
    let path = paths.root_dir.join(&stored.replay_path);
    assert!(path.is_file());
    for replacement in ["", "replay/other.bmzreplay"] {
        other
            .conn()
            .execute(
                "UPDATE score_history SET replay_path=?1 WHERE id=?2",
                rusqlite::params![replacement, stored.score_history_id],
            )
            .unwrap();
        assert!(save_manual_slot(&mut scores, &paths, &result, &mut stored, 2).is_err());
    }
    // The deletion transaction has committed, but the other window
    // has not yet unlinked the files it now owns.
    let deleted = other.delete_chart_scores(ChartScoreDeleteScope::CurrentBucket(key)).unwrap();
    assert!(deleted.unreferenced_replay_paths.contains(&stored.replay_path));
    assert!(path.is_file());
    assert!(save_manual_slot(&mut scores, &paths, &result, &mut stored, 2).is_err());
    assert!(scores.replay_slot(key, 2).unwrap().is_none());
    assert!(path.is_file());
}

#[test]
fn save_existing_replay_to_slot_reuses_the_history_file() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let (paths, mut score_db) = manual_replay_fixture(root);
    let mut config = ReplayConfig { auto_save: true, slot_rules: [ReplaySlotRule::Disabled; 4] };
    config.slot_rules[3] = ReplaySlotRule::Always;
    let result = play_result(false);
    let mut stored = store_play_result(
        &mut score_db,
        &paths,
        &config,
        &result,
        manual_replay_request(1_700_000_070),
    )
    .unwrap();
    let before = stored.replay_path.clone();
    assert_eq!(stored.slot_paths[3].as_ref(), Some(&before));
    let saved = save_manual_slot(&mut score_db, &paths, &result, &mut stored, 2)
        .unwrap()
        .expect("manual slot path");
    assert_eq!(saved, before);
    assert_eq!(saved, stored.replay_path);
    assert!(root.join(&saved).is_file());
    assert_eq!(std::fs::read_dir(&paths.replay_dir).unwrap().count(), 1);
    let key = super::super::score_db::ScoreKey::new([4; 32], LnScorePolicy::ForceLn);
    let slot = score_db.replay_slot(key, 2).unwrap().expect("slot record");
    assert_eq!(slot.rule, ReplaySlotRule::Always);
    assert_eq!(slot.replay_path, saved);
    assert_eq!(slot.played_at, 1_700_000_070);
}

#[test]
fn manual_save_when_auto_save_is_off_writes_one_history_file_and_reuses_it() {
    check_deferred_manual_save(ReplayConfig {
        auto_save: false,
        slot_rules: [ReplaySlotRule::Always; 4],
    });
}

#[test]
fn all_slots_disabled_defers_replay_until_manual_save() {
    check_deferred_manual_save(ReplayConfig {
        auto_save: true,
        slot_rules: [ReplaySlotRule::Disabled; 4],
    });
}

#[test]
fn dropping_unsaved_replay_with_all_slots_disabled_leaves_no_file() {
    let config = ReplayConfig { auto_save: true, slot_rules: [ReplaySlotRule::Disabled; 4] };
    let temp = tempfile::tempdir().unwrap();
    let (paths, mut db) = manual_replay_fixture(temp.path());
    let result = play_result(false);
    let unsaved =
        store_play_result(&mut db, &paths, &config, &result, manual_replay_request(1_700_000_070))
            .unwrap();
    let id = unsaved.score_history_id;
    assert!(unsaved.pending_replay.is_some());
    drop(unsaved);
    assert!(!paths.replay_dir.exists());
    assert!(db.replay_path_for_history(id).unwrap().is_none());
}

fn check_deferred_manual_save(config: ReplayConfig) {
    let temp = tempfile::tempdir().unwrap();
    let (paths, mut db) = manual_replay_fixture(temp.path());
    let result = play_result(false);
    let mut request = manual_replay_request(1_700_000_071);
    let held = bmz_core::replay::ReplayReadyHold {
        lane: Lane::Key2,
        alternate_scratch: false,
        started_at: TimeUs(-10_000),
        scratch_direction: None,
    };
    let shift = RecordedGaugeAutoShift {
        mode: GaugeAutoShiftMode::HardToGroove,
        bottom_shiftable_gauge: GaugeType::Easy,
    };
    request.ready_holds.push(held);
    request.start_gauge = GaugeType::Hard;
    request.gauge_auto_shift = shift;
    let mut stored = store_play_result(&mut db, &paths, &config, &result, request).unwrap();
    let key = super::super::score_db::ScoreKey::new(result.chart_sha256, LnScorePolicy::ForceLn);
    assert!(!stored.replay_save_failed);
    assert!(stored.replay_path.is_empty());
    assert!(stored.replay_sha256.is_none());
    assert_eq!(stored.replay_sizes.file, 0);
    assert!(db.replay_path_for_history(stored.score_history_id).unwrap().is_none());
    assert!(db.replay_slots_for_chart(key).unwrap().iter().all(Option::is_none));
    assert!(save_manual_slot(&mut db, &paths, &result, &mut stored, 4).unwrap().is_none());
    assert!(!paths.replay_dir.exists());

    let path =
        save_manual_slot(&mut db, &paths, &result, &mut stored, 0).unwrap().expect("manual save");
    assert_eq!(stored.replay_path, path);
    assert!(stored.replay_sha256.is_some());
    assert_eq!(
        stored.replay_sizes.file as u64,
        paths.root_dir.join(&path).metadata().unwrap().len()
    );
    assert_eq!(db.replay_path_for_history(stored.score_history_id).unwrap().as_ref(), Some(&path));
    assert_eq!(db.best_scores_for_charts(&[key]).unwrap()[0].replay_path, path);
    let replay = crate::storage::replay::load_replay_for_chart(
        &temp.path().join(&path),
        result.chart_sha256,
    )
    .unwrap();
    assert_eq!(replay.played_at, 1_700_000_071);
    assert_eq!(replay.version, 9);
    assert_eq!(replay.judge_revision, crate::storage::replay::REPLAY_JUDGE_REVISION);
    assert_eq!(replay.player().ready_holds, [held]);
    assert_eq!(replay.recorded_gauge_type(), Some(GaugeType::Hard));
    assert_eq!(replay.recorded_gauge_auto_shift(), Some(shift));
    assert_eq!(replay.random_seed, Some(7));
    assert_eq!(replay.events.len(), 1);
    assert_eq!(replay.events[0].time, TimeUs(10));
    for slot in [1, 2, 3, 0] {
        let saved = save_manual_slot(&mut db, &paths, &result, &mut stored, slot).unwrap();
        assert_eq!(saved.as_ref(), Some(&path));
        let row = db.replay_slot(key, slot).unwrap().unwrap();
        assert_eq!(row.replay_path, path);
        assert_eq!(row.played_at, replay.played_at);
    }
    assert_eq!(std::fs::read_dir(&paths.replay_dir).unwrap().count(), 1);
    assert_eq!(db.recent_history(10, 0).unwrap().len(), 1);
}

#[test]
fn manual_save_failure_preserves_the_previous_slot_and_allows_a_retry() {
    let temp = tempfile::tempdir().unwrap();
    let (paths, mut db) = manual_replay_fixture(temp.path());
    let mut config = ReplayConfig { auto_save: true, slot_rules: [ReplaySlotRule::Always; 4] };
    let result = play_result(false);
    let old =
        store_play_result(&mut db, &paths, &config, &result, manual_replay_request(1)).unwrap();
    config.auto_save = false;
    let mut stored =
        store_play_result(&mut db, &paths, &config, &result, manual_replay_request(2)).unwrap();
    let key = super::super::score_db::ScoreKey::new(result.chart_sha256, LnScorePolicy::ForceLn);
    let mut blocked = paths.clone();
    blocked.replay_dir = temp.path().join("blocked");
    std::fs::write(&blocked.replay_dir, []).unwrap();
    assert!(save_manual_slot(&mut db, &blocked, &result, &mut stored, 1).is_err());
    assert!(db.replay_path_for_history(stored.score_history_id).unwrap().is_none());
    assert_eq!(db.replay_slot(key, 1).unwrap().unwrap().replay_path, old.replay_path);
    let path = save_manual_slot(&mut db, &paths, &result, &mut stored, 1).unwrap().unwrap();
    assert_ne!(old.replay_path, path);
    assert_eq!(db.replay_slot(key, 1).unwrap().unwrap().replay_path, path);
    assert_eq!(db.replay_slot(key, 0).unwrap().unwrap().replay_path, old.replay_path);
    assert_eq!(std::fs::read_dir(&paths.replay_dir).unwrap().count(), 2);
}

#[test]
fn manual_slot_failure_rolls_back_history_best_and_file_until_retry() {
    let temp = tempfile::tempdir().unwrap();
    let (paths, mut db) = manual_replay_fixture(temp.path());
    let config = ReplayConfig { auto_save: false, slot_rules: [ReplaySlotRule::Disabled; 4] };
    let mut result = play_result(false);
    let mut first =
        store_play_result(&mut db, &paths, &config, &result, manual_replay_request(1)).unwrap();
    let key = super::super::score_db::ScoreKey::new(result.chart_sha256, LnScorePolicy::ForceLn);
    let original = save_manual_slot(&mut db, &paths, &result, &mut first, 1).unwrap().unwrap();
    result.score.judges.fast_pgreat = 1;
    let mut best =
        store_play_result(&mut db, &paths, &config, &result, manual_replay_request(2)).unwrap();
    db.conn()
        .execute_batch(
            "CREATE TRIGGER fail_slot BEFORE UPDATE ON replay_slots
         BEGIN SELECT RAISE(ABORT, 'test slot failure'); END;",
        )
        .unwrap();
    assert!(save_manual_slot(&mut db, &paths, &result, &mut best, 1).is_err());
    assert!(db.replay_path_for_history(best.score_history_id).unwrap().is_none());
    assert!(db.best_scores_for_charts(&[key]).unwrap()[0].replay_path.is_empty());
    assert_eq!(db.replay_slot(key, 1).unwrap().unwrap().replay_path, original);
    assert!(best.slot_paths[1].is_none());
    assert!(best.pending_replay.is_some());
    assert_eq!(std::fs::read_dir(&paths.replay_dir).unwrap().count(), 1);
    db.conn().execute_batch("DROP TRIGGER fail_slot").unwrap();
    let best_path = save_manual_slot(&mut db, &paths, &result, &mut best, 1).unwrap().unwrap();
    assert!(best.pending_replay.is_none());
    assert_eq!(best.slot_paths[1].as_ref(), Some(&best_path));
    assert_eq!(db.best_scores_for_charts(&[key]).unwrap()[0].replay_path, best_path);
    assert!(paths.root_dir.join(original).is_file());

    result.score.judges.fast_pgreat = 0;
    let mut other =
        store_play_result(&mut db, &paths, &config, &result, manual_replay_request(3)).unwrap();
    let other_path = save_manual_slot(&mut db, &paths, &result, &mut other, 2).unwrap().unwrap();
    assert_ne!(other_path, best_path);
    assert_eq!(db.best_scores_for_charts(&[key]).unwrap()[0].replay_path, best_path);
    assert_eq!(db.recent_history(10, 0).unwrap().len(), 3);
}

#[test]
fn manual_course_save_reuses_stage_save_and_rolls_back_incomplete_attempts() {
    use crate::storage::score_db::{CourseScoreChartRecord, CourseScoreInsert};

    let temp = tempfile::tempdir().unwrap();
    let (paths, mut db) = manual_replay_fixture(temp.path());
    let config = ReplayConfig { auto_save: false, slot_rules: [ReplaySlotRule::Always; 4] };
    let result = play_result(false);
    // The same chart can appear more than once in a course.
    let [first, mut last] = [10, 20].map(|played_at| {
        let mut request = manual_replay_request(played_at);
        request.mode = StorePlayResultMode::CourseStage;
        store_play_result(&mut db, &paths, &config, &result, request).unwrap()
    });
    let mut plays = vec![first.clone(), last.clone()];
    let id = db
        .insert_played_course_score(
            &CourseScoreInsert {
                freq_semitones: None,
                course_hash: "manual".into(),
                ln_policy: LnScorePolicy::ForceLn,
                rule_mode: bmz_gameplay::rule::RuleMode::Beatoraja,
                source: "local".into(),
                course_key: "test".into(),
                title: "Manual".into(),
                kind: "dan".into(),
                constraints_json: "{}".into(),
                folder_ir_disabled: true,
                chart_sha256s_json: "[]".into(),
                ex_score: 0,
                max_ex_score: 4,
                clear_type: "Normal".into(),
                gauge_type: "Normal".into(),
                gauge_value: 80.0,
                max_combo: 0,
                bp: 2,
                course_failed: false,
                course_clear: true,
                arrange: "Normal".into(),
                trophies_json: "[]".into(),
                played_at: 20,
                charts: (0..2)
                    .map(|position| CourseScoreChartRecord {
                        position,
                        chart_sha256: result.chart_sha256,
                        ex_score: 0,
                        max_combo: 0,
                        clear_type: "Normal".into(),
                        gauge_value: 80.0,
                    })
                    .collect(),
                replays: vec![],
                achieved_trophies: vec![],
            },
            &[],
            &[first.score_history_id, last.score_history_id, i64::MAX],
            false,
        )
        .unwrap();
    assert!(db.course_ir_privacy(id).unwrap().0);
    for play in [&first, &last] {
        assert!(db.play_ir_privacy(play.score_history_id).unwrap().disabled);
        let linked_course: Option<i64> = db
            .conn()
            .query_row(
                "SELECT course_score_id FROM score_history WHERE id = ?1",
                [play.score_history_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(linked_course, None);
    }
    let mut record = CourseReplaySlotRecord {
        course_hash: "manual".into(),
        ln_policy: LnScorePolicy::ForceLn,
        rule_mode: bmz_gameplay::rule::RuleMode::Beatoraja,
        slot: 2,
        rule: ReplaySlotRule::Always.as_str().into(),
        course_score_id: id,
        played_at: 20,
        ex_score: 0,
        bp: 2,
        max_combo: 0,
        clear_rank: ClearType::Normal as u8,
    };
    assert!(!paths.replay_dir.exists());
    assert!(!db.course_replay_attempt_is_complete(id).unwrap());
    let last_path = save_manual_slot(&mut db, &paths, &result, &mut last, 0).unwrap().unwrap();
    let final_stage = plays.pop().unwrap();
    assert!(save_course_replay_to_slot(&mut db, &paths, &mut plays, &record).is_err());
    assert!(db.list_course_replays(id).unwrap().is_empty());
    assert!(db.replay_path_for_history(first.score_history_id).unwrap().is_none());
    assert_eq!(std::fs::read_dir(&paths.replay_dir).unwrap().count(), 1);
    plays.push(final_stage);
    let stage_file = paths.root_dir.join(&last_path);
    let original = std::fs::read(&stage_file).unwrap();
    std::fs::write(&stage_file, b"broken replay").unwrap();
    assert!(save_course_replay_to_slot(&mut db, &paths, &mut plays, &record).is_err());
    assert!(save_manual_slot(&mut db, &paths, &result, &mut last, 2).is_err());
    assert_eq!(std::fs::read_dir(&paths.replay_dir).unwrap().count(), 1);
    assert!(db.list_course_replays(id).unwrap().is_empty());
    std::fs::write(&stage_file, &original).unwrap();
    save_course_replay_to_slot(&mut db, &paths, &mut plays, &record).unwrap();
    assert!(plays.iter().all(|play| play.pending_replay.is_none()));
    assert!(db.course_replay_attempt_is_complete(id).unwrap());
    let stages = db.list_course_replays(id).unwrap();
    assert_eq!(stages.len(), 2);
    assert_eq!(stages[1].replay_path, last_path);
    assert_ne!(stages[0].replay_path, last_path);
    assert_eq!(
        db.replay_path_for_history(first.score_history_id).unwrap().as_ref(),
        Some(&stages[0].replay_path)
    );
    for (row, time) in stages.iter().zip([10, 20]) {
        let file = crate::storage::replay::load_replay_for_chart(
            &paths.root_dir.join(&row.replay_path),
            row.chart_sha256,
        )
        .unwrap();
        assert_eq!(file.played_at, time);
    }
    record.slot = 3;
    // A valid replay for the same chart still belongs to a different play.
    std::fs::copy(paths.root_dir.join(&stages[0].replay_path), &stage_file).unwrap();
    assert!(save_course_replay_to_slot(&mut db, &paths, &mut plays, &record).is_err());
    assert!(
        db.course_replay_slot("manual", record.ln_policy, record.rule_mode, 3).unwrap().is_none()
    );
    std::fs::write(&stage_file, original).unwrap();
    save_course_replay_to_slot(&mut db, &paths, &mut plays, &record).unwrap();
    assert_eq!(std::fs::read_dir(&paths.replay_dir).unwrap().count(), 2);
    assert_eq!(
        db.course_replay_slot_presence("manual", record.ln_policy, record.rule_mode).unwrap(),
        [false, false, true, true]
    );
    std::fs::remove_file(paths.root_dir.join(&last_path)).unwrap();
    record.slot = 1;
    assert!(save_course_replay_to_slot(&mut db, &paths, &mut plays, &record).is_err());
    assert!(
        db.course_replay_slot("manual", record.ln_policy, record.rule_mode, 1).unwrap().is_none()
    );
}

#[test]
fn no_manual_request_or_ineligible_play_never_creates_a_replay() {
    let temp = tempfile::tempdir().unwrap();
    let (paths, mut db) = manual_replay_fixture(temp.path());
    let config = ReplayConfig { auto_save: false, slot_rules: [ReplaySlotRule::Always; 4] };
    let result = play_result(false);
    drop(store_play_result(&mut db, &paths, &config, &result, manual_replay_request(1)).unwrap());
    for (autoplay, update_score) in [(true, true), (false, false)] {
        let mut request = manual_replay_request(2);
        request.update_score = update_score;
        let result = play_result(autoplay);
        let mut stored = store_play_result(&mut db, &paths, &config, &result, request).unwrap();
        assert!(save_manual_slot(&mut db, &paths, &result, &mut stored, 0).unwrap().is_none());
    }
    assert!(!paths.replay_dir.exists());
}

#[test]
fn store_play_result_saves_failed_replay_for_non_autoplay() {
    // save_failed_runs は廃止 — 失敗ランは常に保存される (オートプレイ除く)
    let root = make_temp_dir("store-failed-result");
    let paths = ProfilePaths {
        root_dir: root.clone(),
        profile_toml: root.join("profile.toml"),
        collection_db: root.join("collection.db"),
        score_db: root.join("score.db"),
        network_db: root.join("network.db"),
        replay_dir: root.join("replay"),
    };
    let mut conn = Connection::open_in_memory().unwrap();
    configure_connection(&conn).unwrap();
    run_migrations(&mut conn, SCORE_MIGRATIONS).unwrap();
    let mut score_db = ScoreDatabase::from_connection(conn);
    let config = ReplayConfig {
        auto_save: true,
        slot_rules: crate::config::profile_config::default_slot_rules(),
    };
    let mut result = play_result(false);
    result.clear_type = ClearType::Failed;

    let stored = store_play_result(
        &mut score_db,
        &paths,
        &config,
        &result,
        StorePlayResultRequest {
            ir_privacy: Default::default(),
            source_key_mode: None,
            judge_algorithm: JudgeAlgorithm::Combo,
            ln_policy: LnScorePolicy::ForceLn,
            double_option: DoubleOptionScoreBucket::Off,
            applied_double_option: DoubleOption::Off,
            played_at: 1_700_000_062,
            playtime_seconds: 0,
            random_seed: None,
            gauge_option: String::new(),
            start_gauge: GaugeType::Normal,
            gauge_auto_shift: Default::default(),
            assist_easy_equal_damage: false,
            bmz_chart_modifiers: None,
            rule_mode: String::new(),
            assist_mask: 0,
            kaleid: None,
            judge_window_rates: None,
            configured_judge_window_rates: None,
            branch_decisions: None,
            ready_holds: Vec::new(),
            late_batch_starts: Vec::new(),
            input_grace: Vec::new(),
            post_settlement_events: Vec::new(),
            replay_events: Vec::new(),
            arrange: ArrangeOption::Normal,
            arrange_2p: ArrangeOption::Normal,
            arrange_seed: None,
            arrange_seed_2p: None,
            lr2_seed: None,
            bms_random_choices: Vec::new(),
            bms_switch_choices: Vec::new(),
            seed_scheme: String::new(),
            s_random_scheme: crate::screens::play_session::SRandomScheme::Lm120HzV1,
            s_random_scheme_2p: None,
            h_random_threshold_ms: None,
            freq_semitones: 0,
            freq_audio_mode: Default::default(),
            arrange_pattern: None,
            update_score: true,
            mode: StorePlayResultMode::Normal,
        },
    )
    .unwrap();

    assert!(!stored.replay_path.is_empty());
    assert!(root.join(&stored.replay_path).exists());

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn store_play_result_course_stage_updates_single_best_with_rounded_clear() {
    let root = make_temp_dir("store-course-stage-result");
    let paths = ProfilePaths {
        root_dir: root.clone(),
        profile_toml: root.join("profile.toml"),
        collection_db: root.join("collection.db"),
        score_db: root.join("score.db"),
        network_db: root.join("network.db"),
        replay_dir: root.join("replay"),
    };
    let mut conn = Connection::open_in_memory().unwrap();
    configure_connection(&conn).unwrap();
    run_migrations(&mut conn, SCORE_MIGRATIONS).unwrap();
    let mut score_db = ScoreDatabase::from_connection(conn);
    let config = ReplayConfig {
        auto_save: true,
        slot_rules: crate::config::profile_config::default_slot_rules(),
    };
    let mut result = play_result(false);
    result.clear_type = ClearType::Failed;

    let stored = store_play_result(
        &mut score_db,
        &paths,
        &config,
        &result,
        StorePlayResultRequest {
            ir_privacy: Default::default(),
            source_key_mode: None,
            judge_algorithm: JudgeAlgorithm::Combo,
            ln_policy: LnScorePolicy::ForceLn,
            double_option: DoubleOptionScoreBucket::Off,
            applied_double_option: DoubleOption::Off,
            played_at: 1_700_000_063,
            playtime_seconds: 0,
            random_seed: None,
            gauge_option: String::new(),
            start_gauge: GaugeType::Normal,
            gauge_auto_shift: Default::default(),
            assist_easy_equal_damage: false,
            bmz_chart_modifiers: None,
            rule_mode: String::new(),
            assist_mask: 0,
            kaleid: None,
            judge_window_rates: None,
            configured_judge_window_rates: None,
            branch_decisions: None,
            ready_holds: Vec::new(),
            late_batch_starts: Vec::new(),
            input_grace: Vec::new(),
            post_settlement_events: Vec::new(),
            replay_events: Vec::new(),
            arrange: ArrangeOption::Normal,
            arrange_2p: ArrangeOption::Normal,
            arrange_seed: None,
            arrange_seed_2p: None,
            lr2_seed: None,
            bms_random_choices: Vec::new(),
            bms_switch_choices: Vec::new(),
            seed_scheme: String::new(),
            s_random_scheme: crate::screens::play_session::SRandomScheme::Lm120HzV1,
            s_random_scheme_2p: None,
            h_random_threshold_ms: None,
            freq_semitones: 0,
            freq_audio_mode: Default::default(),
            arrange_pattern: None,
            update_score: true,
            mode: StorePlayResultMode::CourseStage,
        },
    )
    .unwrap();

    assert!(stored.score_history_id > 0);
    assert!(!stored.replay_path.is_empty());
    assert!(stored.slot_paths.iter().all(Option::is_none));

    // The stage can be uploaded separately only by explicit opt-in, including
    // between songs and when a later assisted song prevents a course link.
    let stage: (bool, Option<i64>) = score_db
        .conn()
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM score_history_course_stages WHERE score_history_id = ?1),
                    course_score_id FROM score_history WHERE id = ?1",
            [stored.score_history_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(stage, (true, None));
    let history = score_db.recent_history(10, 0).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].clear_type, "NoPlay");
    assert_eq!(history[0].bp, result.total_notes);
    let bests = score_db
        .best_scores_for_charts(&[super::super::score_db::ScoreKey::new(
            [4; 32],
            LnScorePolicy::ForceLn,
        )])
        .unwrap();
    assert_eq!(bests.len(), 1);
    assert_eq!(bests[0].clear_type, "NoPlay");
    assert_eq!(bests[0].ex_score, result.score.ex_score());
    assert_eq!(bests[0].max_combo, result.score.max_combo);
    assert_eq!(bests[0].bp, result.total_notes);
    assert!(
        score_db
            .replay_slot(super::super::score_db::ScoreKey::new([4; 32], LnScorePolicy::ForceLn), 0,)
            .unwrap()
            .is_none()
    );

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn course_stage_clear_type_keeps_only_combo_lamps() {
    assert_eq!(course_stage_clear_type(ClearType::NoPlay), ClearType::NoPlay);
    assert_eq!(course_stage_clear_type(ClearType::Failed), ClearType::NoPlay);
    assert_eq!(course_stage_clear_type(ClearType::Normal), ClearType::NoPlay);
    assert_eq!(course_stage_clear_type(ClearType::FullCombo), ClearType::FullCombo);
    assert_eq!(course_stage_clear_type(ClearType::Perfect), ClearType::Perfect);
    assert_eq!(course_stage_clear_type(ClearType::Max), ClearType::Max);
}

#[test]
fn store_play_result_keeps_score_and_previous_slot_when_replay_saving_fails() {
    let root = make_temp_dir("store-slot-files");
    let paths = ProfilePaths {
        root_dir: root.clone(),
        profile_toml: root.join("profile.toml"),
        collection_db: root.join("collection.db"),
        score_db: root.join("score.db"),
        network_db: root.join("network.db"),
        replay_dir: root.join("replay"),
    };
    let mut conn = Connection::open_in_memory().unwrap();
    configure_connection(&conn).unwrap();
    run_migrations(&mut conn, SCORE_MIGRATIONS).unwrap();
    conn.execute_batch(
        "CREATE TRIGGER fail_auto_replay_slot BEFORE INSERT ON replay_slots
         WHEN NEW.slot = 0 AND NEW.played_at = 1700000102
         BEGIN SELECT RAISE(ABORT, 'test replay slot write failed'); END;",
    )
    .unwrap();
    let mut score_db = ScoreDatabase::from_connection(conn);
    let config = ReplayConfig {
        auto_save: true,
        slot_rules: crate::config::profile_config::default_slot_rules(),
    };
    let result = play_result(false);
    let request = |played_at| StorePlayResultRequest {
        ir_privacy: Default::default(),
        source_key_mode: None,
        judge_algorithm: JudgeAlgorithm::Combo,
        ln_policy: LnScorePolicy::ForceLn,
        double_option: DoubleOptionScoreBucket::Off,
        applied_double_option: DoubleOption::Off,
        played_at,
        playtime_seconds: 0,
        random_seed: None,
        gauge_option: String::new(),
        start_gauge: GaugeType::Normal,
        gauge_auto_shift: Default::default(),
        assist_easy_equal_damage: false,
        bmz_chart_modifiers: None,
        rule_mode: String::new(),
        assist_mask: 0,
        kaleid: None,
        judge_window_rates: None,
        configured_judge_window_rates: None,
        branch_decisions: None,
        ready_holds: Vec::new(),
        late_batch_starts: Vec::new(),
        input_grace: Vec::new(),
        post_settlement_events: Vec::new(),
        replay_events: Vec::new(),
        arrange: ArrangeOption::Normal,
        arrange_2p: ArrangeOption::Normal,
        arrange_seed: None,
        arrange_seed_2p: None,
        lr2_seed: None,
        bms_random_choices: Vec::new(),
        bms_switch_choices: Vec::new(),
        seed_scheme: String::new(),
        s_random_scheme: crate::screens::play_session::SRandomScheme::Lm120HzV1,
        s_random_scheme_2p: None,
        h_random_threshold_ms: None,
        freq_semitones: 0,
        freq_audio_mode: Default::default(),
        arrange_pattern: None,
        update_score: true,
        mode: StorePlayResultMode::Normal,
    };

    let stored =
        store_play_result(&mut score_db, &paths, &config, &result, request(1_700_000_100)).unwrap();

    // First play with empty slot table -> enabled default slots are populated.
    assert!(stored.slot_paths[..3].iter().all(|p| p.is_some()));
    assert!(stored.slot_paths[3].is_none());
    for path in stored.slot_paths.iter().flatten() {
        assert_eq!(path, &stored.replay_path);
        assert!(root.join(path).exists());
    }

    // Second play with same score: Always slot updates, but score/miss/combo rules do not
    let stored2 =
        store_play_result(&mut score_db, &paths, &config, &result, request(1_700_000_101)).unwrap();

    // Default slot 0 = Always (always overwrites)
    assert!(stored2.slot_paths[0].is_some());
    // Slot 1..2 use Score/Bp which require strict improvement; slot 3 is disabled.
    assert!(stored2.slot_paths[1].is_none());
    assert!(stored2.slot_paths[2].is_none());
    assert!(stored2.slot_paths[3].is_none());

    let slot_failed =
        store_play_result(&mut score_db, &paths, &config, &result, request(1_700_000_102)).unwrap();
    assert!(slot_failed.replay_save_failed);
    assert!(slot_failed.slot_paths[0].is_none());
    let key = super::super::score_db::ScoreKey::with_options(
        result.chart_sha256,
        LnScorePolicy::ForceLn,
        DoubleOptionScoreBucket::Off,
        bmz_gameplay::rule::RuleMode::Beatoraja,
    );
    let previous = score_db.replay_slot(key, 0).unwrap().unwrap();
    assert_eq!(previous.replay_path, stored2.replay_path);
    assert_ne!(previous.replay_path, slot_failed.replay_path);
    assert!(root.join(previous.replay_path).is_file());
    assert_eq!(score_db.recent_history(10, 0).unwrap().len(), 3);

    let mut blocked_paths = paths.clone();
    blocked_paths.replay_dir = root.join("not-a-directory");
    std::fs::write(&blocked_paths.replay_dir, []).unwrap();
    let replay_failed =
        store_play_result(&mut score_db, &blocked_paths, &config, &result, request(1_700_000_103))
            .unwrap();
    assert!(replay_failed.replay_save_failed);
    assert!(replay_failed.replay_path.is_empty());
    assert!(replay_failed.replay_sha256.is_none());
    assert!(replay_failed.slot_paths.iter().all(Option::is_none));
    assert_eq!(score_db.replay_path_for_history(replay_failed.score_history_id).unwrap(), None);
    assert_eq!(score_db.recent_history(10, 0).unwrap().len(), 4);

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn store_play_result_skips_slots_for_autoplay_when_disabled() {
    let root = make_temp_dir("store-slot-autoplay-skip");
    let paths = ProfilePaths {
        root_dir: root.clone(),
        profile_toml: root.join("profile.toml"),
        collection_db: root.join("collection.db"),
        score_db: root.join("score.db"),
        network_db: root.join("network.db"),
        replay_dir: root.join("replay"),
    };
    let mut conn = Connection::open_in_memory().unwrap();
    configure_connection(&conn).unwrap();
    run_migrations(&mut conn, SCORE_MIGRATIONS).unwrap();
    let mut score_db = ScoreDatabase::from_connection(conn);
    let config = ReplayConfig {
        auto_save: true,
        slot_rules: crate::config::profile_config::default_slot_rules(),
    };
    let result = play_result(true);

    let stored = store_play_result(
        &mut score_db,
        &paths,
        &config,
        &result,
        StorePlayResultRequest {
            ir_privacy: Default::default(),
            source_key_mode: None,
            judge_algorithm: JudgeAlgorithm::Combo,
            ln_policy: LnScorePolicy::ForceLn,
            double_option: DoubleOptionScoreBucket::Off,
            applied_double_option: DoubleOption::Off,
            played_at: 1_700_000_110,
            playtime_seconds: 0,
            random_seed: None,
            gauge_option: String::new(),
            start_gauge: GaugeType::Normal,
            gauge_auto_shift: Default::default(),
            assist_easy_equal_damage: false,
            bmz_chart_modifiers: None,
            rule_mode: String::new(),
            assist_mask: 0,
            kaleid: None,
            judge_window_rates: None,
            configured_judge_window_rates: None,
            branch_decisions: None,
            ready_holds: Vec::new(),
            late_batch_starts: Vec::new(),
            input_grace: Vec::new(),
            post_settlement_events: Vec::new(),
            replay_events: Vec::new(),
            arrange: ArrangeOption::Normal,
            arrange_2p: ArrangeOption::Normal,
            arrange_seed: None,
            arrange_seed_2p: None,
            lr2_seed: None,
            bms_random_choices: Vec::new(),
            bms_switch_choices: Vec::new(),
            seed_scheme: String::new(),
            s_random_scheme: crate::screens::play_session::SRandomScheme::Lm120HzV1,
            s_random_scheme_2p: None,
            h_random_threshold_ms: None,
            freq_semitones: 0,
            freq_audio_mode: Default::default(),
            arrange_pattern: None,
            update_score: true,
            mode: StorePlayResultMode::Normal,
        },
    )
    .unwrap();

    assert_eq!(stored.replay_path, "");
    assert!(stored.slot_paths.iter().all(|p| p.is_none()));

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn slot_rule_score_update_only_when_strictly_better() {
    let prev = ReplaySlotRecord {
        chart_sha256: [0; 32],
        slot: 0,
        rule: ReplaySlotRule::ScoreUpdate,
        replay_path: String::new(),
        ln_policy: LnScorePolicy::ForceLn,
        double_option: DoubleOptionScoreBucket::Off,
        rule_mode: bmz_gameplay::rule::RuleMode::Beatoraja,
        played_at: 0,
        ex_score: Some(100),
        bp: Some(10),
        cb: Some(10),
        max_combo: Some(50),
        clear_rank: Some(ClearType::Normal as u8),
        source_kind: crate::storage::score_db::ScoreSourceKind::Local,
        source_path: String::new(),
        source_fingerprint: String::new(),
    };

    assert!(evaluate_slot_update(
        ReplaySlotRule::ScoreUpdate,
        Some(&prev),
        &CandidateMetrics { ex_score: 101, bp: 10, cb: 10, max_combo: 50, clear_rank: 5 }
    ));
    assert!(!evaluate_slot_update(
        ReplaySlotRule::ScoreUpdate,
        Some(&prev),
        &CandidateMetrics { ex_score: 100, bp: 10, cb: 10, max_combo: 50, clear_rank: 5 }
    ));
    assert!(!evaluate_slot_update(
        ReplaySlotRule::ScoreUpdate,
        Some(&prev),
        &CandidateMetrics { ex_score: 50, bp: 0, cb: 0, max_combo: 100, clear_rank: 6 }
    ));
}

fn imported_slot(chart_sha256: [u8; 32]) -> ReplaySlotRecord {
    ReplaySlotRecord {
        chart_sha256,
        slot: 0,
        rule: ReplaySlotRule::ScoreUpdate,
        replay_path: String::new(),
        ln_policy: LnScorePolicy::ForceLn,
        double_option: DoubleOptionScoreBucket::Off,
        rule_mode: bmz_gameplay::rule::RuleMode::Beatoraja,
        played_at: 0,
        ex_score: None,
        bp: None,
        cb: None,
        max_combo: None,
        clear_rank: None,
        source_kind: crate::storage::score_db::ScoreSourceKind::Beatoraja,
        source_path: "source.brd".to_string(),
        source_fingerprint: String::new(),
    }
}

#[test]
fn comparison_rule_replaces_imported_slot_with_unknown_metrics() {
    let prev = imported_slot([0; 32]);
    assert!(evaluate_slot_update(
        ReplaySlotRule::ScoreUpdate,
        Some(&prev),
        &CandidateMetrics { ex_score: 1, bp: 1, cb: 1, max_combo: 1, clear_rank: 1 }
    ));
}

#[test]
fn local_slot_cleanup_preserves_a_fixed_name_reused_after_commit() {
    let temp = tempfile::tempdir().unwrap();
    let (paths, mut db) = manual_replay_fixture(temp.path());
    paths.ensure_dirs().unwrap();
    let mut old = imported_slot(play_result(false).chart_sha256);
    let name = crate::storage::replay::replay_slot_file_name(
        old.chart_sha256,
        old.ln_policy,
        old.double_option,
        old.rule_mode,
        old.slot,
    );
    old.replay_path = format!("replay/{name}");
    let file = paths.root_dir.join(&old.replay_path);
    std::fs::write(&file, b"old generation").unwrap();
    db.upsert_replay_slot(&old).unwrap();
    let local = ReplaySlotRecord {
        replay_path: "replay/local.bmzreplay".to_owned(),
        source_kind: crate::storage::score_db::ScoreSourceKind::Local,
        ..old
    };
    std::fs::write(paths.root_dir.join(&local.replay_path), b"local").unwrap();
    let mut cleanup = crate::storage::replay_import::LocalSlotCleanup::default();
    let mut play = crate::storage::score_db::fixture_score_record(120, ClearType::Normal);
    play.chart_sha256 = local.chart_sha256;
    play.played_at = local.played_at;
    play.replay_path = local.replay_path.clone();
    let history = ReplaySlotHistory::Existing(db.insert_score(&play).unwrap());
    db.save_local_replay_slot(history, &local, |_| true, |old| cleanup.record(&paths, old))
        .unwrap();
    std::fs::write(&file, b"later recording").unwrap();
    cleanup.finish(&db, &paths);
    assert_eq!(std::fs::read(&file).unwrap(), b"later recording");
}

#[test]
fn local_saves_retire_only_unreferenced_imported_generations() {
    use crate::storage::replay::replay_slot_file_name;

    for (automatic, deferred) in [(true, false), (false, false), (false, true)] {
        let temp = tempfile::tempdir().unwrap();
        let (paths, mut db) = manual_replay_fixture(temp.path());
        paths.ensure_dirs().unwrap();
        let result = play_result(false);
        let mut old = imported_slot(result.chart_sha256);
        let key = old.score_key();
        let name = replay_slot_file_name(
            old.chart_sha256,
            old.ln_policy,
            old.double_option,
            old.rule_mode,
            old.slot,
        );
        old.replay_path = format!("replay/slot-import-0123456789ab-{name}");
        let file = paths.root_dir.join(&old.replay_path);
        std::fs::write(&file, b"previous generation").unwrap();
        db.upsert_replay_slot(&old).unwrap();
        let mut config =
            ReplayConfig { auto_save: !deferred, slot_rules: [ReplaySlotRule::Disabled; 4] };
        config.slot_rules[if automatic { 0 } else { 1 }] = ReplaySlotRule::Always;
        let mut stored =
            store_play_result(&mut db, &paths, &config, &result, manual_replay_request(1)).unwrap();
        if !automatic {
            assert!(file.exists());
            if deferred {
                db.conn()
                    .execute_batch(
                        "CREATE TRIGGER fail_slot BEFORE UPDATE ON replay_slots
                         BEGIN SELECT RAISE(ABORT, 'test slot failure'); END;",
                    )
                    .unwrap();
                assert!(save_manual_slot(&mut db, &paths, &result, &mut stored, 0).is_err());
                assert_eq!(db.replay_slot(key, 0).unwrap().unwrap(), old);
                assert_eq!(std::fs::read(&file).unwrap(), b"previous generation");
                db.conn().execute_batch("DROP TRIGGER fail_slot").unwrap();
            }
            save_manual_slot(&mut db, &paths, &result, &mut stored, 0).unwrap().unwrap();
        }
        assert_eq!(db.replay_slot(key, 0).unwrap().unwrap().replay_path, stored.replay_path);
        assert!(paths.root_dir.join(&stored.replay_path).is_file());
        assert!(!file.exists(), "automatic={automatic}, deferred={deferred}");

        // A replay still used by another slot must survive a manual replacement.
        std::fs::write(&file, b"shared generation").unwrap();
        db.upsert_replay_slot(&old).unwrap();
        db.upsert_replay_slot(&ReplaySlotRecord { slot: 2, ..old }).unwrap();
        save_manual_slot(&mut db, &paths, &result, &mut stored, 0).unwrap().unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"shared generation");
        if automatic {
            config.slot_rules[2] = ReplaySlotRule::Always;
            store_play_result(&mut db, &paths, &config, &result, manual_replay_request(2)).unwrap();
        } else {
            save_manual_slot(&mut db, &paths, &result, &mut stored, 2).unwrap().unwrap();
        }
        let last = db.replay_slot(key, 2).unwrap().unwrap();
        assert_eq!(last.source_kind, crate::storage::score_db::ScoreSourceKind::Local);
        assert!(paths.root_dir.join(last.replay_path).is_file());
        assert!(!file.exists(), "last shared slot replaced, automatic={automatic}");
    }
}

#[test]
fn candidate_metrics_uses_bp_and_cb_helpers() {
    let mut result = play_result(false);
    result.score.judges.fast_bad = 1;
    result.score.judges.slow_poor = 2;
    result.score.judges.fast_empty_poor = 3;

    let metrics = candidate_metrics(&result);

    assert_eq!(metrics.cb, 3);
    assert_eq!(metrics.bp, 6);
}

#[test]
fn candidate_metrics_counts_unprocessed_notes_for_failed_runs() {
    let mut result = play_result(false);
    result.clear_type = ClearType::Failed;
    result.total_notes = 10;

    let metrics = candidate_metrics(&result);

    assert_eq!(metrics.cb, 10);
    assert_eq!(metrics.bp, 10);
}

#[test]
fn slot_rule_bp_update_only_when_strictly_smaller() {
    let prev = ReplaySlotRecord {
        chart_sha256: [0; 32],
        slot: 0,
        rule: ReplaySlotRule::BpUpdate,
        replay_path: String::new(),
        ln_policy: LnScorePolicy::ForceLn,
        double_option: DoubleOptionScoreBucket::Off,
        rule_mode: bmz_gameplay::rule::RuleMode::Beatoraja,
        played_at: 0,
        ex_score: Some(100),
        bp: Some(10),
        cb: Some(10),
        max_combo: Some(50),
        clear_rank: Some(ClearType::Normal as u8),
        source_kind: crate::storage::score_db::ScoreSourceKind::Local,
        source_path: String::new(),
        source_fingerprint: String::new(),
    };

    assert!(evaluate_slot_update(
        ReplaySlotRule::BpUpdate,
        Some(&prev),
        &CandidateMetrics { ex_score: 90, bp: 9, cb: 9, max_combo: 30, clear_rank: 5 }
    ));
    assert!(!evaluate_slot_update(
        ReplaySlotRule::BpUpdate,
        Some(&prev),
        &CandidateMetrics { ex_score: 90, bp: 10, cb: 10, max_combo: 30, clear_rank: 5 }
    ));
}

#[test]
fn slot_rule_clear_update_only_when_higher_rank() {
    let prev = ReplaySlotRecord {
        chart_sha256: [0; 32],
        slot: 0,
        rule: ReplaySlotRule::ClearUpdate,
        replay_path: String::new(),
        ln_policy: LnScorePolicy::ForceLn,
        double_option: DoubleOptionScoreBucket::Off,
        rule_mode: bmz_gameplay::rule::RuleMode::Beatoraja,
        played_at: 0,
        ex_score: Some(100),
        bp: Some(10),
        cb: Some(10),
        max_combo: Some(50),
        clear_rank: Some(ClearType::Normal as u8),
        source_kind: crate::storage::score_db::ScoreSourceKind::Local,
        source_path: String::new(),
        source_fingerprint: String::new(),
    };

    assert!(evaluate_slot_update(
        ReplaySlotRule::ClearUpdate,
        Some(&prev),
        &CandidateMetrics {
            ex_score: 90,
            bp: 9,
            cb: 9,
            max_combo: 30,
            clear_rank: ClearType::Hard as u8,
        }
    ));
    assert!(!evaluate_slot_update(
        ReplaySlotRule::ClearUpdate,
        Some(&prev),
        &CandidateMetrics {
            ex_score: 90,
            bp: 9,
            cb: 9,
            max_combo: 30,
            clear_rank: ClearType::Failed as u8,
        }
    ));
}

#[test]
fn slot_rule_always_overwrites_unconditionally() {
    let prev = ReplaySlotRecord {
        chart_sha256: [0; 32],
        slot: 0,
        rule: ReplaySlotRule::Always,
        replay_path: String::new(),
        ln_policy: LnScorePolicy::ForceLn,
        double_option: DoubleOptionScoreBucket::Off,
        rule_mode: bmz_gameplay::rule::RuleMode::Beatoraja,
        played_at: 0,
        ex_score: Some(10_000),
        bp: Some(0),
        cb: Some(0),
        max_combo: Some(9_999),
        clear_rank: Some(ClearType::Perfect as u8),
        source_kind: crate::storage::score_db::ScoreSourceKind::Local,
        source_path: String::new(),
        source_fingerprint: String::new(),
    };

    assert!(evaluate_slot_update(
        ReplaySlotRule::Always,
        Some(&prev),
        &CandidateMetrics {
            ex_score: 0,
            bp: 9_999,
            cb: 9_999,
            max_combo: 0,
            clear_rank: ClearType::Failed as u8,
        }
    ));
}

#[test]
fn slot_rule_disabled_never_writes() {
    let candidate = CandidateMetrics {
        ex_score: 10,
        bp: 1,
        cb: 1,
        max_combo: 10,
        clear_rank: ClearType::AssistEasy as u8,
    };

    assert!(!evaluate_slot_update(ReplaySlotRule::Disabled, None, &candidate));
    assert!(!slot_rule_passes(ReplaySlotRule::Disabled, Some((0, 999, 0, 0)), &candidate));
}

#[test]
fn slot_rule_first_record_always_written() {
    let candidate = CandidateMetrics {
        ex_score: 0,
        bp: 0,
        cb: 0,
        max_combo: 0,
        clear_rank: ClearType::Failed as u8,
    };
    for &rule in &[
        ReplaySlotRule::Always,
        ReplaySlotRule::ScoreUpdate,
        ReplaySlotRule::BpUpdate,
        ReplaySlotRule::MaxComboUpdate,
        ReplaySlotRule::ClearUpdate,
    ] {
        assert!(
            evaluate_slot_update(rule, None, &candidate),
            "first record must be written for rule {rule:?}"
        );
    }
}

#[test]
fn midi_requires_a_strict_plurality_of_presses() {
    let event = |device_kind, kind| ReplayEvent {
        applied_after: None,
        lane: Lane::Key1,
        kind,
        time: TimeUs(10),
        device_kind,
        scratch_direction: None,
    };
    let midi = || event(InputDeviceKind::Midi, InputKind::Press);
    let mut events = vec![
        midi(),
        event(InputDeviceKind::Keyboard, InputKind::Press),
        event(InputDeviceKind::Midi, InputKind::Release),
    ];
    assert_eq!(classify_replay_device_type(&events), InputDeviceKind::Keyboard);
    events.push(midi());
    assert_eq!(classify_replay_device_type(&events), InputDeviceKind::Midi);
    events.extend((0..2).map(|_| event(InputDeviceKind::Controller, InputKind::Press)));
    assert_eq!(classify_replay_device_type(&events), InputDeviceKind::Controller);
}

#[test]
fn classify_replay_device_type_uses_controller_majority() {
    let events = vec![
        ReplayEvent {
            applied_after: None,
            lane: Lane::Key1,
            kind: InputKind::Press,
            time: TimeUs(10),
            device_kind: InputDeviceKind::Controller,
            scratch_direction: None,
        },
        ReplayEvent {
            applied_after: None,
            lane: Lane::Key2,
            kind: InputKind::Press,
            time: TimeUs(20),
            device_kind: InputDeviceKind::Controller,
            scratch_direction: None,
        },
        ReplayEvent {
            applied_after: None,
            lane: Lane::Scratch,
            kind: InputKind::Press,
            time: TimeUs(30),
            device_kind: InputDeviceKind::Keyboard,
            scratch_direction: None,
        },
        ReplayEvent {
            applied_after: None,
            lane: Lane::Key1,
            kind: InputKind::Release,
            time: TimeUs(40),
            device_kind: InputDeviceKind::Keyboard,
            scratch_direction: None,
        },
    ];

    assert_eq!(classify_replay_device_type(&events), InputDeviceKind::Controller);
}

#[test]
fn classify_replay_device_type_defaults_keyboard_for_ties() {
    let events = vec![
        ReplayEvent {
            applied_after: None,
            lane: Lane::Key1,
            kind: InputKind::Press,
            time: TimeUs(10),
            device_kind: InputDeviceKind::Controller,
            scratch_direction: None,
        },
        ReplayEvent {
            applied_after: None,
            lane: Lane::Key2,
            kind: InputKind::Press,
            time: TimeUs(20),
            device_kind: InputDeviceKind::Keyboard,
            scratch_direction: None,
        },
    ];

    assert_eq!(classify_replay_device_type(&events), InputDeviceKind::Keyboard);
}

fn play_result(autoplay: bool) -> PlayResult {
    PlayResult {
        chart_sha256: [4; 32],
        clear_type: ClearType::Normal,
        gauge_type: GaugeType::Normal,
        gauge_value: 80.0,
        total_notes: 1,
        score: ScoreState::default(),
        autoplay,
    }
}

fn make_temp_dir(label: &str) -> std::path::PathBuf {
    let stamp =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let path =
        std::env::temp_dir().join(format!("bmz-player-{label}-{}-{stamp}", std::process::id()));
    std::fs::create_dir_all(&path).unwrap();
    path
}
