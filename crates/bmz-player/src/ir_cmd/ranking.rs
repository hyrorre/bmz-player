use super::download::{now_unix_seconds, parse_scope, primary_provider};
use super::jobs::{sync_cli_jobs, sync_cli_jobs_for_kind};
use super::*;
use crate::storage::library_db::{ChartListItem, LibraryDatabase};
use bmz_core::key_mode::SourceKeyMode;
use bmz_gameplay::rule::RuleMode;

fn ranking_chart(
    path: &Path,
    profile: &ProfileConfig,
    sha256: &str,
) -> Result<(RuleMode, Option<ChartListItem>)> {
    let hash = crate::storage::common::hex_to_hash::<32>(sha256)?;
    let chart = if path.try_exists()? {
        LibraryDatabase::open_read_only(path)?.list_charts_by_sha256(hash)?.into_iter().next()
    } else {
        None
    };
    let mode = chart.as_ref().and_then(ChartListItem::source_key_mode).unwrap_or(SourceKeyMode::K7);
    let rule = profile.source_options_for(mode).rule_mode;
    anyhow::ensure!(rule != RuleMode::Lr2, "LR2 rankings are local only");
    Ok((rule, chart))
}

#[test]
fn ranking_resolves_registered_mode_before_applying_local_only_guard() {
    use bmz_core::key_mode::InputKeyMode;
    let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
    let mut boot = data.boot();
    let path = data.paths.data_dir.join("ranking.bms");
    std::fs::write(&path, "#TITLE Ranking\n#BPM 120\n#00111:01\n").unwrap();
    let chart =
        crate::storage::import::import_chart_file(&mut boot.library_db, &path, None, Some(1), 0)
            .unwrap();
    let hash = crate::storage::common::hash_to_hex(&chart.chart.identity.file_sha256);
    let profile = &mut boot.profile_config;
    profile.activate_play_mode(InputKeyMode::K5);
    profile.play.rule_mode = RuleMode::Dx;
    profile.activate_play_mode(InputKeyMode::K7);
    profile.play.rule_mode = RuleMode::Lr2;
    let db = &data.paths.library_db;
    assert_eq!(ranking_chart(db, profile, &hash).unwrap().0, RuleMode::Dx);
    assert!(ranking_chart(db, profile, &"00".repeat(32)).is_err());
    profile.play.rule_mode = RuleMode::Beatoraja;
    profile.activate_play_mode(InputKeyMode::K5);
    profile.play.rule_mode = RuleMode::Lr2;
    profile.activate_play_mode(InputKeyMode::K7);
    assert!(ranking_chart(db, profile, &hash).is_err());
    assert_eq!(ranking_chart(db, profile, &"00".repeat(32)).unwrap().0, RuleMode::Beatoraja);
}

pub(super) async fn ranking(
    app_paths: &AppPaths,
    profile_paths: &ProfilePaths,
    profile: &ProfileConfig,
    sha256: &str,
    ln_policy: &str,
    scope: &str,
    limit: u32,
) -> Result<()> {
    let (rule_mode, chart) = ranking_chart(&app_paths.library_db, profile, sha256)?;
    let provider = primary_provider(profile)?;
    let md5 = chart
        .as_ref()
        .filter(|_| crate::ir::bms_ir::is_bms_ir_config(provider))
        .map(|chart| crate::storage::common::hash_to_hex(&chart.md5));
    let guard = crate::ir::folder_privacy::RequestPrivacy::Chart {
        local_score_id: None,
        profile_root: profile_paths.root_dir.clone(),
        sha256: Some(sha256.to_owned()),
        md5: md5.clone(),
    };
    guard.check()?;
    if crate::ir::bms_ir::is_bms_ir_config(provider)
        || crate::ir::rian_ir::is_rian_ir_config(provider)
    {
        let provenance = chart.as_ref().map(|chart| chart.kaleid.clone()).unwrap_or_default();
        if let Some(reason) = crate::ir::kaleid::block_reason(provider, &provenance) {
            bail!(reason);
        }
    }
    let scope = parse_scope(scope)?;
    let now = now_unix_seconds();
    if crate::ir::rian_ir::is_rian_ir_config(provider) {
        if scope != IrRankingScope::Global {
            bail!("rianIR supports --scope global only");
        }
        let provider_key = crate::ir::provider_key::configured_provider_key(provider)
            .context("IR provider key is not set; log in again")?;
        let credentials = ensure_fresh_credentials(
            profile_paths.root_dir.as_path(),
            provider_key,
            &provider.base_url,
            now,
        )
        .await
        .ok();
        guard.check()?;
        let result = crate::ir::rian_ir::RianIrClient::new(&provider.base_url)?
            .fetch_ranking(
                sha256,
                crate::ir::rian_ir::body_for_rule_mode(rule_mode),
                scope,
                limit,
                credentials.as_ref().map(|credentials| credentials.account_id.as_str()),
            )
            .await?;
        print_ranking(&result, ln_policy, rule_mode);
        return Ok(());
    }
    if crate::ir::bms_ir::is_bms_ir_config(provider) {
        let credentials = crate::ir::sync::credentials_for_account(
            profile_paths.root_dir.as_path(),
            provider,
            &provider.account_id,
            now,
        )
        .await?;
        let double_option = crate::select_options::DoubleOptionScoreBucket::Off;
        let total_notes =
            crate::ln_policy::LnScorePolicy::from_str_opt(ln_policy).and_then(|policy| {
                crate::ir::ranking::library_total_notes(
                    chart.as_ref()?,
                    policy,
                    double_option,
                    Default::default(),
                )
            });
        let result = crate::ir::bms_ir::BmsIrClient::new(&provider.base_url)?
            .with_privacy(guard)
            .fetch_ranking(
                sha256,
                md5.as_deref(),
                total_notes,
                &IrRankingRequest {
                    scope,
                    ln_policy: ln_policy.to_string(),
                    double_option,
                    rule_mode,
                    limit,
                    offset: 0,
                },
                &credentials.account_id,
                &credentials.access_token,
            )
            .await?;
        print_ranking(&result, ln_policy, rule_mode);
        return Ok(());
    }
    let mut client = BmzOfficialIrClient::anonymous(&provider.base_url)?;
    if let Some(provider_key) = crate::ir::provider_key::configured_provider_key(provider)
        && let Ok(credentials) = ensure_fresh_credentials(
            profile_paths.root_dir.as_path(),
            provider_key,
            &provider.base_url,
            now,
        )
        .await
    {
        client.set_access_token(credentials.access_token);
    }

    guard.check()?;
    let result = client
        .fetch_ranking(
            sha256,
            &IrRankingRequest {
                scope,
                ln_policy: ln_policy.to_string(),
                double_option: crate::select_options::DoubleOptionScoreBucket::Off,
                rule_mode,
                limit,
                offset: 0,
            },
        )
        .await?;

    print_ranking(&result, ln_policy, rule_mode);
    Ok(())
}

fn ranking_header(
    result: &crate::ir::types::IrRankingResult,
    ln_policy: &str,
    rule_mode: RuleMode,
) -> String {
    let mut header = format!("chart: {}", result.chart.sha256);
    if let Some(view) = &result.all_rules {
        if !view.applied {
            header.push_str("\nsame rule only");
        } else if !view.clients.is_empty() {
            header.push_str("\nclients: ");
            header.push_str(&view.client_names());
        }
    }
    if result.ranking.entries.is_empty() {
        header.push_str(&format!("\nno scores for ln_policy={ln_policy}"));
        if !result.all_rules.as_ref().is_some_and(|view| view.applied) {
            header.push_str(" rule_mode=");
            header.push_str(rule_mode.display_name());
        }
    }
    header
}

#[test]
fn empty_ranking_header_uses_the_applied_view() {
    let mut result: crate::ir::types::IrRankingResult = serde_json::from_str(
        r#"{
        "chart":{"sha256":"abc"},"ranking":{"scope":"global","entries":[]},
        "all_rules":{"applied":true,"clients":null}
    }"#,
    )
    .unwrap();
    let header = |result: &_| ranking_header(result, "ForceLn", RuleMode::Beatoraja);
    assert_eq!(header(&result), "chart: abc\nno scores for ln_policy=ForceLn");
    let view = result.all_rules.as_mut().unwrap();
    view.clients.push("lr2".into());
    assert_eq!(header(&result), "chart: abc\nclients: LR2\nno scores for ln_policy=ForceLn");
    result.all_rules.as_mut().unwrap().applied = false;
    assert_eq!(
        header(&result),
        "chart: abc\nsame rule only\nno scores for ln_policy=ForceLn rule_mode=beatoraja"
    );
    result.all_rules = None;
    assert_eq!(header(&result), "chart: abc\nno scores for ln_policy=ForceLn rule_mode=beatoraja");
}

fn print_ranking(result: &crate::ir::types::IrRankingResult, ln_policy: &str, rule_mode: RuleMode) {
    println!("{}", ranking_header(result, ln_policy, rule_mode));
    if result.ranking.entries.is_empty() {
        return;
    }
    println!("{:>4}  {:<24} {:>7} {:<16} {:>6} {:>5}", "#", "player", "EX", "clear", "combo", "bp");
    for entry in &result.ranking.entries {
        println!(
            "{:>4}  {:<24} {:>7} {:<16} {:>6} {:>5}{}",
            entry.rank,
            entry.player.ranking_name(&entry.name_prefix),
            entry.score.ex_score,
            entry.score.clear,
            entry.score.max_combo,
            entry.score.min_bp,
            entry
                .record
                .as_ref()
                .map(|record| format!("  {}", record.origin_label()))
                .unwrap_or_default(),
        );
    }
    if let Some(own) = &result.ranking.self_summary {
        println!("self rank: {}", own.rank);
    }
}

pub(super) async fn sync(
    app_paths: &AppPaths,
    profile_paths: &ProfilePaths,
    profile: &ProfileConfig,
) -> Result<()> {
    crate::storage::migration::migrate_score_db(&profile_paths.score_db)?;
    crate::storage::migration::migrate_network_db(&profile_paths.network_db)?;
    let mut network_db = NetworkDatabase::open(&profile_paths.network_db)?;
    let report = sync_cli_jobs(
        &mut network_db,
        &profile_paths.score_db,
        profile_paths.root_dir.as_path(),
        app_paths.logs_dir.as_path(),
        &profile.ir,
        IR_CLI_SYNC_BATCH_LIMIT,
    )
    .await?;
    println!("submitted: {}, failed: {}", report.submitted, report.failed);
    for message in &report.messages {
        println!("  {message}");
    }
    Ok(())
}

pub(super) async fn attest_submitted_scores(
    app_paths: &AppPaths,
    profile_paths: &ProfilePaths,
    profile: &ProfileConfig,
    provider: Option<&str>,
    sync_after_enqueue: bool,
    all: bool,
) -> Result<()> {
    crate::storage::migration::migrate_score_db(&profile_paths.score_db)?;
    crate::storage::migration::migrate_network_db(&profile_paths.network_db)?;

    let (provider_key, account_id) = resolve_local_upload_target(&profile.ir, provider)?;
    let mut network_db = NetworkDatabase::open(&profile_paths.network_db)?;
    crate::ir::folder_privacy::JobPrivacyCheck::reconsider_holds(
        &profile_paths.root_dir,
        &profile_paths.score_db,
        &mut network_db,
    )?;
    let score_db = ScoreDatabase::open(&profile_paths.score_db)?;
    let policy = crate::ir::folder_privacy::FolderPrivacy::load(&profile_paths.root_dir)?;
    let library = crate::ir::folder_privacy::open_library(&profile_paths.root_dir, &policy)?;
    let enqueued = network_db.enqueue_allowed_ir_score_attestation_jobs(
        &provider_key,
        &account_id,
        now_unix_seconds(),
        |id| {
            if score_db.play_ir_privacy(id)?.disabled {
                return Ok(false);
            }
            let Some(library) = &library else {
                return Ok(true);
            };
            let Some(sha256) = score_db.chart_sha256_for_history(id)? else {
                return Ok(false);
            };
            Ok(!policy.blocks_history(&score_db, library, id, &sha256)?)
        },
    )?;
    println!("provider: {provider_key}");
    println!("account: {account_id}");
    println!("queued score attestations: {enqueued}");

    let mut remaining = network_db.unfinished_ir_score_job_count_for_kind(
        &provider_key,
        &account_id,
        IrJobKind::Attestation,
    )?;
    if !sync_after_enqueue || remaining == 0 {
        println!("remaining queued score attestations: {remaining}");
        return Ok(());
    }

    let mut submitted = 0_u32;
    loop {
        let report = sync_cli_jobs_for_kind(
            &mut network_db,
            &profile_paths.score_db,
            profile_paths.root_dir.as_path(),
            app_paths.logs_dir.as_path(),
            &profile.ir,
            &provider_key,
            &account_id,
            IrJobKind::Attestation,
            IR_CLI_SYNC_BATCH_LIMIT,
        )
        .await?;
        submitted = submitted.saturating_add(report.submitted);
        println!("submitted: {}, failed: {}", report.submitted, report.failed);
        for message in &report.messages {
            println!("  {message}");
        }
        remaining = network_db.unfinished_ir_score_job_count_for_kind(
            &provider_key,
            &account_id,
            IrJobKind::Attestation,
        )?;
        println!("remaining queued score attestations: {remaining}");
        if report.failed > 0 {
            bail!(
                "score attestation stopped after {submitted} submissions because {} jobs failed",
                report.failed
            );
        }
        if !all || remaining == 0 {
            return Ok(());
        }
        if report.processed == 0 {
            bail!(
                "score attestation is waiting for an existing sending job; rerun after its 5-minute lease expires"
            );
        }
    }
}
