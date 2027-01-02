use std::sync::Arc;
use std::time::{Duration, Instant};

use bmz_chart::hash::compute_chart_identity;
use bmz_chart::model::{ChartMetadata, NoteEvent, NoteKind, PlayableChart};
use bmz_core::clear::ClearType;
use bmz_core::ids::NoteId;
use bmz_core::input::{InputDeviceKind, InputKind, InputSource};
use bmz_core::lane::Lane;
use bmz_core::time::{ChartTick, TimeUs};
use bmz_gameplay::input::backend::NullInputBackend;
use bmz_gameplay::input::binding::LaneBinding;
use bmz_gameplay::input::system::InputSystem;
use bmz_gameplay::input::translator::DefaultInputTranslator;
use bmz_gameplay::judge::engine::JudgeEngine;
use bmz_gameplay::replay::ReplayRecorder;
use bmz_gameplay::session::{
    AutoKeysoundScheduler, BgmScheduler, GameSession, PlayAudioMix, PlayOffsets, PlayState,
};
use rusqlite::Connection;

use super::*;
use crate::config::profile_config::KeyModeConversionConfig;
use crate::config::profile_config::{SevenToNinePattern, SevenToNineRuleMode, SevenToNineType};

#[test]
fn folder_ir_disabled_play_keeps_local_results_and_subsequent_allowed_play_queues() {
    use crate::config::profile_config::IrSendPolicyConfig;
    let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
    let mut boot = data.boot();
    let folder = data.paths.data_dir.join("Unpublished");
    std::fs::create_dir(&folder).unwrap();
    let source = folder.join("song.bms");
    std::fs::write(&source, "#TITLE Unpublished\n").unwrap();
    boot.app_config.songs.roots.push(crate::config::app_config::PathEntry {
        path: folder.to_string_lossy().into_owned(),
        enabled: false,
        recursive: false,
        disable_ir: true,
    });
    crate::config::save::save_app_config(&data.paths.config_toml, &boot.app_config).unwrap();
    let mut bmz = IrProviderConfig::bmz_ir();
    bmz.enabled = true;
    bmz.provider_key = "bmz".into();
    bmz.account_id = "test-account".into();
    bmz.send_policy = IrSendPolicyConfig::Always;
    let config = IrConfig { providers: vec![bmz], ..Default::default() };
    let mut s = session();
    s.state = PlayState::Finished;
    s.score.judges.fast_pgreat = 1;
    s.score.past_notes = 1;
    s.score.combo = 1;
    s.score.max_combo = 1;
    s.replay_recorder.events.push(ReplayEvent {
        applied_after: None,
        lane: Lane::Key1,
        kind: InputKind::Press,
        time: TimeUs(0),
        device_kind: InputDeviceKind::Keyboard,
        scratch_direction: None,
    });
    let privacy =
        crate::ir::folder_privacy::PlayIrPrivacy { source: Some(source), ..Default::default() };
    let finish = |boot: &mut crate::bootstrap::BootstrappedApp, at| {
        finish_session_result(
            &mut boot.score_db,
            &mut boot.network_db,
            FinishSessionResultRequest {
                ir_privacy: Some(&privacy),
                profile_paths: &boot.profile_paths,
                replay_config: &boot.profile_config.replay,
                ir_config: &config,
                session: &s,
                played_at: at,
                applied_arrange: &AppliedArrange::default(),
                source_ln_profile: ChartLnProfile::from_chart(&s.chart),
                chart_length_ms: None,
                play_duration_ms: None,
                target_ex_score: None,
                score_key: score_key(&s),
                practice_mode: false,
                finish_mode: FinishResultMode::Normal,
            },
        )
        .unwrap()
    };
    let first = finish(&mut boot, 100);
    assert!(first.summary.folder_ir_disabled);
    assert_eq!(first.summary.ir_queued_jobs, 0);
    assert!(!first.stored.replay_path.is_empty());
    assert!(boot.score_db.play_ir_privacy(first.stored.score_history_id).unwrap().disabled);
    assert!(boot.network_db.pending_ir_score_jobs(100, 100).unwrap().is_empty());
    let best = boot.score_db.best_scores_for_charts(&[score_key(&s)]).unwrap().remove(0);
    assert_eq!((best.ex_score, best.play_count), (2, 1));
    assert_eq!(boot.score_db.recent_history(10, 0).unwrap().len(), 1);

    boot.app_config.songs.roots.clear();
    crate::config::save::save_app_config(&data.paths.config_toml, &boot.app_config).unwrap();
    let second = finish(&mut boot, 200);
    assert!(!second.summary.folder_ir_disabled);
    assert_eq!(second.summary.ir_queued_jobs, 1);
    assert!(boot.score_db.play_ir_privacy(first.stored.score_history_id).unwrap().disabled);
    assert!(!boot.score_db.play_ir_privacy(second.stored.score_history_id).unwrap().disabled);
}

#[test]
fn course_stage_complete_song_uses_completion_and_update_uses_real_metrics() {
    use crate::config::profile_config::IrSendPolicyConfig::*;
    let mut result = play_result_from_session(&session());
    result.clear_type = ClearType::Normal;
    result.gauge_value = 80.0;
    assert!(should_send_ir_score(CompleteSong, &result, ClearType::NoPlay, true, None));
    assert!(!should_send_ir_score(CompleteSong, &result, ClearType::FullCombo, false, None));
    assert!(should_send_ir_score(Always, &result, ClearType::NoPlay, false, None));
    let mut best = crate::storage::score_db::BestScoreSummary {
        numeric_score_available: true,
        play_options: None,
        chart_sha256: [7; 32],
        ln_policy: crate::ln_policy::LnScorePolicy::ForceLn,
        double_option: crate::select_options::DoubleOptionScoreBucket::Off,
        rule_mode: bmz_gameplay::rule::RuleMode::Beatoraja,
        clear_type: "NoPlay".into(),
        gauge_type: "Class".into(),
        gauge_value: Some(80.0),
        ex_score: 0,
        bp: 0,
        cb: 0,
        max_combo: 0,
        judge_counts: Default::default(),
        fast_slow_counts: Default::default(),
        play_count: 1,
        clear_count: 0,
        device_type: InputDeviceKind::Keyboard,
        played_at: 1,
        replay_path: String::new(),
    };
    best.ex_score = result.score.ex_score();
    best.clear_type = "NoPlay".into();
    best.max_combo = result.score.max_combo;
    best.bp = result.record_bp();
    best.cb = result.record_cb();
    assert!(!should_send_ir_score(UpdateScore, &result, ClearType::NoPlay, true, Some(&best)));
    for metric in 0..5 {
        let mut previous = best.clone();
        let mut current = result.clone();
        let mut lamp = ClearType::NoPlay;
        match metric {
            0 => current.score.judges.fast_great += 1,
            1 => lamp = ClearType::FullCombo,
            2 => current.score.max_combo += 1,
            3 => previous.bp += 1,
            _ => previous.cb += 1,
        }
        assert!(should_send_ir_score(UpdateScore, &current, lamp, true, Some(&previous)));
    }
}

#[test]
fn pending_finished_play_waits_for_worker_completion() {
    let completed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let worker_completed = Arc::clone(&completed);
    let (sender, receiver) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        worker_completed.store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = sender.send(Err(anyhow::anyhow!("expected test error")));
    });
    let pending =
        PendingFinishedPlaySession { receiver, worker: Some(worker), started_at: Instant::now() };

    let error = pending.wait_for_completion().unwrap_err();

    assert!(completed.load(std::sync::atomic::Ordering::SeqCst));
    assert!(error.to_string().contains("expected test error"));
}

#[test]
fn last_play_result_uses_saved_attempt_including_clear_only_and_excludes_unsaved_modes() {
    let root = make_temp_dir("last-play-result");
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
    let mut network_db = open_network_db();
    for (mode, expected) in [(0, Some(100)), (1, Some(101)), (2, None), (3, None), (4, None)] {
        let mut session = session();
        if mode == 1 {
            session.assist.level = bmz_gameplay::session::AssistLevel::Assist;
            session.assist.configured_mask = crate::assist::EXPAND_JUDGE_MASK;
        }
        if mode == 2 {
            session.autoplay = Some(bmz_gameplay::autoplay::AutoplayController::default());
        }
        if mode == 3 {
            session.replay_player = Some(bmz_gameplay::replay::ReplayPlayer::default());
        }
        let finished = finish_session_result(
            &mut score_db,
            &mut network_db,
            FinishSessionResultRequest {
                ir_privacy: None,
                profile_paths: &paths,
                replay_config: &ReplayConfig {
                    auto_save: false,
                    slot_rules: crate::config::profile_config::default_slot_rules(),
                },
                ir_config: &IrConfig::default(),
                session: &session,
                source_ln_profile: ChartLnProfile::from_chart(&session.chart),
                chart_length_ms: None,
                play_duration_ms: None,
                played_at: 100 + mode,
                applied_arrange: &AppliedArrange::default(),
                target_ex_score: None,
                score_key: score_key(&session),
                practice_mode: mode == 4,
                finish_mode: FinishResultMode::Normal,
            },
        )
        .unwrap();
        assert_eq!(finished.summary.last_played_at, expected, "mode {mode}");
        assert_eq!(
            score_db.last_played_times_for_charts(&[score_key(&session)]).unwrap()
                [&score_key(&session)],
            if mode == 0 { 100 } else { 101 }
        );
    }
    std::fs::remove_dir_all(root).unwrap();
}
use crate::config::play::DEFAULT_JUDGE_WINDOW;
use crate::config::profile_config::{IrConfig, IrProviderConfig, ReplayConfig};
use crate::storage::common::configure_connection;
use crate::storage::migration::{NETWORK_MIGRATIONS, SCORE_MIGRATIONS, run_migrations};

#[test]
fn latency_stall_test_never_persists_manual_result() {
    // The process-wide launch flag must not leak into concurrently running tests.
    if std::env::var_os("BMZ_TEST_LATENCY_CHILD").is_none() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "screens::play_finish::tests::latency_stall_test_never_persists_manual_result",
            ])
            .env("BMZ_TEST_LATENCY_CHILD", "1")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    crate::cli::configure_latency_stall_test(true);
    let root = make_temp_dir("latency-no-save");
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
    let mut network_db = open_network_db();
    let replay = ReplayConfig {
        auto_save: true,
        slot_rules: crate::config::profile_config::default_slot_rules(),
    };
    let ir = IrConfig {
        providers: vec![IrProviderConfig {
            provider: "bms-ir".into(),
            provider_key: "bms-ir".into(),
            base_url: crate::ir::bms_ir::BMS_IR_DEFAULT_BASE_URL.into(),
            enabled: true,
            account_display_name: "Player".into(),
            account_id: "account-1".into(),
            send_policy: Default::default(),
            role: Default::default(),
            last_login_at: None,
            last_success_at: None,
        }],
        ..Default::default()
    };
    let session = session();
    let finished = finish_session_result(
        &mut score_db,
        &mut network_db,
        FinishSessionResultRequest {
            ir_privacy: None,
            profile_paths: &paths,
            replay_config: &replay,
            ir_config: &ir,
            session: &session,
            source_ln_profile: ChartLnProfile::from_chart(&session.chart),
            chart_length_ms: None,
            play_duration_ms: None,
            played_at: 1_700_000_102,
            applied_arrange: &AppliedArrange::default(),
            target_ex_score: None,
            score_key: score_key(&session),
            practice_mode: false,
            finish_mode: FinishResultMode::Normal,
        },
    )
    .unwrap();
    assert!(score_db.best_scores_for_charts(&[score_key(&session)]).unwrap().is_empty());
    assert_eq!(finished.summary.saved_replay_slots, [false; 4]);
    assert_eq!(finished.summary.ir_queued_jobs, 0);
    assert!(!paths.replay_dir.exists());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn should_send_ir_score_follows_policy() {
    use crate::config::profile_config::IrSendPolicyConfig::*;
    use crate::storage::score_db::BestScoreSummary;

    let mut result = play_result_from_session(&session());
    result.gauge_value = 0.0;
    // Failed (ゲージ 0) は CompleteSong では送らない。
    assert!(should_send_ir_score(Always, &result, result.clear_type, true, None));
    assert!(!should_send_ir_score(CompleteSong, &result, result.clear_type, true, None));
    result.gauge_value = 12.0;
    assert!(should_send_ir_score(CompleteSong, &result, result.clear_type, true, None));
    // ゲージが残っていても、Esc などで途中に止めたプレイは CompleteSong では送らない。
    assert!(!should_send_ir_score(CompleteSong, &result, result.clear_type, false, None));
    assert!(should_send_ir_score(Always, &result, result.clear_type, false, None));

    // UpdateScore: ベストが無ければ送る。
    assert!(should_send_ir_score(UpdateScore, &result, result.clear_type, true, None));

    let best = BestScoreSummary {
        numeric_score_available: true,
        play_options: None,
        chart_sha256: [0; 32],
        ln_policy: crate::ln_policy::LnScorePolicy::ForceLn,
        double_option: crate::select_options::DoubleOptionScoreBucket::Off,
        rule_mode: bmz_gameplay::rule::RuleMode::Beatoraja,
        clear_type: "Hard".to_string(),
        gauge_type: "Normal".to_string(),
        gauge_value: Some(100.0),
        ex_score: 100,
        bp: 0,
        cb: 0,
        max_combo: 100,
        judge_counts: Default::default(),
        fast_slow_counts: Default::default(),
        play_count: 1,
        clear_count: 1,
        device_type: InputDeviceKind::Keyboard,
        played_at: 0,
        replay_path: String::new(),
    };
    // session() の結果は EX 0 / Failed / combo 0 / BP 1 なので全項目で劣る。
    assert!(!should_send_ir_score(UpdateScore, &result, result.clear_type, true, Some(&best)));
    // EX が改善すれば送る。
    let mut improved = result.clone();
    improved.score.judges.fast_pgreat = 100;
    assert!(should_send_ir_score(UpdateScore, &improved, improved.clear_type, true, Some(&best)));
}

fn open_network_db() -> NetworkDatabase {
    let mut conn = Connection::open_in_memory().unwrap();
    configure_connection(&conn).unwrap();
    run_migrations(&mut conn, NETWORK_MIGRATIONS).unwrap();
    NetworkDatabase::from_connection(conn)
}

#[test]
fn play_result_from_session_uses_session_state() {
    let session = session();

    let result = play_result_from_session(&session);

    assert_eq!(result.chart_sha256, session.chart.identity.file_sha256);
    assert_eq!(result.clear_type, ClearType::Failed);
    assert!(!result.autoplay);
}

#[test]
fn play_result_uses_assist_clear_lamp_for_successful_play() {
    let mut session = session();
    session.gauge.set_initial_value(100.0);
    session.assist.level = bmz_gameplay::session::AssistLevel::LightAssist;
    assert_eq!(play_result_from_session(&session).clear_type, ClearType::LightAssistEasy);
    session.assist.level = bmz_gameplay::session::AssistLevel::Assist;
    assert_eq!(play_result_from_session(&session).clear_type, ClearType::AssistEasy);
}

#[test]
fn assist_easy_gauge_lamp_depends_only_on_effective_assist_level() {
    let mut session = session();
    session.gauge =
        bmz_gameplay::gauge::GaugeState::new(bmz_core::clear::GaugeType::AssistEasy, 160.0, 1);
    session.gauge.set_initial_value(100.0);
    // 1ノーツを見逃した (FCではない) 完走。
    session.score.past_notes = 1;
    // ゲージ選択だけでは実効アシストにならない。
    assert_eq!(play_result_from_session(&session).clear_type, ClearType::LightAssistEasy);
    session.assist.level = bmz_gameplay::session::AssistLevel::LightAssist;
    assert_eq!(play_result_from_session(&session).clear_type, ClearType::LightAssistEasy);
    session.assist.level = bmz_gameplay::session::AssistLevel::Assist;
    assert_eq!(play_result_from_session(&session).clear_type, ClearType::AssistEasy);
}

#[test]
fn effective_assist_persists_clear_lamp_counts_and_player_stats() {
    let root = make_temp_dir("finish-assist");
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
    let mut network_db = open_network_db();
    let mut session = session();
    session.gauge.set_initial_value(100.0);
    session.assist.level = bmz_gameplay::session::AssistLevel::Assist;
    session.assist.configured_mask = crate::assist::EXPAND_JUDGE_MASK;

    let stored = store_session_result(
        &mut score_db,
        &mut network_db,
        &paths,
        &ReplayConfig {
            auto_save: true,
            slot_rules: crate::config::profile_config::default_slot_rules(),
        },
        &IrConfig::default(),
        &session,
        1_700_000_100,
        &AppliedArrange::default(),
        score_key(&session),
        false,
    )
    .unwrap();

    assert_eq!(stored.score_history_id, 0);
    assert!(stored.replay_path.is_empty());
    let best = score_db.best_scores_for_charts(&[score_key(&session)]).unwrap().pop().unwrap();
    assert_eq!(best.clear_type, "AssistEasy");
    assert_eq!(best.ex_score, 0);
    assert_eq!(best.max_combo, 0);
    assert_eq!(best.play_count, 1);
    assert_eq!(best.clear_count, 1);
    assert!(score_db.recent_history(10, 0).unwrap().is_empty());
    let stats = score_db.player_stats().unwrap();
    assert_eq!(stats.play_count, 1);
    assert_eq!(stats.clear_count, 1);
    let job_count: i64 = network_db
        .conn()
        .query_row("SELECT COUNT(*) FROM ir_score_jobs", [], |row| row.get(0))
        .unwrap();
    assert_eq!(job_count, 0);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn seven_to_nine_7k_rule_saves_normal_source_mode_replay() {
    let root = make_temp_dir("finish-session");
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
    let mut network_db = open_network_db();
    let replay_config = ReplayConfig {
        auto_save: true,
        slot_rules: crate::config::profile_config::default_slot_rules(),
    };
    let mut session = session();
    session.replay_recorder.record(bmz_core::input::InputEvent {
        lane: Lane::Key1,
        kind: InputKind::Press,
        time: TimeUs(10),
        source: InputSource::Human,
        device_kind: InputDeviceKind::Keyboard,
        scratch_direction: None,
    });

    let applied = AppliedArrange {
        key_mode_conversion: KeyModeConversionConfig::SevenToNine,
        seven_to_nine_pattern: SevenToNinePattern::Sc9Key1To7,
        seven_to_nine_type: SevenToNineType::Fixed,
        seven_to_nine_rule_mode: SevenToNineRuleMode::Keys7,
        ..Default::default()
    };
    let stored = store_session_result(
        &mut score_db,
        &mut network_db,
        &paths,
        &replay_config,
        &crate::config::profile_config::IrConfig::default(),
        &session,
        1_700_000_100,
        &applied,
        score_key(&session),
        false,
    )
    .unwrap();

    assert!(stored.score_history_id > 0);
    assert!(!stored.replay_path.is_empty());
    assert!(root.join(&stored.replay_path).exists());
    let replay = crate::storage::replay::load_replay(&root.join(&stored.replay_path)).unwrap();
    assert_eq!(replay.events.len(), 1);
    assert_eq!(replay.events[0].lane, Lane::Key1);

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn finish_session_result_returns_summary() {
    let root = make_temp_dir("finish-summary");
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
    let mut network_db = open_network_db();
    let replay_config = ReplayConfig {
        auto_save: true,
        slot_rules: crate::config::profile_config::default_slot_rules(),
    };
    let mut session = session();
    let mut windows = session.judge.core.window_set;
    Arc::get_mut(&mut session.chart).unwrap().metadata.source_format =
        bmz_chart::model::ChartSourceFormat::Bms;
    windows.note.pgreat_us = 7_000;
    session.judge.set_window_set(windows);
    // The play started on HARD, and HARD TO GROOVE left it on the Normal gauge.
    session.gauge.original = bmz_core::clear::GaugeType::Hard;
    session.gauge.auto_shift = true;
    session.gauge.auto_shift_mode = bmz_gameplay::gauge::GaugeAutoShiftMode::HardToGroove;
    session.gauge.bottom_shiftable_gauge = bmz_core::clear::GaugeType::Easy;
    let lane_shuffle_pattern = vec![0, 6, 4, 2, 7, 5, 3, 1, 8, 9, 10, 11, 12, 13, 14, 15];
    let applied_arrange = AppliedArrange {
        auto_scratch_applied: false,
        lr2_placement: Default::default(),
        source_key_mode: None,
        arrange: crate::select_options::ArrangeOption::Random,
        arrange_2p: crate::select_options::ArrangeOption::Mirror,
        double_option: crate::select_options::DoubleOption::Off,
        seed: Some(6481),
        seed_2p: None,
        legacy_seed: false,
        s_random_scheme: crate::screens::play_session::SRandomScheme::Lm120HzV1,
        s_random_scheme_2p: None,
        h_random_threshold_ms: None,
        lr2_seed: Some(2179),
        bms_random_choices: vec![1, 2],
        bms_switch_choices: vec![2_000_000_000_000],
        pattern: Some(lane_shuffle_pattern.clone()),
        local_display_pattern: None,
        pattern_is_partial: false,
        draws_for_2p: false,
        requested_keys: None,
        key_mode_conversion: KeyModeConversionConfig::Off,
        seven_to_nine_pattern: Default::default(),
        seven_to_nine_type: Default::default(),
        seven_to_nine_rule_mode: Default::default(),
        beatoraja_replay_layout: None,
        bmz_chart_modifiers: None,
        freq_semitones: 3,
        freq_audio_mode: bmz_core::freq::FreqAudioMode::Speed,
    };

    let finished = finish_session_result(
        &mut score_db,
        &mut network_db,
        FinishSessionResultRequest {
            ir_privacy: None,
            profile_paths: &paths,
            replay_config: &replay_config,
            ir_config: &all_ir_providers(),
            session: &session,
            source_ln_profile: ChartLnProfile::from_chart(&session.chart),
            chart_length_ms: None,
            play_duration_ms: None,
            played_at: 1_700_000_102,
            applied_arrange: &applied_arrange,
            target_ex_score: Some(1600),
            score_key: score_key(&session),
            practice_mode: false,
            finish_mode: FinishResultMode::Normal,
        },
    )
    .unwrap();

    assert_eq!(finished.summary.score_history_id, finished.stored.score_history_id);
    assert_eq!(finished.summary.last_played_at, Some(1_700_000_102));
    assert_eq!(finished.summary.clear_type, finished.result.clear_type);
    assert_eq!(finished.summary.arrange, "RANDOM");
    assert_eq!(finished.summary.arrange_2p, "MIRROR");
    assert_eq!(finished.summary.lane_shuffle_pattern, lane_shuffle_pattern);
    assert_eq!(finished.summary.target_ex_score, Some(1600));
    assert_eq!(finished.summary.note_judge_window, Some(windows.note));
    assert_eq!(finished.summary.saved_replay_slots, [true, true, true, false]);
    assert_eq!(finished.summary.replay_slots, [true, true, true, false]);
    let recorded =
        crate::storage::replay::load_replay(&paths.root_dir.join(&finished.stored.replay_path))
            .unwrap();
    assert_eq!(finished.result.gauge_type, bmz_core::clear::GaugeType::Normal);
    assert_eq!(recorded.recorded_gauge_type(), Some(bmz_core::clear::GaugeType::Hard));
    assert_eq!(
        recorded.recorded_gauge_auto_shift(),
        Some(crate::storage::replay::RecordedGaugeAutoShift {
            mode: bmz_gameplay::gauge::GaugeAutoShiftMode::HardToGroove,
            bottom_shiftable_gauge: bmz_core::clear::GaugeType::Easy,
        })
    );
    assert_eq!(recorded.freq_semitones, Some(3));
    assert_eq!(score_db.recent_history(1, 0).unwrap()[0].freq_semitones, Some(3));
    assert_eq!(recorded.recorded_freq_semitones(), 3);
    assert_eq!(recorded.freq_audio_mode, bmz_core::freq::FreqAudioMode::Speed);
    assert_eq!(recorded.lr2_seed, Some(2179));
    assert_eq!(recorded.random_seed, Some(6481));
    let jobs = network_db.pending_ir_score_jobs(1_700_000_102, 10).unwrap();
    let mut providers: Vec<_> = jobs.iter().map(|job| job.provider.as_str()).collect();
    providers.sort_unstable();
    assert_eq!(providers, ["bms-ir", "bmz", "rian-ir"], "{:?}", finished.summary.ir_last_error);
    for job in jobs {
        let payload: crate::ir::types::IrScoreSubmission =
            serde_json::from_str(&job.payload_json).unwrap();
        assert_eq!(payload.play_options["seed"], "6481");
        assert_eq!(payload.play_options["random_seed"], "6481");
        assert_eq!(payload.play_options["seed_scheme"], "beatoraja_24bit_v1");
    }

    // First play creates a best, but Result still refers to the absent pre-save best.
    assert_eq!(finished.summary.skin_attempt.best_score_options, None);
    let old_options =
        score_db.best_scores_for_charts(&[score_key(&session)]).unwrap()[0].play_options;
    assert_eq!(old_options.unwrap().arrange_1p, 2);
    let mut improved_session = session;
    improved_session.score.judges.fast_pgreat += 1;
    let next_arrange = AppliedArrange {
        arrange: crate::select_options::ArrangeOption::Mirror,
        ..AppliedArrange::default()
    };
    let improved = finish_session_result(
        &mut score_db,
        &mut network_db,
        FinishSessionResultRequest {
            ir_privacy: None,
            profile_paths: &paths,
            replay_config: &replay_config,
            ir_config: &crate::config::profile_config::IrConfig::default(),
            session: &improved_session,
            source_ln_profile: ChartLnProfile::from_chart(&improved_session.chart),
            chart_length_ms: None,
            play_duration_ms: None,
            played_at: 1_700_000_103,
            applied_arrange: &next_arrange,
            target_ex_score: None,
            score_key: score_key(&improved_session),
            practice_mode: false,
            finish_mode: FinishResultMode::Normal,
        },
    )
    .unwrap();
    assert_eq!(improved.summary.skin_attempt.best_score_options, old_options);
    let saved = score_db.best_scores_for_charts(&[score_key(&improved_session)]).unwrap().remove(0);
    assert_eq!(saved.play_options.unwrap().arrange_1p, 1);
    assert!(saved.ex_score > improved.summary.previous_best_ex_score.unwrap());

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn finish_session_result_course_stage_rounds_summary_clear_type() {
    let root = make_temp_dir("finish-course-stage");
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
    let mut network_db = open_network_db();
    let replay_config = ReplayConfig {
        auto_save: true,
        slot_rules: crate::config::profile_config::default_slot_rules(),
    };
    let session = session();

    let finished = finish_session_result(
        &mut score_db,
        &mut network_db,
        FinishSessionResultRequest {
            ir_privacy: None,
            profile_paths: &paths,
            replay_config: &replay_config,
            ir_config: &crate::config::profile_config::IrConfig::default(),
            session: &session,
            source_ln_profile: ChartLnProfile::from_chart(&session.chart),
            chart_length_ms: None,
            play_duration_ms: None,
            played_at: 1_700_000_109,
            applied_arrange: &AppliedArrange::default(),
            target_ex_score: None,
            score_key: score_key(&session),
            practice_mode: false,
            finish_mode: FinishResultMode::CourseStage,
        },
    )
    .unwrap();

    assert_eq!(finished.result.clear_type, ClearType::Failed);
    assert_eq!(finished.summary.clear_type, ClearType::NoPlay);
    assert_eq!(finished.summary.saved_replay_slots, [false; 4]);
    let bests = score_db.best_scores_for_charts(&[score_key(&session)]).unwrap();
    assert_eq!(bests.len(), 1);
    assert_eq!(bests[0].clear_type, "NoPlay");
    assert_eq!(finished.summary.best_ex_score, Some(bests[0].ex_score));
    assert_eq!(finished.summary.best_clear_type, Some(ClearType::NoPlay));
    let history = score_db.recent_history(10, 0).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].clear_type, "NoPlay");
    assert_eq!(history[0].bp, session.chart.total_notes);

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn helper_course_stage_payload_uses_finished_lamp_and_original_bp() {
    let root = tempfile::tempdir().unwrap();
    let paths = profile_paths(root.path());
    let mut scores = open_score_db();
    let mut network = open_network_db();
    for expected in [
        ClearType::Hard,
        ClearType::Failed,
        ClearType::FullCombo,
        ClearType::Perfect,
        ClearType::Max,
    ] {
        let mut s = session();
        s.gauge = bmz_gameplay::gauge::GaugeState::new(
            bmz_core::clear::GaugeType::Hard,
            160.0,
            s.chart.total_notes,
        );
        s.gauge.set_initial_value(100.0);
        s.score.past_notes = 1;
        s.score.combo = 1;
        s.score.judges.fast_pgreat = 1;
        match expected {
            ClearType::Hard => {
                s.score.combo = 0;
                s.score.judges.fast_bad = 1;
            }
            ClearType::Failed => {
                s.state = PlayState::Failed;
                s.score.past_notes = 0;
                s.score.combo = 0;
                s.score.judges.fast_bad = 1;
            }
            ClearType::FullCombo => s.score.judges.fast_good = 1,
            ClearType::Perfect => s.score.judges.fast_great = 1,
            ClearType::Max => {}
            _ => unreachable!(),
        }
        let finished = finish_session_result(
            &mut scores,
            &mut network,
            FinishSessionResultRequest {
                ir_privacy: None,
                profile_paths: &paths,
                replay_config: &ReplayConfig {
                    auto_save: false,
                    slot_rules: crate::config::profile_config::default_slot_rules(),
                },
                ir_config: &IrConfig::default(),
                session: &s,
                played_at: 100,
                applied_arrange: &AppliedArrange::default(),
                source_ln_profile: ChartLnProfile::from_chart(&s.chart),
                chart_length_ms: None,
                play_duration_ms: None,
                target_ex_score: None,
                score_key: score_key(&s),
                practice_mode: false,
                finish_mode: FinishResultMode::CourseStage,
            },
        )
        .unwrap();
        assert_eq!(finished.result.clear_type, expected);
        let lamp = if matches!(expected, ClearType::Hard | ClearType::Failed) {
            ClearType::NoPlay
        } else {
            expected
        };
        let payload = crate::app::helper_result_payload(&finished, false, false, false).unwrap();
        assert_eq!(payload["clearLamp"], lamp.as_str());
        assert_eq!(payload["clearLampId"], lamp as u8);
        assert_eq!(payload["missCount"], finished.result.record_bp());
        if expected == ClearType::Failed {
            assert!(finished.result.record_bp() > finished.result.score.bp());
        }
    }
}

#[test]
fn failed_song_ir_matches_local_misses_and_only_queues_an_improvement() {
    use crate::config::profile_config::IrSendPolicyConfig;
    use crate::ir::types::IrScoreSubmission;
    use bmz_core::clear::GaugeType;

    for (mode, manually_stopped, empty_poor, lamp) in [
        (FinishResultMode::CourseStage, false, 0, "NoPlay"),
        (FinishResultMode::CourseStage, true, 1, "NoPlay"),
        (FinishResultMode::Normal, false, 0, "Failed"),
        (FinishResultMode::Normal, true, 1, "Failed"),
    ] {
        let root = tempfile::tempdir().unwrap();
        let paths = profile_paths(root.path());
        let mut score_db = open_score_db();
        let mut network_db = open_network_db();
        let mut ir_config = all_ir_providers();
        for provider in &mut ir_config.providers {
            provider.send_policy = IrSendPolicyConfig::UpdateScore;
        }
        let mut session = session();
        let chart = Arc::make_mut(&mut session.chart);
        chart.metadata.source_format = bmz_chart::model::ChartSourceFormat::Bms;
        chart.total_notes = 1710;
        session.scored_total_notes = chart.total_notes;
        let gauge =
            if mode == FinishResultMode::CourseStage { GaugeType::Class } else { GaugeType::Hard };
        session.gauge = GaugeState::new(gauge, 160.0, chart.total_notes);
        session.gauge.set_initial_value(if manually_stopped { 80.0 } else { 0.0 });
        session.state = PlayState::Failed;
        session.manually_stopped = manually_stopped;
        session.score.past_notes = 6;
        session.score.judges.fast_pgreat = 1;
        session.score.judges.slow_poor = 5;
        session.score.judges.fast_empty_poor = empty_poor;
        session.score.max_combo = 1;

        let expected = (1709 + empty_poor, 1709);
        for (played_at, expected_jobs) in [(100, 3), (101, 0)] {
            let finished = finish_session_result(
                &mut score_db,
                &mut network_db,
                FinishSessionResultRequest {
                    ir_privacy: None,
                    profile_paths: &paths,
                    replay_config: &ReplayConfig {
                        auto_save: false,
                        slot_rules: crate::config::profile_config::default_slot_rules(),
                    },
                    ir_config: &ir_config,
                    session: &session,
                    source_ln_profile: ChartLnProfile::from_chart(&session.chart),
                    chart_length_ms: Some(100_000),
                    play_duration_ms: Some(1_000),
                    played_at,
                    applied_arrange: &AppliedArrange::default(),
                    target_ex_score: None,
                    score_key: score_key(&session),
                    practice_mode: false,
                    finish_mode: mode,
                },
            )
            .unwrap();
            assert_eq!((finished.summary.bp, finished.summary.cb), expected);
            assert_eq!(finished.summary.ir_queued_jobs, expected_jobs);
        }
        let history = score_db.recent_history(2, 0).unwrap();
        assert_eq!(history.len(), 2);
        for entry in history {
            assert_eq!(entry.clear_type, lamp);
            assert_eq!((entry.bp, entry.cb), expected);
        }
        let best = score_db.best_scores_for_charts(&[score_key(&session)]).unwrap().pop().unwrap();
        assert_eq!((best.bp, best.cb), expected);
        let jobs = network_db.pending_ir_score_jobs(101, 10).unwrap();
        assert_eq!(jobs.len(), 3);
        for job in jobs {
            let payload: IrScoreSubmission = serde_json::from_str(&job.payload_json).unwrap();
            assert_eq!(payload.result.clear, lamp);
            assert_eq!(
                payload.play_options.contains_key("course_stage"),
                mode == FinishResultMode::CourseStage
            );
            assert_eq!(
                (payload.result.min_bp, payload.result.min_cb),
                expected,
                "{}",
                job.provider
            );
            assert_eq!(payload.result.pass_notes, Some(6));
            assert_eq!(payload.result.judges.slow.poor, 5);
            assert_eq!(payload.result.judges.fast.empty_poor, empty_poor);
        }
    }
}

#[test]
fn seven_to_nine_7k_rule_enqueues_ir_as_source_7k() {
    let root = make_temp_dir("finish-ir");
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
    let mut network_db = open_network_db();
    let replay_config = ReplayConfig {
        auto_save: false,
        slot_rules: crate::config::profile_config::default_slot_rules(),
    };
    let ir_config = IrConfig {
        primary_provider: "bmz-official".to_string(),
        providers: vec![IrProviderConfig {
            provider: "bmz-official".to_string(),
            provider_key: "bmz-official".to_string(),
            base_url: String::new(),
            enabled: true,
            account_display_name: "Player".to_string(),
            account_id: "account-1".to_string(),
            send_policy: Default::default(),
            role: Default::default(),
            last_login_at: None,
            last_success_at: None,
        }],
        ..IrConfig::default()
    };
    let mut session = session();
    Arc::get_mut(&mut session.chart).unwrap().end_time = TimeUs(123_456_789);
    assert!(crate::screens::play_session::apply_seven_to_nine(
        Arc::make_mut(&mut session.chart),
        Default::default(),
        Default::default(),
        125,
    ));
    let applied = AppliedArrange {
        key_mode_conversion: KeyModeConversionConfig::SevenToNine,
        seven_to_nine_rule_mode: SevenToNineRuleMode::Keys7,
        ..Default::default()
    };

    let finished = finish_session_result(
        &mut score_db,
        &mut network_db,
        FinishSessionResultRequest {
            ir_privacy: None,
            profile_paths: &paths,
            replay_config: &replay_config,
            ir_config: &ir_config,
            session: &session,
            source_ln_profile: ChartLnProfile::from_chart(&session.chart),
            chart_length_ms: Some(123_456),
            play_duration_ms: Some(120_000),
            played_at: 1_700_000_108,
            applied_arrange: &applied,
            target_ex_score: None,
            score_key: score_key(&session),
            practice_mode: false,
            finish_mode: FinishResultMode::Normal,
        },
    )
    .unwrap();

    assert_eq!(finished.summary.ir_queued_jobs, 1);
    let jobs = network_db.pending_ir_score_jobs(1_700_000_108, 10).unwrap();
    assert_eq!(jobs.len(), 1);
    let payload: serde_json::Value = serde_json::from_str(&jobs[0].payload_json).unwrap();
    assert_eq!(payload["chart"]["length_ms"], 123_456);
    assert_eq!(payload["chart"]["mode"], "7K");
    assert_eq!(payload["rule"]["key_mode"], "7K");
    assert_eq!(payload["result"]["duration_ms"], 120_000);

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn finish_session_result_once_reuses_cached_result() {
    let root = make_temp_dir("finish-once");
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
    let mut network_db = open_network_db();
    let replay_config = ReplayConfig {
        auto_save: true,
        slot_rules: crate::config::profile_config::default_slot_rules(),
    };
    let session = session();
    let mut cached = None;

    let first = finish_session_result_once(
        &mut cached,
        &mut score_db,
        &mut network_db,
        FinishSessionResultOnceRequest {
            ir_privacy: None,
            profile_paths: &paths,
            replay_config: &replay_config,
            ir_config: &crate::config::profile_config::IrConfig::default(),
            session: &session,
            source_ln_profile: ChartLnProfile::from_chart(&session.chart),
            chart_length_ms: None,
            play_duration_ms: None,
            played_at: 1_700_000_103,
            applied_arrange: &AppliedArrange::default(),
            effective_target: None,
            target: Default::default(),
            score_key: score_key(&session),
            practice_mode: false,
            finish_mode: FinishResultMode::Normal,
        },
    )
    .unwrap();
    let second = finish_session_result_once(
        &mut cached,
        &mut score_db,
        &mut network_db,
        FinishSessionResultOnceRequest {
            ir_privacy: None,
            profile_paths: &paths,
            replay_config: &replay_config,
            ir_config: &crate::config::profile_config::IrConfig::default(),
            session: &session,
            source_ln_profile: ChartLnProfile::from_chart(&session.chart),
            chart_length_ms: None,
            play_duration_ms: None,
            played_at: 1_700_000_104,
            applied_arrange: &AppliedArrange::default(),
            effective_target: None,
            target: Default::default(),
            score_key: score_key(&session),
            practice_mode: false,
            finish_mode: FinishResultMode::Normal,
        },
    )
    .unwrap();

    assert_eq!(first.stored.score_history_id, second.stored.score_history_id);
    assert_eq!(score_db.recent_history(10, 0).unwrap().len(), 1);

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn finish_session_result_skips_storage_for_autoplay() {
    let root = make_temp_dir("finish-autoplay");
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
    let mut network_db = open_network_db();
    let replay_config = ReplayConfig {
        auto_save: true,
        slot_rules: crate::config::profile_config::default_slot_rules(),
    };
    let mut session = session();
    session.autoplay = Some(bmz_gameplay::autoplay::AutoplayController::default());

    let finished = finish_session_result(
        &mut score_db,
        &mut network_db,
        FinishSessionResultRequest {
            ir_privacy: None,
            profile_paths: &paths,
            replay_config: &replay_config,
            ir_config: &crate::config::profile_config::IrConfig::default(),
            session: &session,
            source_ln_profile: ChartLnProfile::from_chart(&session.chart),
            chart_length_ms: None,
            play_duration_ms: None,
            played_at: 1_700_000_105,
            applied_arrange: &AppliedArrange::default(),
            target_ex_score: None,
            score_key: score_key(&session),
            practice_mode: false,
            finish_mode: FinishResultMode::Normal,
        },
    )
    .unwrap();

    // オートプレイ時はDB保存・リプレイ保存をしない。
    assert_eq!(finished.summary.last_played_at, None);
    assert!(score_db.last_played_times_for_charts(&[score_key(&session)]).unwrap().is_empty());
    assert_eq!(finished.stored.score_history_id, 0);
    assert!(finished.stored.replay_path.is_empty());
    assert!(finished.stored.slot_paths.iter().all(Option::is_none));
    assert_eq!(score_db.recent_history(10, 0).unwrap().len(), 0);

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn local_battle_captures_both_results_without_saving_scores_replays_or_ir() {
    let root = tempfile::tempdir().unwrap();
    let paths = profile_paths(root.path());
    let mut score_db = open_score_db();
    let mut network_db = open_network_db();
    let mut host = session();
    host.session_mode_index = 5;
    let mut second = session();
    second.state = PlayState::Playing;
    second.score.judges.fast_pgreat = 1;
    second.score.past_notes = 1;
    second.score.max_combo = 1;
    host.opponent.local = Some(Box::new(bmz_gameplay::session::LocalBattlePlayer {
        name: "Player 2".into(),
        guest: false,
        hispeed_transition_ms: 150,
        lane_edited: false,
        session: second,
        frame_judgements: Vec::new(),
    }));
    assert!(host.ensure_result_ready(None).is_err());
    host.local_player_mut().unwrap().state = PlayState::Finished;
    let finished = finish_session_result(
        &mut score_db,
        &mut network_db,
        FinishSessionResultRequest {
            profile_paths: &paths,
            replay_config: &ReplayConfig {
                auto_save: true,
                slot_rules: crate::config::profile_config::default_slot_rules(),
            },
            ir_config: &all_ir_providers(),
            ir_privacy: None,
            session: &host,
            source_ln_profile: ChartLnProfile::from_chart(&host.chart),
            chart_length_ms: None,
            play_duration_ms: None,
            played_at: 100,
            applied_arrange: &AppliedArrange::default(),
            target_ex_score: None,
            score_key: score_key(&host),
            // Storage must also be guarded when the caller forgets to disable it.
            practice_mode: false,
            finish_mode: FinishResultMode::Normal,
        },
    )
    .unwrap();
    let other = finished.summary.battle_opponent.as_ref().unwrap();
    assert_eq!(other.ex_score, 2);
    assert_eq!(other.max_combo, 1);
    assert_eq!(other.local_outcome(0, host.scored_total_notes), Some(std::cmp::Ordering::Less));
    assert_eq!(other.local_outcome(0, host.scored_total_notes + 1), None);
    let local = other.local.as_ref().unwrap();
    assert_eq!(local.name, "Player 2");
    assert_eq!(
        local.clear,
        Some(play_result_from_session(host.local_player().unwrap()).clear_type)
    );
    assert!(!finished.score_data_changed);
    assert_eq!(finished.stored.score_history_id, 0);
    assert!(finished.stored.pending_replay.is_none());
    assert!(finished.stored.slot_paths.iter().all(Option::is_none));
    assert!(!paths.replay_dir.exists());
    assert_eq!(finished.summary.last_played_at, None);
    assert!(score_db.recent_history(10, 0).unwrap().is_empty());
    assert!(score_db.best_scores_for_charts(&[score_key(&host)]).unwrap().is_empty());
    assert!(network_db.pending_ir_score_jobs(200, 10).unwrap().is_empty());
}

#[test]
fn finish_session_result_skips_all_storage_for_key_mode_conversion() {
    let root = make_temp_dir("finish-key-mode-conversion");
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
    let mut network_db = open_network_db();
    let replay_config = ReplayConfig {
        auto_save: true,
        slot_rules: crate::config::profile_config::default_slot_rules(),
    };
    let session = session();
    let applied_arrange = AppliedArrange {
        key_mode_conversion: KeyModeConversionConfig::SevenToNine,
        seven_to_nine_pattern: SevenToNinePattern::Sc9Key1To7,
        seven_to_nine_type: SevenToNineType::Alternation,
        seven_to_nine_rule_mode: SevenToNineRuleMode::Keys9,
        ..Default::default()
    };

    let finished = finish_session_result(
        &mut score_db,
        &mut network_db,
        FinishSessionResultRequest {
            ir_privacy: None,
            profile_paths: &paths,
            replay_config: &replay_config,
            ir_config: &crate::config::profile_config::IrConfig::default(),
            session: &session,
            source_ln_profile: ChartLnProfile::from_chart(&session.chart),
            chart_length_ms: None,
            play_duration_ms: None,
            played_at: 1_700_000_105,
            applied_arrange: &applied_arrange,
            target_ex_score: None,
            score_key: score_key(&session),
            practice_mode: false,
            finish_mode: FinishResultMode::Normal,
        },
    )
    .unwrap();

    assert_eq!(finished.stored.score_history_id, 0);
    assert!(finished.stored.replay_path.is_empty());
    assert!(finished.stored.slot_paths.iter().all(Option::is_none));
    assert!(!finished.score_data_changed);
    assert_eq!(finished.summary.last_played_at, None);
    assert_eq!(score_db.recent_history(10, 0).unwrap().len(), 0);

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn manual_retry_slot_uses_the_judged_rule_even_with_a_stale_replay_key() {
    use crate::storage::play_result::save_replay_to_slot;
    use bmz_gameplay::rule::RuleMode;

    let root = tempfile::tempdir().unwrap();
    let paths = profile_paths(root.path());
    paths.ensure_dirs().unwrap();
    let mut scores = open_score_db();
    let mut network = open_network_db();
    let mut play = session();
    play.gauge.set_initial_value(100.0);
    // An LR2 play without a GOOD or better is not saved.
    play.score.judges.fast_pgreat = 1;
    play.score.past_notes = 1;
    play.replay_recorder.events.push(ReplayEvent {
        applied_after: None,
        lane: Lane::Key1,
        kind: InputKind::Press,
        time: TimeUs(0),
        device_kind: InputDeviceKind::Keyboard,
        scratch_direction: None,
    });
    let recorded = score_key(&play);
    let mut first_path = None;
    for (i, rule) in [RuleMode::Beatoraja, RuleMode::Lr2, RuleMode::Dx].into_iter().enumerate() {
        play.rule_mode = rule;
        let mut finished = finish_session_result(
            &mut scores,
            &mut network,
            FinishSessionResultRequest {
                ir_privacy: None,
                profile_paths: &paths,
                replay_config: &ReplayConfig {
                    auto_save: false,
                    slot_rules: crate::config::profile_config::default_slot_rules(),
                },
                ir_config: &Default::default(),
                session: &play,
                source_ln_profile: ChartLnProfile::from_chart(&play.chart),
                chart_length_ms: None,
                play_duration_ms: None,
                played_at: 1_700_000_000 + i as i64,
                applied_arrange: &AppliedArrange::default(),
                target_ex_score: None,
                score_key: recorded,
                practice_mode: false,
                finish_mode: FinishResultMode::Normal,
            },
        )
        .unwrap();
        assert_eq!(finished.rule_mode, rule);
        let path = save_replay_to_slot(
            &mut scores,
            &paths,
            &finished.result,
            &mut finished.stored,
            finished.ln_policy,
            finished.double_option,
            finished.rule_mode,
            3,
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            scores.replay_slot(recorded.with_rule_mode(rule), 3).unwrap().unwrap().replay_path,
            path
        );
        let original = first_path.get_or_insert(path);
        assert_eq!(&scores.replay_slot(recorded, 3).unwrap().unwrap().replay_path, original);
        assert!(paths.root_dir.join(&*original).is_file());
    }
}

#[test]
fn finish_session_result_skips_storage_for_replay_playback() {
    let root = make_temp_dir("finish-replay");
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
    let mut network_db = open_network_db();
    let replay_config = ReplayConfig {
        auto_save: true,
        slot_rules: crate::config::profile_config::default_slot_rules(),
    };
    let mut session = session();
    session.replay_player = Some(bmz_gameplay::replay::ReplayPlayer::default());

    let finished = finish_session_result(
        &mut score_db,
        &mut network_db,
        FinishSessionResultRequest {
            ir_privacy: None,
            profile_paths: &paths,
            replay_config: &replay_config,
            ir_config: &crate::config::profile_config::IrConfig::default(),
            session: &session,
            source_ln_profile: ChartLnProfile::from_chart(&session.chart),
            chart_length_ms: None,
            play_duration_ms: None,
            played_at: 1_700_000_106,
            applied_arrange: &AppliedArrange::default(),
            target_ex_score: None,
            score_key: score_key(&session),
            practice_mode: false,
            finish_mode: FinishResultMode::Normal,
        },
    )
    .unwrap();

    assert!(finished.replay_playback);
    assert_eq!(finished.summary.last_played_at, None);
    assert!(score_db.last_played_times_for_charts(&[score_key(&session)]).unwrap().is_empty());
    assert_eq!(finished.stored.score_history_id, 0);
    assert!(finished.stored.replay_path.is_empty());
    assert!(finished.stored.slot_paths.iter().all(Option::is_none));
    assert_eq!(score_db.recent_history(10, 0).unwrap().len(), 0);

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn store_session_result_rejects_unfinished_session() {
    let root = make_temp_dir("unfinished-session");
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
    let mut network_db = open_network_db();
    let replay_config = ReplayConfig {
        auto_save: true,
        slot_rules: crate::config::profile_config::default_slot_rules(),
    };
    let mut session = session();
    session.state = PlayState::Playing;

    let result = store_session_result(
        &mut score_db,
        &mut network_db,
        &paths,
        &replay_config,
        &crate::config::profile_config::IrConfig::default(),
        &session,
        1_700_000_101,
        &AppliedArrange::default(),
        score_key(&session),
        false,
    );

    assert!(result.is_err());

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn finish_settled_session_result_accepts_playing_session_after_judgement() {
    let root = make_temp_dir("settled-session");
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
    let mut network_db = open_network_db();
    let replay_config = ReplayConfig {
        auto_save: true,
        slot_rules: crate::config::profile_config::default_slot_rules(),
    };
    let mut session = session();
    session.state = PlayState::Playing;
    session.judge.process_input(
        &session.chart,
        bmz_core::input::InputEvent {
            lane: Lane::Key1,
            kind: InputKind::Press,
            time: TimeUs(0),
            source: InputSource::Human,
            device_kind: InputDeviceKind::Keyboard,
            scratch_direction: None,
        },
    );
    let settled_at = TimeUs(i64::MAX);
    assert!(bmz_gameplay::session::result_is_settled(&session, settled_at));
    let mut cached = None;
    let finished = finish_settled_session_result_once(
        &mut cached,
        &mut score_db,
        &mut network_db,
        FinishSessionResultOnceRequest {
            ir_privacy: None,
            profile_paths: &paths,
            replay_config: &replay_config,
            ir_config: &crate::config::profile_config::IrConfig::default(),
            session: &session,
            source_ln_profile: ChartLnProfile::from_chart(&session.chart),
            chart_length_ms: None,
            play_duration_ms: None,
            played_at: 1_700_000_111,
            applied_arrange: &AppliedArrange::default(),
            effective_target: None,
            target: crate::select_options::TargetOption::RankAaa,
            score_key: score_key(&session),
            practice_mode: true,
            finish_mode: FinishResultMode::Normal,
        },
        settled_at,
    )
    .unwrap();

    assert!(cached.is_some());
    assert_eq!(finished.summary.last_played_at, None);
    assert_eq!(finished.summary.target, crate::select_options::TargetOption::RankAaa);

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn spawned_settled_session_result_persists_on_background_worker() {
    let root = make_temp_dir("spawned-settled-session");
    let paths = ProfilePaths {
        root_dir: root.clone(),
        profile_toml: root.join("profile.toml"),
        collection_db: root.join("collection.db"),
        score_db: root.join("score.db"),
        network_db: root.join("network.db"),
        replay_dir: root.join("replay"),
    };
    crate::storage::migration::migrate_score_db(&paths.score_db).unwrap();
    crate::storage::migration::migrate_network_db(&paths.network_db).unwrap();
    let replay_config = ReplayConfig {
        auto_save: true,
        slot_rules: crate::config::profile_config::default_slot_rules(),
    };
    let mut session = session();
    Arc::make_mut(&mut session.chart).end_time = TimeUs(120_000_000);
    let applied_arrange = AppliedArrange { freq_semitones: 12, ..Default::default() };
    session.audio_clock.set_playback_rate_percent(crate::config::play::freq_playback_rate_percent(
        applied_arrange.freq_semitones,
    ));
    session.state = PlayState::Playing;
    session.judge.process_input(
        &session.chart,
        bmz_core::input::InputEvent {
            lane: Lane::Key1,
            kind: InputKind::Press,
            time: TimeUs(0),
            source: InputSource::Human,
            device_kind: InputDeviceKind::Keyboard,
            scratch_direction: None,
        },
    );
    let settled_at = TimeUs(i64::MAX);

    let frozen_window = session.judge.core.window_set.note;
    let effective_target = crate::select_options::ResolvedTarget::new("IR_TOP", 1);
    let pending = spawn_settled_session_result(
        FinishSessionResultOnceRequest {
            ir_privacy: None,
            profile_paths: &paths,
            replay_config: &replay_config,
            ir_config: &crate::config::profile_config::IrConfig::default(),
            session: &session,
            source_ln_profile: ChartLnProfile::from_chart(&session.chart),
            chart_length_ms: None,
            play_duration_ms: None,
            played_at: 1_700_000_112,
            applied_arrange: &applied_arrange,
            effective_target: Some(&effective_target),
            target: crate::select_options::TargetOption::IrTop,
            score_key: score_key(&session),
            practice_mode: false,
            finish_mode: FinishResultMode::Normal,
        },
        settled_at,
        crate::screens::result_model::ResultGraphCollector::default(),
    )
    .unwrap();

    session.judge.core.window_set.note.pgreat_us = 1;
    let deadline = Instant::now() + Duration::from_secs(5);
    let finished = loop {
        if let Some(finished) = pending.try_recv().unwrap() {
            break finished;
        }
        assert!(Instant::now() < deadline, "background result save timed out");
        std::thread::sleep(Duration::from_millis(1));
    };

    assert!(finished.stored.score_history_id > 0);
    assert_eq!(finished.summary.effective_target_name.as_deref(), Some("IR_TOP"));
    assert_eq!(finished.summary.target_ex_score, Some(1));
    assert_eq!(finished.summary.note_judge_window, Some(frozen_window));
    assert_eq!(finished.summary.target, crate::select_options::TargetOption::IrTop);
    assert!(!finished.summary.graph.note_graph_buckets.is_empty());
    assert!(root.join(&finished.stored.replay_path).is_file());
    let stats = ScoreDatabase::open(&paths.score_db).unwrap().player_stats().unwrap();
    assert_eq!(stats.playtime_seconds, 60);

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn directly_owned_session_saves_its_settled_gauge_end_points() {
    let root = make_temp_dir("direct-settled-gauges");
    let paths = ProfilePaths {
        root_dir: root.clone(),
        profile_toml: root.join("profile.toml"),
        collection_db: root.join("collection.db"),
        score_db: root.join("score.db"),
        network_db: root.join("network.db"),
        replay_dir: root.join("replay"),
    };
    crate::storage::migration::migrate_score_db(&paths.score_db).unwrap();
    crate::storage::migration::migrate_network_db(&paths.network_db).unwrap();
    let replay_config = ReplayConfig {
        auto_save: true,
        slot_rules: crate::config::profile_config::default_slot_rules(),
    };
    let mut session = session();
    session.state = PlayState::Ready;
    let scoring_end = session.chart.end_time;
    let chart = Arc::make_mut(&mut session.chart);
    let mut invisible = chart.lane_notes[Lane::Key1.index()][0].clone();
    invisible.id = NoteId(2);
    invisible.kind = NoteKind::Invisible;
    invisible.time = TimeUs(5_000_000);
    chart.lane_notes[Lane::Key1.index()].push(invisible);
    chart.end_time = TimeUs(5_000_000);
    let mut audio = bmz_audio::queue::ScheduledSoundQueue::new();
    session.audio_clock.pause_at(TimeUs(0));
    bmz_gameplay::session::advance_session_frame(&mut session, &mut audio);
    let settled_at =
        TimeUs(scoring_end.0 + session.judge.core.window_set.result_settle_margin_us() + 1);
    session.audio_clock.pause_at(settled_at);
    bmz_gameplay::session::advance_session_frame(&mut session, &mut audio);
    // The GameSession itself closed scoring; no gameplay worker is involved.
    assert_eq!(session.scoring_closed_at, Some(settled_at));
    assert!(settled_at < session.chart.end_time);
    assert_eq!(session.state, PlayState::Playing);
    let expected: Vec<_> = session
        .gauge
        .gauges
        .iter()
        .map(|gauge| {
            ((settled_at.0 / 1_000) as i32, gauge.definition.gauge_type as i32, gauge.value)
        })
        .collect();
    let end_points = |graph: &bmz_render::snapshot::ResultGraphSnapshot| {
        graph
            .gauge_points
            .iter()
            .map(|point| (point.time_ms, point.gauge_type, point.value))
            .collect::<Vec<_>>()
    };

    // Synchronous Finished path: the caller builds the graph from the same session.
    let collector = crate::screens::result_model::ResultGraphCollector::default();
    assert_eq!(end_points(&collector.snapshot_for_source(&session)), expected);

    // Asynchronous settled save path.
    let pending = spawn_settled_session_result(
        FinishSessionResultOnceRequest {
            ir_privacy: None,
            profile_paths: &paths,
            replay_config: &replay_config,
            ir_config: &crate::config::profile_config::IrConfig::default(),
            session: &session,
            source_ln_profile: ChartLnProfile::from_chart(&session.chart),
            chart_length_ms: None,
            play_duration_ms: None,
            played_at: 1_700_000_113,
            applied_arrange: &AppliedArrange::default(),
            effective_target: None,
            target: Default::default(),
            score_key: score_key(&session),
            practice_mode: false,
            finish_mode: FinishResultMode::Normal,
        },
        settled_at,
        collector,
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let finished = loop {
        if let Some(finished) = pending.try_recv().unwrap() {
            break finished;
        }
        assert!(Instant::now() < deadline, "background result save timed out");
        std::thread::sleep(Duration::from_millis(1));
    };
    assert_eq!(end_points(&finished.summary.graph), expected);
    assert!(finished.stored.score_history_id > 0);
    assert_eq!(
        finished.gauge_carry.iter().map(|carry| carry.value).collect::<Vec<_>>(),
        expected.iter().map(|(_, _, value)| *value).collect::<Vec<_>>()
    );

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn early_finish_round_trips_saved_gauge_and_lamp_before_later_mine() {
    use bmz_core::{clear::GaugeType, input::InputEvent};
    use bmz_gameplay::{gauge::GaugeState, session::PlayEndRequest};

    let mine_time = TimeUs(1_000_000);
    let finish_time = TimeUs(250_500);
    let mut live = session();
    let chart = Arc::make_mut(&mut live.chart);
    chart.lane_notes[Lane::Key1.index()].push(NoteEvent {
        id: NoteId(2),
        kind: NoteKind::Mine,
        time: mine_time,
        damage: Some(200.0),
        ..chart.lane_notes[Lane::Key1.index()][0].clone()
    });
    chart.end_time = mine_time;
    live.gauge = GaugeState::new(GaugeType::Hard, 160.0, chart.total_notes);
    live.state = PlayState::Playing;
    live.conditional.pending_inputs.push(InputEvent {
        lane: Lane::Key1,
        kind: InputKind::Press,
        time: TimeUs(0),
        source: InputSource::Human,
        device_kind: InputDeviceKind::Keyboard,
        scratch_direction: None,
    });

    let mut audio = bmz_audio::queue::ScheduledSoundQueue::new();
    live.audio_clock.pause_at(TimeUs(0));
    bmz_gameplay::session::advance_session_frame(&mut live, &mut audio);
    assert!(live.judge.is_exhausted(&live.chart));
    live.play_end.request(PlayEndRequest::Finish);
    live.audio_clock.pause_at(finish_time);
    bmz_gameplay::session::advance_session_frame(&mut live, &mut audio);
    assert_eq!(live.state, PlayState::Finished);

    let mut replay = session();
    replay.chart = Arc::clone(&live.chart);
    replay.gauge = GaugeState::new(GaugeType::Hard, 160.0, replay.chart.total_notes);
    assert_early_finish_round_trip(
        &live,
        replay,
        TimeUs(mine_time.0 + 20_000),
        100.0,
        ClearType::Max,
    );
}

#[test]
fn lr2_hold_judgements_round_trip_through_result_storage() {
    use crate::config::profile_config::ProfileConfig;
    use crate::screens::play_session::{PlaySessionOptions, build_game_session};
    use bmz_core::input::{InputEvent, ScratchDirection};
    use bmz_gameplay::rule::RuleMode;
    use bmz_gameplay::session::advance_session_frame;

    let root = tempfile::tempdir().unwrap();
    let mut profile = ProfileConfig::new_default("test", "Test", 1);
    profile.play.rule_mode = RuleMode::Lr2;
    for mode in [2, 3, 4] {
        let path = root.path().join(format!("hold{mode}.bms"));
        let hln = mode == 4;
        let body = if hln {
            "#00156:01\n#00256:01".to_owned()
        } else {
            // The tap at 1000 ms and the charge head at 1150 ms share one press.
            format!("#00011:0001\n#00051:{}01{}\n#00151:01", "00".repeat(23), "00".repeat(16))
        };
        std::fs::write(
            &path,
            format!(
                "#TITLE Hold\n#BPM 120\n#RANK 2\n#TOTAL 19\n#WAV01 k.wav\n#LNMODE {mode}\n{body}\n"
            ),
        )
        .unwrap();
        let chart =
            Arc::new(bmz_chart::import::import_bms_chart(&path, None, false).unwrap().chart);
        let setup = || {
            build_game_session(
                chart.clone(),
                &profile,
                PlaySessionOptions {
                    rule_mode: RuleMode::Lr2,
                    gauge_override: Some(bmz_core::clear::GaugeType::Normal),
                    ..Default::default()
                },
            )
        };
        let mut live = setup();
        let edges = if hln {
            [
                (2_400_800, InputKind::Press, Some(ScratchDirection::Up)),
                (2_400_900, InputKind::Press, Some(ScratchDirection::Down)),
            ]
        } else {
            [(1_150_000, InputKind::Press, None), (2_000_000, InputKind::Release, None)]
        };
        for (time, kind, scratch_direction) in edges {
            live.conditional.pending_inputs.push(InputEvent {
                lane: if hln { Lane::Scratch } else { Lane::Key1 },
                kind,
                time: TimeUs(time),
                source: InputSource::Human,
                device_kind: InputDeviceKind::Keyboard,
                scratch_direction,
            });
        }
        let end = TimeUs(chart.end_time.0 + bmz_gameplay::session::SESSION_END_MARGIN_US + 1);
        live.audio_clock.pause_at(end);
        let frame =
            advance_session_frame(&mut live, &mut bmz_audio::queue::ScheduledSoundQueue::new());
        assert_eq!(live.score.past_notes, if hln { 1 } else { 3 });
        assert_eq!(live.score.max_combo, if hln { 0 } else { 2 });
        if hln {
            assert_eq!(live.gauge.current().value, 78.5);
        }
        let (replay, replay_frame) = if hln {
            // Without a GOOD or better LR2 saves nothing, so replay the recorded inputs.
            let snapshot = FinishSessionSnapshot::from_session(
                &live,
                ChartLnProfile::from_chart(&live.chart),
                &AppliedArrange::default(),
            );
            assert!(lr2_play_is_unrecorded(&snapshot, FinishResultMode::Normal));
            let mut replay = setup();
            replay.replay_player = Some(bmz_gameplay::replay::ReplayPlayer {
                events: live.replay_recorder.events.clone(),
                ..Default::default()
            });
            replay.audio_clock.pause_at(end);
            let frame = advance_session_frame(
                &mut replay,
                &mut bmz_audio::queue::ScheduledSoundQueue::new(),
            );
            (replay, frame)
        } else {
            let (_, replay, frame) = assert_recorded_stop_round_trip(&live, setup(), end);
            assert_eq!(replay.replay_player.as_ref().unwrap().events, live.replay_recorder.events);
            (replay, frame)
        };
        assert_eq!(frame.judgements, replay_frame.judgements);
        assert_eq!(live.gauge, replay.gauge);
        assert_eq!(live.score.past_notes, replay.score.past_notes);
    }
}

#[test]
fn ready_holds_round_trip_a_scratch_ln_and_mines_without_press_edges() {
    use crate::config::profile_config::ProfileConfig;
    use crate::screens::play_session::{PlaySessionOptions, build_game_session};
    use bmz_core::input::{InputEvent, ScratchDirection};
    use bmz_gameplay::rule::RuleMode;
    use bmz_gameplay::session::{advance_session_frame, update_lane_key_states};

    let root = tempfile::tempdir().unwrap();
    for rule_mode in [RuleMode::Lr2, RuleMode::Beatoraja, RuleMode::Lr2Oraja, RuleMode::Dx] {
        let path = root.path().join("ready.bms");
        let scratch = rule_mode == RuleMode::Lr2;
        let ln = if scratch { "#00056:0001\n#00156:01\n" } else { "" };
        std::fs::write(
            &path,
            // The untouched Key2 mine keeps settlement after the final tap's miss window.
            format!(
                "#TITLE READY\n#BPM 120\n#WAV01 k.wav\n#000D1:000A0000\n{ln}#00218:01\n#003D2:0A\n"
            ),
        )
        .unwrap();
        let chart =
            Arc::new(bmz_chart::import::import_bms_chart(&path, None, false).unwrap().chart);
        let mut profile = ProfileConfig::new_default("test", "Test", 1);
        profile.play.rule_mode = rule_mode;
        let setup = || {
            build_game_session(
                chart.clone(),
                &profile,
                PlaySessionOptions { rule_mode, ..Default::default() },
            )
        };
        let mut live = setup();
        let key = InputEvent {
            lane: Lane::Key1,
            kind: InputKind::Press,
            time: TimeUs(-100_000),
            source: InputSource::Human,
            device_kind: InputDeviceKind::Keyboard,
            scratch_direction: None,
        };
        let down = InputEvent {
            lane: Lane::Scratch,
            scratch_direction: Some(ScratchDirection::Down),
            ..key
        };
        update_lane_key_states(&mut live, &[key, down]);
        let mut audio = bmz_audio::queue::ScheduledSoundQueue::new();
        let mut hits = Vec::new();
        let mut judgements = Vec::new();
        // Finish naturally past the final tap and the end margin. An explicit stop
        // may be refused when all scoring notes have already been processed.
        let end = chart.end_time.0 + bmz_gameplay::session::SESSION_END_MARGIN_US + 1;
        // Poll the last tap on the same millisecond grid as playback, so even
        // unselected gauges record the same death time on its missed judgement.
        for now in [0, 500_000, 1_000_000, 1_100_000, 2_000_000]
            .into_iter()
            .chain((4_000_000..=4_500_000).step_by(1_000))
            .chain([end])
        {
            if scratch && matches!(now, 1_000_000 | 1_100_000) {
                live.conditional.pending_inputs.push(InputEvent {
                    kind: if now == 1_000_000 { InputKind::Press } else { InputKind::Release },
                    time: TimeUs(now),
                    scratch_direction: Some(ScratchDirection::Up),
                    ..down
                });
            }
            live.audio_clock.pause_at(TimeUs(now));
            let frame = advance_session_frame(&mut live, &mut audio);
            hits.extend(frame.mine_hits.into_iter().map(|hit| (hit.note_id, hit.damage)));
            judgements.extend(frame.judgements);
        }
        assert_eq!(live.replay_recorder.events.len(), if scratch { 2 } else { 0 });
        assert_eq!(hits.len(), 1, "{rule_mode:?}");
        assert_eq!(live.score.ex_score(), if scratch { 2 } else { 0 });
        assert_eq!(live.state, PlayState::Finished, "{rule_mode:?}");
        let (_, replay, frame) = assert_recorded_stop_round_trip(&live, setup(), TimeUs(end));
        assert_eq!(replay.replay_player.as_ref().unwrap().ready_holds.len(), 2);
        let outcomes = |events: &[bmz_gameplay::judge::model::JudgementEvent]| {
            events.iter().map(|e| (e.note_id, e.judge)).collect::<Vec<_>>()
        };
        assert_eq!(outcomes(&frame.judgements), outcomes(&judgements));
        assert_eq!(
            frame.mine_hits.iter().map(|hit| (hit.note_id, hit.damage)).collect::<Vec<_>>(),
            hits
        );
        assert_eq!(replay.gauge, live.gauge);
    }
}

#[test]
fn manual_stop_replays_the_last_scored_press_without_hitting_the_next_mine() {
    use bmz_core::{clear::GaugeType, input::InputEvent};
    use bmz_gameplay::{gauge::GaugeState, session::PlayEndRequest};

    let mut live = session();
    let chart = Arc::make_mut(&mut live.chart);
    let notes = &mut chart.lane_notes[Lane::Key1.index()];
    notes[0].time = TimeUs(250_125);
    notes.push(NoteEvent {
        id: NoteId(2),
        kind: NoteKind::Mine,
        time: TimeUs(250_250),
        damage: Some(200.0),
        ..notes[0].clone()
    });
    notes.push(NoteEvent { id: NoteId(3), time: TimeUs(1_000_000), ..notes[0].clone() });
    chart.end_time = TimeUs(1_000_000);
    chart.total_notes = 2;
    live.scored_total_notes = chart.total_notes;
    live.gauge = GaugeState::new(GaugeType::Hard, 160.0, chart.total_notes);
    let mut replay = session();
    replay.chart = Arc::clone(&live.chart);
    replay.scored_total_notes = live.scored_total_notes;
    replay.gauge = live.gauge.clone();
    live.state = PlayState::Playing;
    live.conditional.pending_inputs.push(InputEvent {
        lane: Lane::Key1,
        kind: InputKind::Press,
        time: TimeUs(250_125),
        source: InputSource::Human,
        device_kind: InputDeviceKind::Keyboard,
        scratch_direction: None,
    });
    let mut audio = bmz_audio::queue::ScheduledSoundQueue::new();
    live.audio_clock.pause_at(TimeUs(250_125));
    bmz_gameplay::session::advance_session_frame(&mut live, &mut audio);
    live.play_end.request(PlayEndRequest::ManualStop);
    live.audio_clock.pause_at(TimeUs(250_500));
    bmz_gameplay::session::advance_session_frame(&mut live, &mut audio);

    let (history, replay, frame) = assert_recorded_stop_round_trip(&live, replay, TimeUs(400_000));
    assert_eq!(history.ex_score, 2);
    assert_eq!(history.clear_type, ClearType::Failed.as_str());
    assert_eq!(history.gauge_value, Some(100.0));
    assert!(frame.mine_hits.is_empty());
    assert_eq!(replay.replay_player.unwrap().scored_until(), Some(TimeUs(250_125)));
}

#[test]
fn finish_playtime_uses_the_same_clock_for_stops_and_completions() {
    for (freq_semitones, stop_seconds, stopped_playtime, completed_playtime) in
        [(-12, 110, 220, 240), (0, 119, 119, 120), (12, 119, 59, 60)]
    {
        let mut live = session();
        Arc::make_mut(&mut live.chart).end_time = TimeUs(120_000_000);
        let arrange = AppliedArrange { freq_semitones, ..Default::default() };
        live.audio_clock.set_playback_rate_percent(
            crate::config::play::freq_playback_rate_percent(freq_semitones),
        );
        live.audio_clock.pause_at(TimeUs(stop_seconds * 1_000_000));
        for (state, expected) in
            [(PlayState::Failed, stopped_playtime), (PlayState::Finished, completed_playtime)]
        {
            live.state = state;
            let snapshot =
                FinishSessionSnapshot::from_session(&live, ChartLnProfile::default(), &arrange);
            assert_eq!(snapshot.playtime_seconds, expected, "FREQ {freq_semitones}, {state:?}");
        }
    }
}

#[test]
fn manual_stop_adds_only_elapsed_time_to_player_stats() {
    use bmz_gameplay::session::PlayEndRequest;

    let replay_config = ReplayConfig {
        auto_save: false,
        slot_rules: crate::config::profile_config::default_slot_rules(),
    };
    for (finish_mode, assist, freq_semitones, expected_seconds) in [
        (FinishResultMode::Normal, AssistLevel::None, 0, 10),
        (FinishResultMode::Normal, AssistLevel::Assist, 12, 5),
        (FinishResultMode::CourseStage, AssistLevel::None, 3, 9),
    ] {
        let mut live = session();
        let chart = Arc::make_mut(&mut live.chart);
        chart.end_time = TimeUs(120_000_000);
        chart.lane_notes[Lane::Key1.index()][0].time = chart.end_time;
        live.assist.level = assist;
        live.state = PlayState::Playing;
        let applied_arrange = AppliedArrange { freq_semitones, ..Default::default() };
        live.audio_clock.set_playback_rate_percent(
            crate::config::play::freq_playback_rate_percent(freq_semitones),
        );
        let stopped_at = TimeUs(10_750_000);
        live.audio_clock.pause_at(stopped_at);
        live.play_end.request(PlayEndRequest::ManualStop);
        bmz_gameplay::session::advance_session_frame(
            &mut live,
            &mut bmz_audio::queue::ScheduledSoundQueue::new(),
        );
        assert!(live.manually_stopped);
        assert_eq!(live.result_settled_at(), Some(stopped_at));
        // The clock can advance during the exit transition before the save.
        live.audio_clock.pause_at(TimeUs(13_000_000));

        let root = tempfile::tempdir().unwrap();
        let mut scores = open_score_db();
        finish_session_result(
            &mut scores,
            &mut open_network_db(),
            FinishSessionResultRequest {
                ir_privacy: None,
                profile_paths: &profile_paths(root.path()),
                replay_config: &replay_config,
                ir_config: &IrConfig::default(),
                session: &live,
                played_at: 1_700_000_114,
                applied_arrange: &applied_arrange,
                source_ln_profile: ChartLnProfile::from_chart(&live.chart),
                chart_length_ms: None,
                play_duration_ms: None,
                target_ex_score: None,
                score_key: score_key(&live),
                practice_mode: false,
                finish_mode,
            },
        )
        .unwrap();

        let stats = scores.player_stats().unwrap();
        assert_eq!(stats.play_count, 1, "{finish_mode:?}, {assist:?}");
        assert_eq!(stats.playtime_seconds, expected_seconds, "{finish_mode:?}, {assist:?}");
    }
}

#[test]
fn negative_offset_hard_failure_after_a_branch_round_trips() {
    use crate::config::profile_config::ProfileConfig;
    use crate::screens::play_session::{PlaySessionOptions, build_game_session};
    use bmz_core::{clear::GaugeType, input::InputEvent};
    use bmz_gameplay::gauge::{GaugeProperty, GaugeState};

    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("branches.bms");
    std::fs::write(
        &path,
        concat!(
            "#BPM 120\n#HLNOBJ ZZ\n#00011:0000000000000001\n#00211:ZZ\n",
            "#CONDITIONAL 1\n#WHEN AUTO==0\n#00101:02\n#DEFAULT\n#ENDCONDITIONAL\n",
            "#CONDITIONAL 3\n#WHEN SCORE==0\n#00411:01\n#DEFAULT\n#ENDCONDITIONAL\n",
        ),
    )
    .unwrap();
    let chart = Arc::new(bmz_chart::import::import_bms_chart(&path, None, false).unwrap().chart);
    let setup = || {
        let mut session = build_game_session(
            chart.clone(),
            &ProfileConfig::new_default("test", "Test", 1),
            PlaySessionOptions::default(),
        );
        session.gauge = GaugeState::new_with_property(
            GaugeType::Hard,
            160.0,
            session.scored_total_notes,
            GaugeProperty::FiveKeys,
        );
        session.gauge.set_initial_value(6.0);
        session
    };
    let mut live = setup();
    live.offsets.input_offset_us = -50_000;
    let mut audio = bmz_audio::queue::ScheduledSoundQueue::new();
    for now in [1_800_000, 1_815_000, 2_000_000, 2_040_000] {
        if now < 2_000_000 {
            live.conditional.pending_inputs.push(InputEvent {
                lane: Lane::Key1,
                kind: if now == 1_800_000 { InputKind::Press } else { InputKind::Release },
                time: TimeUs(now - 50_000),
                source: InputSource::Human,
                device_kind: InputDeviceKind::Keyboard,
                scratch_direction: None,
            });
        }
        live.audio_clock.pause_at(TimeUs(now));
        bmz_gameplay::session::advance_session_frame(&mut live, &mut audio);
        if now == 2_000_000 {
            assert_eq!(live.state, PlayState::Playing);
            assert_eq!(live.conditional.evaluations.len(), 1);
        }
    }
    assert_eq!(live.state, PlayState::Failed);
    assert_eq!(live.scoring_closed_at, Some(TimeUs(1_980_001)));
    let (_, replay, _) = assert_recorded_stop_round_trip(&live, setup(), TimeUs(2_100_000));
    assert_eq!(replay.conditional.decisions, live.conditional.decisions);
    assert_eq!(replay.conditional.decisions.len(), 2);
    assert_eq!(replay.conditional.evaluations.len(), 1);
}

#[test]
fn early_finish_round_trips_saved_hcn_gauge_and_lamp_with_input_offset() {
    use crate::config::profile_config::ProfileConfig;
    use crate::screens::play_session::{PlaySessionOptions, build_game_session_with_input_backend};
    use bmz_gameplay::input::backend::{DeviceInputEvent, DeviceTimestamp, PhysicalControl};
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("hcn.bms");
    std::fs::write(&path, "#TITLE HCN\n#BPM 120\n#TOTAL 120\n#LNMODE 3\n#00051:0001\n#00151:01\n")
        .unwrap();
    let chart = Arc::new(bmz_chart::import::import_bms_chart(&path, None, false).unwrap().chart);
    let mut profile = ProfileConfig::new_default("test", "Test", 1);
    profile.play.rule_mode = bmz_gameplay::rule::RuleMode::Beatoraja;
    let keys = crate::input::shared::SharedInputBackend::default();
    let session = || {
        build_game_session_with_input_backend(
            Arc::clone(&chart),
            &profile,
            PlaySessionOptions {
                gauge_override: Some(bmz_core::clear::GaugeType::Normal),
                ..Default::default()
            },
            Box::new(keys.clone()),
        )
    };
    // Both releases are judged at 1.240s. With negative compensation a later
    // HCN drain falls between the last scoring update and the physical exit.
    for (offset, finish) in [(50_000, 1_242_000), (-50_000, 1_510_000)] {
        let mut live = session();
        live.offsets.input_offset_us = offset;
        let mut audio = bmz_audio::queue::ScheduledSoundQueue::new();
        let press = 1_000_000 - offset;
        for now in (press..=finish).step_by(1_000) {
            if now == press || now == 1_240_000 - offset {
                keys.push_shared_event(DeviceInputEvent {
                    device: crate::input::winit::W_KEYBOARD_DEVICE_ID,
                    control: PhysicalControl::KeyboardKey("Z".into()),
                    kind: if now == press { InputKind::Press } else { InputKind::Release },
                    timestamp: DeviceTimestamp::Unknown,
                    bounce_policy: Default::default(),
                });
            }
            if now == finish {
                assert!(live.judge.is_exhausted(&live.chart));
                live.play_end.request(bmz_gameplay::session::PlayEndRequest::Finish);
            }
            live.audio_clock.pause_at(TimeUs(now));
            bmz_gameplay::session::advance_session_frame(&mut live, &mut audio);
        }
        assert!(live.finished_early);
        assert_eq!(live.replay_recorder.events[1].time, TimeUs(1_240_000));
        let (_, replay, frame) =
            assert_recorded_stop_round_trip(&live, session(), TimeUs(2_100_000));
        assert!(frame.mine_hits.is_empty());
        assert_eq!(replay.state, PlayState::Finished);
        let player = replay.replay_player.unwrap();
        assert!(player.events.iter().all(|edge| edge.applied_after.is_none()));
        assert_eq!(player.scored_until(), live.replay_stop_scored_through());
    }
}

#[test]
fn manual_stop_discards_inputs_judged_after_the_stop_with_positive_offset() {
    use crate::config::profile_config::ProfileConfig;
    use crate::screens::play_session::{PlaySessionOptions, build_game_session_with_input_backend};
    use bmz_gameplay::input::backend::{DeviceInputEvent, DeviceTimestamp, PhysicalControl};
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("taps.bms");
    // Taps at 2.0s and 3.0s. The second keeps notes remaining at the stop.
    std::fs::write(&path, "#TITLE TAPS\n#BPM 120\n#00111:0101\n").unwrap();
    let chart = Arc::new(bmz_chart::import::import_bms_chart(&path, None, false).unwrap().chart);
    let profile = ProfileConfig::new_default("test", "Test", 1);
    let keys = crate::input::shared::SharedInputBackend::default();
    let session = || {
        build_game_session_with_input_backend(
            Arc::clone(&chart),
            &profile,
            PlaySessionOptions::default(),
            Box::new(keys.clone()),
        )
    };
    let mut live = session();
    live.offsets.input_offset_us = 50_000;
    let mut audio = bmz_audio::queue::ScheduledSoundQueue::new();
    // The press at 1.950s is judged at 2.000s. The release at 1.990s would be
    // judged at 2.040s, after the stop at 2.010s.
    for now in (1_950_000..=2_010_000).step_by(1_000) {
        if now == 1_950_000 || now == 1_990_000 {
            keys.push_shared_event(DeviceInputEvent {
                device: crate::input::winit::W_KEYBOARD_DEVICE_ID,
                control: PhysicalControl::KeyboardKey("Z".into()),
                kind: if now == 1_950_000 { InputKind::Press } else { InputKind::Release },
                timestamp: DeviceTimestamp::Unknown,
                bounce_policy: Default::default(),
            });
        }
        if now == 2_010_000 {
            assert!(live.score.ex_score() > 0);
            live.play_end.request(bmz_gameplay::session::PlayEndRequest::ManualStop);
        }
        live.audio_clock.pause_at(TimeUs(now));
        bmz_gameplay::session::advance_session_frame(&mut live, &mut audio);
    }
    assert!(live.manually_stopped);
    // Only the press judged before the stop is recorded.
    assert_eq!(
        live.replay_recorder.events.iter().map(|event| event.time).collect::<Vec<_>>(),
        [TimeUs(2_000_000)]
    );
    assert_recorded_stop_round_trip(&live, session(), TimeUs(2_100_000));
}

fn assert_early_finish_round_trip(
    live: &GameSession,
    replay: GameSession,
    playback_time: TimeUs,
    gauge: f32,
    lamp: ClearType,
) {
    let (history, replay, frame) = assert_recorded_stop_round_trip(live, replay, playback_time);
    assert!(frame.mine_hits.is_empty());
    assert_eq!(replay.state, PlayState::Finished);
    assert_eq!(history.gauge_value, Some(gauge));
    assert_eq!(history.clear_type, lamp.as_str());
}

/// Save `live`, replay its stored file and compare the replayed result with the history.
fn assert_recorded_stop_round_trip(
    live: &GameSession,
    mut replay: GameSession,
    playback_time: TimeUs,
) -> (crate::storage::score_db::ScoreHistoryEntry, GameSession, bmz_gameplay::session::SessionFrame)
{
    let root = tempfile::tempdir().unwrap();
    let paths = profile_paths(root.path());
    let mut score_db = open_score_db();
    let finished = finish_session_result_once(
        &mut None,
        &mut score_db,
        &mut open_network_db(),
        FinishSessionResultOnceRequest {
            ir_privacy: None,
            profile_paths: &paths,
            replay_config: &ReplayConfig {
                auto_save: true,
                slot_rules: crate::config::profile_config::default_slot_rules(),
            },
            ir_config: &IrConfig::default(),
            session: live,
            source_ln_profile: ChartLnProfile::from_chart(&live.chart),
            chart_length_ms: None,
            play_duration_ms: None,
            played_at: 1_700_000_114,
            applied_arrange: &AppliedArrange::default(),
            effective_target: None,
            target: Default::default(),
            score_key: score_key(live),
            practice_mode: false,
            finish_mode: FinishResultMode::Normal,
        },
    )
    .unwrap();
    let history = score_db.recent_history(1, 0).unwrap().pop().unwrap();
    assert_eq!(history.id, finished.stored.score_history_id);

    replay.state = PlayState::Ready;
    replay.replay_player = Some(
        crate::storage::replay::load_replay_player(&root.path().join(&history.replay_path))
            .unwrap(),
    );
    replay.conditional = bmz_gameplay::session::conditional::ConditionalRuntime::from_player(
        replay.replay_player.as_ref(),
    );
    replay.audio_clock.pause_at(playback_time);
    let frame = bmz_gameplay::session::advance_session_frame(
        &mut replay,
        &mut bmz_audio::queue::ScheduledSoundQueue::new(),
    );
    assert_eq!(replay.state, live.state);
    assert_eq!(replay.scoring_closed_at, live.scoring_closed_at);
    let replayed = play_result_from_session(&replay);
    assert_eq!(
        (
            replayed.score.ex_score(),
            replayed.record_bp(),
            replayed.score.max_combo,
            Some(replayed.gauge_value),
            replayed.clear_type.as_str()
        ),
        (
            history.ex_score,
            history.bp,
            history.max_combo,
            history.gauge_value,
            history.clear_type.as_str()
        )
    );
    (history, replay, frame)
}

#[test]
fn recorded_stop_snapshot_ends_at_the_scoring_cutoff() {
    for manual_stop in [false, true] {
        let mut live = session();
        // The result is captured after the clock passed the cutoff.
        live.audio_clock.pause_at(TimeUs(95_000));
        live.scoring_closed_at = Some(TimeUs(80_000));
        live.finished_early = !manual_stop;
        live.manually_stopped = manual_stop;
        live.replay_recorder.events.push(ReplayEvent {
            applied_after: None,
            lane: Lane::Key1,
            kind: InputKind::Press,
            time: TimeUs(78_000),
            device_kind: InputDeviceKind::Keyboard,
            scratch_direction: None,
        });
        let snapshot = FinishSessionSnapshot::from_session(
            &live,
            ChartLnProfile::default(),
            &AppliedArrange::default(),
        );
        assert_eq!(snapshot.kaleid.ended_at, TimeUs(80_000), "manual_stop={manual_stop}");
        assert_eq!(snapshot.kaleid.finished_early, !manual_stop);
        assert_eq!(snapshot.kaleid.manually_stopped, manual_stop);
        assert_eq!(snapshot.replay_events, live.replay_recorder.events);
    }
}

#[test]
fn finish_snapshot_preserves_the_started_session_mode() {
    let mut session = session();
    session.session_mode_index = 1;
    session.opponent.score = Some(session.score.clone());

    let snapshot = FinishSessionSnapshot::from_session(
        &session,
        ChartLnProfile::default(),
        &AppliedArrange::default(),
    );

    assert_eq!(snapshot.skin_attempt.session_mode_index, Some(1));
}

#[test]
fn battle_result_keeps_the_opponent_final_score_for_lr2_2p() {
    let single = FinishSessionSnapshot::from_session(
        &session(),
        ChartLnProfile::default(),
        &AppliedArrange::default(),
    );
    assert_eq!(single.battle_opponent, None);

    let mut session = session();
    session.session_mode_index = 4;
    let mut score =
        bmz_gameplay::score::ScoreState { combo: 3, max_combo: 7, ..Default::default() };
    score.judges.fast_pgreat = 5;
    score.judges.slow_great = 2;
    score.judges.fast_poor = 1;
    session.opponent.score = Some(score);
    session.opponent.gauge = Some(session.gauge.clone());
    let snapshot = FinishSessionSnapshot::from_session(
        &session,
        ChartLnProfile::default(),
        &AppliedArrange::default(),
    );
    let opponent = snapshot.battle_opponent.expect("battle opponent");
    assert_eq!((opponent.ex_score, opponent.max_combo), (12, 7));
    assert_eq!(
        (opponent.judge_counts.pgreat, opponent.judge_counts.great, opponent.judge_counts.poor),
        (5, 2, 1)
    );
    assert_eq!(opponent.total_notes, session.scored_total_notes);
    assert_eq!(opponent.gauge, session.gauge.current().value);
}

#[test]
fn battle_result_keeps_the_primary_key_mode_for_skin_state() {
    for session_mode_index in [0, 4] {
        let mut session = session();
        crate::screens::play_session::expand_opponent_for_test(Arc::make_mut(&mut session.chart));
        session.session_mode_index = session_mode_index;

        let snapshot = FinishSessionSnapshot::from_session(
            &session,
            ChartLnProfile::default(),
            &AppliedArrange::default(),
        );

        assert_eq!(snapshot.chart.layout_key_mode().raw(), bmz_core::lane::KeyMode::K14);
        assert_eq!(snapshot.key_modes().rule().raw(), bmz_core::lane::KeyMode::K7);
        assert_eq!(
            snapshot.skin_attempt.keys.effective_key_mode(),
            Some(bmz_core::lane::KeyMode::K7)
        );
        assert_eq!(snapshot.skin_attempt.session_mode_index, Some(usize::from(session_mode_index)));
    }
}

#[test]
fn seven_to_nine_7k_rule_keeps_source_mode_for_result_and_ir() {
    let mut session = session();
    assert!(crate::screens::play_session::apply_seven_to_nine(
        Arc::make_mut(&mut session.chart),
        Default::default(),
        Default::default(),
        125,
    ));
    let applied = AppliedArrange {
        key_mode_conversion: KeyModeConversionConfig::SevenToNine,
        seven_to_nine_rule_mode: SevenToNineRuleMode::Keys7,
        ..Default::default()
    };

    let snapshot =
        FinishSessionSnapshot::from_session(&session, ChartLnProfile::default(), &applied);

    assert_eq!(snapshot.key_modes().rule().raw(), bmz_core::lane::KeyMode::K7);
    assert!(Arc::ptr_eq(&snapshot.chart, &session.chart));
    assert_eq!(snapshot.chart.source_key_mode().raw(), KeyMode::K7);
    assert_eq!(snapshot.chart.layout_key_mode().raw(), KeyMode::K9);
    assert!(!applied.score_persistence_disabled());
    assert!(
        AppliedArrange { seven_to_nine_rule_mode: SevenToNineRuleMode::Keys9, ..applied }
            .score_persistence_disabled()
    );
}

pub(crate) fn session() -> GameSession {
    let chart = Arc::new(chart());
    let timing_map = bmz_chart::timing::TimingMap::from_chart_timing_events(
        chart.metadata.initial_bpm,
        &chart.timing_events,
    );
    GameSession {
        comparisons: Vec::new(),
        comparison_only: false,
        play_end: Arc::default(),
        conditional: Default::default(),
        session_mode_index: 0,
        chart: Arc::clone(&chart),
        scored_total_notes: bmz_gameplay::score::scored_note_count(&chart),
        assist: Default::default(),
        timing_map: Arc::new(timing_map),
        audio_clock: bmz_audio::clock::AudioClock::stopped(48_000),
        input_system: InputSystem {
            backend: Box::new(NullInputBackend),
            translator: Box::new(DefaultInputTranslator {
                binding: LaneBinding { entries: Vec::new() },
            }),
            bounce_filter: Default::default(),
        },
        judge: JudgeEngine::new(DEFAULT_JUDGE_WINDOW),
        base_judge_window: DEFAULT_JUDGE_WINDOW,
        base_judge_windows: JudgeWindows::uniform(DEFAULT_JUDGE_WINDOW),
        rule_mode: bmz_gameplay::rule::RuleMode::Beatoraja,
        score: Default::default(),
        opponent: Default::default(),
        course_combo_carry: 0,
        course_combo_carry_active: false,
        course_max_combo: 0,
        gauge: bmz_gameplay::gauge::GaugeState::new(
            bmz_core::clear::GaugeType::Normal,
            160.0,
            chart.total_notes,
        ),
        replay_recorder: ReplayRecorder::default(),
        replay_player: None,
        replay_judge_rate_percent: 100,
        replay_lane_projection: None,
        replay_lane_mask: None,
        display_only_lane_mask: [false; bmz_core::lane::LANE_COUNT],
        autoplay: None,
        recent_inputs: Vec::new(),
        lane_keyon_started_at: std::array::from_fn(|_| Default::default()),
        lane_keyoff_started_at: std::array::from_fn(|_| Default::default()),
        lane_key_hold: std::array::from_fn(|_| Default::default()),
        lane_scratch_angle_delta_ms: std::array::from_fn(|_| Default::default()),
        scratch_motion: Default::default(),
        scratch_angle_last_render_at: None,
        lane_auto_release_at: std::array::from_fn(|_| Default::default()),
        recent_judgements: Vec::new(),
        recent_display_judgements: Vec::new(),
        last_miss_judgement_time: None,
        miss_hidden_by_good_time: None,
        pending_skin_events: Vec::new(),
        next_skin_event_sequence: 0,
        result_judgements: Default::default(),
        hit_error_ring: bmz_gameplay::hit_error::HitErrorRing::default(),
        gauge_increase_started_at: None,
        gauge_max_started_at: None,
        full_combo_started_at: None,
        bgm_scheduler: BgmScheduler::default(),
        auto_keysound_scheduler: AutoKeysoundScheduler::default(),
        offsets: PlayOffsets { input_offset_us: 0, visual_offset_us: 0 },
        input_offset_auto_adjust_enabled: false,
        input_offset_auto_adjust: None,
        audio_mix: PlayAudioMix {
            master_volume: 1.0,
            chart_normalization_gain: 1.0,
            normalize_chart_volume: true,
            key_volume: 1.0,
            bgm_volume: 1.0,
            auto_keysound: false,
            auto_keysound_fallback: false,
            auto_keysound_mine: true,
        },
        hispeed: 2.0,
        hispeed_change_base: 2.0,
        hispeed_mode: bmz_gameplay::session::HispeedMode::Classic,
        base_hispeed_mode: bmz_gameplay::session::HispeedMode::Classic,
        floating_policy: bmz_gameplay::session::FloatingPolicy::Toggle,
        normal_hispeed_level: 18,
        target_green_number: 300,
        constant_enabled: false,
        constant_used: false,
        constant_fade_ms: 100,
        guide_se_enabled: false,
        note_retention: false,
        missed_note_fall: false,
        hsfix_base_bpm: 120.0,
        lr2_hispeed: false,
        lift: 0.0,
        lane_cover: 0.0,
        lane_cover_visible: true,
        lane_cover_changing: false,
        lanecover_enabled: false,
        lift_enabled: true,
        hidden_enabled: false,
        hispeed_auto_adjust: false,
        hidden_cover: 0.0,
        skin_offsets: Vec::new(),
        bga_enabled: true,
        poor_bga_duration_us: 500_000,
        hide_misslayer_on_good: false,
        play_keysound_on_miss: false,
        result_wait_end_time: None,
        bga_stretch: 1,
        show_ln_tail_cap: false,
        show_hidden_notes: false,
        show_replay_inputs: false,
        practice_source_hidden_notes: None,
        hide_auto_scratch_notes: false,
        auto_scratch_lanes: [false; bmz_core::lane::LANE_COUNT],
        lane_hcn_timer: [None; bmz_core::lane::LANE_COUNT],
        lane_hcn_keysound_muted: [None; bmz_core::lane::LANE_COUNT],
        pending_keysounds: Vec::new(),
        pending_keysound_volumes: Vec::new(),
        hsfix_index: 0,
        input_timestamp_anchor: None,
        pending_mine_hits: Vec::new(),
        state: PlayState::Finished,
        manually_stopped: false,
        finished_early: false,
        scoring_closed_at: None,
        natural_result_settled_at: None,
        last_hcn_gauge_at: None,
        lane_hcn_gauge_at: std::array::from_fn(|_| None),
    }
}

pub(crate) fn chart() -> PlayableChart {
    let note = NoteEvent {
        id: NoteId(1),
        lane: Lane::Key1,
        kind: NoteKind::Tap,
        tick: ChartTick(0),
        sub_tick: 0,
        time: TimeUs(0),
        sound: None,
        layered_sounds: Vec::new(),
        damage: None,
    };
    let mut lane_notes = std::array::from_fn(|_| Vec::new());
    lane_notes[Lane::Key1.index()].push(note);

    PlayableChart {
        identity: compute_chart_identity(b"finish-session"),
        metadata: ChartMetadata {
            kaleid: bmz_chart::kaleid::KaleidProvenance::imported(),
            ..ChartMetadata::default()
        },
        lane_notes,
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
        total_notes: 1,
        end_time: TimeUs(0),
    }
}

fn score_key(session: &GameSession) -> ScoreKey {
    ScoreKey::new(session.chart.identity.file_sha256, crate::ln_policy::LnScorePolicy::ForceLn)
        .with_rule_mode(session.rule_mode)
}

fn make_temp_dir(label: &str) -> std::path::PathBuf {
    let stamp =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let path =
        std::env::temp_dir().join(format!("bmz-player-{label}-{}-{stamp}", std::process::id()));
    std::fs::create_dir_all(&path).unwrap();
    path
}

fn open_score_db() -> ScoreDatabase {
    let mut conn = Connection::open_in_memory().unwrap();
    configure_connection(&conn).unwrap();
    run_migrations(&mut conn, SCORE_MIGRATIONS).unwrap();
    ScoreDatabase::from_connection(conn)
}

fn profile_paths(root: &std::path::Path) -> ProfilePaths {
    ProfilePaths {
        root_dir: root.to_path_buf(),
        profile_toml: root.join("profile.toml"),
        collection_db: root.join("collection.db"),
        score_db: root.join("score.db"),
        network_db: root.join("network.db"),
        replay_dir: root.join("replay"),
    }
}

/// BMZ IR / rianIR / BMS-IR をすべて有効にした送信設定。
fn all_ir_providers() -> IrConfig {
    let providers =
        [IrProviderConfig::bmz_ir(), IrProviderConfig::rian_ir(), IrProviderConfig::bms_ir()]
            .into_iter()
            .map(|mut provider| {
                provider.provider_key = provider.provider.clone();
                provider.enabled = true;
                provider.account_id = "account-1".to_string();
                provider
            })
            .collect();
    IrConfig { primary_provider: "bms-ir".to_string(), providers, ..IrConfig::default() }
}

#[test]
fn replay_size_limit_preserves_local_replay_and_only_omits_oversized_uploads() {
    let mut config = all_ir_providers();
    config.providers.truncate(1);
    config.primary_provider = config.providers[0].provider_key.clone();
    config.providers[0].send_policy = crate::config::profile_config::IrSendPolicyConfig::Always;
    for (events, include) in [(2, true), (52_000, false)] {
        let root = tempfile::tempdir().unwrap();
        let paths = profile_paths(root.path());
        let mut scores = open_score_db();
        let mut network = open_network_db();
        let mut s = session();
        s.replay_recorder.events = (0..events)
            .map(|i| bmz_core::replay::ReplayEvent {
                applied_after: None,
                lane: Lane::Key1,
                kind: if i % 2 == 0 { InputKind::Press } else { InputKind::Release },
                time: TimeUs(i * 20_000),
                device_kind: InputDeviceKind::Keyboard,
                scratch_direction: None,
            })
            .collect();
        let finished = finish_session_result(
            &mut scores,
            &mut network,
            FinishSessionResultRequest {
                ir_privacy: None,
                profile_paths: &paths,
                replay_config: &ReplayConfig {
                    auto_save: true,
                    slot_rules: crate::config::profile_config::default_slot_rules(),
                },
                ir_config: &config,
                session: &s,
                played_at: 100,
                applied_arrange: &AppliedArrange::default(),
                source_ln_profile: ChartLnProfile::from_chart(&s.chart),
                chart_length_ms: None,
                play_duration_ms: None,
                target_ex_score: None,
                score_key: score_key(&s),
                practice_mode: false,
                finish_mode: FinishResultMode::Normal,
            },
        )
        .unwrap();
        let saved = &finished.stored;
        let path = paths.root_dir.join(&saved.replay_path);
        assert!(!saved.replay_save_failed);
        assert!(path.metadata().unwrap().len() <= 4 * 1024 * 1024);
        assert_eq!(saved.replay_sizes.toml <= 4 * 1024 * 1024, include);
        assert!(path.extension().unwrap() == "bmzreplay");
        assert_eq!(
            crate::storage::replay::load_replay(&path).unwrap().events.len(),
            events as usize
        );
        let hash = bmz_updater::manifest::hash_file(&path).unwrap();
        assert_eq!(saved.replay_sha256.as_ref(), Some(&hash));
        let jobs = network.pending_ir_score_jobs(100, 10).unwrap();
        assert_eq!(jobs.len(), 1);
        let payload: crate::ir::types::IrScoreSubmission =
            serde_json::from_str(&jobs[0].payload_json).unwrap();
        assert_eq!(
            payload.replay.map(|r| (r.hash, r.format)),
            include.then_some((hash, "bmz-replay-gzip-v1".to_owned()))
        );
    }
}

#[test]
fn ir_ineligibility_is_recorded_per_provider_separately_from_send_policy() {
    use crate::config::profile_config::IrSendPolicyConfig;
    use crate::screens::result_ir::ResultIrIneligibleProvider;
    let root = tempfile::tempdir().unwrap();
    let paths = profile_paths(root.path());
    let mut scores = open_score_db();
    let mut network = open_network_db();
    let mut s = session();
    let chart = Arc::make_mut(&mut s.chart);
    chart.metadata.source_format = bmz_chart::model::ChartSourceFormat::Bms;
    // rianIR・BMS-IRは部分対応の結果を受け入れない。BMZ IRは受け入れる。
    chart.metadata.kaleid.diagnostics.push("invalid #LNMODE 0; ignored".to_string());
    let kaleid = chart.metadata.kaleid.clone();
    let expected = vec![
        ResultIrIneligibleProvider {
            provider_key: "rian-ir".to_string(),
            reason: crate::ir::kaleid::rian_ir_block_reason(&kaleid).unwrap().to_string(),
        },
        ResultIrIneligibleProvider {
            provider_key: "bms-ir".to_string(),
            reason: crate::ir::kaleid::bms_ir_block_reason(&kaleid).unwrap().to_string(),
        },
    ];
    let mut config = all_ir_providers();
    for (index, policy) in
        [IrSendPolicyConfig::Always, IrSendPolicyConfig::UpdateScore].into_iter().enumerate()
    {
        config.providers[0].send_policy = policy;
        let finished = finish_session_result(
            &mut scores,
            &mut network,
            FinishSessionResultRequest {
                ir_privacy: None,
                profile_paths: &paths,
                replay_config: &ReplayConfig {
                    auto_save: false,
                    slot_rules: crate::config::profile_config::default_slot_rules(),
                },
                ir_config: &config,
                session: &s,
                played_at: 100 + index as i64,
                applied_arrange: &AppliedArrange::default(),
                source_ln_profile: ChartLnProfile::from_chart(&s.chart),
                chart_length_ms: None,
                play_duration_ms: None,
                target_ex_score: None,
                score_key: score_key(&s),
                practice_mode: false,
                finish_mode: FinishResultMode::Normal,
            },
        )
        .unwrap();
        // 2回目は同じ成績のため、UPDATE SCOREの送信ポリシーでBMZ IRへ送らない。
        // 送信ポリシーで送らなかったproviderには理由を付けない（「送信対象なし」）。
        assert_eq!(finished.summary.ir_queued_jobs, u32::from(index == 0));
        assert_eq!(finished.summary.ir_ineligible, expected);
        assert_eq!(finished.summary.ir_last_error, None);
    }
    let jobs = network.pending_ir_score_jobs(200, 10).unwrap();
    assert_eq!(jobs.iter().map(|job| job.provider.as_str()).collect::<Vec<_>>(), ["bmz"]);
}

#[test]
fn double_battle_saves_separate_bests_and_enqueues_only_supported_ir_providers() {
    use crate::select_options::{DoubleOption, DoubleOptionScoreBucket};
    for (sp, dp) in [(KeyMode::K5, KeyMode::K10), (KeyMode::K7, KeyMode::K14)] {
        let root = tempfile::tempdir().unwrap();
        let paths = profile_paths(root.path());
        let mut scores = open_score_db();
        let mut network = open_network_db();
        for (index, double) in
            [DoubleOption::Battle, DoubleOption::BattleAutoScratch].into_iter().enumerate()
        {
            let mut s = session();
            let chart = Arc::make_mut(&mut s.chart);
            chart.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(sp);
            chart.metadata.source_format = bmz_chart::model::ChartSourceFormat::Bms;
            crate::screens::play_session::apply_double_option(chart, double);
            assert_eq!(chart.layout_key_mode().raw(), dp);
            assert_eq!(chart.total_notes, 2);
            s.scored_total_notes = 2;
            s.score.judges.fast_pgreat = 1;
            s.score.judges.slow_great = 1;
            s.score.past_notes = 2;
            s.score.max_combo = 2;
            s.state = PlayState::Finished;
            if double == DoubleOption::BattleAutoScratch {
                s.autoplay = Some(bmz_gameplay::autoplay::AutoplayController::for_lanes(&[
                    Lane::Scratch,
                    Lane::Scratch2,
                ]));
            }
            let key = ScoreKey::with_options(
                s.chart.identity.file_sha256,
                crate::ln_policy::LnScorePolicy::ForceLn,
                double.score_bucket(),
                s.rule_mode,
            );
            let arrange = AppliedArrange {
                source_key_mode: Some(s.chart.source_key_mode()),
                double_option: double,
                ..Default::default()
            };
            let finished = finish_session_result(
                &mut scores,
                &mut network,
                FinishSessionResultRequest {
                    ir_privacy: None,
                    profile_paths: &paths,
                    replay_config: &ReplayConfig {
                        auto_save: false,
                        slot_rules: crate::config::profile_config::default_slot_rules(),
                    },
                    ir_config: &all_ir_providers(),
                    session: &s,
                    played_at: 100 + index as i64,
                    applied_arrange: &arrange,
                    source_ln_profile: ChartLnProfile::from_chart(&s.chart),
                    chart_length_ms: None,
                    play_duration_ms: None,
                    target_ex_score: None,
                    score_key: key,
                    practice_mode: false,
                    finish_mode: FinishResultMode::Normal,
                },
            )
            .unwrap();
            assert!(finished.score_data_changed);
            assert_eq!(finished.summary.ir_queued_jobs, 2);
            assert_eq!(
                finished.summary.ir_ineligible,
                [crate::screens::result_ir::ResultIrIneligibleProvider {
                    provider_key: "rian-ir".to_string(),
                    reason: "rianIR does not accept BATTLE / BATTLE AS scores".to_string(),
                }]
            );
            let best = scores.best_scores_for_charts(&[key]).unwrap();
            assert_eq!(best.len(), 1);
            assert_eq!(finished.saved_best_score.as_deref(), best.first());
            assert_eq!(best[0].ex_score, 3);
            assert_eq!(best[0].double_option, double.score_bucket());
            assert_ne!(best[0].clear_type, "AssistEasy");
            assert_ne!(best[0].clear_type, "LightAssistEasy");
            let normal_key = ScoreKey { double_option: DoubleOptionScoreBucket::Off, ..key };
            assert!(scores.best_scores_for_charts(&[normal_key]).unwrap().is_empty());
        }
        let jobs = network.pending_ir_score_jobs(200, 10).unwrap();
        assert_eq!(jobs.len(), 4);
        for job in jobs {
            assert!(matches!(job.provider.as_str(), "bmz" | "bms-ir"));
            let payload: crate::ir::types::IrScoreSubmission =
                serde_json::from_str(&job.payload_json).unwrap();
            assert_eq!(payload.chart.mode, sp.as_str());
            assert_eq!(payload.rule.key_mode, sp.as_str());
            assert_eq!(payload.chart.notes.total, 1);
            assert_eq!(payload.result.notes, 2);
            crate::ir::bms_ir::ensure_score_payload_supported(&payload).unwrap();
        }
    }
}

/// 1ノーツをPGREAT、1ノーツを見逃した、FCではないASSIST EASY完走。
fn assist_easy_session(gauge: bmz_gameplay::gauge::GaugeState) -> GameSession {
    use bmz_core::judge::{Judge, TimingSide};
    use bmz_gameplay::judge::model::JudgementEvent;

    let mut session = session();
    Arc::get_mut(&mut session.chart).unwrap().metadata.source_format =
        bmz_chart::model::ChartSourceFormat::Bms;
    session.gauge = gauge;
    for (note, judge) in [(1, Judge::PGreat), (2, Judge::Poor)] {
        session.score.apply(&JudgementEvent {
            note_id: Some(NoteId(note)),
            lane: Lane::Key1,
            judge,
            side: TimingSide::Slow,
            delta: TimeUs(0),
            time: TimeUs(0),
            affects_score: true,
            advances_score: true,
        });
    }
    session
}

fn assist_easy_gauge() -> bmz_gameplay::gauge::GaugeState {
    let mut gauge =
        bmz_gameplay::gauge::GaugeState::new(bmz_core::clear::GaugeType::AssistEasy, 160.0, 1);
    gauge.set_initial_value(100.0);
    gauge
}

/// GASで上位ゲージがすべて落ち、ASSIST EASYだけが最終クリアゲージになった状態。
fn auto_shift_to_assist_easy_gauge() -> bmz_gameplay::gauge::GaugeState {
    let mut gauge = bmz_gameplay::gauge::GaugeState::new_auto_shift(160.0, 1);
    for gauge in &mut gauge.gauges {
        gauge.value = 0.0;
    }
    gauge
        .gauges
        .iter_mut()
        .find(|gauge| gauge.definition.gauge_type == bmz_core::clear::GaugeType::AssistEasy)
        .unwrap()
        .value = 100.0;
    gauge.selected = bmz_core::clear::GaugeType::AssistEasy;
    gauge
}

fn finish_with_all_providers(
    score_db: &mut ScoreDatabase,
    network_db: &mut NetworkDatabase,
    paths: &ProfilePaths,
    session: &GameSession,
    played_at: i64,
) -> FinishedPlaySession {
    finish_session_result(
        score_db,
        network_db,
        FinishSessionResultRequest {
            ir_privacy: None,
            profile_paths: paths,
            replay_config: &ReplayConfig {
                auto_save: false,
                slot_rules: crate::config::profile_config::default_slot_rules(),
            },
            ir_config: &all_ir_providers(),
            session,
            source_ln_profile: ChartLnProfile::from_chart(&session.chart),
            chart_length_ms: None,
            play_duration_ms: None,
            played_at,
            applied_arrange: &AppliedArrange::default(),
            target_ex_score: None,
            score_key: score_key(session),
            practice_mode: false,
            finish_mode: FinishResultMode::Normal,
        },
    )
    .unwrap()
}

fn assert_assist_easy_gauge_play_is_saved_and_submitted(label: &str, session: GameSession) {
    let root = make_temp_dir(label);
    let paths = profile_paths(&root);
    let mut score_db = open_score_db();
    let mut network_db = open_network_db();

    let finished =
        finish_with_all_providers(&mut score_db, &mut network_db, &paths, &session, 1_700_000_200);

    assert_eq!(finished.result.clear_type, ClearType::LightAssistEasy, "{label}");
    assert_eq!(finished.summary.clear_type, ClearType::LightAssistEasy, "{label}");
    assert!(finished.score_data_changed, "{label}");
    assert!(finished.stored.score_history_id > 0, "{label}");
    let best = score_db.best_scores_for_charts(&[score_key(&session)]).unwrap().pop().unwrap();
    assert_eq!(best.clear_type, "LightAssistEasy", "{label}");
    assert_eq!(best.gauge_type, "AssistEasy", "{label}");
    assert_eq!(best.ex_score, 2, "{label}");
    assert_eq!(best.play_count, 1, "{label}");
    assert_eq!(best.clear_count, 1, "{label}");
    let history = score_db.recent_history(10, 0).unwrap();
    assert_eq!(history.len(), 1, "{label}");
    let assist_mask: u32 = score_db
        .conn()
        .query_row("SELECT assist_mask FROM score_history", [], |row| row.get(0))
        .unwrap();
    assert_eq!(assist_mask, 0, "{label}: no-effect EXTRA NOTE must remain eligible for backfill");
    assert_eq!(history[0].clear_type, "LightAssistEasy", "{label}");
    assert_eq!(history[0].ex_score, 2, "{label}");
    let stats = score_db.player_stats().unwrap();
    assert_eq!((stats.play_count, stats.clear_count), (1, 1), "{label}");

    assert_eq!(finished.summary.ir_queued_jobs, 3, "{label}");
    let jobs = network_db.pending_ir_score_jobs(1_700_000_200, 10).unwrap();
    let mut providers: Vec<_> = jobs.iter().map(|job| job.provider.as_str()).collect();
    providers.sort_unstable();
    assert_eq!(providers, ["bms-ir", "bmz", "rian-ir"], "{label}");
    for job in &jobs {
        let payload: crate::ir::types::IrScoreSubmission =
            serde_json::from_str(&job.payload_json).unwrap();
        assert_eq!(payload.result.clear, "LightAssistEasy", "{label}");
        assert_eq!(payload.rule.gauge, "AssistEasy", "{label}");
        assert!(!payload.play_options.contains_key("assist_mask"), "{label}");
        if job.provider == "bms-ir" {
            crate::ir::bms_ir::ensure_score_payload_supported(&payload).unwrap();
        }
    }

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn assist_easy_gauge_play_saves_numeric_score_and_enqueues_every_ir() {
    assert_assist_easy_gauge_play_is_saved_and_submitted(
        "finish-assist-easy-gauge",
        assist_easy_session(assist_easy_gauge()),
    );
}

#[test]
fn assist_easy_equal_damage_preserves_lamp_and_ir_for_direct_and_gas_clear() {
    use bmz_core::{clear::GaugeType, judge::Judge, key_mode::RuleKeyMode};
    use bmz_gameplay::gauge::{GaugeAutoShiftMode, GaugeProperty, GaugeRules, GaugeState};
    for (label, mode) in [
        ("finish-harder-assist-easy", GaugeAutoShiftMode::Off),
        ("finish-harder-gas-assist-easy", GaugeAutoShiftMode::BestClear),
    ] {
        let mut gauge = GaugeState::for_play(
            GaugeType::AssistEasy,
            mode,
            160.0,
            2,
            GaugeRules {
                property: GaugeProperty::SevenKeys,
                rule_mode: bmz_gameplay::rule::RuleMode::Beatoraja,
                key_mode: RuleKeyMode::K7,
                legacy_beatoraja_gauge: false,
                assist_easy_equal_damage: true,
                legacy_course: None,
            },
        );
        for g in &mut gauge.gauges {
            g.value = if g.definition.gauge_type == GaugeType::AssistEasy { 100.0 } else { 0.0 };
        }
        gauge.apply_judge(Judge::Poor, 1.0);
        assert_eq!(gauge.result_gauge().value, 95.5);
        assert_assist_easy_gauge_play_is_saved_and_submitted(label, assist_easy_session(gauge));
    }
}

#[test]
fn replay_comparison_results_switch_without_saving_or_submitting_either_rule() {
    use bmz_gameplay::replay::ReplayPlayer;
    use bmz_gameplay::rule::RuleMode;
    use bmz_gameplay::session::RuleComparison;

    let paths = profile_paths(&make_temp_dir("replay-comparison"));
    let mut score = open_score_db();
    let mut network = open_network_db();
    let mut primary = session();
    primary.rule_mode = RuleMode::Dx;
    primary.replay_player = Some(ReplayPlayer::default());
    let mut other = session();
    other.replay_player = Some(ReplayPlayer::default());
    primary.comparisons.push(RuleComparison::new(other));
    let mut finished =
        finish_with_all_providers(&mut score, &mut network, &paths, &primary, 1_700_000_200);

    assert!(finished.replay_playback);
    assert!(!finished.score_data_changed);
    assert!(finished.cycle_displayed_rule(0));
    assert_eq!(finished.comparison().unwrap().rule, RuleMode::Beatoraja);
    assert_eq!(finished.displayed_summary().score_history_id, 0);
    assert!(finished.cycle_displayed_rule(0));
    assert!(finished.comparison().is_none());
    assert_eq!(finished.displayed_summary().score_history_id, 0);
    assert!(finished.stored.replay_path.is_empty());
    assert!(finished.stored.slot_paths.iter().all(Option::is_none));
    assert!(score.recent_history(10, 0).unwrap().is_empty());
    assert_eq!(score.player_stats().unwrap().play_count, 0);
    assert!(network.pending_ir_score_jobs(1_700_000_200, 10).unwrap().is_empty());
    std::fs::remove_dir_all(paths.root_dir).unwrap();
}

fn finish_comparison_play(session: &mut GameSession, press: Option<TimeUs>) {
    if let Some(time) = press {
        session.conditional.pending_inputs.push(bmz_core::input::InputEvent {
            lane: Lane::Key1,
            kind: InputKind::Press,
            time,
            source: InputSource::Human,
            device_kind: InputDeviceKind::Keyboard,
            scratch_direction: None,
        });
    }
    let end = TimeUs(session.chart.end_time.0 + bmz_gameplay::session::SESSION_END_MARGIN_US + 1);
    session.audio_clock.pause_at(end);
    bmz_gameplay::session::advance_session_frame(
        session,
        &mut bmz_audio::queue::ScheduledSoundQueue::new(),
    );
    assert_eq!(session.state, PlayState::Finished);
}

fn saved_primary_replay(live: &GameSession) -> crate::storage::replay::ReplayFile {
    use crate::storage::replay::{load_replay, save_replay};

    let root = tempfile::tempdir().unwrap();
    let finished = finish_with_all_providers(
        &mut open_score_db(),
        &mut open_network_db(),
        &profile_paths(root.path()),
        live,
        1_700_000_200,
    );
    let path = root.path().join("saved.bmzreplay");
    save_replay(&path, finished.stored.pending_replay.as_ref().unwrap()).unwrap();
    let replay = load_replay(&path).unwrap();
    assert_eq!(replay.rule_mode, Some(live.rule_mode));
    replay
}

#[test]
fn lr2_replay_preserves_a_late_comparison_bad_outside_the_primary_input_stream() {
    use crate::config::profile_config::ProfileConfig;
    use crate::screens::play_session::{PlaySessionOptions, build_game_session};

    let mut chart = chart();
    chart.metadata.source_format = bmz_chart::model::ChartSourceFormat::Bms;
    chart.lane_notes[Lane::Key1.index()][0].time = TimeUs(1_000_000);
    chart.end_time = TimeUs(1_000_000);
    // An earlier note the primary hits: OpenLR2 saves no play without a GOOD or better.
    let earlier = NoteEvent {
        id: NoteId(2),
        lane: Lane::Key2,
        time: TimeUs(500_000),
        ..chart.lane_notes[Lane::Key1.index()][0].clone()
    };
    chart.lane_notes[Lane::Key2.index()].push(earlier);
    chart.total_notes = 2;
    let chart = Arc::new(chart);
    let mut profile = ProfileConfig::new_default("test", "Test", 1);
    profile.play.rule_mode = RuleMode::Lr2;
    profile.play.additional_rules = vec![RuleMode::Beatoraja];
    let options = PlaySessionOptions {
        rule_mode: RuleMode::Lr2,
        gauge_override: Some(GaugeType::Normal),
        compare_rules: true,
        ..Default::default()
    };
    let mut live = build_game_session(chart.clone(), &profile, options.clone());
    live.conditional.pending_inputs.push(bmz_core::input::InputEvent {
        lane: Lane::Key2,
        kind: InputKind::Press,
        time: TimeUs(500_000),
        source: InputSource::Human,
        device_kind: InputDeviceKind::Keyboard,
        scratch_direction: None,
    });
    live.audio_clock.pause_at(TimeUs(500_000));
    bmz_gameplay::session::advance_session_frame(
        &mut live,
        &mut bmz_audio::queue::ScheduledSoundQueue::new(),
    );
    assert_eq!(live.score.judges.fast_pgreat + live.score.judges.slow_pgreat, 1);
    live.audio_clock.pause_at(TimeUs(1_201_000));
    bmz_gameplay::session::advance_session_frame(
        &mut live,
        &mut bmz_audio::queue::ScheduledSoundQueue::new(),
    );
    assert!(live.scoring_closed_at.is_some());
    assert!(live.comparisons[0].session.scoring_closed_at.is_none());
    finish_comparison_play(&mut live, Some(TimeUs(1_205_000)));
    assert_eq!(live.comparisons[0].session.score.judges.slow_bad, 1);

    let saved = saved_primary_replay(&live);
    assert_eq!(saved.events.len(), 1);
    assert_eq!(saved.events[0].lane, Lane::Key2);
    assert_eq!(saved.events, live.replay_recorder.events);
    assert_eq!(saved.post_settlement_events.len(), 1);
    assert_eq!(saved.post_settlement_events, live.replay_recorder.post_settlement_events);
    let mut player = saved.player();
    let polled = player.poll_until(TimeUs(3_000_000));
    assert_eq!(polled.iter().map(|input| input.lane).collect::<Vec<_>>(), [Lane::Key2]);
    assert_eq!(player.next_post_settlement_index, 0);
    // The player above has given its inputs away.
    let mut replay = build_game_session(
        chart,
        &profile,
        PlaySessionOptions { replay_player: Some(saved.player()), ..options },
    );
    finish_comparison_play(&mut replay, None);
    assert_eq!(replay.score.ghost, live.score.ghost);
    assert_eq!(replay.comparisons[0].session.score.judges.slow_bad, 1);
}

#[test]
fn dx_replays_preserve_configured_judge_window_rates_for_lr2_comparisons() {
    use crate::config::profile_config::{AssistOptionConfig, ProfileConfig};
    use crate::screens::play_session::{PlaySessionOptions, build_game_session};

    let mut profile = ProfileConfig::new_default("test", "Test", 1);
    profile.play.rule_mode = RuleMode::Dx;
    profile.play.additional_rules = vec![RuleMode::Lr2];
    for (rate, compare_live) in [(50, true), (50, false), (100, true)] {
        let assist = AssistOptionConfig {
            expand_judge: true,
            key_pgreat_rate: rate,
            key_great_rate: 100,
            scratch_pgreat_rate: 100,
            scratch_great_rate: 100,
            ..Default::default()
        };
        let mut chart = chart();
        chart.metadata.source_format = bmz_chart::model::ChartSourceFormat::Bms;
        chart.lane_notes[Lane::Key1.index()][0].time = TimeUs(1_000_000);
        chart.end_time = TimeUs(1_000_000);
        let assist_runtime = crate::assist::apply_chart_assists(&mut chart, assist, 0);
        assert!(assist_runtime.score_update_enabled());
        let chart = Arc::new(chart);
        let mut live = build_game_session(
            chart.clone(),
            &profile,
            PlaySessionOptions {
                assist,
                assist_runtime,
                compare_rules: compare_live,
                ..Default::default()
            },
        );
        // 12 ms is inside DX's fixed PGREAT and LR2's normal 18 ms, outside LR2's 50% window.
        finish_comparison_play(&mut live, Some(TimeUs(1_012_000)));
        assert_eq!(live.score.ex_score(), 2);
        let expected = if rate == 50 { 1 } else { 2 };
        if compare_live {
            assert_eq!(live.comparisons[0].session.score.ex_score(), expected);
        }

        let saved = saved_primary_replay(&live);
        assert_eq!(saved.judge_window_rates, Some(Default::default()));
        assert_eq!(saved.configured_judge_window_rates.is_some(), rate != 100);
        let mut replay = build_game_session(
            chart,
            &profile,
            PlaySessionOptions {
                replay_player: Some(saved.player()),
                compare_rules: true,
                ..Default::default()
            },
        );
        finish_comparison_play(&mut replay, None);
        assert_eq!(replay.score.ex_score(), live.score.ex_score());
        assert_eq!(replay.comparisons[0].session.score.ex_score(), expected);
    }
}

#[test]
fn lr2_replays_preserve_assist_easy_equal_damage_for_beatoraja_comparisons() {
    use crate::config::profile_config::ProfileConfig;
    use crate::screens::play_session::{PlaySessionOptions, build_game_session};

    let mut chart = chart();
    chart.metadata.source_format = bmz_chart::model::ChartSourceFormat::Bms;
    chart.metadata.total = Some(88.0);
    chart.lane_notes[Lane::Key1.index()][0].time = TimeUs(1_000_000);
    let second = NoteEvent {
        id: NoteId(2),
        time: TimeUs(2_000_000),
        ..chart.lane_notes[Lane::Key1.index()][0].clone()
    };
    chart.lane_notes[Lane::Key1.index()].push(second);
    chart.total_notes = 2;
    chart.end_time = TimeUs(2_000_000);
    let chart = Arc::new(chart);

    let mut profile = ProfileConfig::new_default("test", "Test", 1);
    profile.play.rule_mode = RuleMode::Lr2;
    profile.play.additional_rules = vec![RuleMode::Beatoraja];
    let result = |session: &GameSession| {
        let result = play_result_from_session(session);
        (result.gauge_value, result.clear_type)
    };
    for (enabled, compare_live) in [(true, true), (true, false), (false, true)] {
        profile.play.assist_easy_equal_damage = enabled;
        let options = PlaySessionOptions {
            rule_mode: RuleMode::Lr2,
            gauge_override: Some(GaugeType::AssistEasy),
            compare_rules: compare_live,
            ..Default::default()
        };
        let mut live = build_game_session(chart.clone(), &profile, options.clone());
        finish_comparison_play(&mut live, Some(TimeUs(1_000_000)));
        assert_eq!(result(&live), (68.0, ClearType::LightAssistEasy));
        let expected =
            if enabled { (59.5, ClearType::Failed) } else { (61.0, ClearType::LightAssistEasy) };
        assert_eq!(live.comparisons.len(), usize::from(compare_live));
        if compare_live {
            assert_eq!(result(&live.comparisons[0].session), expected);
        }

        let saved = saved_primary_replay(&live);
        assert_eq!(saved.assist_easy_equal_damage, enabled);
        profile.play.assist_easy_equal_damage = !enabled;
        let mut replay = build_game_session(
            chart.clone(),
            &profile,
            PlaySessionOptions {
                replay_player: Some(saved.player()),
                compare_rules: true,
                ..options
            },
        );
        finish_comparison_play(&mut replay, None);
        assert_eq!(result(&replay), result(&live));
        assert_eq!(result(&replay.comparisons[0].session), expected);
    }
}

#[test]
fn lr2_cross_rule_comparisons_never_persist_in_either_direction() {
    use bmz_gameplay::rule::RuleMode;
    use bmz_gameplay::session::RuleComparison;

    for (primary_rule, comparison_rule) in
        [(RuleMode::Lr2, RuleMode::Beatoraja), (RuleMode::Beatoraja, RuleMode::Lr2)]
    {
        let root = tempfile::tempdir().unwrap();
        let paths = profile_paths(root.path());
        let mut score = open_score_db();
        let mut network = open_network_db();
        let mut primary = assist_easy_session(assist_easy_gauge());
        primary.rule_mode = primary_rule;
        let mut other = session();
        other.rule_mode = comparison_rule;
        primary.comparisons.push(RuleComparison::new(other));
        let mut finished =
            finish_with_all_providers(&mut score, &mut network, &paths, &primary, 1_700_000_200);
        assert!(finished.cycle_displayed_rule(0));
        assert_eq!(finished.comparison().unwrap().rule, comparison_rule);
        assert_eq!(finished.displayed_summary().score_history_id, 0);
        assert_eq!(score.player_stats().unwrap().play_count, 1);
        assert_eq!(score.recent_history(10, 0).unwrap().len(), 1);
        let key = score_key(&primary);
        assert_eq!(score.best_scores_for_charts(&[key]).unwrap().len(), 1);
        assert!(
            score
                .best_scores_for_charts(&[key.with_rule_mode(comparison_rule)])
                .unwrap()
                .is_empty()
        );
        let jobs = network.pending_ir_score_jobs(1_700_000_200, 10).unwrap();
        assert_eq!(jobs.is_empty(), primary_rule == RuleMode::Lr2);
        for job in jobs {
            let payload: crate::ir::types::IrScoreSubmission =
                serde_json::from_str(&job.payload_json).unwrap();
            assert_eq!(payload.rule.rule_mode, primary_rule.as_str());
        }
    }
}

#[test]
fn compared_rules_only_store_and_submit_the_primary_attempt() {
    use bmz_gameplay::rule::RuleMode;
    use bmz_gameplay::session::RuleComparison;
    let paths = profile_paths(&make_temp_dir("primary-only"));
    let mut score = open_score_db();
    let mut network = open_network_db();
    let mut primary = assist_easy_session(assist_easy_gauge());
    primary.rule_mode = RuleMode::Dx;
    primary.comparisons.push(RuleComparison::new(session()));
    let mut finished =
        finish_with_all_providers(&mut score, &mut network, &paths, &primary, 1_700_000_200);
    assert_eq!(finished.comparisons.len(), 1);
    assert!(finished.cycle_displayed_rule(0));
    assert_eq!(finished.display_index, 1);
    assert_eq!(finished.comparison().unwrap().rule, RuleMode::Beatoraja);
    assert_eq!(finished.displayed_summary().score_history_id, 0);
    assert!(finished.displayed_summary().previous_best_ex_score.is_none());
    let history = score.recent_history(10, 0).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(score.player_stats().unwrap().play_count, 1);
    assert!(
        score
            .best_scores_for_charts(&[score_key(&primary).with_rule_mode(RuleMode::Beatoraja)])
            .unwrap()
            .is_empty()
    );
    let jobs = network.pending_ir_score_jobs(1_700_000_200, 10).unwrap();
    assert_eq!(jobs.len(), 2);
    for job in jobs {
        assert_ne!(job.provider, "bms-ir");
        let payload: crate::ir::types::IrScoreSubmission =
            serde_json::from_str(&job.payload_json).unwrap();
        assert_eq!(payload.rule.rule_mode, "Dx");
    }
    let prior = assist_easy_session(assist_easy_gauge());
    let baseline =
        finish_with_all_providers(&mut score, &mut network, &paths, &prior, 1_700_000_201);
    let mut next = finish_session_result(
        &mut score,
        &mut network,
        FinishSessionResultRequest {
            ir_privacy: None,
            profile_paths: &paths,
            replay_config: &ReplayConfig {
                auto_save: true,
                slot_rules: [crate::config::profile_config::ReplaySlotRule::Always; 4],
            },
            ir_config: &all_ir_providers(),
            session: &primary,
            source_ln_profile: ChartLnProfile::from_chart(&primary.chart),
            chart_length_ms: None,
            play_duration_ms: None,
            played_at: 1_700_000_202,
            applied_arrange: &AppliedArrange::default(),
            target_ex_score: Some(12),
            score_key: score_key(&primary),
            practice_mode: false,
            finish_mode: FinishResultMode::Normal,
        },
    )
    .unwrap();
    assert_eq!(next.comparisons[0].summary.target_ex_score, Some(12));
    let target = crate::select_options::ResolvedTarget::new("Rival", 17);
    next.set_result_target(Default::default(), Some(&target));
    let other = &next.comparisons[0].summary;
    assert_eq!(other.previous_best_ex_score, Some(baseline.summary.ex_score));
    assert_eq!(other.previous_best_max_combo, Some(baseline.summary.max_combo));
    assert_eq!(other.previous_best_bp, Some(baseline.summary.bp));
    assert_eq!(other.previous_best_clear_type, Some(baseline.summary.clear_type));
    assert_eq!(other.effective_target_name.as_deref(), Some("Rival"));
    assert_eq!(other.target_ex_score, Some(17));
    assert_eq!(other.saved_replay_slots, [true; 4]);
    assert_eq!(other.replay_slots, next.summary.replay_slots);
    assert_eq!(other.saved_replay_slots, next.summary.saved_replay_slots);
    assert_eq!(score.player_stats().unwrap().play_count, 3);
    std::fs::remove_dir_all(paths.root_dir).unwrap();
}

#[test]
fn extra_notes_without_an_effect_save_and_submit_like_off() {
    let mut session = assist_easy_session(assist_easy_gauge());
    let config = crate::config::profile_config::AssistOptionConfig {
        extra_note_depth: 1,
        ..Default::default()
    };
    let chart = Arc::make_mut(&mut session.chart);
    chart.bgm_events.clear();
    let mut runtime = crate::assist::apply_chart_assists(chart, config, 0);
    assert!(crate::assist::apply_extra_note_assist(chart, config, &mut runtime, false).is_none());
    assert_eq!(runtime.level, bmz_gameplay::session::AssistLevel::None);
    assert_eq!(crate::assist::recorded_mask(runtime), 0);
    session.assist = runtime;
    assert_assist_easy_gauge_play_is_saved_and_submitted("extra-note-no-effect", session);
}

#[test]
fn extra_notes_with_an_effect_keep_clear_only_for_clear_and_forced_failure() {
    for failed in [false, true] {
        let root = make_temp_dir("extra-note-effective");
        let paths = profile_paths(&root);
        let mut score_db = open_score_db();
        let mut network_db = open_network_db();
        let mut session = assist_easy_session(assist_easy_gauge());
        let config = crate::config::profile_config::AssistOptionConfig {
            extra_note_depth: 1,
            ..Default::default()
        };
        let chart = Arc::make_mut(&mut session.chart);
        chart.bgm_events.push(bmz_chart::model::SoundEvent {
            time: chart.lane_notes[Lane::Key1.index()][0].time,
            tick: ChartTick(0),
            sub_tick: 0,
            sound: bmz_core::ids::SoundId(1),
        });
        let mut runtime = crate::assist::apply_chart_assists(chart, config, 0);
        assert!(
            crate::assist::apply_extra_note_assist(chart, config, &mut runtime, false).is_some()
        );
        session.assist = runtime;
        if failed {
            session.state = PlayState::Failed;
        }
        let finished = finish_with_all_providers(
            &mut score_db,
            &mut network_db,
            &paths,
            &session,
            1_700_000_400,
        );
        let best = score_db.best_scores_for_charts(&[score_key(&session)]).unwrap().pop().unwrap();
        assert_eq!(best.clear_type, if failed { "Failed" } else { "AssistEasy" });
        assert_eq!(best.play_count, 1);
        assert_eq!(best.ex_score, 0);
        assert_eq!(finished.stored.score_history_id, 0);
        assert_eq!(finished.summary.ir_queued_jobs, 0);
        assert!(score_db.recent_history(10, 0).unwrap().is_empty());
        assert!(finished.stored.replay_path.is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn auto_shift_to_assist_easy_saves_numeric_score_and_enqueues_every_ir() {
    assert_assist_easy_gauge_play_is_saved_and_submitted(
        "finish-gas-assist-easy",
        assist_easy_session(auto_shift_to_assist_easy_gauge()),
    );
}

#[test]
fn effective_assist_with_assist_easy_gauge_stays_clear_only_without_ir() {
    for (level, mask, lamp) in [
        (
            bmz_gameplay::session::AssistLevel::LightAssist,
            crate::assist::BPM_GUIDE_MASK,
            "LightAssistEasy",
        ),
        (
            bmz_gameplay::session::AssistLevel::Assist,
            crate::assist::EXPAND_JUDGE_MASK,
            "AssistEasy",
        ),
    ] {
        let root = make_temp_dir("finish-assist-easy-effective-assist");
        let paths = profile_paths(&root);
        let mut score_db = open_score_db();
        let mut network_db = open_network_db();
        let mut session = assist_easy_session(assist_easy_gauge());
        session.assist.level = level;
        session.assist.configured_mask = mask;
        session.assist.effective_mask = mask;

        let finished = finish_with_all_providers(
            &mut score_db,
            &mut network_db,
            &paths,
            &session,
            1_700_000_300,
        );

        assert_eq!(finished.result.clear_type.as_str(), lamp, "{level:?}");
        assert_eq!(finished.stored.score_history_id, 0, "{level:?}");
        let best = score_db.best_scores_for_charts(&[score_key(&session)]).unwrap().pop().unwrap();
        assert_eq!(best.clear_type, lamp, "{level:?}");
        assert_eq!(best.ex_score, 0, "{level:?}");
        assert_eq!((best.play_count, best.clear_count), (1, 1), "{level:?}");
        assert!(score_db.recent_history(10, 0).unwrap().is_empty(), "{level:?}");
        assert_eq!(finished.summary.ir_queued_jobs, 0, "{level:?}");
        assert!(network_db.pending_ir_score_jobs(1_700_000_300, 10).unwrap().is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn assist_easy_gauge_lamp_ranks_between_assist_and_easy() {
    let root = make_temp_dir("finish-assist-easy-rank");
    let paths = profile_paths(&root);
    let mut score_db = open_score_db();
    let mut network_db = open_network_db();

    // 旧実装でASSIST EASYゲージから保存されたAssistEasyランプは上書きで改善される。
    let mut assisted = assist_easy_session(assist_easy_gauge());
    assisted.assist.level = bmz_gameplay::session::AssistLevel::Assist;
    assisted.assist.configured_mask = crate::assist::EXPAND_JUDGE_MASK;
    finish_with_all_providers(&mut score_db, &mut network_db, &paths, &assisted, 1_700_000_400);
    let session = assist_easy_session(assist_easy_gauge());
    finish_with_all_providers(&mut score_db, &mut network_db, &paths, &session, 1_700_000_401);
    let best = score_db.best_scores_for_charts(&[score_key(&session)]).unwrap().pop().unwrap();
    assert_eq!(best.clear_type, "LightAssistEasy");

    // Easyランプは後からのASSIST EASYクリアで下がらない。
    let mut easy_gauge =
        bmz_gameplay::gauge::GaugeState::new(bmz_core::clear::GaugeType::Easy, 160.0, 1);
    easy_gauge.set_initial_value(100.0);
    let easy = assist_easy_session(easy_gauge);
    finish_with_all_providers(&mut score_db, &mut network_db, &paths, &easy, 1_700_000_402);
    finish_with_all_providers(&mut score_db, &mut network_db, &paths, &session, 1_700_000_403);
    let best = score_db.best_scores_for_charts(&[score_key(&session)]).unwrap().pop().unwrap();
    assert_eq!(best.clear_type, "Easy");
    assert_eq!(best.play_count, 4);
    assert_eq!(best.clear_count, 4);
    let stats = score_db.player_stats().unwrap();
    assert_eq!((stats.play_count, stats.clear_count), (4, 4));

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn complete_song_policy_skips_manually_stopped_play() {
    for (manually_stopped, expected_jobs) in [(false, 1), (true, 0)] {
        let root = make_temp_dir("finish-ir-complete-song");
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
        let mut network_db = open_network_db();
        let replay_config = ReplayConfig {
            auto_save: false,
            slot_rules: crate::config::profile_config::default_slot_rules(),
        };
        let ir_config = IrConfig {
            primary_provider: "bmz-official".to_string(),
            providers: vec![IrProviderConfig {
                provider: "bmz-official".to_string(),
                provider_key: "bmz-official".to_string(),
                base_url: String::new(),
                enabled: true,
                account_display_name: "Player".to_string(),
                account_id: "account-1".to_string(),
                send_policy: crate::config::profile_config::IrSendPolicyConfig::CompleteSong,
                role: Default::default(),
                last_login_at: None,
                last_success_at: None,
            }],
            ..IrConfig::default()
        };
        let mut session = session();
        if manually_stopped {
            // Esc 中断と同じく、ゲージを残したまま Failed で止める。
            session.state = PlayState::Failed;
            session.manually_stopped = true;
        }
        assert!(session.gauge.result_gauge().value > 0.0);

        let finished = finish_session_result(
            &mut score_db,
            &mut network_db,
            FinishSessionResultRequest {
                ir_privacy: None,
                profile_paths: &paths,
                replay_config: &replay_config,
                ir_config: &ir_config,
                session: &session,
                source_ln_profile: ChartLnProfile::from_chart(&session.chart),
                chart_length_ms: None,
                play_duration_ms: None,
                played_at: 1_700_000_120,
                applied_arrange: &AppliedArrange::default(),
                target_ex_score: None,
                score_key: score_key(&session),
                practice_mode: false,
                finish_mode: FinishResultMode::Normal,
            },
        )
        .unwrap();

        assert_eq!(
            finished.summary.ir_queued_jobs, expected_jobs,
            "manually_stopped={manually_stopped}"
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}

/// A 7K LR2 play with one PGREAT that OpenLR2 would have had the same way.
fn lr2_submit_session() -> GameSession {
    let mut session = session();
    let chart = Arc::make_mut(&mut session.chart);
    chart.metadata.source_format = bmz_chart::model::ChartSourceFormat::Bms;
    chart.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7);
    session.rule_mode = bmz_gameplay::rule::RuleMode::Lr2;
    session.score.judges.fast_pgreat = 1;
    session.score.past_notes = 1;
    session.score.max_combo = 1;
    session.state = PlayState::Finished;
    session
}

#[test]
fn lr2_scores_are_queued_only_after_a_login_that_accepts_them() {
    use crate::ir::bms_ir::{BmsIrCapabilities, RankingSession};
    use crate::screens::play_session::Lr2PlacementOrigin;

    let root = tempfile::tempdir().unwrap();
    let paths = profile_paths(root.path());
    let session = lr2_submit_session();
    // The login cache is shared by the whole process, so this test has its own player.
    let player_id = 7_700_001;
    let mut config = all_ir_providers();
    for provider in &mut config.providers {
        if crate::ir::bms_ir::is_bms_ir_config(provider) {
            provider.account_id = player_id.to_string();
        }
    }
    let base_url =
        reqwest::Url::parse(&config.providers[2].base_url).expect("BMS-IR has a fixed URL");
    let applied =
        AppliedArrange { lr2_placement: Lr2PlacementOrigin::OpenLr2, ..Default::default() };
    let finish = |applied: &AppliedArrange, played_at| {
        let mut score_db = open_score_db();
        let mut network_db = open_network_db();
        let finished = finish_session_result(
            &mut score_db,
            &mut network_db,
            FinishSessionResultRequest {
                ir_privacy: None,
                profile_paths: &paths,
                replay_config: &ReplayConfig {
                    auto_save: false,
                    slot_rules: crate::config::profile_config::default_slot_rules(),
                },
                ir_config: &config,
                session: &session,
                source_ln_profile: ChartLnProfile::from_chart(&session.chart),
                chart_length_ms: None,
                play_duration_ms: None,
                played_at,
                applied_arrange: applied,
                target_ex_score: None,
                score_key: score_key(&session),
                practice_mode: false,
                finish_mode: FinishResultMode::Normal,
            },
        )
        .unwrap();
        let jobs = network_db.pending_ir_score_jobs(played_at, 10).unwrap();
        (finished, jobs)
    };

    // No login, then a server that does not take LR2 rule scores.
    for (step, played_at) in [1_700_000_000, 1_700_000_100].into_iter().enumerate() {
        if step == 1 {
            RankingSession::logged_in_with(&base_url, player_id, BmsIrCapabilities::default());
        }
        let (finished, jobs) = finish(&applied, played_at);
        assert!(finished.stored.score_history_id > 0);
        assert!(jobs.is_empty());
        assert_eq!(finished.summary.ir_queued_jobs, 0);
        assert!(finished.summary.ir_ineligible.is_empty());
    }

    RankingSession::logged_in_with(
        &base_url,
        player_id,
        BmsIrCapabilities { lr2_rule_submit: true, ..Default::default() },
    );
    let (finished, jobs) = finish(&applied, 1_700_000_200);
    assert_eq!(finished.summary.ir_queued_jobs, 1);
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].provider, "bms-ir");
    let payload: crate::ir::types::IrScoreSubmission =
        serde_json::from_str(&jobs[0].payload_json).unwrap();
    assert_eq!(payload.rule.rule_mode, "Lr2");
    assert_eq!(payload.play_options["g_battle"], serde_json::json!(false));
    assert_eq!(payload.play_options["constant_used"], serde_json::json!(false));
    assert_eq!(payload.play_options["freq_semitones"], serde_json::json!(0));
    assert_eq!(payload.play_options["gauge_auto_shift"], serde_json::json!("Off"));
    assert!(!payload.play_options.contains_key("seed"));
    assert!(!payload.play_options.contains_key("random_seed"));
    crate::ir::bms_ir::ensure_score_payload_supported(&payload).unwrap();

    // A refused play is recorded as ineligible, with its reason.
    let (finished, jobs) = finish(&AppliedArrange::default(), 1_700_000_300);
    assert!(jobs.is_empty());
    assert_eq!(finished.summary.ir_ineligible.len(), 1);
}

#[test]
fn lr2_payload_carries_the_lr2_seed_and_other_rules_keep_their_options() {
    use bmz_gameplay::rule::RuleMode;

    let applied = AppliedArrange {
        arrange: crate::select_options::ArrangeOption::Random,
        seed: Some(12_345),
        lr2_seed: Some(4_979),
        ..Default::default()
    };
    let payload = |rule_mode| {
        let mut session = lr2_submit_session();
        session.rule_mode = rule_mode;
        let snapshot =
            FinishSessionSnapshot::from_session(&session, ChartLnProfile::default(), &applied);
        play_score_submission(PlayScoreSubmissionRequest {
            snapshot: &snapshot,
            played_at: 1_700_000_000,
            score_key: score_key(&session),
            applied_arrange: &applied,
            source_ln_profile: ChartLnProfile::default(),
            finish_mode: FinishResultMode::Normal,
            chart_length_ms: None,
            play_duration_ms: None,
            device_type: InputDeviceKind::Keyboard,
            idempotency_key: "key".into(),
            replay_hash: None,
        })
    };

    let lr2 = payload(RuleMode::Lr2);
    assert_eq!(lr2.play_options["seed_scheme"], serde_json::json!("lr2"));
    assert_eq!(lr2.play_options["random_seed"], serde_json::json!("4979"));
    assert!(!lr2.play_options.contains_key("seed"));

    let other = payload(RuleMode::Beatoraja);
    assert_eq!(
        other.play_options["seed_scheme"],
        serde_json::json!(crate::storage::replay::SEED_SCHEME_BEATORAJA_24BIT_V1)
    );
    for key in ["freq_semitones", "constant_used", "g_battle", "gauge_auto_shift"] {
        assert!(!other.play_options.contains_key(key), "{key}");
    }
}

/// BMS-IR gets "normal" as the 2P option of a single play, whatever a DP left behind.
#[test]
fn an_lr2_single_play_is_sent_with_a_normal_2p_option() {
    use crate::select_options::ArrangeOption;

    let session = lr2_submit_session();
    let applied = AppliedArrange {
        arrange_2p: ArrangeOption::Mirror,
        lr2_placement: crate::screens::play_session::Lr2PlacementOrigin::OpenLr2,
        ..Default::default()
    };
    let snapshot =
        FinishSessionSnapshot::from_session(&session, ChartLnProfile::default(), &applied);
    let payload = play_score_submission(PlayScoreSubmissionRequest {
        snapshot: &snapshot,
        played_at: 1_700_000_000,
        score_key: score_key(&session),
        applied_arrange: &applied,
        source_ln_profile: ChartLnProfile::default(),
        finish_mode: FinishResultMode::Normal,
        chart_length_ms: None,
        play_duration_ms: None,
        device_type: InputDeviceKind::Keyboard,
        idempotency_key: "key".into(),
        replay_hash: None,
    });

    assert_eq!(payload.play_options["arrange_2p"], serde_json::json!("normal"));
    crate::ir::bms_ir::ensure_score_payload_supported(&payload).unwrap();
}

/// A submission built without asking the queueing gate still says what the play used.
#[test]
fn an_lr2_payload_shows_freq_and_constant_and_is_refused_by_itself() {
    let plain = AppliedArrange {
        lr2_placement: crate::screens::play_session::Lr2PlacementOrigin::OpenLr2,
        ..Default::default()
    };
    let check = crate::ir::bms_ir::ensure_score_payload_supported;
    let session = lr2_submit_session();
    let payload = lr2_submission(&session, &plain);
    assert_eq!(payload.play_options["freq_semitones"], serde_json::json!(0));
    assert_eq!(payload.play_options["constant_used"], serde_json::json!(false));
    check(&payload).unwrap();

    for semitones in [3, -3] {
        let applied = AppliedArrange { freq_semitones: semitones, ..plain.clone() };
        let payload = lr2_submission(&session, &applied);
        assert_eq!(payload.play_options["freq_semitones"], serde_json::json!(semitones));
        assert_eq!(check(&payload).unwrap_err().to_string(), "LR2 rule FREQ scores are not sent");
    }

    let mut constant = lr2_submit_session();
    constant.set_constant_enabled(true);
    constant.set_constant_enabled(false);
    let mut payload = lr2_submission(&constant, &plain);
    assert_eq!(payload.play_options["constant_used"], serde_json::json!(true));
    assert!(check(&payload).is_err());
    // Even with a clear that any play can have, the flag alone refuses it.
    payload.result.clear = "Normal".into();
    assert_eq!(check(&payload).unwrap_err().to_string(), "LR2 rule assisted scores are not sent");

    // The viewer's CONSTANT is not part of a replayed play.
    constant.replay_player = Some(bmz_gameplay::replay::ReplayPlayer::default());
    let payload = lr2_submission(&constant, &plain);
    assert_eq!(payload.play_options["constant_used"], serde_json::json!(false));
}

/// JUDGE AREA and MARK NOTE only draw: the play is sent without an assist.
#[test]
fn an_lr2_play_with_display_only_assists_is_sent() {
    use crate::config::profile_config::AssistOptionConfig;
    use crate::ir::bms_ir::{BmsIrCapabilities, RankingSession};

    let player_id = 7_700_002;
    let mut config = all_ir_providers();
    for provider in &mut config.providers {
        if crate::ir::bms_ir::is_bms_ir_config(provider) {
            provider.account_id = player_id.to_string();
        }
    }
    let base_url = reqwest::Url::parse(&config.providers[2].base_url).unwrap();
    RankingSession::logged_in_with(
        &base_url,
        player_id,
        BmsIrCapabilities { lr2_rule_submit: true, ..Default::default() },
    );
    let applied = AppliedArrange {
        lr2_placement: crate::screens::play_session::Lr2PlacementOrigin::OpenLr2,
        ..Default::default()
    };
    for (judge_area, mark_note, mask) in [(true, false, 4), (false, true, 16), (true, true, 20)] {
        let mut session = lr2_submit_session();
        let options = AssistOptionConfig { judge_area, mark_note, ..Default::default() };
        session.assist =
            crate::assist::apply_chart_assists(Arc::make_mut(&mut session.chart), options, 1);
        let root = tempfile::tempdir().unwrap();
        let mut score_db = open_score_db();
        let mut network_db = open_network_db();
        let finished = finish_session_result(
            &mut score_db,
            &mut network_db,
            FinishSessionResultRequest {
                ir_privacy: None,
                profile_paths: &profile_paths(root.path()),
                replay_config: &ReplayConfig {
                    auto_save: false,
                    slot_rules: crate::config::profile_config::default_slot_rules(),
                },
                ir_config: &config,
                session: &session,
                source_ln_profile: ChartLnProfile::from_chart(&session.chart),
                chart_length_ms: None,
                play_duration_ms: None,
                played_at: 1_700_000_000,
                applied_arrange: &applied,
                target_ex_score: None,
                score_key: score_key(&session),
                practice_mode: false,
                finish_mode: FinishResultMode::Normal,
            },
        )
        .unwrap();

        assert!(finished.summary.ir_ineligible.is_empty(), "{:?}", finished.summary.ir_ineligible);
        let jobs = network_db.pending_ir_score_jobs(1_700_000_000, 10).unwrap();
        assert_eq!(jobs.len(), 1, "mask {mask}");
        let payload: crate::ir::types::IrScoreSubmission =
            serde_json::from_str(&jobs[0].payload_json).unwrap();
        crate::ir::bms_ir::ensure_score_payload_supported(&payload).unwrap();
        assert!(!payload.play_options.contains_key("assist_mask"));
    }
}

fn finish_lr2(
    session: &GameSession,
    finish_mode: FinishResultMode,
) -> (FinishedPlaySession, ScoreDatabase) {
    let root = tempfile::tempdir().unwrap();
    let mut score_db = open_score_db();
    let finished = finish_session_result(
        &mut score_db,
        &mut open_network_db(),
        FinishSessionResultRequest {
            ir_privacy: None,
            profile_paths: &profile_paths(root.path()),
            replay_config: &ReplayConfig {
                auto_save: true,
                slot_rules: crate::config::profile_config::default_slot_rules(),
            },
            ir_config: &all_ir_providers(),
            session,
            source_ln_profile: ChartLnProfile::from_chart(&session.chart),
            chart_length_ms: None,
            play_duration_ms: None,
            played_at: 1_700_000_000,
            applied_arrange: &AppliedArrange::default(),
            target_ex_score: None,
            score_key: score_key(session),
            practice_mode: false,
            finish_mode,
        },
    )
    .unwrap();
    (finished, score_db)
}

/// AUTO SCRATCH over an empty lane is a normal play; over a mine alone it is saved as a clear
/// lamp only and not sent.
#[test]
fn an_lr2_auto_scratch_play_is_sent_only_when_the_scratch_lane_is_empty() {
    use crate::ir::bms_ir::{BmsIrCapabilities, RankingSession};

    let player_id = 7_700_003;
    let mut config = all_ir_providers();
    for provider in &mut config.providers {
        if crate::ir::bms_ir::is_bms_ir_config(provider) {
            provider.account_id = player_id.to_string();
        }
    }
    let base_url = reqwest::Url::parse(&config.providers[2].base_url).unwrap();
    RankingSession::logged_in_with(
        &base_url,
        player_id,
        BmsIrCapabilities { lr2_rule_submit: true, ..Default::default() },
    );
    let applied = AppliedArrange {
        lr2_placement: crate::screens::play_session::Lr2PlacementOrigin::OpenLr2,
        ..Default::default()
    };
    for scratch in [None, Some(NoteKind::Invisible), Some(NoteKind::Mine)] {
        let mut session = lr2_submit_session();
        let chart = Arc::make_mut(&mut session.chart);
        if let Some(kind) = scratch {
            let mut note = chart.lane_notes[Lane::Key1.index()][0].clone();
            note.id = NoteId(9);
            note.lane = Lane::Scratch;
            note.kind = kind;
            chart.lane_notes[Lane::Scratch.index()].push(note);
        }
        crate::assist::merge_auto_scratch_assist_level(
            &mut session.assist,
            chart,
            &[Lane::Scratch],
            session.rule_mode,
        );
        crate::assist::move_auto_scratch_notes_to_background(chart, &[Lane::Scratch]);
        session.auto_scratch_lanes[Lane::Scratch.index()] = true;

        let root = tempfile::tempdir().unwrap();
        let mut score_db = open_score_db();
        let mut network_db = open_network_db();
        let finished = finish_session_result(
            &mut score_db,
            &mut network_db,
            FinishSessionResultRequest {
                ir_privacy: None,
                profile_paths: &profile_paths(root.path()),
                replay_config: &ReplayConfig {
                    auto_save: false,
                    slot_rules: crate::config::profile_config::default_slot_rules(),
                },
                ir_config: &config,
                session: &session,
                source_ln_profile: ChartLnProfile::from_chart(&session.chart),
                chart_length_ms: None,
                play_duration_ms: None,
                played_at: 1_700_000_000,
                applied_arrange: &applied,
                target_ex_score: None,
                score_key: score_key(&session),
                practice_mode: false,
                finish_mode: FinishResultMode::Normal,
            },
        )
        .unwrap();
        let mine = scratch == Some(NoteKind::Mine);
        let jobs = network_db.pending_ir_score_jobs(1_700_000_000, 10).unwrap();
        assert_eq!(jobs.len(), usize::from(!mine), "{scratch:?}");
        assert_eq!(finished.summary.clear_type == ClearType::AssistEasy, mine, "{scratch:?}");
        assert_eq!(score_db.recent_history(10, 0).unwrap().is_empty(), mine, "{scratch:?}");
    }
}

/// A scratch mine of a branch counts for LR2's AUTO SCRATCH only once the branch is part of the
/// play: chosen, or left as the DEFAULT of a play that ended first.
#[test]
fn an_lr2_auto_scratch_play_counts_only_the_branches_it_played() {
    use crate::screens::play_session::{PlaySessionOptions, load_prepared_play_session_for_chart};
    use bmz_core::input::{InputDeviceKind, InputEvent, InputKind, InputSource};

    const MINE: &str = "#005D6:01\n";
    let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
    let mut boot = data.boot();
    boot.profile_config.play.rule_mode = bmz_gameplay::rule::RuleMode::Lr2;
    boot.profile_config.play.assist.auto_scratch = true;
    // (common rows, chosen branch, DEFAULT, second block, stop before the choice,
    //  assisted before the choice, assisted at the end)
    let cases = [
        ("", "", MINE, "", false, false, false),
        ("", MINE, "", "", false, false, true),
        ("#000D6:0001\n", "", "", "", false, true, true),
        // A common mine behind an undecided block counts once the block is decided.
        ("#005D6:01\n", "", "", "", false, false, true),
        ("", "", MINE, "", true, false, true),
        ("", "", "#005D6:00\n#00536:01\n", "", true, false, false),
        (
            "",
            "",
            "",
            "#CONDITIONAL 3\n#WHEN SCORE>=0\n#DEFAULT\n#005D6:01\n#ENDCONDITIONAL\n",
            false,
            false,
            false,
        ),
        (
            "",
            "",
            "",
            "#CONDITIONAL 3\n#WHEN SCORE>=0\n#005D6:01\n#DEFAULT\n#ENDCONDITIONAL\n",
            false,
            false,
            true,
        ),
    ];
    for (index, (common, chosen, default, second, stop, before, after)) in
        cases.into_iter().enumerate()
    {
        let path = data.paths.data_dir.join(format!("scratch{index}.bmc"));
        std::fs::write(
            &path,
            format!(
                "#BPM 120\n#TITLE {index}\n#WAV01 a.wav\n#00619:01\n{common}#CONDITIONAL 0.99\n\
                 #WHEN SCORE>=0\n#00211:01\n{chosen}#DEFAULT\n#00211:01\n{default}\
                 #ENDCONDITIONAL\n{second}"
            ),
        )
        .unwrap();
        let id =
            crate::storage::import::import_chart_file(&mut boot.library_db, &path, None, None, 100)
                .unwrap()
                .chart_id;
        let mut session = load_prepared_play_session_for_chart(
            &boot.library_db,
            id,
            &boot.profile_config,
            PlaySessionOptions { assist: boot.profile_config.play.assist, ..Default::default() },
        )
        .unwrap()
        .session;
        let advance = |session: &mut GameSession, at: i64| {
            session.audio_clock.pause_at(TimeUs(at));
            bmz_gameplay::session::advance_session_frame(
                session,
                &mut bmz_audio::queue::ScheduledSoundQueue::new(),
            );
        };
        let assisted = |session: &GameSession| session.result_assist().level == AssistLevel::Assist;
        advance(&mut session, 1_000_000);
        assert_eq!(assisted(&session), before, "before {index}");
        for (lane, at) in [(Lane::Key1, 4_000_000), (Lane::Key7, 12_000_000)] {
            session.conditional.pending_inputs.push(InputEvent {
                lane,
                kind: InputKind::Press,
                time: TimeUs(at),
                source: InputSource::Human,
                device_kind: InputDeviceKind::Keyboard,
                scratch_direction: None,
            });
        }
        if stop {
            session.manually_stopped = true;
            session.state = PlayState::Failed;
            advance(&mut session, 1_100_000);
        } else {
            for at in (2_000_000..=30_000_000).step_by(500_000) {
                advance(&mut session, at);
            }
        }
        assert_eq!(assisted(&session), after, "after {index}");
        if stop {
            continue;
        }
        assert_eq!(session.state, PlayState::Finished, "{index}");
        assert_eq!(session.score.ex_score(), 4, "{index}");
        let (finished, score_db) = finish_lr2(&session, FinishResultMode::Normal);
        let history = score_db.recent_history(10, 0).unwrap();
        let best = score_db.best_scores_for_charts(&[score_key(&session)]).unwrap().pop().unwrap();
        let expected = if after { (ClearType::AssistEasy, 0, 0) } else { (ClearType::Max, 1, 4) };
        assert_eq!(
            (finished.summary.clear_type, history.len(), best.ex_score),
            expected,
            "{index}"
        );
    }
}

#[test]
fn an_lr2_play_with_constant_is_saved_as_light_assist() {
    let mut session = lr2_submit_session();
    session.set_constant_enabled(true);
    session.set_constant_enabled(false);
    let (finished, score_db) = finish_lr2(&session, FinishResultMode::Normal);

    assert_eq!(finished.summary.clear_type, ClearType::LightAssistEasy);
    assert!(score_db.recent_history(10, 0).unwrap().is_empty());
    assert_eq!(finished.summary.ir_queued_jobs, 0);
    let best = score_db.best_scores_for_charts(&[score_key(&session)]).unwrap().pop().unwrap();
    assert_eq!(
        (best.clear_type.as_str(), best.play_count, best.ex_score),
        ("LightAssistEasy", 1, 0)
    );
}

#[test]
fn an_lr2_play_without_a_good_or_processed_note_leaves_no_record() {
    let mut bad_only = lr2_submit_session();
    bad_only.score.judges.fast_pgreat = 0;
    bad_only.score.judges.fast_bad = 1;
    let mut nothing = lr2_submit_session();
    nothing.score.past_notes = 0;
    for session in [&bad_only, &nothing] {
        let (finished, score_db) = finish_lr2(session, FinishResultMode::Normal);
        assert!(!finished.score_data_changed);
        assert!(finished.stored.score_history_id <= 0);
        assert!(score_db.recent_history(10, 0).unwrap().is_empty());
        assert!(score_db.best_scores_for_charts(&[score_key(session)]).unwrap().is_empty());
        assert_eq!(score_db.player_stats().unwrap().play_count, 0);
    }

    // One GOOD is enough, course stages are kept, and other rules are unchanged.
    let mut one_good = bad_only;
    one_good.score.judges.fast_good = 1;
    let (finished, _) = finish_lr2(&one_good, FinishResultMode::Normal);
    assert!(finished.stored.score_history_id > 0);
    one_good.score.judges.fast_good = 0;
    let (finished, _) = finish_lr2(&one_good, FinishResultMode::CourseStage);
    assert!(finished.stored.score_history_id > 0);
    one_good.rule_mode = bmz_gameplay::rule::RuleMode::Beatoraja;
    let (finished, _) = finish_lr2(&one_good, FinishResultMode::Normal);
    assert!(finished.stored.score_history_id > 0);
}

#[test]
fn a_closed_full_combo_keeps_one_lamp_and_is_still_closed() {
    let mut session = lr2_submit_session();
    session.state = PlayState::Failed;
    let (finished, score_db) = finish_lr2(&session, FinishResultMode::Normal);

    assert!(finished.closed);
    assert_eq!(finished.summary.clear_type, ClearType::FullCombo);
    assert_eq!(score_db.recent_history(1, 0).unwrap()[0].clear_type, "FullCombo");
    let applied = AppliedArrange::default();
    let snapshot =
        FinishSessionSnapshot::from_session(&session, ChartLnProfile::default(), &applied);
    assert_eq!(snapshot.result.clear_type, ClearType::FullCombo);
}

#[test]
fn constant_on_at_session_start_counts_as_used() {
    use crate::config::profile_config::ProfileConfig;
    use crate::screens::play_session::{PlaySessionOptions, build_game_session};

    let mut profile = ProfileConfig::new_default("test", "Test", 1);
    for on in [false, true] {
        profile.lane.constant_enabled = on;
        let built = build_game_session(Arc::new(chart()), &profile, PlaySessionOptions::default());
        assert_eq!(built.constant_used, on);
    }
}

/// The LR2 submission of a finished play, built as the queue builds it.
fn lr2_submission(
    session: &GameSession,
    applied: &AppliedArrange,
) -> crate::ir::types::IrScoreSubmission {
    let snapshot = FinishSessionSnapshot::from_session(session, ChartLnProfile::default(), applied);
    play_score_submission(PlayScoreSubmissionRequest {
        snapshot: &snapshot,
        played_at: 1_700_000_000,
        score_key: score_key(session),
        applied_arrange: applied,
        source_ln_profile: ChartLnProfile::default(),
        finish_mode: FinishResultMode::Normal,
        chart_length_ms: None,
        play_duration_ms: None,
        device_type: InputDeviceKind::Keyboard,
        idempotency_key: "key".into(),
        replay_hash: None,
    })
}

#[test]
fn an_lr2_course_stage_with_constant_makes_the_course_assisted() {
    let mut session = lr2_submit_session();
    session.set_constant_enabled(true);
    session.set_constant_enabled(false);
    let (finished, score_db) = finish_lr2(&session, FinishResultMode::CourseStage);

    // The course stage keeps the assisted result; its summary only shows the combo lamps.
    assert_eq!(finished.result.clear_type, ClearType::LightAssistEasy);
    assert_eq!(finished.summary.clear_type, ClearType::NoPlay);
    assert_eq!(finished.summary.ir_queued_jobs, 0);
    let best = score_db.best_scores_for_charts(&[score_key(&session)]).unwrap().pop().unwrap();
    assert_eq!((best.play_count, best.ex_score), (1, 0));

    // Without CONSTANT the same stage keeps its numeric score.
    let plain = lr2_submit_session();
    let (finished, score_db) = finish_lr2(&plain, FinishResultMode::CourseStage);
    assert_ne!(finished.result.clear_type, ClearType::LightAssistEasy);
    let best = score_db.best_scores_for_charts(&[score_key(&plain)]).unwrap().pop().unwrap();
    assert!(best.ex_score > 0);
}

#[test]
fn an_lr2_submission_without_a_seed_omits_seed_and_scheme() {
    // A beatoraja seed on the arrangement is never sent as an LR2 seed.
    let applied = AppliedArrange { seed: Some(12_345), ..Default::default() };
    let payload = lr2_submission(&lr2_submit_session(), &applied);

    for key in ["seed", "random_seed", "seed_scheme"] {
        assert!(!payload.play_options.contains_key(key), "{key}");
    }
}

#[test]
fn ex_hard_and_assist_easy_lamps_are_mapped_and_the_gauge_is_final() {
    use bmz_core::clear::GaugeType;

    // Both notes are processed but the combo is broken, so the gauge decides the clear.
    let broken_combo = |gauge_type| {
        let mut session = lr2_submit_session();
        session.scored_total_notes = 2;
        session.score.past_notes = 2;
        let mut gauge = bmz_gameplay::gauge::GaugeState::new(gauge_type, 160.0, 2);
        gauge.set_initial_value(100.0);
        session.gauge = gauge;
        session
    };

    let ex_hard = broken_combo(GaugeType::ExHard);
    let payload = lr2_submission(&ex_hard, &AppliedArrange::default());
    assert_eq!((payload.result.clear.as_str(), payload.rule.gauge.as_str()), ("ExHard", "ExHard"));
    let sent = crate::ir::bms_ir::score_as_sent(&payload);
    assert_eq!((sent.result.clear.as_str(), sent.rule.gauge.as_str()), ("Hard", "ExHard"));

    let assist_easy = broken_combo(GaugeType::AssistEasy);
    let payload = lr2_submission(&assist_easy, &AppliedArrange::default());
    assert_eq!(
        (payload.result.clear.as_str(), payload.rule.gauge.as_str()),
        ("LightAssistEasy", "AssistEasy")
    );
    assert_eq!(crate::ir::bms_ir::score_as_sent(&payload).result.clear, "Failed");

    // GAS ended on ASSIST EASY: the gauge sent is the final one, not the one the play started with.
    let mut shifted = lr2_submit_session();
    shifted.scored_total_notes = 2;
    shifted.score.past_notes = 2;
    shifted.gauge = auto_shift_to_assist_easy_gauge();
    let snapshot = FinishSessionSnapshot::from_session(
        &shifted,
        ChartLnProfile::default(),
        &AppliedArrange::default(),
    );
    assert_ne!(snapshot.start_gauge, GaugeType::AssistEasy);
    let payload = lr2_submission(&shifted, &AppliedArrange::default());
    assert_eq!(payload.rule.gauge, "AssistEasy");
    assert_eq!(crate::ir::bms_ir::score_as_sent(&payload).result.clear, "Failed");
}

#[test]
fn other_rules_submissions_are_unchanged() {
    use bmz_gameplay::rule::RuleMode;

    let applied = AppliedArrange {
        arrange: crate::select_options::ArrangeOption::Random,
        seed: Some(12_345),
        lr2_seed: Some(4_979),
        ..Default::default()
    };
    let expected_keys = [
        "applied_double_option",
        "arrange_1p",
        "arrange_2p",
        "device_type",
        "double_option",
        "kaleid",
        "option",
        "random_seed",
        "rule_mode",
        "seed",
        "seed_scheme",
        "source_kind",
    ];
    for rule_mode in [RuleMode::Beatoraja, RuleMode::Lr2Oraja, RuleMode::Dx] {
        let mut session = lr2_submit_session();
        session.rule_mode = rule_mode;
        let payload = lr2_submission(&session, &applied);

        let mut keys: Vec<&str> = payload.play_options.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys, expected_keys, "{rule_mode:?}");
        assert_eq!(
            payload.play_options["seed_scheme"],
            serde_json::json!(crate::storage::replay::SEED_SCHEME_BEATORAJA_24BIT_V1),
            "{rule_mode:?}"
        );
        assert_eq!(payload.play_options["seed"], serde_json::json!("12345"), "{rule_mode:?}");
    }
}

#[test]
fn gauge_auto_shift_names_match_the_wire_form() {
    use bmz_gameplay::gauge::GaugeAutoShiftMode;

    for (mode, name) in [
        (GaugeAutoShiftMode::Off, "Off"),
        (GaugeAutoShiftMode::Continue, "Continue"),
        (GaugeAutoShiftMode::HardToGroove, "HardToGroove"),
        (GaugeAutoShiftMode::BestClear, "BestClear"),
        (GaugeAutoShiftMode::SelectToUnder, "SelectToUnder"),
    ] {
        let mut session = lr2_submit_session();
        session.gauge.auto_shift_mode = mode;
        let payload = lr2_submission(&session, &AppliedArrange::default());
        assert_eq!(payload.play_options["gauge_auto_shift"], serde_json::json!(name));
    }
}

#[test]
fn a_five_or_seven_key_g_battle_play_sends_g_battle_true() {
    use crate::select_options::SessionMode;

    for key_mode in [KeyMode::K5, KeyMode::K7] {
        let mut session = lr2_submit_session();
        Arc::make_mut(&mut session.chart).metadata.key_modes =
            bmz_core::key_mode::PlayKeyModes::from_import(key_mode);
        session.session_mode_index =
            crate::skin_extension::session_mode_index(SessionMode::GBattle) as u8;
        let payload = lr2_submission(&session, &AppliedArrange::default());

        assert_eq!(payload.play_options["g_battle"], serde_json::json!(true), "{key_mode:?}");
        crate::ir::bms_ir::ensure_score_payload_supported(&payload).unwrap();
    }
}

#[test]
fn saved_replay_preserves_two_lr2_repolls_at_one_conventional_scoring_time() {
    use bmz_core::input::{InputEvent, ScratchDirection};

    use crate::config::profile_config::ProfileConfig;
    use crate::screens::play_session::{PlaySessionOptions, build_game_session};

    let mut chart = chart();
    chart.metadata.source_format = bmz_chart::model::ChartSourceFormat::Bms;
    chart.end_time = TimeUs(1_001_100);
    chart.lane_notes[Lane::Key1.index()][0].time = chart.end_time;
    let tap = chart.lane_notes[Lane::Key1.index()][0].clone();
    for (id, time) in [(2, 999_000), (3, 1_000_000)] {
        chart.lane_notes[Lane::Scratch.index()].push(NoteEvent {
            id: NoteId(id),
            lane: Lane::Scratch,
            time: TimeUs(time),
            ..tap.clone()
        });
    }
    chart.total_notes = 3;
    let chart = Arc::new(chart);
    let mut profile = ProfileConfig::new_default("test", "Test", 1);
    profile.play.rule_mode = RuleMode::Beatoraja;
    profile.play.additional_rules = vec![RuleMode::Lr2];
    let options = PlaySessionOptions {
        rule_mode: RuleMode::Beatoraja,
        gauge_override: Some(GaugeType::Normal),
        compare_rules: true,
        ..Default::default()
    };
    let mut live = build_game_session(chart.clone(), &profile, options.clone());
    live.offsets.input_offset_us = -5_000;
    for (lane, direction, time, at) in [
        (Lane::Key1, None, 1_001_100, 1_006_300),
        (Lane::Scratch, Some(ScratchDirection::Up), 999_100, 1_006_700),
        (Lane::Scratch, Some(ScratchDirection::Down), 999_500, 1_007_000),
    ] {
        live.conditional.pending_inputs.push(InputEvent {
            lane,
            kind: InputKind::Press,
            time: TimeUs(time),
            source: InputSource::Human,
            device_kind: InputDeviceKind::Keyboard,
            scratch_direction: direction,
        });
        live.audio_clock.pause_at(TimeUs(at));
        bmz_gameplay::session::advance_session_frame(
            &mut live,
            &mut bmz_audio::queue::ScheduledSoundQueue::new(),
        );
    }
    finish_comparison_play(&mut live, None);
    assert_eq!(live.comparisons[0].session.score.ex_score(), 6);
    let saved = saved_primary_replay(&live);
    assert_eq!(saved.late_batch_starts, [2]);
    assert_eq!(saved.input_grace.len(), 2);
    assert_eq!(saved.input_grace, live.replay_recorder.input_grace);
    assert_eq!(saved.events, live.replay_recorder.events);
    assert_eq!(saved.events[1].applied_after, Some(TimeUs(1_001_100)));
    assert_eq!(saved.events[2].applied_after, saved.events[1].applied_after);
    let mut replay = build_game_session(
        chart,
        &profile,
        PlaySessionOptions { replay_player: Some(saved.player()), ..options },
    );
    finish_comparison_play(&mut replay, None);
    assert_eq!(replay.score.ghost, live.score.ghost);
    assert_eq!(replay.comparisons[0].session.score.ex_score(), 6);
    assert_eq!(replay.comparisons[0].session.gauge, live.comparisons[0].session.gauge);
}

#[test]
fn saved_lr2_repoll_keeps_grace_on_the_reordered_late_edge() {
    use crate::config::profile_config::ProfileConfig;
    use crate::screens::play_session::{PlaySessionOptions, build_game_session};
    use bmz_core::input::InputEvent;

    let mut chart = chart();
    chart.metadata.source_format = bmz_chart::model::ChartSourceFormat::Bms;
    chart.end_time = TimeUs(1_000_000);
    chart.lane_notes[Lane::Key1.index()][0].time = chart.end_time;
    let chart = Arc::new(chart);
    let mut profile = ProfileConfig::new_default("test", "Test", 1);
    profile.play.rule_mode = RuleMode::Lr2;
    profile.play.additional_rules = vec![RuleMode::Beatoraja];
    for compare_rules in [true, false] {
        let options = PlaySessionOptions {
            rule_mode: RuleMode::Lr2,
            gauge_override: Some(GaugeType::Normal),
            compare_rules,
            ..Default::default()
        };
        let mut live = build_game_session(chart.clone(), &profile, options.clone());
        live.offsets.input_offset_us = -5_000;
        for (lane, time, at) in
            [(Lane::Key1, 1_000_800, 1_006_000), (Lane::Key2, 1_000_500, 1_006_500)]
        {
            live.conditional.pending_inputs.push(InputEvent {
                lane,
                kind: InputKind::Press,
                time: TimeUs(time),
                source: InputSource::Human,
                device_kind: InputDeviceKind::Keyboard,
                scratch_direction: None,
            });
            live.audio_clock.pause_at(TimeUs(at));
            bmz_gameplay::session::advance_session_frame(
                &mut live,
                &mut bmz_audio::queue::ScheduledSoundQueue::new(),
            );
        }
        finish_comparison_play(&mut live, None);
        assert_eq!(live.replay_recorder.events[0].applied_after, None);
        assert_eq!(live.replay_recorder.events[1].applied_after, Some(TimeUs(1_000_000)));
        let saved = saved_primary_replay(&live);
        assert_eq!(saved.input_grace.len(), 1);
        assert_eq!(saved.input_grace[0].time, TimeUs(998_000));
        for grace in &saved.input_grace {
            assert_eq!(saved.events[grace.input_count].lane, Lane::Key2);
        }
        let mut replay = build_game_session(
            chart.clone(),
            &profile,
            PlaySessionOptions { replay_player: Some(saved.player()), ..options },
        );
        finish_comparison_play(&mut replay, None);
        assert_eq!(replay.score.ghost, live.score.ghost);
        if compare_rules {
            assert_eq!(
                replay.comparisons[0].session.score.ghost,
                live.comparisons[0].session.score.ghost
            );
        }
    }
}

#[test]
fn lr2_course_stage_replay_keeps_its_course_gauge_as_a_single_song() {
    use crate::config::profile_config::ProfileConfig;
    use crate::screens::play_session::{Lr2CourseGauge, PlaySessionOptions, build_game_session};
    use bmz_gameplay::gauge::LegacyCourseType;

    let mut chart = chart();
    chart.metadata.source_format = bmz_chart::model::ChartSourceFormat::Bms;
    chart.lane_notes[Lane::Key1.index()][0].time = TimeUs(1_000_000);
    chart.end_time = TimeUs(1_000_000);
    let chart = Arc::new(chart);
    let mut profile = ProfileConfig::new_default("test", "Test", 1);
    profile.play.rule_mode = RuleMode::Lr2;
    profile.play.additional_rules = vec![RuleMode::Beatoraja];

    for (course, kind, gauge) in [
        (LegacyCourseType::Grade, "grade", GaugeType::Normal),
        (LegacyCourseType::Other, "other", GaugeType::Easy),
    ] {
        let mut live = build_game_session(
            chart.clone(),
            &profile,
            PlaySessionOptions {
                lr2_course: Some(Lr2CourseGauge { course, gauge }),
                ..Default::default()
            },
        );
        finish_comparison_play(&mut live, Some(TimeUs(1_000_000)));
        let saved = saved_primary_replay(&live);
        assert_eq!(saved.lr2_course_gauge.as_deref(), Some(kind));
        assert_eq!(saved.recorded_gauge_type(), Some(gauge));

        let options = |rule_mode| {
            let mut start = crate::screens::play_start::PlayStartOptions::default();
            crate::screens::play_start::apply_replay(&mut start, &saved).unwrap();
            let mut options = crate::screens::play_start::play_session_options_from_start(
                &Default::default(),
                start,
            );
            options.rule_mode = rule_mode;
            options
        };
        let mut replay = build_game_session(chart.clone(), &profile, options(RuleMode::Lr2));
        assert_eq!(replay.gauge.legacy_course, Some(course));
        assert_eq!(replay.gauge.selected, gauge);
        assert_eq!(replay.gauge.current().legacy_hp, Some(100.0));
        // The course gauge belongs to LR2: another rule scores the single gauge.
        let comparison = &replay.comparisons[0].session.gauge;
        assert_eq!(comparison.legacy_course, None);
        assert_eq!(comparison.selected, gauge);
        finish_comparison_play(&mut replay, None);
        assert_eq!(replay.gauge.current().value, live.gauge.current().value);

        // With LR2 as the comparison rule of the same recording.
        let mut beatoraja = profile.clone();
        beatoraja.play.rule_mode = RuleMode::Beatoraja;
        beatoraja.play.additional_rules = vec![RuleMode::Lr2];
        let mut file = saved.clone();
        file.rule_mode = Some(RuleMode::Beatoraja);
        let compared = build_game_session(
            chart.clone(),
            &beatoraja,
            PlaySessionOptions {
                replay_player: Some(file.player()),
                gauge_override: Some(gauge),
                replay_gauge: Some(gauge),
                compare_rules: true,
                ..Default::default()
            },
        );
        assert_eq!(compared.gauge.legacy_course, None);
        assert_eq!(compared.comparisons[0].session.gauge.legacy_course, Some(course));

        // A value written by another program leaves the replay readable.
        let mut unknown = saved.clone();
        unknown.lr2_course_gauge = Some("unknown".to_string());
        assert_eq!(unknown.player().recorded_lr2_course, None);
    }

    // A single play records no course.
    let mut live = build_game_session(chart, &profile, Default::default());
    finish_comparison_play(&mut live, Some(TimeUs(1_000_000)));
    assert_eq!(saved_primary_replay(&live).lr2_course_gauge, None);
}

/// An LR2 grade stage: NORMAL with gauge auto shift CONTINUE.
fn finished_lr2_grade_stage(
    chart: PlayableChart,
    inputs: &[(Lane, InputKind, i64)],
    mines: &[(i64, f64)],
) -> (FinishedPlaySession, GameSession, crate::screens::course_session::ActiveCourseSession) {
    let start = crate::screens::play_start::PlayStartOptions {
        gauge: Some(crate::config::profile_config::GaugeTypeConfig::Normal),
        gauge_auto_shift: crate::config::profile_config::GaugeAutoShiftConfig::Continue,
        ..Default::default()
    };
    finished_lr2_stage(
        chart,
        inputs,
        mines,
        bmz_core::course::CourseClassConstraint::Grade,
        start,
        2,
    )
}

/// Plays `inputs` on an LR2 course stage, finishes it, and puts it first in a
/// course of `stages` stages.
fn finished_lr2_stage(
    mut chart: PlayableChart,
    inputs: &[(Lane, InputKind, i64)],
    mines: &[(i64, f64)],
    class: bmz_core::course::CourseClassConstraint,
    mut start: crate::screens::play_start::PlayStartOptions,
    stages: usize,
) -> (FinishedPlaySession, GameSession, crate::screens::course_session::ActiveCourseSession) {
    use crate::config::profile_config::ProfileConfig;
    use crate::screens::play_session::build_game_session;
    use bmz_gameplay::rule::RuleMode;

    chart.metadata.key_modes =
        bmz_core::key_mode::PlayKeyModes::from_import(bmz_core::lane::KeyMode::K7);
    // A last mine that no input reaches: LR2 judges a press on a lane with no
    // objects left as a POOR.
    let end = chart.end_time.0;
    chart.lane_notes[Lane::Key2.index()] = mines
        .iter()
        .copied()
        .chain([(end - 100_000, 0.0)])
        .zip(1000..)
        .map(|((time, damage), id)| NoteEvent {
            id: NoteId(id),
            lane: Lane::Key2,
            kind: NoteKind::Mine,
            tick: ChartTick(bmz_chart::timing::us_to_ticks(time, 120.0)),
            sub_tick: 0,
            time: TimeUs(time),
            sound: None,
            layered_sounds: Vec::new(),
            damage: Some(damage),
        })
        .collect();
    let events = inputs
        .iter()
        .map(|&(lane, kind, time)| bmz_core::replay::ReplayEvent {
            applied_after: None,
            lane,
            kind,
            time: TimeUs(time),
            device_kind: Default::default(),
            scratch_direction: None,
        })
        .collect();
    let mut replay = crate::storage::replay::ReplayFile::new(
        [1; 32],
        1,
        None,
        crate::select_options::ArrangeOption::Normal,
        None,
        None,
        events,
    );
    replay.rule_mode = Some(RuleMode::Lr2);
    replay.judge_revision = crate::storage::replay::REPLAY_JUDGE_REVISION;
    // A replay takes its recorded branches: the first one, for a dynamic chart.
    if chart.metadata.conditional.is_some() {
        replay = replay.with_branch_decisions(Some(vec![bmz_core::replay::BranchDecision {
            block: 0,
            branch: 0,
            time: TimeUs(1),
        }]));
    }

    let mut profile = ProfileConfig::new_default("default", "Default", 1);
    profile.play.rule_mode = RuleMode::Lr2;
    // The replay only supplies the inputs; the play is that of `start`.
    let mut replayed = crate::screens::play_start::PlayStartOptions::default();
    crate::screens::play_start::apply_replay(&mut replayed, &replay).unwrap();
    crate::screens::play_start::apply_course_constraints(
        &mut start,
        &bmz_core::course::CourseConstraints { class, ..Default::default() },
    );
    let defaults = Default::default();
    let mut options = crate::screens::play_start::play_session_options_from_start(&defaults, start);
    options.replay_player =
        crate::screens::play_start::play_session_options_from_start(&defaults, replayed)
            .replay_player;
    let mut session = build_game_session(Arc::new(chart), &profile, options);
    let mut queue = bmz_audio::queue::ScheduledSoundQueue::new();
    for time in (0..=end + 2_000_000).step_by(16_000) {
        session.audio_clock.pause_at(TimeUs(time));
        bmz_gameplay::session::advance_session_frame(&mut session, &mut queue);
    }
    // Auto shift plays on; without it a dead gauge closes the play.
    if session.state != PlayState::Failed {
        session.state = PlayState::Finished;
    } else {
        assert!(!session.gauge.auto_shift);
    }

    let root = make_temp_dir("lr2-course-progress");
    let finished = finish_with_all_providers(
        &mut open_score_db(),
        &mut open_network_db(),
        &profile_paths(&root),
        &session,
        1_700_000_000,
    );
    let mut course =
        crate::screens::course_session::tests::make_partial_session(stages, Vec::new());
    course.rule_mode = RuleMode::Lr2;
    course.course_total_notes = session.chart.total_notes;
    course.current_index = 1;
    course.entry_start_options = vec![Default::default(); stages];
    course.entry_results.push(crate::screens::course_session::CourseEntryResult {
        chart_id: 1,
        finished: finished.clone(),
    });
    (finished, session, course)
}

fn key1_note(id: u32, time: i64) -> NoteEvent {
    NoteEvent {
        id: NoteId(id),
        lane: Lane::Key1,
        kind: NoteKind::Tap,
        tick: ChartTick(bmz_chart::timing::us_to_ticks(time, 120.0)),
        sub_tick: 0,
        time: TimeUs(time),
        sound: None,
        layered_sounds: Vec::new(),
        damage: None,
    }
}

#[test]
fn lr2_course_stops_on_a_dead_gauge_even_on_a_full_combo() {
    // 100 GOODs, then an empty POOR and a PGREAT on the last note.
    let mut notes: Vec<_> =
        (0..100).map(|i| key1_note(i + 1, 1_000_000 + i64::from(i) * 250_000)).collect();
    notes.push(key1_note(101, 28_000_000));
    let mut inputs =
        vec![(Lane::Key2, InputKind::Press, 400_000), (Lane::Key2, InputKind::Release, 600_000)];
    for note in &notes[..100] {
        inputs.push((Lane::Key1, InputKind::Press, note.time.0 + 70_000));
        inputs.push((Lane::Key1, InputKind::Release, note.time.0 + 110_000));
    }
    inputs.extend([
        (Lane::Key2, InputKind::Press, 26_400_000),
        (Lane::Key2, InputKind::Release, 26_600_000),
        (Lane::Key1, InputKind::Press, 27_500_000),
        (Lane::Key1, InputKind::Release, 27_540_000),
        (Lane::Key1, InputKind::Press, 28_000_000),
    ]);
    let mut chart = chart();
    chart.lane_notes[Lane::Key1.index()] = notes;
    chart.total_notes = 101;
    chart.end_time = TimeUs(29_000_000);

    let (finished, session, course) =
        finished_lr2_grade_stage(chart, &inputs, &[(500_000, 50.0), (26_500_000, 51.0)]);

    let judges = &session.score.judges;
    assert_eq!(judges.fast_good + judges.slow_good, 100);
    // LR2 counts a hit mine here too.
    assert_eq!(judges.fast_empty_poor + judges.slow_empty_poor, 3);
    assert_eq!(judges.fast_pgreat + judges.slow_pgreat, 1);
    assert!(session.gauge.gauges.iter().all(|gauge| gauge.legacy_hp == Some(0.0)));
    // The stage keeps its full combo.
    assert_eq!(finished.result.clear_type, ClearType::FullCombo);
    assert!(finished.ends_course());
    assert!(course.next_stage_start().is_none());
    let result = course.into_result();
    assert_eq!((result.played_entries, result.total_entries), (1, 2));
    assert_eq!(result.final_clear_type, ClearType::Failed);
    assert!(result.course_failed && !result.course_clear);
}

#[test]
fn lr2_course_goes_on_at_exactly_hp_two() {
    // A mine leaves GROOVE at exactly 2. With a second note, an early press on
    // it then takes the gauge below 2.
    for (early_press, hp, goes_on) in [(false, 2.0, true), (true, 0.0, false)] {
        let mut chart = chart();
        chart.lane_notes[Lane::Key1.index()] = vec![key1_note(1, 1_000_000)];
        chart.total_notes = 1;
        chart.end_time = TimeUs(6_000_000);
        let mut inputs = vec![
            (Lane::Key1, InputKind::Press, 1_000_000),
            (Lane::Key1, InputKind::Release, 1_040_000),
            (Lane::Key2, InputKind::Press, 1_900_000),
            (Lane::Key2, InputKind::Release, 2_200_000),
        ];
        if early_press {
            chart.lane_notes[Lane::Key1.index()].push(key1_note(2, 5_000_000));
            chart.total_notes = 2;
            inputs.extend([
                (Lane::Key1, InputKind::Press, 4_500_000),
                (Lane::Key1, InputKind::Release, 4_540_000),
                (Lane::Key1, InputKind::Press, 5_000_000),
            ]);
        }

        let (finished, session, course) =
            finished_lr2_grade_stage(chart, &inputs, &[(2_000_000, 98.0)]);

        assert_eq!(session.gauge.current().legacy_hp, Some(hp), "{early_press}");
        // Only PGREATs: the stage is a full combo either way.
        assert!(
            matches!(finished.result.clear_type, ClearType::FullCombo | ClearType::Max),
            "{early_press}: {:?}",
            finished.result.clear_type
        );
        assert_eq!(!finished.ends_course(), goes_on, "{early_press}");
        assert_eq!(course.next_stage_start().is_some(), goes_on, "{early_press}");
    }
}

#[test]
fn lr2_course_best_clear_judges_the_last_stage_with_its_floor() {
    use crate::config::profile_config::{
        BottomShiftableGaugeConfig as Floor, GaugeAutoShiftConfig, GaugeTypeConfig,
    };

    // 59 POORs and a PGREAT leave only EASY.
    let mut chart = chart();
    chart.lane_notes[Lane::Key1.index()] =
        (0..60).map(|i| key1_note(i + 1, 1_000_000 + i64::from(i) * 250_000)).collect();
    chart.total_notes = 60;
    chart.end_time = TimeUs(18_000_000);
    let inputs = [(Lane::Key1, InputKind::Press, 15_750_000)];

    for selected in [GaugeTypeConfig::Easy, GaugeTypeConfig::AssistEasy] {
        for (floor, gauge, clear) in [
            (Floor::Normal, GaugeType::Normal, ClearType::Failed),
            (Floor::Easy, GaugeType::Easy, ClearType::Easy),
        ] {
            for stages in [2, 1] {
                let label = format!("{selected:?} {floor:?} of {stages}");
                let start = crate::screens::play_start::PlayStartOptions {
                    gauge: Some(selected),
                    gauge_auto_shift: GaugeAutoShiftConfig::BestClear,
                    bottom_shiftable_gauge: floor,
                    ..Default::default()
                };
                let (finished, session, course) = finished_lr2_stage(
                    chart.clone(),
                    &inputs,
                    &[],
                    bmz_core::course::CourseClassConstraint::None,
                    start,
                    stages,
                );

                let easy = session
                    .gauge
                    .gauges
                    .iter()
                    .find(|gauge| gauge.definition.gauge_type == GaugeType::Easy)
                    .and_then(|gauge| gauge.legacy_hp)
                    .unwrap();
                assert!((easy - 15.96).abs() < 0.01, "{label}: {easy}");
                assert_eq!(session.gauge.selected, gauge, "{label}");
                assert_eq!(finished.result.gauge_type, gauge, "{label}");
                assert_eq!(finished.result.clear_type, clear, "{label}");
                if stages == 2 {
                    let goes_on = clear != ClearType::Failed;
                    assert_eq!(course.next_stage_start().is_some(), goes_on, "{label}");
                } else {
                    assert_eq!(course.into_result().final_clear_type, clear, "{label}");
                }
            }
        }
    }
}

#[test]
fn lr2_course_stage_without_notes_keeps_the_exact_hp() {
    use bmz_core::course::CourseClassConstraint;

    let start = || crate::screens::play_start::PlayStartOptions {
        gauge: Some(crate::config::profile_config::GaugeTypeConfig::Normal),
        ..Default::default()
    };
    // PGREAT, a missed note, then a mine that leaves GROOVE just at or above 2.
    for (damage, hp, clear) in
        [(96.0, 2.0, ClearType::Failed), (95.999999999, 2.000000001, ClearType::Normal)]
    {
        let mut first = chart();
        first.lane_notes[Lane::Key1.index()] =
            vec![key1_note(1, 1_000_000), key1_note(2, 1_500_000)];
        first.total_notes = 2;
        first.end_time = TimeUs(3_000_000);
        let inputs = [
            (Lane::Key1, InputKind::Press, 1_000_000),
            (Lane::Key1, InputKind::Release, 1_040_000),
            (Lane::Key2, InputKind::Press, 1_900_000),
        ];
        let mut bgm_only = chart();
        bgm_only.lane_notes[Lane::Key1.index()] = Vec::new();
        bgm_only.total_notes = 0;
        bgm_only.end_time = TimeUs(3_000_000);

        // The stage without notes as the last one, then as a middle one.
        for stages in [2, 3] {
            let (_, _, mut course) = finished_lr2_stage(
                first.clone(),
                &inputs,
                &[(2_000_000, damage)],
                CourseClassConstraint::None,
                start(),
                stages,
            );
            let (_, _, options) = course.next_stage_start().unwrap();
            let (finished, _, _) = finished_lr2_stage(
                bgm_only.clone(),
                &[],
                &[],
                CourseClassConstraint::None,
                options,
                stages,
            );
            course
                .entry_results
                .push(crate::screens::course_session::CourseEntryResult { chart_id: 2, finished });
            course.current_index = 2;

            if stages == 2 {
                assert_eq!(course.into_result().final_clear_type, clear, "{hp}");
            } else {
                let (_, _, options) = course.next_stage_start().unwrap();
                let groove = options
                    .initial_gauge_values
                    .unwrap()
                    .into_iter()
                    .find(|value| value.gauge_type == GaugeType::Normal)
                    .unwrap();
                assert!((groove.legacy_hp.unwrap() - hp).abs() < 1e-12, "{hp}: {groove:?}");
            }
        }
    }
}

#[test]
fn lr2_course_fails_on_poors_that_a_branch_brings_to_an_empty_last_stage() {
    use std::io::Write;

    // Sixty notes, only in the branch that an empty chart's RATE of 100 takes.
    let mut file = tempfile::NamedTempFile::new().unwrap();
    let measures: String =
        (1..=4).map(|measure| format!("#00{measure}11:{}\n", "01".repeat(15))).collect();
    write!(
        file,
        "#BPM 120\n#WAV01 a.wav\n#CONDITIONAL 0\n#WHEN RATE==100\n{measures}#DEFAULT\n#ENDCONDITIONAL\n"
    )
    .unwrap();
    let chart = bmz_chart::import::import_chart(file.path(), Some(1), false).unwrap().chart;
    assert_eq!(chart.total_notes, 0);
    let mut chart = chart;
    chart.end_time = TimeUs(12_000_000);

    let start = crate::screens::play_start::PlayStartOptions {
        gauge: Some(crate::config::profile_config::GaugeTypeConfig::Normal),
        ..Default::default()
    };
    let (finished, session, course) = finished_lr2_stage(
        chart,
        &[(Lane::Key1, InputKind::Press, 2_000_000)],
        &[],
        bmz_core::course::CourseClassConstraint::None,
        start,
        1,
    );

    assert_eq!(session.scored_total_notes, 60);
    let judges = &session.score.judges;
    assert_eq!(judges.fast_pgreat + judges.slow_pgreat, 1);
    assert_eq!(judges.fast_poor + judges.slow_poor, 59);
    assert_eq!(finished.result.gauge_value, 0.0);
    assert_eq!(course.into_result().final_clear_type, ClearType::Failed);
}
