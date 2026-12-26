//! Asks the development relay whether it answers (`GET /health`), for the arena page. The window
//! thread only looks at the answer; a tokio task waits for it.

use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;

use crate::ui::ArenaHealth;

const TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Default)]
pub(in crate::app) struct HealthProbe {
    state: ArenaHealth,
    pending: Option<Receiver<bool>>,
}

impl HealthProbe {
    /// `address` has been accepted by `RelayUrl`: it is `http` on this computer, without a path.
    pub fn check(&mut self, address: &str) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            self.state = ArenaHealth::Failed;
            return;
        };
        let url = format!("{}/health", address.trim_end_matches('/'));
        let (tx, rx) = mpsc::channel();
        runtime.spawn(async move {
            let _ = tx.send(answers(&url).await);
        });
        self.state = ArenaHealth::Checking;
        self.pending = Some(rx);
    }

    pub fn state(&mut self) -> ArenaHealth {
        let answer = match self.pending.as_ref().map(Receiver::try_recv) {
            Some(Ok(ok)) => ok,
            Some(Err(TryRecvError::Disconnected)) => false,
            Some(Err(TryRecvError::Empty)) | None => return self.state,
        };
        self.pending = None;
        self.state = if answer { ArenaHealth::Ok } else { ArenaHealth::Failed };
        self.state
    }
}

/// As the relay is on this computer, neither a proxy nor a redirect is followed.
async fn answers(url: &str) -> bool {
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(TIMEOUT)
        .build();
    let Ok(client) = client else { return false };
    client.get(url).send().await.is_ok_and(|response| response.status().is_success())
}
