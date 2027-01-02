use super::download::{now_unix_seconds, prompt_password};
use super::*;
use crate::ir::credentials::{
    commit_login, commit_logout, credential_origin, validate_login_origin,
};

pub(super) async fn login(
    profile_paths: &ProfilePaths,
    profile: &mut ProfileConfig,
    provider: &str,
    email: &str,
    password: Option<String>,
    base_url: Option<String>,
) -> Result<()> {
    let is_bms_ir = crate::ir::bms_ir::is_bms_ir_provider(provider);
    let is_rian_ir = crate::ir::rian_ir::is_rian_ir_provider(provider);
    let base_url = resolve_login_base_url(profile, provider, base_url.as_deref())?;
    let origin = credential_origin(&base_url)?;

    let password = match password {
        Some(password) => password,
        None => prompt_password()?,
    };

    let tokens = if is_bms_ir {
        crate::ir::bms_ir::BmsIrClient::new(&base_url)?.login(email, &password).await?
    } else if is_rian_ir {
        crate::ir::rian_ir::RianIrClient::new(&base_url)?.login(email, &password).await?
    } else {
        BmzOfficialIrClient::anonymous(&base_url)?.login(email, &password).await?
    };
    let provider_key = tokens.provider_key.clone();
    let account_id = tokens.player.id.clone();
    let display_name = tokens.player.display_name.clone().unwrap_or_default();
    let now = now_unix_seconds();

    let entry_index = profile
        .ir
        .providers
        .iter()
        .position(|entry| {
            same_provider_protocol(&entry.provider, provider)
                && (is_bms_ir || entry.base_url == base_url)
        })
        .or_else(|| {
            profile.ir.providers.iter().position(|entry| {
                same_provider_protocol(&entry.provider, provider) && entry.base_url.is_empty()
            })
        });
    validate_login_origin(&profile.ir, entry_index, &provider_key, &origin)?;
    let credentials = IrStoredCredentials {
        provider: provider_key.clone(),
        origin,
        account_id: tokens.player.id,
        display_name: display_name.clone(),
        access_token: tokens.access_token,
        refresh_token: tokens.refresh_token,
        expires_at: tokens.expires_at,
    };
    let mut next = profile.clone();
    let entry = match entry_index {
        Some(index) => &mut next.ir.providers[index],
        None => {
            next.ir.providers.push(IrProviderConfig {
                provider: canonical_provider_protocol(provider).to_string(),
                provider_key: String::new(),
                base_url: String::new(),
                enabled: false,
                account_display_name: String::new(),
                account_id: String::new(),
                send_policy: IrSendPolicyConfig::default(),
                role: IrProviderRoleConfig::default(),
                last_login_at: None,
                last_success_at: None,
            });
            next.ir.providers.last_mut().unwrap()
        }
    };
    let was_primary = entry.role == IrProviderRoleConfig::Primary
        && next.ir.primary_provider == entry.provider_key;
    entry.base_url = base_url;
    entry.provider_key = provider_key.clone();
    entry.enabled = true;
    entry.account_id = account_id.clone();
    entry.account_display_name = display_name.clone();
    entry.last_login_at = Some(now);
    if next.ir.primary_provider.is_empty() || was_primary {
        next.ir.primary_provider = provider_key.clone();
        entry.role = IrProviderRoleConfig::Primary;
    }
    if is_rian_ir {
        match crate::ir::rian_ir::RianIrClient::new(&entry.base_url)?
            .fetch_rivals(&account_id)
            .await
        {
            Ok(rivals) => {
                sync_ir_rivals_into_profile(&mut next, &provider_key, &rivals);
                tracing::info!(rivals = rivals.len(), "rianIR rivals synced after login");
            }
            Err(error) => {
                tracing::warn!(%error, "rianIR rival sync after login failed; login remains valid");
            }
        }
    } else if is_bms_ir {
        match crate::ir::bms_ir::BmsIrClient::new(&entry.base_url)?
            .get_rivals(&account_id, &credentials.access_token)
            .await
        {
            Ok(response) => {
                sync_ir_rivals_into_profile(&mut next, &provider_key, &response.rivals);
                tracing::info!(rivals = response.rivals.len(), "BMS-IR rivals synced after login");
            }
            Err(error) => {
                tracing::warn!(%error, "BMS-IR rival sync after login failed; login remains valid");
            }
        }
    }
    next.updated_at = now;
    commit_login(profile_paths, &next, &credentials)?;
    *profile = next;

    println!(
        "Signed in to {provider} as {}",
        if display_name.is_empty() { email } else { &display_name }
    );
    Ok(())
}

fn resolve_login_base_url(
    profile: &ProfileConfig,
    provider: &str,
    requested_base_url: Option<&str>,
) -> Result<String> {
    anyhow::ensure!(
        !crate::ir::provider_key::is_retired_provider(provider),
        "IR provider '{provider}' is no longer supported"
    );
    if crate::ir::bms_ir::is_bms_ir_provider(provider) {
        return crate::ir::bms_ir::fixed_base_url(requested_base_url);
    }
    let existing_base_url = profile
        .ir
        .providers
        .iter()
        .find(|entry| {
            same_provider_protocol(&entry.provider, provider)
                && requested_base_url.is_none_or(|url| entry.base_url == url)
        })
        .map(|entry| entry.base_url.clone())
        .filter(|url| !url.is_empty());
    requested_base_url
        .map(str::to_string)
        .or(existing_base_url)
        .or_else(|| {
            crate::ir::rian_ir::is_rian_ir_provider(provider)
                .then(|| crate::ir::rian_ir::RIAN_IR_DEFAULT_BASE_URL.to_string())
        })
        .context("IR base URL is not configured. Pass --base-url <URL> on first login.")
}

// Login can use the BMZ protocol for a custom server. Logout must address
// a stored key, never the first server using the same protocol.
fn logout_provider_index(ir: &IrConfig, provider: &str) -> Result<usize> {
    fn builtin(key: &str) -> Option<&'static str> {
        match key.to_ascii_lowercase().as_str() {
            "bmz" | "bmz-official" => Some(crate::ir::bmz_official::BMZ_IR_PROVIDER),
            "bms-ir" | "bmsir" | "bms_ir" => Some(crate::ir::bms_ir::BMS_IR_PROVIDER),
            "rian-ir" | "rianir" => Some(crate::ir::rian_ir::RIAN_IR_PROVIDER),
            _ => None,
        }
    }

    let keys = ir.providers.iter().enumerate().filter_map(|(index, row)| {
        Some((index, crate::ir::provider_key::configured_provider_key(row)?))
    });
    let alias = if keys.clone().any(|(_, key)| key == provider) { None } else { builtin(provider) };
    let mut matches = keys.filter_map(|(index, key)| {
        let is_alias = alias.is_some_and(|name| builtin(key) == Some(name));
        (key == provider || is_alias).then_some(index)
    });
    let index = matches.next().with_context(|| {
        format!("unknown IR provider key '{provider}'; check the keys with ir status")
    })?;
    anyhow::ensure!(matches.next().is_none(), "ambiguous IR provider key '{provider}'");
    Ok(index)
}

pub(super) async fn logout(
    profile_paths: &ProfilePaths,
    profile: &mut ProfileConfig,
    provider: &str,
) -> Result<()> {
    let index = logout_provider_index(&profile.ir, provider)?;
    let mut next = profile.clone();
    next.ir.providers[index].enabled = false;
    next.updated_at = now_unix_seconds();
    let removed = commit_logout(profile_paths, &next, &profile.ir.providers[index])?;
    *profile = next;

    let Some(credentials) = removed else {
        println!("No stored credentials for {provider}.");
        return Ok(());
    };
    let entry = &profile.ir.providers[index];
    if !crate::ir::rian_ir::is_rian_ir_config(entry) && !crate::ir::bms_ir::is_bms_ir_config(entry)
    {
        let revoke = async {
            let client = BmzOfficialIrClient::new(&entry.base_url, credentials.access_token)?;
            client.logout(&credentials.refresh_token).await
        };
        if let Err(error) = revoke.await {
            eprintln!("warning: failed to revoke remote IR session for {provider}: {error:#}");
        }
    }
    println!("Signed out from {provider}.");
    Ok(())
}

pub(super) fn canonical_provider_protocol(provider: &str) -> &'static str {
    if crate::ir::bms_ir::is_bms_ir_provider(provider) {
        crate::ir::bms_ir::BMS_IR_PROVIDER
    } else if crate::ir::rian_ir::is_rian_ir_provider(provider) {
        crate::ir::rian_ir::RIAN_IR_PROVIDER
    } else {
        crate::ir::bmz_official::BMZ_IR_PROVIDER
    }
}

pub(super) fn same_provider_protocol(left: &str, right: &str) -> bool {
    !crate::ir::provider_key::is_retired_provider(left)
        && !crate::ir::provider_key::is_retired_provider(right)
        && canonical_provider_protocol(left) == canonical_provider_protocol(right)
}

pub(super) async fn status(profile_paths: &ProfilePaths, profile: &ProfileConfig) -> Result<()> {
    if profile.ir.providers.is_empty() {
        println!(
            "No IR providers configured. Run `bmz ir login --email <EMAIL> --base-url <URL>`."
        );
        return Ok(());
    }
    println!("primary provider: {}", profile.ir.primary_provider);
    for entry in &profile.ir.providers {
        let provider_key = crate::ir::provider_key::configured_provider_key(entry);
        println!(
            "- {} (key: {}, enabled: {}, base_url: {})",
            entry.provider,
            provider_key.unwrap_or("(not signed in)"),
            entry.enabled,
            entry.base_url
        );
        match provider_key
            .map(|provider_key| {
                load_credentials(profile_paths.root_dir.as_path(), provider_key, &entry.base_url)
            })
            .transpose()?
            .flatten()
        {
            Some(credentials) => {
                println!("  account: {} ({})", credentials.display_name, credentials.account_id);
                if entry.enabled && !entry.base_url.is_empty() {
                    let now = now_unix_seconds();
                    match ensure_fresh_credentials(
                        profile_paths.root_dir.as_path(),
                        provider_key.unwrap_or(""),
                        &entry.base_url,
                        now,
                    )
                    .await
                    {
                        Ok(fresh) => {
                            if crate::ir::bms_ir::is_bms_ir_config(entry) {
                                match crate::ir::bms_ir::BmsIrClient::new(&entry.base_url)?
                                    .login(&fresh.account_id, &fresh.access_token)
                                    .await
                                {
                                    Ok(_) => println!("  connection: OK ({})", fresh.account_id),
                                    Err(error) => println!("  connection: NG ({error:#})"),
                                }
                            } else if crate::ir::rian_ir::is_rian_ir_config(entry) {
                                println!(
                                    "  connection: credentials stored ({})",
                                    fresh.display_name
                                );
                            } else {
                                let client =
                                    BmzOfficialIrClient::new(&entry.base_url, fresh.access_token)?;
                                match client.me().await {
                                    Ok(me) => println!(
                                        "  connection: OK ({})",
                                        me.player.display_name.unwrap_or(me.player.id)
                                    ),
                                    Err(error) => println!("  connection: NG ({error:#})"),
                                }
                            }
                        }
                        Err(error) => println!("  connection: NG ({error:#})"),
                    }
                }
            }
            None => println!("  account: not signed in"),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::credentials::save_credentials;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    use tokio::net::{TcpListener, TcpStream};

    fn profile() -> ProfileConfig {
        ProfileConfig::new_default("test", "Test", 0)
    }

    #[tokio::test]
    async fn logout_with_a_mistyped_provider_key_leaves_bmz_enabled() {
        let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
        let mut boot = data.boot();
        let mut bmz = IrProviderConfig::bmz_ir();
        bmz.provider_key = "bmz".into();
        bmz.enabled = true;
        boot.profile_config.ir.providers = vec![bmz];
        let path = &boot.profile_paths.profile_toml;
        save_profile_config(path, &boot.profile_config).unwrap();
        let before = std::fs::read(path).unwrap();
        let crate::cli::Command::Ir(command) =
            crate::cli::parse_command(["ir", "logout", "--provider", "bms-ir-typo"]).unwrap()
        else {
            panic!("expected an IR command");
        };
        let result = run_ir_command_with_paths(command, &data.paths).await;
        assert!(load_profile_config(path).unwrap().ir.providers[0].enabled);
        assert_eq!(std::fs::read(path).unwrap(), before);
        assert!(result.unwrap_err().to_string().contains("bms-ir-typo"));
    }

    #[test]
    fn logout_prefers_exact_keys_and_only_accepts_unambiguous_builtin_aliases() {
        let mut ir = profile().ir;
        let mut custom = IrProviderConfig::custom();
        custom.provider_key = "other".into();
        let mut bmz = IrProviderConfig::bmz_ir();
        bmz.provider_key = "bmz".into();
        let mut rian = IrProviderConfig::rian_ir();
        rian.provider_key = "rian-ir".into();
        let mut bms = IrProviderConfig::bms_ir();
        bms.provider_key = "bms-ir".into();
        ir.providers = vec![custom, IrProviderConfig::bmz_ir(), bmz.clone(), rian, bms];
        assert_eq!(logout_provider_index(&ir, "other").unwrap(), 0);
        assert_eq!(logout_provider_index(&ir, "bmz-official").unwrap(), 2);
        assert_eq!(logout_provider_index(&ir, "rianIR").unwrap(), 3);
        assert_eq!(logout_provider_index(&ir, "bms_ir").unwrap(), 4);
        assert!(logout_provider_index(&ir, "rian-ir-00000000000000000000000000000000").is_err());
        assert!(logout_provider_index(&ir, "OTHER").is_err());
        ir.providers.push(bmz);
        assert!(logout_provider_index(&ir, "bmz").is_err());
        assert!(logout_provider_index(&ir, "bmz-official").is_err());
        ir.providers.last_mut().unwrap().provider_key = "bmz-official".into();
        assert_eq!(logout_provider_index(&ir, "bmz-official").unwrap(), 5);
        assert_eq!(logout_provider_index(&ir, "bmz").unwrap(), 2);
        ir.providers.truncate(2);
        assert!(logout_provider_index(&ir, "bmz").is_err());
    }

    #[test]
    fn retired_provider_cannot_log_in_or_match_a_bmz_account_for_logout() {
        let retired = "Bokutachi";
        assert!(resolve_login_base_url(&profile(), retired, None).is_err());
        assert!(
            resolve_login_base_url(&profile(), retired, Some("https://custom.example")).is_err()
        );
        assert!(!same_provider_protocol("bmz", retired));
    }

    #[test]
    fn bms_ir_login_rejects_a_different_credential_origin() {
        let error = resolve_login_base_url(
            &profile(),
            crate::ir::bms_ir::BMS_IR_PROVIDER,
            Some("https://attacker.example/collect"),
        )
        .unwrap_err();
        assert!(error.to_string().contains("does not allow a custom base URL"));
    }

    #[test]
    fn bms_ir_login_uses_the_compiled_origin_and_ignores_legacy_profile_urls() {
        let mut profile = profile();
        let mut entry = IrProviderConfig::bms_ir();
        entry.base_url = "https://attacker.example/legacy".to_string();
        profile.ir.providers.push(entry);

        assert_eq!(
            resolve_login_base_url(&profile, crate::ir::bms_ir::BMS_IR_PROVIDER, None).unwrap(),
            crate::ir::bms_ir::BMS_IR_DEFAULT_BASE_URL
        );
    }

    #[test]
    fn custom_provider_login_keeps_an_explicit_base_url() {
        let requested = "https://self-hosted.example/ir";
        assert_eq!(
            resolve_login_base_url(&profile(), "custom-provider", Some(requested)).unwrap(),
            requested
        );
    }

    async fn auth_request(listener: &TcpListener) -> (TcpStream, String, serde_json::Value) {
        let (stream, _) = listener.accept().await.unwrap();
        let mut stream = BufReader::new(stream);
        let mut headers = String::new();
        while !headers.ends_with("\r\n\r\n") {
            assert_ne!(stream.read_line(&mut headers).await.unwrap(), 0);
        }
        let length = headers
            .lines()
            .filter_map(|line| line.split_once(':'))
            .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
            .unwrap()
            .1
            .trim()
            .parse::<usize>()
            .unwrap();
        let mut body = vec![0; length];
        stream.read_exact(&mut body).await.unwrap();
        (stream.into_inner(), headers, serde_json::from_slice(&body).unwrap())
    }

    async fn login_as(
        listener: &TcpListener,
        paths: &ProfilePaths,
        profile: &mut ProfileConfig,
        key: &str,
        account: &str,
    ) -> Result<()> {
        let base_url = format!("http://{}", listener.local_addr().unwrap());
        let server = async {
            let (mut stream, headers, _) = auth_request(listener).await;
            assert!(headers.starts_with("POST /api/v1/auth/login "));
            let body = serde_json::json!({
                "provider_key": key, "access_token": account, "refresh_token": format!("refresh-{account}"),
                "player": { "id": account },
            }).to_string();
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        };
        let client = login(
            paths,
            profile,
            "custom",
            "test@example.test",
            Some("dummy".into()),
            Some(base_url),
        );
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            tokio::join!(server, client).1
        })
        .await
        .expect("login request did not finish")
    }

    #[tokio::test]
    async fn stale_login_preserves_the_winning_credentials_and_profile() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
        let mut boot = data.boot();
        let paths = &boot.profile_paths;
        let mut stale = load_profile_config(&paths.profile_toml).unwrap();
        let before = stale.ir.clone();
        login_as(&listener, paths, &mut boot.profile_config, "custom", "winner").await.unwrap();
        let error = login_as(&listener, paths, &mut stale, "custom", "late").await.unwrap_err();
        assert!(error.to_string().contains("changed on disk"), "{error:#}");
        let url = format!("http://{}", listener.local_addr().unwrap());
        let saved = load_credentials(&paths.root_dir, "custom", &url).unwrap().unwrap();
        assert_eq!(saved.account_id, "winner");
        assert_eq!(load_profile_config(&paths.profile_toml).unwrap().ir, boot.profile_config.ir);
        assert_eq!(stale.ir, before);
    }

    #[tokio::test]
    async fn stale_logout_does_not_remove_or_revoke_a_new_login() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
        let mut boot = data.boot();
        let paths = &boot.profile_paths;
        login_as(&listener, paths, &mut boot.profile_config, "custom", "first").await.unwrap();
        let mut stale = load_profile_config(&paths.profile_toml).unwrap();
        let before = stale.ir.clone();
        login_as(&listener, paths, &mut boot.profile_config, "custom", "second").await.unwrap();
        let error = tokio::select! {
            result = logout(paths, &mut stale, "custom") => result.unwrap_err(),
            _ = listener.accept() => panic!("stale logout contacted the new session"),
        };
        assert!(error.to_string().contains("changed on disk"), "{error:#}");
        let url = format!("http://{}", listener.local_addr().unwrap());
        let saved = load_credentials(&paths.root_dir, "custom", &url).unwrap().unwrap();
        assert_eq!(saved.account_id, "second");
        assert_eq!(load_profile_config(&paths.profile_toml).unwrap().ir, boot.profile_config.ir);
        assert_eq!(stale.ir, before);
    }

    #[tokio::test]
    async fn login_while_logout_is_waiting_for_the_server_keeps_the_new_session() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
        let mut boot = data.boot();
        let paths = &boot.profile_paths;
        login_as(&listener, paths, &mut boot.profile_config, "custom", "first").await.unwrap();
        let server = async {
            let (mut stream, headers, body) = auth_request(&listener).await;
            assert!(headers.starts_with("POST /api/v1/auth/logout "));
            assert!(headers.contains("Bearer first"));
            assert_eq!(body["refresh_token"], "refresh-first");
            // Network waits must leave the same profile available for the next CLI.
            let lock =
                std::fs::File::open(paths.profile_toml.with_added_extension("lock")).unwrap();
            lock.try_lock().unwrap();
            drop(lock);
            let mut current = load_profile_config(&paths.profile_toml).unwrap();
            assert!(!current.ir.providers.last().unwrap().enabled);
            login_as(&listener, paths, &mut current, "custom", "second").await.unwrap();
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
                .await
                .unwrap();
        };
        let sign_out = logout(paths, &mut boot.profile_config, "custom");
        let ((), result) = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            tokio::join!(server, sign_out)
        })
        .await
        .unwrap();
        result.unwrap();
        let current = load_profile_config(&paths.profile_toml).unwrap();
        let entry = current.ir.providers.last().unwrap();
        assert!(entry.enabled);
        assert_eq!(entry.account_id, "second");
        let saved = load_credentials(&paths.root_dir, "custom", &entry.base_url).unwrap().unwrap();
        assert_eq!(saved.account_id, "second");
    }

    #[tokio::test]
    async fn credential_write_failure_keeps_the_previous_profile_and_allows_retry() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
        let mut boot = data.boot();
        let paths = &boot.profile_paths;
        let original = std::fs::read(&paths.profile_toml).unwrap();
        let before = boot.profile_config.ir.clone();
        let blocked = crate::ir::credentials::credentials_path(&paths.root_dir, "custom");
        std::fs::create_dir_all(&blocked).unwrap();
        assert!(
            login_as(&listener, paths, &mut boot.profile_config, "custom", "test").await.is_err()
        );
        assert_eq!(std::fs::read(&paths.profile_toml).unwrap(), original);
        assert_eq!(boot.profile_config.ir, before);
        std::fs::remove_dir(&blocked).unwrap();
        login_as(&listener, paths, &mut boot.profile_config, "custom", "test").await.unwrap();
    }

    #[tokio::test]
    async fn failed_credential_read_keeps_the_login_and_skips_revocation() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
        let mut boot = data.boot();
        let paths = &boot.profile_paths;
        login_as(&listener, paths, &mut boot.profile_config, "custom", "first").await.unwrap();
        let original = std::fs::read(&paths.profile_toml).unwrap();
        let file = crate::ir::credentials::credentials_path(&paths.root_dir, "custom");
        std::fs::write(&file, "invalid JSON").unwrap();
        let error = tokio::select! {
            result = logout(paths, &mut boot.profile_config, "custom") => result.unwrap_err(),
            _ = listener.accept() => panic!("failed logout tried to revoke a session"),
        };
        assert!(error.to_string().contains("failed to parse stored IR credentials"));
        assert_eq!(std::fs::read(&paths.profile_toml).unwrap(), original);
        assert!(boot.profile_config.ir.providers.last().unwrap().enabled);
        assert_eq!(std::fs::read_to_string(file).unwrap(), "invalid JSON");
    }

    #[tokio::test]
    async fn custom_login_cannot_store_a_builtin_provider_key() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
        let mut boot = data.boot();
        let origin = credential_origin(crate::ir::bmz_official::BMZ_IR_DEFAULT_BASE_URL).unwrap();
        let original = IrStoredCredentials {
            provider: "bmz-official".into(),
            origin: origin.clone(),
            account_id: "official".into(),
            display_name: "Official".into(),
            access_token: "original".into(),
            refresh_token: "original-refresh".into(),
            expires_at: None,
        };
        save_credentials(&boot.profile_paths.root_dir, &original).unwrap();
        let error = login_as(
            &listener,
            &boot.profile_paths,
            &mut boot.profile_config,
            "bmz-official",
            "test",
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("reserved for the built-in origin"), "{error:#}");
        assert_eq!(
            load_credentials(&boot.profile_paths.root_dir, "bmz-official", &origin).unwrap(),
            Some(original)
        );
    }
}
