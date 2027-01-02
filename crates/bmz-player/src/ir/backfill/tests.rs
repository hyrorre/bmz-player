use crate::config::profile_config::{IrConfig, IrProviderConfig};
use crate::ir::download::{IR_SCORE_DOWNLOAD_SOURCE, import_ir_score_entries};
use crate::ir::types::{IrJudgePayload, IrJudgeSidePayload, IrOwnScoreHistoryEntry};
use crate::storage::library_db::{ChartImportRecord, LibraryDatabase};
use crate::storage::migration::{LIBRARY_MIGRATIONS, SCORE_MIGRATIONS};
use crate::storage::score_db::{ScoreDatabase, ScoreRecord};
use bmz_chart::hash::compute_chart_identity;
use bmz_chart::model::{ChartMetadata, PlayableChart};
use bmz_core::time::TimeUs;
use rusqlite::Connection;

use super::*;
use crate::storage::common::configure_connection;
use crate::storage::migration::{NETWORK_MIGRATIONS, run_migrations};
use crate::storage::network_db::NewIrScoreSubmission;

fn test_network_db() -> NetworkDatabase {
    let mut connection = Connection::open_in_memory().unwrap();
    configure_connection(&connection).unwrap();
    run_migrations(&mut connection, NETWORK_MIGRATIONS).unwrap();
    NetworkDatabase::from_connection(connection)
}

fn test_score_db() -> ScoreDatabase {
    let mut connection = Connection::open_in_memory().unwrap();
    configure_connection(&connection).unwrap();
    run_migrations(&mut connection, SCORE_MIGRATIONS).unwrap();
    ScoreDatabase::from_connection(connection)
}

fn test_library_db() -> LibraryDatabase {
    let mut connection = Connection::open_in_memory().unwrap();
    configure_connection(&connection).unwrap();
    run_migrations(&mut connection, LIBRARY_MIGRATIONS).unwrap();
    LibraryDatabase::from_connection(connection)
}

pub(crate) fn test_playable_chart(title: &str) -> PlayableChart {
    PlayableChart {
        identity: compute_chart_identity(title.as_bytes()),
        metadata: ChartMetadata { title: title.to_string(), ..Default::default() },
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
        bga_asset_by_bmp_key: Default::default(),
        bar_lines: Vec::new(),
        sounds: Vec::new(),
        bga_assets: Vec::new(),
        total_notes: 12,
        end_time: TimeUs(10_000_000),
    }
}

fn imported_score_entry(chart_sha256: [u8; 32]) -> IrOwnScoreHistoryEntry {
    IrOwnScoreHistoryEntry {
        auto_scratch_scoring: None,
        score_id: "remote-score".to_string(),
        idempotency_key: None,
        chart_sha256: crate::storage::common::hash_to_hex(&chart_sha256),
        clear: "Hard".to_string(),
        ex_score: 21,
        max_combo: 12,
        min_bp: 1,
        min_cb: 1,
        bp: 1,
        cb: 1,
        gauge: "HARD".to_string(),
        ln_policy: "ForceLn".to_string(),
        double_option: "off".to_string(),
        applied_double_option: "off".to_string(),
        source_kind: "beatoraja".to_string(),
        rule_mode: "Beatoraja".to_string(),
        judges: IrJudgePayload {
            fast: IrJudgeSidePayload {
                pgreat: 10,
                great: 1,
                good: 0,
                bad: 0,
                poor: 0,
                empty_poor: 0,
            },
            slow: IrJudgeSidePayload {
                pgreat: 0,
                great: 0,
                good: 0,
                bad: 1,
                poor: 0,
                empty_poor: 0,
            },
        },
        notes: 12,
        pass_notes: 12,
        duration_ms: Some(10_000),
        device_type: "controller".to_string(),
        arrange_1p: None,
        arrange_2p: None,
        random_seed: None,
        seed_scheme: String::new(),
        assist_mask: Some(0),
        played_at: Some(1_700_000_000),
        server_received_at: 1_700_000_001,
        verification: "unverified".to_string(),
        replay_hash: None,
    }
}

#[test]
fn local_upload_defaults_use_the_fast_cli_batch_size() {
    assert_eq!(DEFAULT_UPLOAD_LOCAL_LIMIT, 200);
    assert_eq!(IrLocalUploadOptions::default().limit, 200);
}

#[test]
fn rian_ir_local_backfill_target_is_disabled() {
    let mut provider = IrProviderConfig::rian_ir();
    provider.enabled = true;
    provider.provider_key = "rian-ir".to_string();
    provider.account_id = "player".to_string();

    let error = target_from_provider(&provider).unwrap_err();
    assert_eq!(error.to_string(), "rianIR local score backfill is disabled");
}

fn test_row() -> BackfillScoreRow {
    BackfillScoreRow {
        id: 42,
        idempotency_key: "bmz-score-v2-test-history-key".to_string(),
        chart_sha256: [2; 32],
        ln_policy: LnScorePolicy::ForceCn,
        double_option: DoubleOptionScoreBucket::Battle,
        applied_double_option: DoubleOption::Battle,
        played_at: 1234,
        clear_type: "Hard".to_string(),
        gauge_type: "Hard".to_string(),
        total_notes: 1000,
        ex_score: 1500,
        bp: 12,
        cb: 3,
        max_combo: 456,
        fast_pgreat: 10,
        slow_pgreat: 20,
        fast_great: 30,
        slow_great: 40,
        fast_good: 5,
        slow_good: 6,
        fast_bad: 7,
        slow_bad: 8,
        fast_poor: 9,
        slow_poor: 10,
        fast_empty_poor: 11,
        slow_empty_poor: 12,
        random_seed: Some(99),
        seed_scheme: crate::storage::replay::SEED_SCHEME_BEATORAJA_24BIT_V1.to_string(),
        arrange: ArrangeOption::Random,
        arrange_2p: ArrangeOption::Mirror,
        gauge_option: String::new(),
        rule_mode: "Beatoraja".to_string(),
        assist_mask: 4,
        autoplay: false,
        device_type: InputDeviceKind::Controller,
        replay_path: None,
        course_stage: false,
        source_kind: ScoreSourceKind::Beatoraja,
    }
}

fn test_chart() -> ChartListItem {
    ChartListItem {
        source_path: None,
        kaleid: bmz_chart::kaleid::KaleidProvenance::imported(),
        chart_id: 7,
        md5: [1; 16],
        sha256: [2; 32],
        title: "title".to_string(),
        subtitle: "sub".to_string(),
        artist: "artist".to_string(),
        subartist: "subartist".to_string(),
        genre: "genre".to_string(),
        difficulty_name: "Another".to_string(),
        play_level: "12".to_string(),
        mode: "7K".to_string(),
        total_notes: 1000,
        initial_bpm: 150.0,
        min_bpm: 100.0,
        max_bpm: 200.0,
        length_ms: 120_000,
        folder_path: "/songs".to_string(),
        stage_file: String::new(),
        banner_file: String::new(),
        backbmp_file: String::new(),
        preview_file: String::new(),
        has_document: false,
        has_bga: false,
        has_long_notes: true,
        has_mines: true,
        has_bms_random: false,
        judge_rank: Some(100),
        judge_rank_kind: Some(bmz_chart::model::JudgeRankKind::BmsonJudgeRank),
        lr2_rank: None,
        lr2_dsc: false,
        bms_total: 300.0,
        ln_profile: crate::ln_policy::ChartLnProfile {
            has_defined_hln: false,
            has_undefined_ln: false,
            has_defined_ln: false,
            has_defined_cn: true,
            has_defined_hcn: false,
        },
        ln_counts: crate::ln_policy::ChartLnCounts { defined_cn_pairs: 50, ..Default::default() },
    }
}

fn test_analysis() -> ChartAnalysis {
    ChartAnalysis {
        normal_notes: 950,
        long_notes: 50,
        scratch_notes: 10,
        long_scratch_notes: 0,
        density: 1.0,
        peak_density: 2.0,
        end_density: 0.5,
        total_gauge: 300.0,
        main_bpm: 150.0,
        distribution: Vec::new(),
        speed_changes: Vec::new(),
        lane_notes: vec![crate::storage::library_db::ChartLaneNotes {
            lane_index: 0,
            normal_notes: 1,
            long_notes: 2,
            mines: 3,
        }],
    }
}

#[test]
fn local_backfill_payload_marks_submission_source_and_omits_evidence() {
    let payload =
        build_local_score_submission(&test_row(), &test_chart(), Some(&test_analysis()), None);

    assert!(is_local_backfill_submission(&payload));
    assert!(payload.evidence.is_empty());
    assert_eq!(payload.idempotency_key, "bmz-score-v2-test-history-key");
    assert_eq!(payload.play_options["submission_source"], LOCAL_BACKFILL_SOURCE);
    assert_eq!(payload.play_options["local_score_history_id"], 42);
    assert_eq!(payload.result.pass_notes, Some(145));
}

#[test]
fn failed_local_backfill_roundtrips_processed_notes_and_unprocessed_bp_cb() {
    let mut row = test_row();
    row.clear_type = "Failed".to_string();
    row.total_notes = 20;
    row.double_option = DoubleOptionScoreBucket::Off;
    row.ex_score = 21;
    row.bp = 11;
    row.cb = 9;
    row.fast_pgreat = 10;
    row.slow_pgreat = 0;
    row.fast_great = 1;
    row.slow_great = 0;
    row.fast_good = 0;
    row.slow_good = 0;
    row.fast_bad = 0;
    row.slow_bad = 1;
    row.fast_poor = 0;
    row.slow_poor = 0;
    row.fast_empty_poor = 0;
    row.slow_empty_poor = 2;
    let mut chart = test_chart();
    chart.total_notes = 20;
    chart.ln_counts = Default::default();

    let payload = build_local_score_submission(&row, &chart, None, None);
    assert_eq!(payload.result.notes, 20);
    assert_eq!(payload.result.pass_notes, Some(12));
    assert_eq!(payload.result.min_bp, 11);
    assert_eq!(payload.result.min_cb, 9);

    let mut entry = imported_score_entry(row.chart_sha256);
    entry.clear = payload.result.clear.clone();
    entry.ex_score = payload.result.ex_score;
    entry.min_bp = payload.result.min_bp;
    entry.min_cb = payload.result.min_cb;
    entry.bp = 3;
    entry.cb = 1;
    entry.notes = payload.result.notes;
    entry.pass_notes = payload.result.pass_notes.unwrap();
    entry.judges = payload.result.judges;
    let restored = crate::ir::download::score_record_from_ir_entry(&entry).unwrap();
    assert!(restored.count_unprocessed_notes);
    assert_eq!(restored.score.past_notes, 12);
    assert_eq!(restored.score.bp(), 3);
    assert_eq!(restored.score.cb(), 1);
    assert_eq!(restored.score.bp_with_unprocessed_notes(20), 11);
    assert_eq!(restored.score.cb_with_unprocessed_notes(20), 9);

    let mut score_db = test_score_db();
    score_db.insert_score(&restored).unwrap();
    let stored_bp_cb: (u32, u32) = score_db
        .conn()
        .query_row("SELECT bp, cb FROM score_history", [], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap();
    assert_eq!(stored_bp_cb, (11, 9));

    // The BAD did not consume a note. A local course stage kept the nine
    // remaining notes in its recorded metrics despite its NoPlay lamp.
    row.source_kind = ScoreSourceKind::Local;
    row.clear_type = "NoPlay".into();
    row.bp = 12;
    row.cb = 10;
    let stage = build_local_score_submission(&row, &chart, None, None);
    entry.clear = stage.result.clear;
    entry.pass_notes = stage.result.pass_notes.unwrap();
    entry.min_bp = stage.result.min_bp;
    entry.min_cb = stage.result.min_cb;
    let restored = crate::ir::download::score_record_from_ir_entry(&entry).unwrap();
    assert_eq!(restored.score.past_notes, 11);
    assert!(restored.count_unprocessed_notes);
}

#[test]
fn local_backfill_payload_uses_history_counts_and_options() {
    let payload =
        build_local_score_submission(&test_row(), &test_chart(), Some(&test_analysis()), None);

    assert_eq!(payload.rule.ln_policy, LnScorePolicy::ForceCn);
    assert_eq!(payload.rule.effective_ln_mode, IrEffectiveLnMode::Cn);
    assert_eq!(payload.rule.gauge, "Hard");
    assert_eq!(payload.result.ex_score, 1500);
    assert_eq!(payload.result.duration_ms, None);
    assert!(serde_json::to_value(&payload).unwrap()["result"].get("duration_ms").is_none());
    assert_eq!(payload.result.judges.fast.pgreat, 10);
    assert_eq!(payload.result.judges.slow.empty_poor, 12);
    assert_eq!(payload.play_options["arrange_1p"], "random");
    assert_eq!(payload.play_options["arrange_2p"], "mirror");
    assert_eq!(payload.play_options["double_option"], "battle");
    assert_eq!(payload.play_options["applied_double_option"], "battle");
    assert!(!payload.play_options.contains_key("auto_scratch_scoring"));
    assert_eq!(payload.play_options["source_kind"], "beatoraja");
    assert_eq!(payload.play_options["device_type"], "controller");
    assert_eq!(payload.play_options["assist_mask"], 4);
    assert_eq!(payload.chart.mode, "7K");
    assert_eq!(payload.rule.key_mode, "7K");
    assert_eq!(payload.chart.notes.total, test_chart().scored_total_notes(LnScorePolicy::ForceCn));
    assert_eq!(payload.result.notes, 2 * payload.chart.notes.total);
}

#[test]
fn backfill_derives_both_rule_fields_from_the_unmodified_chart_mode() {
    for (mode, play_mode, option) in [
        ("5K", "single", DoubleOption::Battle),
        ("7K", "single", DoubleOption::BattleAutoScratch),
        ("24K", "single", DoubleOption::Battle),
        ("10K", "double", DoubleOption::Off),
        ("14K", "double", DoubleOption::Flip),
        ("48K", "double", DoubleOption::Off),
        ("unknown", "single", DoubleOption::Off),
    ] {
        let mut chart = test_chart();
        chart.mode = mode.to_owned();
        let mut row = test_row();
        row.double_option = option.score_bucket();
        row.applied_double_option = option;
        let payload = build_local_score_submission(&row, &chart, None, None);
        assert_eq!(payload.chart.mode, mode);
        assert_eq!(payload.rule.key_mode, mode);
        assert_eq!(payload.rule.play_mode, play_mode, "{mode} {option:?}");
    }
}

#[test]
fn local_backfill_payload_resolves_mixed_auto_mode_from_library_profile() {
    let mut row = test_row();
    row.ln_policy = LnScorePolicy::AutoLn;
    let mut chart = test_chart();
    chart.ln_profile.has_defined_ln = true;

    let payload = build_local_score_submission(&row, &chart, Some(&test_analysis()), None);

    assert_eq!(payload.rule.ln_policy, LnScorePolicy::AutoLn);
    assert_eq!(payload.rule.effective_ln_mode, IrEffectiveLnMode::Cn);
    assert!(payload.chart.ln_profile.has_defined_ln);
    assert!(payload.chart.ln_profile.has_defined_cn);
}

#[test]
fn local_backfill_payload_keeps_battle_as_count_without_auto_scratch() {
    let chart = test_chart();
    let battle_notes = 2 * chart.scored_total_notes(LnScorePolicy::ForceCn);
    let mut row = test_row();
    row.double_option = DoubleOptionScoreBucket::BattleAutoScratch;
    row.applied_double_option = DoubleOption::BattleAutoScratch;
    // The played count excludes both auto scratch lanes, below the library count.
    row.total_notes = battle_notes - 40;

    let payload = build_local_score_submission(&row, &chart, Some(&test_analysis()), None);

    assert_eq!(payload.result.notes, battle_notes - 40);
    assert_eq!(payload.chart.notes.total, chart.scored_total_notes(LnScorePolicy::ForceCn));
    assert_eq!(payload.play_options["auto_scratch_scoring"], "unscored");
}

#[test]
fn local_backfill_payload_keeps_flip_separate_from_off_score_bucket() {
    let mut row = test_row();
    row.double_option = DoubleOptionScoreBucket::Off;
    row.applied_double_option = DoubleOption::Flip;

    let payload = build_local_score_submission(&row, &test_chart(), Some(&test_analysis()), None);

    assert_eq!(payload.play_options["double_option"], "off");
    assert_eq!(payload.play_options["applied_double_option"], "flip");
}

#[test]
fn local_backfill_chart_payload_uses_library_metadata() {
    let payload =
        build_local_score_submission(&test_row(), &test_chart(), Some(&test_analysis()), None);

    assert_eq!(payload.chart.sha256, hash_to_hex(&[2; 32]));
    assert_eq!(payload.chart.level, Some(12));
    assert_eq!(payload.chart.notes.total, 1050);
    assert_eq!(payload.result.notes, 2100);
    assert_eq!(payload.chart.notes.ln, 50);
    assert_eq!(payload.chart.notes.cn, 50);
    assert_eq!(payload.chart.notes.mine, 3);
    assert!(payload.chart.features.cn);
    assert!(payload.chart.features.mine);
}

#[test]
fn existing_queue_is_distinct_from_successful_submission() {
    let mut network_db = test_network_db();
    let target = TargetProvider {
        provider_key: "bmz-official".to_string(),
        account_id: "account-1".to_string(),
    };
    let job_id = network_db
        .enqueue_ir_score_job(&NewIrScoreJob {
            provider: target.provider_key.clone(),
            account_id: target.account_id.clone(),
            kind: IrJobKind::Score,
            local_score_id: 42,
            chart_sha256: [2; 32],
            ln_policy: LnScorePolicy::ForceCn,
            payload_json: "{}".to_string(),
            now: 100,
        })
        .unwrap();

    assert_eq!(existing_score_state(&network_db, &target, 42).unwrap(), ExistingScoreState::Queued);

    network_db
        .insert_ir_score_submission(&NewIrScoreSubmission {
            job_id,
            provider: target.provider_key.clone(),
            account_id: target.account_id.clone(),
            kind: IrJobKind::Score,
            local_score_id: 42,
            remote_score_id: "remote-42".to_string(),
            status: "succeeded".to_string(),
            submitted_at: 120,
            log_path: String::new(),
            error: String::new(),
        })
        .unwrap();
    assert_eq!(
        existing_score_state(&network_db, &target, 42).unwrap(),
        ExistingScoreState::Submitted
    );
}

#[test]
fn downloaded_scores_are_skipped_only_for_their_source_account_even_with_resend() {
    let mut score_db = test_score_db();
    let network_db = test_network_db();
    let mut library_db = test_library_db();
    let chart = test_playable_chart("downloaded-score-upload-filter");
    let chart_sha256 = chart.identity.file_sha256;
    library_db
        .upsert_chart_import(&ChartImportRecord {
            root_id: None,
            file_path: std::path::Path::new("/fixture/song.bms"),
            file_size: 1,
            modified_at: 1,
            scanned_at: 1,
            chart: &chart,
        })
        .unwrap();

    let mut imported = crate::ir::download::IrScoreDownloadReport::default();
    import_ir_score_entries(
        &mut score_db,
        &network_db,
        "bmz",
        "account-a",
        &[imported_score_entry(chart_sha256)],
        false,
        1_800_000_000,
        &mut imported,
    )
    .unwrap();
    assert_eq!(imported.imported, 1);
    let stored_source: (String, String, String) = score_db
        .conn()
        .query_row("SELECT source, provider, account_id FROM score_history_sources", [], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .unwrap();
    assert_eq!(stored_source, (IR_SCORE_DOWNLOAD_SOURCE.into(), "bmz".into(), "account-a".into()));

    let mut bmz = IrProviderConfig::bmz_ir();
    bmz.provider_key = "bmz".to_string();
    bmz.enabled = true;
    bmz.account_id = "account-a".to_string();
    let mut other = IrProviderConfig::custom();
    other.provider = "other".to_string();
    other.provider_key = "other".to_string();
    other.base_url = "https://ir.example.invalid".to_string();
    other.enabled = true;
    other.account_id = "other-account".to_string();
    let mut ir_config = IrConfig {
        primary_provider: "bmz".to_string(),
        providers: vec![bmz, other],
        ..IrConfig::default()
    };
    let local_score_id: i64 =
        score_db.conn().query_row("SELECT id FROM score_history", [], |row| row.get(0)).unwrap();

    let same_account = IrLocalUploadOptions {
        provider: Some("bmz".to_string()),
        dry_run: true,
        ..IrLocalUploadOptions::default()
    };
    let key_before_dry_run =
        score_db.ir_submission_idempotency_key_for_history(local_score_id).unwrap();
    let mut dry_run_network = test_network_db();
    let dry_run = enqueue_local_score_jobs(
        std::path::Path::new("."),
        &ir_config,
        &score_db,
        &library_db,
        &mut dry_run_network,
        &same_account,
        1_800_000_001,
    )
    .unwrap();
    assert_eq!(dry_run.candidates, 0);
    assert_eq!(dry_run.skipped_already_submitted, 1);
    assert_eq!(
        score_db.ir_submission_idempotency_key_for_history(local_score_id).unwrap(),
        key_before_dry_run
    );
    assert_eq!(dry_run_network.ir_score_job_status_counts(None, None).unwrap().pending, 0);

    // A different account remains eligible, and dry-run must not create or alter identity state.
    let mut account_b_dry_run =
        IrConfig { providers: ir_config.providers.clone(), ..ir_config.clone() };
    account_b_dry_run.providers[0].account_id = "account-b".to_string();
    let mut candidate_dry_run_network = test_network_db();
    let candidate_dry_run = enqueue_local_score_jobs(
        std::path::Path::new("."),
        &account_b_dry_run,
        &score_db,
        &library_db,
        &mut candidate_dry_run_network,
        &IrLocalUploadOptions {
            provider: Some("bmz".to_string()),
            dry_run: true,
            ..Default::default()
        },
        1_800_000_002,
    )
    .unwrap();
    assert_eq!(candidate_dry_run.candidates, 1);
    assert_eq!(candidate_dry_run.enqueued, 0);
    assert_eq!(
        candidate_dry_run_network.ir_score_job_status_counts(None, None).unwrap().pending,
        0
    );
    let resend_dry_run = enqueue_local_score_jobs(
        std::path::Path::new("."),
        &account_b_dry_run,
        &score_db,
        &library_db,
        &mut candidate_dry_run_network,
        &IrLocalUploadOptions {
            provider: Some("bmz".to_string()),
            dry_run: true,
            resend: true,
            ..Default::default()
        },
        1_800_000_002,
    )
    .unwrap();
    assert_eq!(resend_dry_run.candidates, 1);
    assert_eq!(resend_dry_run.enqueued, 0);
    assert_eq!(
        candidate_dry_run_network.ir_score_job_status_counts(None, None).unwrap().pending,
        0
    );
    assert_eq!(
        score_db.ir_submission_idempotency_key_for_history(local_score_id).unwrap(),
        key_before_dry_run
    );

    let resend = IrLocalUploadOptions { dry_run: false, resend: true, ..same_account.clone() };
    let mut network_db = test_network_db();
    let resent = enqueue_local_score_jobs(
        std::path::Path::new("."),
        &ir_config,
        &score_db,
        &library_db,
        &mut network_db,
        &resend,
        1_800_000_002,
    )
    .unwrap();
    assert_eq!(resent.candidates, 0);
    assert_eq!(resent.enqueued, 0);
    assert_eq!(resent.skipped_already_submitted, 1);

    ir_config.providers[0].account_id = "account-b".to_string();
    let other_account = enqueue_local_score_jobs(
        std::path::Path::new("."),
        &ir_config,
        &score_db,
        &library_db,
        &mut network_db,
        &IrLocalUploadOptions { provider: Some("bmz".to_string()), ..Default::default() },
        1_800_000_003,
    )
    .unwrap();
    assert_eq!(other_account.enqueued, 1);

    let other_provider = enqueue_local_score_jobs(
        std::path::Path::new("."),
        &ir_config,
        &score_db,
        &library_db,
        &mut network_db,
        &IrLocalUploadOptions { provider: Some("other".to_string()), ..Default::default() },
        1_800_000_004,
    )
    .unwrap();
    assert_eq!(other_provider.enqueued, 1);
    let persistent_key =
        score_db.ir_submission_idempotency_key_for_history(local_score_id).unwrap();
    let other_provider_job = network_db
        .pending_ir_score_jobs_ignoring_backoff(1_800_000_004, 10)
        .unwrap()
        .into_iter()
        .find(|job| job.provider == "other")
        .unwrap();
    let payload: crate::ir::types::IrScoreSubmission =
        serde_json::from_str(&other_provider_job.payload_json).unwrap();
    assert_eq!(payload.idempotency_key, persistent_key);
}

#[test]
fn reimport_uses_the_uploaded_key_and_links_the_download_to_the_new_id() {
    let mut scores = test_score_db();
    let mut network = test_network_db();
    let chart_sha256 = [77; 32];
    let mut entry = imported_score_entry(chart_sha256);
    let mut record = crate::ir::download::score_record_from_ir_entry(&entry).unwrap();
    let old = scores.insert_score(&record).unwrap();
    let key = scores.ir_submission_idempotency_key_for_history(old).unwrap();
    let job_id = network
        .enqueue_ir_score_job(&NewIrScoreJob {
            provider: "bmz".into(),
            account_id: "account-a".into(),
            kind: IrJobKind::Score,
            local_score_id: old,
            chart_sha256,
            ln_policy: LnScorePolicy::ForceLn,
            payload_json: serde_json::json!({"idempotency_key":key}).to_string(),
            now: 10,
        })
        .unwrap();
    network
        .complete_ir_score_job(
            &NewIrScoreSubmission {
                job_id,
                provider: "bmz".into(),
                account_id: "account-a".into(),
                kind: IrJobKind::Score,
                local_score_id: old,
                remote_score_id: entry.score_id.clone(),
                status: "succeeded".into(),
                submitted_at: 11,
                log_path: String::new(),
                error: String::new(),
            },
            None,
            "{}",
        )
        .unwrap();
    scores.purge_score_history_ids_and_rebuild(&[old]).unwrap();
    record.played_at += 1;
    let new = scores.insert_score(&record).unwrap();
    assert_ne!(old, new);
    assert_eq!(scores.ir_submission_idempotency_key_for_history(new).unwrap(), key);
    let mut provider = IrProviderConfig::bmz_ir();
    provider.provider_key = "bmz".into();
    provider.account_id = "account-a".into();
    provider.enabled = true;
    let config = IrConfig {
        primary_provider: "bmz".into(),
        providers: vec![provider],
        ..Default::default()
    };
    for resend in [false, true] {
        let report = enqueue_local_score_jobs(
            Path::new("."),
            &config,
            &scores,
            &test_library_db(),
            &mut network,
            &IrLocalUploadOptions {
                provider: Some("bmz".into()),
                dry_run: true,
                resend,
                ..Default::default()
            },
            20,
        )
        .unwrap();
        assert_eq!(report.skipped_already_submitted, 1);
    }
    assert_eq!(network.local_score_id_for_submission_key("bmz", "account-b", &key).unwrap(), None);
    entry.idempotency_key = Some(key);
    let mut downloaded = crate::ir::download::IrScoreDownloadReport::default();
    import_ir_score_entries(
        &mut scores,
        &network,
        "bmz",
        "account-a",
        &[entry],
        false,
        30,
        &mut downloaded,
    )
    .unwrap();
    assert_eq!((downloaded.linked_existing, downloaded.imported), (1, 0));
}

#[test]
fn successful_snapshot_resend_does_not_need_current_chart_or_options() {
    let mut score_db = test_score_db();
    let chart_sha256 = [77; 32];
    let mut entry = imported_score_entry(chart_sha256);
    entry.score_id = "remote-stable".into();
    let local_score_id = score_db
        .insert_score(&crate::ir::download::score_record_from_ir_entry(&entry).unwrap())
        .unwrap();

    let mut provider = IrProviderConfig::bmz_ir();
    provider.provider_key = "bmz".into();
    provider.account_id = "account-a".into();
    provider.enabled = true;
    let ir_config = IrConfig {
        primary_provider: "bmz".into(),
        providers: vec![provider],
        ..IrConfig::default()
    };
    let original_payload = r#"{"idempotency_key":"old-key-stable","result":{"marker":"original"},"play_options":{"replay_upload_intent":null}}"#;
    let mut network_db = test_network_db();
    let job_id = network_db
        .enqueue_ir_score_job(&NewIrScoreJob {
            provider: "bmz".into(),
            account_id: "account-a".into(),
            kind: IrJobKind::Score,
            local_score_id,
            chart_sha256,
            ln_policy: LnScorePolicy::ForceLn,
            payload_json: original_payload.into(),
            now: 10,
        })
        .unwrap();
    network_db
        .complete_ir_score_job(
            &NewIrScoreSubmission {
                job_id,
                provider: "bmz".into(),
                account_id: "account-a".into(),
                kind: IrJobKind::Score,
                local_score_id,
                remote_score_id: "remote-stable".into(),
                status: "succeeded".into(),
                submitted_at: 11,
                log_path: String::new(),
                error: String::new(),
            },
            None,
            "{}",
        )
        .unwrap();

    let report = enqueue_local_score_jobs(
        std::path::Path::new("."),
        &ir_config,
        &score_db,
        &test_library_db(),
        &mut network_db,
        &IrLocalUploadOptions {
            provider: Some("bmz".into()),
            resend: true,
            include_replay: true,
            include_course_stages: true,
            ..Default::default()
        },
        20,
    )
    .unwrap();
    assert_eq!(report.enqueued, 1);
    let job = network_db
        .pending_ir_score_jobs_ignoring_backoff(20, 10)
        .unwrap()
        .into_iter()
        .find(|job| job.local_score_id == local_score_id)
        .unwrap();
    assert_eq!(job.payload_json, original_payload);
    assert_eq!(job_submission_key_from_json(&job.payload_json), "old-key-stable");
}

fn job_submission_key_from_json(payload: &str) -> String {
    serde_json::from_str::<serde_json::Value>(payload).unwrap()["idempotency_key"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[test]
fn unreadable_history_rows_are_skipped_without_blocking_other_scores() {
    let mut score_db = test_score_db();
    let mut network_db = test_network_db();
    let mut library_db = test_library_db();
    let chart = test_playable_chart("unreadable-history-row");
    library_db
        .upsert_chart_import(&ChartImportRecord {
            root_id: None,
            file_path: std::path::Path::new("/fixture/song.bms"),
            file_size: 1,
            modified_at: 1,
            scanned_at: 1,
            chart: &chart,
        })
        .unwrap();
    let mut valid = crate::ir::download::score_record_from_ir_entry(&imported_score_entry(
        chart.identity.file_sha256,
    ))
    .unwrap();
    valid.played_at = 200;
    let valid_id = score_db.insert_score(&valid).unwrap();
    // 壊れたchart hashの行。読み取れないのはこの行だけ。
    let invalid_id = score_db.insert_score(&valid).unwrap();
    score_db
        .conn()
        .execute(
            "UPDATE score_history SET chart_sha256 = 'zz', played_at = 100 WHERE id = ?1",
            [invalid_id],
        )
        .unwrap();

    let mut bmz = IrProviderConfig::bmz_ir();
    bmz.provider_key = "bmz".to_string();
    bmz.enabled = true;
    bmz.account_id = "account-a".to_string();
    let ir_config = IrConfig {
        primary_provider: "bmz".to_string(),
        providers: vec![bmz],
        ..IrConfig::default()
    };
    let mut scan = IrLocalUploadScan::default();
    let report = enqueue_local_score_jobs_with_scan(
        std::path::Path::new("."),
        &ir_config,
        &score_db,
        &library_db,
        &mut network_db,
        &IrLocalUploadOptions::default(),
        1_800_000_000,
        &mut scan,
    )
    .unwrap();

    assert_eq!((report.enqueued, report.skipped_invalid), (1, 1));
    assert_eq!(report.messages.len(), 1);
    assert!(report.messages[0].starts_with(&format!("score {invalid_id}:")));
    assert!(network_db.has_ir_score_job("bmz", "account-a", IrJobKind::Score, valid_id).unwrap());

    // 同じ実行の次のbatchでは、失敗した行を再び報告しない。
    let next = enqueue_local_score_jobs_with_scan(
        std::path::Path::new("."),
        &ir_config,
        &score_db,
        &library_db,
        &mut network_db,
        &IrLocalUploadOptions::default(),
        1_800_000_001,
        &mut scan,
    )
    .unwrap();
    assert_eq!((next.enqueued, next.skipped_invalid), (0, 0));
    assert!(next.messages.is_empty());
}

fn paging_fixture(histories: usize) -> (ScoreDatabase, LibraryDatabase, IrConfig, Vec<i64>) {
    let mut score_db = test_score_db();
    let mut library_db = test_library_db();
    let chart = test_playable_chart("paged-backfill");
    library_db
        .upsert_chart_import(&ChartImportRecord {
            root_id: None,
            file_path: std::path::Path::new("/fixture/song.bms"),
            file_size: 1,
            modified_at: 1,
            scanned_at: 1,
            chart: &chart,
        })
        .unwrap();
    let record = crate::ir::download::score_record_from_ir_entry(&imported_score_entry(
        chart.identity.file_sha256,
    ))
    .unwrap();
    let ids = (0..histories)
        .map(|index| {
            // 同じplayed_atの行もidで順序が決まる。
            let record = ScoreRecord { played_at: 1_000 + (index / 2) as i64, ..record.clone() };
            score_db.insert_score(&record).unwrap()
        })
        .collect();
    let mut bmz = IrProviderConfig::bmz_ir();
    bmz.provider_key = "bmz".to_string();
    bmz.enabled = true;
    bmz.account_id = "account-a".to_string();
    let ir_config = IrConfig {
        primary_provider: "bmz".to_string(),
        providers: vec![bmz],
        ..IrConfig::default()
    };
    (score_db, library_db, ir_config, ids)
}

#[test]
fn folder_privacy_survives_backfill_resend_and_new_allowed_history_still_queues() {
    let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
    let boot = data.boot();
    let (_, library, config, _) = paging_fixture(0);
    let mut scores = boot.score_db;
    let mut network = test_network_db();
    let fixture = test_playable_chart("paged-backfill");
    let record = crate::ir::download::score_record_from_ir_entry(&imported_score_entry(
        fixture.identity.file_sha256,
    ))
    .unwrap();
    let source = data.paths.data_dir.join("Unpublished/song.bms");
    std::fs::create_dir_all(source.parent().unwrap()).unwrap();
    std::fs::write(&source, "#TITLE Unpublished\n").unwrap();
    let private_history = scores
        .insert_play_score(
            &record,
            crate::storage::score_db::ScoreInsertMode::Full,
            None,
            &crate::ir::folder_privacy::PlayIrPrivacy {
                source: Some(source.clone()),
                disabled: true,
                ..Default::default()
            },
            None,
        )
        .unwrap();
    let moved = data.paths.data_dir.join("Published.bms");
    std::fs::rename(&source, &moved).unwrap();
    let new_history = scores
        .insert_play_score(
            &ScoreRecord { played_at: record.played_at + 1, ..record },
            crate::storage::score_db::ScoreInsertMode::Full,
            None,
            &crate::ir::folder_privacy::PlayIrPrivacy { source: Some(moved), ..Default::default() },
            None,
        )
        .unwrap();
    assert_eq!(scores.recent_history(10, 0).unwrap().len(), 2);
    let md5 = crate::storage::common::hash_to_hex(&fixture.identity.file_md5);
    let check_request = |id| {
        crate::ir::folder_privacy::RequestPrivacy::Chart {
            profile_root: boot.profile_paths.root_dir.clone(),
            local_score_id: Some(id),
            sha256: None,
            md5: Some(md5.clone()),
        }
        .check()
    };
    assert!(
        check_request(private_history)
            .unwrap_err()
            .is::<crate::ir::folder_privacy::FolderIrDisabled>()
    );
    check_request(new_history).unwrap();
    for (resend, dry_run) in [(false, true), (true, true), (true, false)] {
        let options = IrLocalUploadOptions {
            resend,
            dry_run,
            include_replay: true,
            limit: 1,
            ..Default::default()
        };
        let report = enqueue_local_score_jobs(
            &boot.profile_paths.root_dir,
            &config,
            &scores,
            &library,
            &mut network,
            &options,
            1_800_000_000,
        )
        .unwrap();
        assert_eq!(
            (report.candidates, report.skipped_folder_ir_disabled, report.skipped_invalid),
            (1, 1, 0)
        );
    }
    assert!(
        network
            .ir_score_jobs_for_local_score(IrJobKind::Score, private_history)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        network.ir_score_jobs_for_local_score(IrJobKind::Score, new_history).unwrap().len(),
        1
    );
}

#[test]
fn backfill_uses_file_bytes_for_both_formats() {
    let root = tempfile::tempdir().unwrap();
    let mut row = test_row();
    row.replay_path = Some("replay.bin".into());
    let options = IrLocalUploadOptions { include_replay: true, ..Default::default() };
    for invalid in [b"".as_slice(), &[0xff]] {
        std::fs::write(root.path().join("replay.bin"), invalid).unwrap();
        assert!(replay_payload(root.path(), &row, &options, &mut Default::default()).is_err());
    }
    let gzip = hex_to_hash::<85>(
        include_str!("../../../tests/fixtures/replay-gzip.hex").lines().nth(1).unwrap(),
    )
    .unwrap();
    for (bytes, format) in
        [(b"version = 5\n".as_slice(), "bmz-replay-v1"), (gzip.as_slice(), "bmz-replay-gzip-v1")]
    {
        std::fs::write(root.path().join("replay.bin"), bytes).unwrap();
        let payload =
            replay_payload(root.path(), &row, &options, &mut Default::default()).unwrap().unwrap();
        assert_eq!(payload.format, format);
        assert_eq!(payload.hash, hash_to_hex(&Sha256::digest(bytes)));
        assert_eq!(
            super::super::bmz_official::read_replay_for_upload(&root.path().join("replay.bin"))
                .unwrap(),
            bytes
        );
    }
}

#[test]
fn replay_size_limit_includes_exactly_four_mib_and_keeps_larger_scores() {
    let root = tempfile::tempdir().unwrap();
    let (scores, library, config, ids) = paging_fixture(3);
    let mut network = test_network_db();
    let exact = vec![0x41; 4 * 1024 * 1024];
    std::fs::write(root.path().join("exact"), &exact).unwrap();
    std::fs::File::create(root.path().join("over"))
        .unwrap()
        .set_len(exact.len() as u64 + 1)
        .unwrap();
    for (id, path) in ids.iter().zip(["exact", "over", "missing"]) {
        scores
            .conn()
            .execute(
                "UPDATE score_history SET replay_path=?1 WHERE id=?2",
                rusqlite::params![path, id],
            )
            .unwrap();
    }
    for dry_run in [true, false] {
        let report = enqueue_local_score_jobs(
            root.path(),
            &config,
            &scores,
            &library,
            &mut network,
            &IrLocalUploadOptions { include_replay: true, dry_run, ..Default::default() },
            2000,
        )
        .unwrap();
        assert_eq!(report.candidates, 3);
        assert_eq!(report.enqueued, if dry_run { 0 } else { 3 });
        assert_eq!((report.missing_replays, report.skipped_invalid), (1, 0));
        assert_eq!(report.messages.len(), 1);
        assert!(report.messages[0].contains(&format!("score {}", ids[1])));
        assert!(report.messages[0].contains("4 MiB"));
    }
    let jobs = network.pending_ir_score_jobs(2000, 10).unwrap();
    assert_eq!(jobs.len(), 3);
    for job in jobs {
        let payload: IrScoreSubmission = serde_json::from_str(&job.payload_json).unwrap();
        let expected = (job.local_score_id == ids[0]).then(|| hash_to_hex(&Sha256::digest(&exact)));
        assert_eq!(payload.replay.map(|r| r.hash), expected);
    }
}

#[test]
fn unlinked_course_stage_requires_opt_in_even_for_resend() {
    let (mut score_db, library_db, ir_config, singles) = paging_fixture(1);
    let chart = test_playable_chart("paged-backfill");
    let record = crate::ir::download::score_record_from_ir_entry(&imported_score_entry(
        chart.identity.file_sha256,
    ))
    .unwrap();
    let stage_id = score_db
        .insert_score_with_mode(&record, crate::storage::score_db::ScoreInsertMode::CourseStage)
        .unwrap();
    for resend in [false, true] {
        let mut network = test_network_db();
        let options = IrLocalUploadOptions { resend, ..Default::default() };
        let report = enqueue_local_score_jobs(
            Path::new("."),
            &ir_config,
            &score_db,
            &library_db,
            &mut network,
            &options,
            10,
        )
        .unwrap();
        assert_eq!((report.enqueued, report.skipped_course_stage), (1, 1));
        let jobs = network.pending_ir_score_jobs_ignoring_backoff(10, 10).unwrap();
        assert_eq!(jobs[0].local_score_id, singles[0]);
        let single: serde_json::Value = serde_json::from_str(&jobs[0].payload_json).unwrap();
        assert!(single["play_options"].get("course_stage").is_none());

        let report = enqueue_local_score_jobs(
            Path::new("."),
            &ir_config,
            &score_db,
            &library_db,
            &mut network,
            &IrLocalUploadOptions { include_course_stages: true, ..options },
            11,
        )
        .unwrap();
        assert_eq!((report.enqueued, report.skipped_course_stage), (1, 0));
        let stage = network
            .pending_ir_score_jobs_ignoring_backoff(11, 10)
            .unwrap()
            .into_iter()
            .find(|job| job.local_score_id == stage_id)
            .unwrap();
        let payload: serde_json::Value = serde_json::from_str(&stage.payload_json).unwrap();
        assert_eq!(payload["play_options"]["course_stage"], true);
    }
}

#[test]
fn repeated_batches_resume_after_the_last_enqueued_history() {
    let (score_db, library_db, ir_config, ids) = paging_fixture(3);
    let mut network_db = test_network_db();
    let options = IrLocalUploadOptions { limit: 1, ..IrLocalUploadOptions::default() };
    let mut scan = IrLocalUploadScan::default();
    let mut batches = Vec::new();
    for now in 0..4 {
        let report = enqueue_local_score_jobs_with_scan(
            std::path::Path::new("."),
            &ir_config,
            &score_db,
            &library_db,
            &mut network_db,
            &options,
            1_800_000_000 + now,
            &mut scan,
        )
        .unwrap();
        batches.push((report.scanned, report.enqueued, report.limit_reached));
    }
    // 各batchは前回の続きの1行だけを読む。全件投入後は何も読まない。
    assert_eq!(batches, [(1, 1, true), (1, 1, true), (1, 1, true), (0, 0, false)]);
    for id in ids {
        assert!(network_db.has_ir_score_job("bmz", "account-a", IrJobKind::Score, id).unwrap());
    }
}

#[test]
fn history_scan_reads_every_row_across_pages_once() {
    let histories = SCORE_HISTORY_SCAN_PAGE_SIZE as usize + 3;
    let (score_db, library_db, ir_config, _) = paging_fixture(histories);
    let mut network_db = test_network_db();
    let dry_run = enqueue_local_score_jobs(
        std::path::Path::new("."),
        &ir_config,
        &score_db,
        &library_db,
        &mut network_db,
        &IrLocalUploadOptions { dry_run: true, ..IrLocalUploadOptions::default() },
        1_800_000_000,
    )
    .unwrap();
    assert_eq!(dry_run.scanned as usize, histories);
    assert_eq!(dry_run.candidates as usize, histories);
    assert_eq!(network_db.ir_score_job_status_counts(None, None).unwrap().pending, 0);
}

#[test]
fn legacy_scores_are_counted_as_their_own_skip_not_as_invalid() {
    let (mut score_db, library_db, ir_config, _) = paging_fixture(1);
    let record = crate::ir::download::score_record_from_ir_entry(&imported_score_entry(
        test_playable_chart("paged-backfill").identity.file_sha256,
    ))
    .unwrap();
    score_db
        .insert_score(&ScoreRecord {
            rule_mode: bmz_gameplay::rule::RuleMode::Lr2.as_str().to_string(),
            played_at: 5_000,
            ..record
        })
        .unwrap();
    let mut network_db = test_network_db();
    let report = enqueue_local_score_jobs(
        std::path::Path::new("."),
        &ir_config,
        &score_db,
        &library_db,
        &mut network_db,
        &IrLocalUploadOptions { dry_run: true, ..IrLocalUploadOptions::default() },
        1_800_000_000,
    )
    .unwrap();
    assert_eq!((report.scanned, report.candidates), (2, 1));
    assert_eq!((report.skipped_legacy, report.skipped_invalid), (1, 0));
    assert!(report.messages.is_empty(), "{:?}", report.messages);
}

#[test]
fn lr2_history_is_never_backfilled_or_bulk_resent() {
    let (mut score_db, library_db, ir_config, singles) = paging_fixture(1);
    let record = crate::ir::download::score_record_from_ir_entry(&imported_score_entry(
        test_playable_chart("paged-backfill").identity.file_sha256,
    ))
    .unwrap();
    let legacy_id = score_db
        .insert_score(&ScoreRecord {
            rule_mode: bmz_gameplay::rule::RuleMode::Lr2.as_str().to_string(),
            played_at: 5_000,
            ..record
        })
        .unwrap();
    for resend in [false, true] {
        let mut network = test_network_db();
        let options = IrLocalUploadOptions { resend, ..Default::default() };
        let report = enqueue_local_score_jobs(
            Path::new("."),
            &ir_config,
            &score_db,
            &library_db,
            &mut network,
            &options,
            10,
        )
        .unwrap();
        assert_eq!((report.enqueued, report.skipped_legacy), (1, 1), "resend={resend}");
        let jobs = network.pending_ir_score_jobs_ignoring_backoff(10, 10).unwrap();
        assert_eq!(jobs.len(), 1, "resend={resend}");
        assert_eq!(jobs[0].local_score_id, singles[0]);
        assert!(
            !network.has_ir_score_job("bmz", "account-a", IrJobKind::Score, legacy_id).unwrap()
        );
    }
}
