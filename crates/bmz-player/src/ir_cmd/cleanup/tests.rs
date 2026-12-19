use super::*;
use crate::bootstrap::profile_tests::ProfileTestDir;
use crate::ir::credentials::{credential_origin, save_credentials};
use crate::ir::test_http::{MockReply, mock_posts};
use crate::storage::score_db::{ScoreSourceKind, fixture_score_record};
use bmz_core::clear::ClearType;
use serde_json::json;

fn configure(profile: &mut ProfileConfig, url: &str) {
    let mut provider = IrProviderConfig::bmz_ir();
    provider.provider_key = "test-ir".into();
    provider.enabled = true;
    provider.base_url = url.into();
    provider.account_id = "account-a".into();
    profile.ir.primary_provider = provider.provider_key.clone();
    profile.ir.providers = vec![provider];
}

fn record_link(paths: &ProfilePaths, account: &str, id: i64, remote: &str) {
    rusqlite::Connection::open(&paths.network_db)
        .unwrap()
        .execute(
            "INSERT INTO ir_score_success_ledger
         (provider, account_id, kind, submission_key, local_score_id, remote_score_id, submitted_at)
         VALUES ('test-ir', ?1, 'score', ?2, ?2, ?3, 100)",
            rusqlite::params![account, id, remote],
        )
        .unwrap();
}

#[tokio::test]
async fn imported_cleanup_keeps_both_databases_until_every_batch_is_confirmed() {
    let data = ProfileTestDir::new();
    let mut boot = data.boot();
    let paths = &boot.profile_paths;
    let mut row = fixture_score_record(20, ClearType::Normal);
    let mut local_ids = Vec::new();
    let remote_ids = (0..20).map(|i| format!("remote-{i:02}")).collect::<Vec<_>>();
    // 複数のローカル履歴が同じIR履歴に対応しても、削除要求は1件にまとめる。
    for remote in remote_ids.iter().chain(&remote_ids[..1]) {
        let id = boot.score_db.insert_score(&row).unwrap();
        local_ids.push(id);
        record_link(paths, "account-a", id, remote);
    }
    row.source_kind = ScoreSourceKind::Beatoraja;
    let imported = boot.score_db.insert_score(&row).unwrap();
    let reply = |body: serde_json::Value| MockReply::send("200 OK", "", &body.to_string());
    let (url, server) = mock_posts(vec![
        reply(json!({"deleted_score_ids": &remote_ids[..19]})),
        reply(json!({"deleted_score_ids": ["unexpected"]})),
        reply(json!({"missing_score_ids": &remote_ids[..19]})),
        reply(json!({"retained_score_ids": &remote_ids[19..]})),
    ])
    .await;
    configure(&mut boot.profile_config, &url);
    let cleanup = |apply| cleanup_imported_scores(paths, &boot.profile_config, None, apply);
    cleanup(false).await.unwrap();
    let login = |account: &str| {
        save_credentials(
            &paths.root_dir,
            &IrStoredCredentials {
                provider: "test-ir".into(),
                origin: credential_origin(&url).unwrap(),
                account_id: account.into(),
                display_name: String::new(),
                access_token: "mock-token".into(),
                refresh_token: String::new(),
                expires_at: None,
            },
        )
        .unwrap()
    };
    login("account-b");
    assert!(
        cleanup(true).await.unwrap_err().to_string().contains("belongs to account 'account-a'")
    );
    login("account-a");
    let error = cleanup(true).await.unwrap_err();
    assert!(error.to_string().contains("batch 2 returned an unexpected score set"));
    let links =
        || boot.network_db.successful_ir_score_submissions_for_local_scores(&local_ids).unwrap();
    assert_eq!(links().len(), local_ids.len());
    assert_eq!(
        boot.score_db.legacy_beatoraja_cleanup_plan().unwrap().legacy_history_ids,
        local_ids
    );

    cleanup(true).await.unwrap();
    assert!(links().is_empty());
    assert!(boot.score_db.existing_score_history_ids(&local_ids).unwrap().is_empty());
    assert!(boot.score_db.existing_score_history_ids(&[imported]).unwrap().contains(&imported));
    let requests = server.await.unwrap();
    assert_eq!(requests.len(), 4);
    for (index, (line, body)) in requests.iter().enumerate() {
        assert!(line.starts_with("POST /api/v1/scores/delete-backfills "));
        let expected = if index % 2 == 0 { &remote_ids[..19] } else { &remote_ids[19..] };
        assert_eq!(body, &json!({"score_ids": expected}));
    }
}

#[tokio::test]
async fn duplicate_cleanup_checks_apply_and_other_accounts_before_removing_one_history() {
    let data = ProfileTestDir::new();
    let mut boot = data.boot();
    configure(&mut boot.profile_config, "http://127.0.0.1:0");
    let paths = &boot.profile_paths;
    let row = fixture_score_record(20, ClearType::Normal);
    let first = boot.score_db.insert_score(&row).unwrap();
    let second = boot.score_db.insert_score(&row).unwrap();
    // ID を返さなかった送信でも、別アカウントの成功記録は保護する。
    record_link(paths, "account-b", first, "");
    record_link(paths, "account-a", second, "");
    let cleanup =
        |id, apply| cleanup_duplicate_score_history(paths, &boot.profile_config, None, id, apply);
    assert!(cleanup(second, false).await.unwrap_err().to_string().contains("requires --apply"));
    assert!(cleanup(first, true).await.unwrap_err().to_string().contains("test-ir/account-b"));
    // 選択先の ID なし履歴はサーバーに送らず、従来通りローカルだけを整理する。
    cleanup(second, true).await.unwrap();
    assert_eq!(boot.score_db.existing_score_history_ids(&[first, second]).unwrap(), [first].into());
    assert!(cleanup(first, true).await.unwrap_err().to_string().contains("found 0"));
    assert_eq!(
        boot.network_db.successful_ir_score_submissions_for_local_scores(&[first]).unwrap().len(),
        1
    );
}
