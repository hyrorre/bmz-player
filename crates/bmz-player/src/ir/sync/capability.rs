//! Learns BMS-IR's capabilities for LR2 plays. LR2 asks for no ranking, so nothing else does
//! before a result, and a score is queued only once a login has said LR2 is accepted.
//!
//! This runs beside the job worker, only while the active rule is LR2.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::sync::watch;
use tokio::time::Instant;

use super::{IR_SYNC_LOOP_INTERVAL_SECS, IrSyncFailureClass, credentials_for_account};
use crate::config::profile_config::{IrConfig, IrProviderConfig};
use crate::ir::credentials::load_credentials;

/// The longest wait between two tries, unless the server asks for more.
const MAX_BACKOFF: Duration = Duration::from_secs(60 * 60);

/// The account and token a login was refused with.
type Login = Option<(String, String)>;

enum Wait {
    Backoff { until: Instant, failures: u32 },
    NewCredentials(Login),
}

#[derive(Default)]
struct CapabilityWarmup {
    waits: HashMap<String, Wait>,
}

impl CapabilityWarmup {
    /// Asks every BMS-IR provider whose capabilities are unknown and due.
    async fn step(&mut self, profile_root: &Path, ir_config: &IrConfig, now: Instant) {
        for provider in ir_config.providers.iter().filter(|provider| {
            provider.enabled && !provider.base_url.is_empty() && !provider.account_id.is_empty()
        }) {
            let Some(session) = crate::ir::bms_ir::RankingSession::for_provider(provider) else {
                continue;
            };
            if session.is_known() {
                self.waits.remove(&provider.base_url);
                continue;
            }
            let failures = match self.waits.get(&provider.base_url) {
                Some(Wait::Backoff { until, .. }) if now < *until => continue,
                Some(Wait::Backoff { failures, .. }) => *failures,
                Some(Wait::NewCredentials(refused)) => {
                    if *refused == stored_login(profile_root, provider) {
                        continue;
                    }
                    0
                }
                None => 0,
            };
            // Another path was told to wait. Nothing is asked, so this is not a failure of ours.
            if crate::ir::bms_ir::RankingSession::login_waits(
                &provider.base_url,
                &provider.account_id,
                now,
            ) {
                continue;
            }
            let unix_now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |elapsed| elapsed.as_secs() as i64);
            let credentials =
                credentials_for_account(profile_root, provider, &provider.account_id, unix_now)
                    .await;
            let (error, signed_out) = match credentials {
                Err(error) => (error, true),
                Ok(credentials) => {
                    let looked_up = async {
                        crate::ir::bms_ir::BmsIrClient::new(&provider.base_url)?
                            .ranking_capabilities_at(
                                &credentials.account_id,
                                &credentials.access_token,
                                now,
                            )
                            .await
                    }
                    .await;
                    match looked_up {
                        Ok(_) => {
                            self.waits.remove(&provider.base_url);
                            continue;
                        }
                        Err(error) => (error, false),
                    }
                }
            };
            tracing::debug!(%error, "failed to look up BMS-IR capabilities");
            let refused = signed_out
                || matches!(
                    super::outcome::classify_submission_error(&error),
                    IrSyncFailureClass::Unauthorized | IrSyncFailureClass::Moderated(_)
                );
            let wait = if refused {
                Wait::NewCredentials(stored_login(profile_root, provider))
            } else {
                let exponential = Duration::from_secs(IR_SYNC_LOOP_INTERVAL_SECS)
                    .saturating_mul(1 << failures.min(16))
                    .min(MAX_BACKOFF);
                let asked = crate::ir::http_error::retry_after_seconds_from_error(&error)
                    .map_or(Duration::ZERO, Duration::from_secs);
                let delay = exponential.max(asked);
                Wait::Backoff {
                    until: now.checked_add(delay).unwrap_or(now + MAX_BACKOFF),
                    failures: failures.saturating_add(1),
                }
            };
            self.waits.insert(provider.base_url.clone(), wait);
        }
    }
}

fn stored_login(profile_root: &Path, provider: &IrProviderConfig) -> Login {
    let key = crate::ir::provider_key::configured_provider_key(provider)?;
    let credentials = load_credentials(profile_root, key, &provider.base_url).ok()??;
    Some((credentials.account_id, credentials.access_token))
}

/// Looks up what is missing while `lr2_rule` is set, until `stop` is. A stop also drops a request
/// in flight. BMS-IR tokens do not expire, so no token refresh can be cut off by that.
pub(crate) async fn run_bms_ir_capability_warmup(
    profile_root: PathBuf,
    ir_config: IrConfig,
    mut lr2_rule: watch::Receiver<bool>,
    mut stop: watch::Receiver<bool>,
) {
    let mut warmup = CapabilityWarmup::default();
    let interval = Duration::from_secs(IR_SYNC_LOOP_INTERVAL_SECS);
    while !*stop.borrow() {
        let lr2 = *lr2_rule.borrow_and_update();
        if lr2 {
            tokio::select! {
                _ = stop.changed() => return,
                () = warmup.step(&profile_root, &ir_config, Instant::now()) => {}
            }
        }
        tokio::select! {
            _ = stop.changed() => return,
            changed = lr2_rule.changed() => {
                if changed.is_err() {
                    return;
                }
            }
            () = tokio::time::sleep(interval), if lr2 => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;
    use crate::ir::bms_ir::RankingSession;
    use crate::ir::credentials::{IrStoredCredentials, credential_origin, save_credentials};

    /// A BMS-IR that answers every login with `status`, counting them.
    async fn server(
        status: &'static str,
        headers: &'static str,
        body: String,
    ) -> (String, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_url = format!("http://{}", listener.local_addr().unwrap());
        let logins = Arc::new(AtomicUsize::new(0));
        let seen = Arc::clone(&logins);
        tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut buf = vec![0u8; 65_536];
                let _ = stream.read(&mut buf).await.unwrap();
                seen.fetch_add(1, Ordering::SeqCst);
                let response = format!(
                    "HTTP/1.1 {status}\r\n{headers}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(response.as_bytes()).await.unwrap();
            }
        });
        (base_url, logins)
    }

    fn sign_in(root: &Path, base_url: &str, player_id: &str, token: &str) -> IrConfig {
        let mut provider = IrProviderConfig::bms_ir();
        provider.provider_key = crate::ir::bms_ir::BMS_IR_PROVIDER.to_string();
        provider.base_url = base_url.to_string();
        provider.account_id = player_id.to_string();
        provider.enabled = true;
        save_credentials(
            root,
            &IrStoredCredentials {
                provider: provider.provider_key.clone(),
                origin: credential_origin(base_url).unwrap(),
                account_id: player_id.to_string(),
                display_name: String::new(),
                access_token: token.to_string(),
                refresh_token: String::new(),
                expires_at: None,
            },
        )
        .unwrap();
        IrConfig { providers: vec![provider], ..IrConfig::default() }
    }

    #[tokio::test]
    async fn a_login_teaches_the_capabilities_once() {
        let root = tempfile::tempdir().unwrap();
        let body = r#"{"ok":true,"player_id":7700201,"capabilities":{"lr2_rule_submit":true}}"#;
        let (base_url, logins) = server("200 OK", "", body.into()).await;
        let config = sign_in(root.path(), &base_url, "7700201", "game-token");
        let session = RankingSession::for_provider(&config.providers[0]).unwrap();
        let mut warmup = CapabilityWarmup::default();

        warmup.step(root.path(), &config, Instant::now()).await;
        assert!(session.lr2_rule_submit());
        warmup.step(root.path(), &config, Instant::now() + MAX_BACKOFF).await;
        assert_eq!(logins.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_refused_login_waits_for_other_credentials() {
        let root = tempfile::tempdir().unwrap();
        let (base_url, logins) = server("401 Unauthorized", "", "{}".into()).await;
        let config = sign_in(root.path(), &base_url, "7700202", "old-token");
        let mut warmup = CapabilityWarmup::default();
        let start = Instant::now();

        for hours in 0..3 {
            warmup.step(root.path(), &config, start + MAX_BACKOFF * hours).await;
        }
        assert_eq!(logins.load(Ordering::SeqCst), 1);
        sign_in(root.path(), &base_url, "7700202", "new-token");
        warmup.step(root.path(), &config, start).await;
        assert_eq!(logins.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn other_failures_back_off_and_honour_retry_after() {
        for (status, headers, waits, player_id) in [
            ("500 Internal Server Error", "", [30, 60, 120], "7700203"),
            ("429 Too Many Requests", "Retry-After: 900\r\n", [900, 900, 900], "7700204"),
        ] {
            let root = tempfile::tempdir().unwrap();
            let (base_url, logins) = server(status, headers, "{}".into()).await;
            let config = sign_in(root.path(), &base_url, player_id, "game-token");
            let mut warmup = CapabilityWarmup::default();
            let mut now = Instant::now();

            warmup.step(root.path(), &config, now).await;
            for (tries, wait) in waits.into_iter().enumerate() {
                let early = now + Duration::from_secs(wait - 1);
                warmup.step(root.path(), &config, early).await;
                assert_eq!(logins.load(Ordering::SeqCst), tries + 1, "{status} {wait}");
                // The server's wait is counted from its answer, just after `now`.
                now += Duration::from_secs(wait + 1);
                warmup.step(root.path(), &config, now).await;
                assert_eq!(logins.load(Ordering::SeqCst), tries + 2, "{status} {wait}");
            }
        }
    }

    /// Nothing is asked until the rule is LR2, and a stop ends a request that never answers.
    #[tokio::test]
    async fn only_lr2_asks_and_stop_cancels_the_request() {
        let root = tempfile::tempdir().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_url = format!("http://{}", listener.local_addr().unwrap());
        let config = sign_in(root.path(), &base_url, "7700205", "game-token");
        let (lr2_tx, lr2_rx) = watch::channel(false);
        let (stop_tx, stop_rx) = watch::channel(false);
        let task = tokio::spawn(run_bms_ir_capability_warmup(
            root.path().to_path_buf(),
            config,
            lr2_rx,
            stop_rx,
        ));

        let quiet = tokio::time::timeout(Duration::from_millis(300), listener.accept()).await;
        assert!(quiet.is_err(), "asked while the rule was not LR2");
        lr2_tx.send_replace(true);
        let request =
            tokio::time::timeout(Duration::from_secs(5), listener.accept()).await.unwrap().unwrap();
        stop_tx.send_replace(true);
        tokio::time::timeout(Duration::from_secs(1), task).await.unwrap().unwrap();
        drop(request);
    }
}
