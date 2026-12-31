//! A login fixes the ranking capabilities for its lifetime. Saved game tokens have no
//! expiry, so restore that information lazily on the first ranking request.
use super::{
    BmsIrCapabilities, BmsIrClient, IrProviderConfig, Url, is_bms_ir_config, parse_http_base_url,
    parse_player_id,
};
use crate::ir::http_error::{
    http_response_error, retry_after_seconds_from_error, status_code_from_error,
};
use reqwest::StatusCode;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;
use tokio::sync::OnceCell;
use tokio::time::Instant;

type Sessions = HashMap<(String, u64), RankingSession>;
/// Until when each account waits, and the status that asked for it.
type LoginWaits = HashMap<(String, u64), (Instant, StatusCode)>;
static SESSIONS: LazyLock<Mutex<Sessions>> = LazyLock::new(Mutex::default);

/// Accounts whose `/login` the server asked to wait for. Shared by everything that logs in by
/// itself: the warm-up, queued scores and rankings.
static LOGIN_WAITS: LazyLock<Mutex<LoginWaits>> = LazyLock::new(Mutex::default);

/// The wait after a 429 without `Retry-After`: the first step of the job queue's backoff.
const DEFAULT_LOGIN_WAIT: Duration = Duration::from_secs(60);

/// The cell is also the Select cache key. A new login replaces the cell rather
/// than changing the mode underneath cached results or an in-flight request.
#[derive(Clone, Debug, Default)]
pub(crate) struct RankingSession(Arc<OnceCell<BmsIrCapabilities>>);

impl PartialEq for RankingSession {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl RankingSession {
    fn key(base_url: &Url, player_id: u64) -> (String, u64) {
        // Requests use absolute API paths. Match fixed_base_url's origin check.
        (base_url.origin().ascii_serialization(), player_id)
    }

    pub(super) fn for_player(base_url: &Url, player_id: u64) -> Self {
        let key = Self::key(base_url, player_id);
        SESSIONS.lock().unwrap().entry(key).or_default().clone()
    }

    pub(crate) fn current(base_url: &str, account_id: &str) -> Option<Self> {
        Some(Self::for_player(
            &parse_http_base_url(base_url).ok()?,
            parse_player_id(account_id).ok()?,
        ))
    }

    pub(crate) fn for_provider(provider: &IrProviderConfig) -> Option<Self> {
        if !is_bms_ir_config(provider) {
            return None;
        }
        Self::current(&provider.base_url, &provider.account_id)
    }

    pub(crate) fn all_rules(&self) -> Option<bool> {
        self.0.get().map(|caps| caps.ranking_all_rules)
    }

    pub(crate) fn old_ir_ghost(&self) -> bool {
        self.0.get().is_some_and(|caps| caps.old_ir_ghost)
    }

    /// Whether the capabilities have been learned from a login.
    pub(crate) fn is_known(&self) -> bool {
        self.0.get().is_some()
    }

    /// True only when a login said so; unknown is false and nothing is queued.
    pub(crate) fn lr2_rule_submit(&self) -> bool {
        self.0.get().is_some_and(|caps| caps.lr2_rule_submit)
    }

    /// A background fetch can pick up different credentials after an account switch.
    pub(crate) fn check_current(
        expected: Option<&Self>,
        base_url: &str,
        account_id: &str,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            expected.is_some() && expected == Self::current(base_url, account_id).as_ref(),
            "BMS-IR ranking session changed"
        );
        Ok(())
    }

    pub(crate) fn record_login(base_url: &Url, player_id: u64, capabilities: BmsIrCapabilities) {
        LOGIN_WAITS.lock().unwrap().remove(&Self::key(base_url, player_id));
        SESSIONS.lock().unwrap().insert(
            Self::key(base_url, player_id),
            Self(Arc::new(OnceCell::new_with(Some(capabilities)))),
        );
    }

    /// How long `/login` still has to wait at `now`, and the status that asked for it.
    fn wait_for(key: &(String, u64), now: Instant) -> Option<(Duration, StatusCode)> {
        let waits = LOGIN_WAITS.lock().unwrap();
        let (until, status) = *waits.get(key)?;
        (until > now).then(|| (until - now, status))
    }

    /// Whether an automatic login of this account has to wait at `now`.
    pub(crate) fn login_waits(base_url: &str, account_id: &str, now: Instant) -> bool {
        let (Ok(url), Ok(id)) = (parse_http_base_url(base_url), parse_player_id(account_id)) else {
            return false;
        };
        Self::wait_for(&Self::key(&url, id), now).is_some()
    }

    /// Remembers what a failed `/login` answered at `now` asks every later one to wait.
    pub(super) fn record_login_failure(
        base_url: &Url,
        player_id: u64,
        error: &anyhow::Error,
        now: Instant,
    ) {
        let Some(status) = status_code_from_error(error) else {
            return;
        };
        let delay = match retry_after_seconds_from_error(error) {
            Some(seconds) => Duration::from_secs(seconds),
            None if status == StatusCode::TOO_MANY_REQUESTS => DEFAULT_LOGIN_WAIT,
            None => return,
        };
        // A server can name any number of seconds; a day is past any retry that matters.
        let until = now + delay.min(Duration::from_secs(24 * 60 * 60));
        // A later failure, such as of a login by hand during the wait, never shortens it.
        let mut waits = LOGIN_WAITS.lock().unwrap();
        let wait = waits.entry(Self::key(base_url, player_id)).or_insert((until, status));
        if until > wait.0 {
            *wait = (until, status);
        }
    }

    #[cfg(test)]
    pub(crate) fn end_login_wait(base_url: &str, account_id: &str) {
        let url = parse_http_base_url(base_url).unwrap();
        let key = Self::key(&url, parse_player_id(account_id).unwrap());
        LOGIN_WAITS.lock().unwrap().get_mut(&key).expect("a login wait").0 = Instant::now();
    }

    #[cfg(test)]
    pub(crate) fn logged_in_with(base_url: &Url, player_id: u64, caps: BmsIrCapabilities) {
        Self::record_login(base_url, player_id, caps);
    }

    #[cfg(test)]
    pub(crate) fn logged_in(base_url: &Url, player_id: u64, ranking_all_rules: bool) {
        Self::record_login(
            base_url,
            player_id,
            BmsIrCapabilities { ranking_all_rules, ..Default::default() },
        );
    }
}

impl BmsIrClient {
    pub(crate) async fn ranking_capabilities(
        &self,
        player_id: &str,
        game_token: &str,
    ) -> anyhow::Result<BmsIrCapabilities> {
        self.ranking_capabilities_at(player_id, game_token, Instant::now()).await
    }

    /// [`Self::ranking_capabilities`] for a caller that keeps its own time. Before the time the
    /// server asked to wait for, fails like the refused login did without sending one.
    pub(crate) async fn ranking_capabilities_at(
        &self,
        player_id: &str,
        game_token: &str,
        at: Instant,
    ) -> anyhow::Result<BmsIrCapabilities> {
        let id = parse_player_id(player_id)?;
        let session = RankingSession::for_player(&self.base_url, id);
        // The cell runs one login at a time, so the one after a refused login sees its wait.
        let caps = session
            .0
            .get_or_try_init(|| async {
                let key = RankingSession::key(&self.base_url, id);
                if let Some((left, status)) = RankingSession::wait_for(&key, at.max(Instant::now()))
                {
                    let seconds = left.as_secs() + u64::from(left.subsec_nanos() != 0);
                    return Err(http_response_error(
                        "BMS-IR login",
                        status,
                        "",
                        Some(&seconds.to_string()),
                    )
                    .context("BMS-IR login is waiting for the time the server asked for"));
                }
                self.check_login(id, game_token, at).await
            })
            .await?;
        Ok(*caps)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_and_client_share_a_login_only_on_the_same_origin() {
        let mut provider = IrProviderConfig::bms_ir();
        provider.base_url = "  HTTPS://Ranking-Session.TEST:443/path/?foo=1#x  ".into();
        provider.account_id = "123".into();
        let old = RankingSession::for_provider(&provider).unwrap();
        let client = BmsIrClient::new_with_timeout(
            "https://ranking-session.test/",
            std::time::Duration::from_secs(1),
        )
        .unwrap();
        assert_eq!(old, RankingSession::for_player(&client.base_url, 123));
        RankingSession::logged_in(&client.base_url, 123, true);
        let new = RankingSession::for_provider(&provider).unwrap();
        assert_ne!(old, new);
        assert_eq!(new.all_rules(), Some(true));
        for url in ["http://ranking-session.test:80", "https://ranking-session.test:8443"] {
            assert_ne!(new, RankingSession::current(url, "123").unwrap());
        }
        assert!(RankingSession::current("https://user@ranking-session.test", "123").is_none());
    }
}
