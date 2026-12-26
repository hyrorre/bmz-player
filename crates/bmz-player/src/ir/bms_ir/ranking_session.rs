//! A login fixes the ranking mode for its lifetime. Saved game tokens have no
//! expiry, so restore that information lazily on the first ranking request.
use super::{BmsIrClient, IrProviderConfig, is_bms_ir_config, parse_player_id};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use tokio::sync::OnceCell;

type Sessions = HashMap<(String, u64), RankingSession>;
static SESSIONS: LazyLock<Mutex<Sessions>> = LazyLock::new(Mutex::default);

/// The cell is also the Select cache key. A new login replaces the cell rather
/// than changing the mode underneath cached results or an in-flight request.
#[derive(Clone, Debug, Default)]
pub(crate) struct RankingSession(Arc<OnceCell<bool>>);

impl PartialEq for RankingSession {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl RankingSession {
    fn for_player(base_url: &str, player_id: u64) -> Self {
        SESSIONS
            .lock()
            .unwrap()
            .entry((base_url.trim_end_matches('/').to_owned(), player_id))
            .or_default()
            .clone()
    }

    pub(crate) fn current(base_url: &str, account_id: &str) -> Option<Self> {
        Some(Self::for_player(base_url, parse_player_id(account_id).ok()?))
    }

    pub(crate) fn for_provider(provider: &IrProviderConfig) -> Option<Self> {
        if !is_bms_ir_config(provider) {
            return None;
        }
        Self::current(&provider.base_url, &provider.account_id)
    }

    pub(crate) fn all_rules(&self) -> Option<bool> {
        self.0.get().copied()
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

    pub(crate) fn logged_in(base_url: &str, player_id: u64, all_rules: bool) {
        SESSIONS.lock().unwrap().insert(
            (base_url.trim_end_matches('/').to_owned(), player_id),
            Self(Arc::new(OnceCell::new_with(Some(all_rules)))),
        );
    }
}

impl BmsIrClient {
    pub(super) async fn ranking_all_rules(
        &self,
        player_id: &str,
        game_token: &str,
    ) -> anyhow::Result<bool> {
        let id = parse_player_id(player_id)?;
        let session = RankingSession::for_player(self.base_url.as_str(), id);
        let mode = session.0.get_or_try_init(|| self.check_login(id, game_token)).await?;
        Ok(*mode)
    }
}
