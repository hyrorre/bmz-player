//! Read-only chart queries shared by player integrations.
use std::path::PathBuf;
use std::sync::atomic::Ordering;

use tokio::sync::oneshot;
use winit::event_loop::EventLoopProxy;

use super::{AppUserEvent, WinitApp};
use crate::config::app_config::PathEntry;
use crate::ir::folder_privacy::FolderPrivacy;
use crate::screens::select_model::SelectChartRow;
use crate::storage::common::hash_to_hex;
use crate::storage::library_db::LibraryDatabase;

#[cfg(test)]
mod tests;

pub(super) enum Query {
    Selected,
    Lookup([u8; 32]),
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum QueryError {
    Busy,
    Missing,
}

/// Only these fields can leave the player. Never serialize a library row.
pub(super) struct ChartInfo {
    pub(super) sha256: String,
    pub(super) title: String,
    pub(super) length_ms: i64,
    pub(super) has_bms_random: bool,
}

// Keep thread dispatch here so callers never perform library I/O on the window thread.
pub(super) struct Request {
    query: Query,
    reply: oneshot::Sender<Result<Snapshot, QueryError>>,
}

impl Query {
    pub(super) async fn execute(
        self,
        proxy: &EventLoopProxy<AppUserEvent>,
    ) -> Result<ChartInfo, QueryError> {
        let (reply, rx) = oneshot::channel();
        proxy
            .send_event(AppUserEvent::ChartQuery(Request { query: self, reply }))
            .map_err(|_| QueryError::Busy)?;
        let snapshot = rx.await.map_err(|_| QueryError::Busy)??;
        tokio::task::spawn_blocking(move || snapshot.resolve())
            .await
            .map_err(|_| QueryError::Busy)?
            .ok_or(QueryError::Missing)
    }
}

impl Request {
    pub(super) fn capture(self, app: &WinitApp) {
        if !self.reply.is_closed() {
            let _ = self.reply.send(app.chart_query_snapshot(self.query));
        }
    }
}

struct Snapshot {
    library_path: PathBuf,
    profile_root: PathBuf,
    blocked_roots: Vec<PathEntry>,
    sha256: [u8; 32],
}

// Table hints can refer to charts that are not installed.
fn selected_hash(ready: bool, row: Option<&SelectChartRow>) -> Result<[u8; 32], QueryError> {
    if !ready {
        return Err(QueryError::Busy);
    }
    row.and_then(|row| row.chart.as_ref()).map(|chart| chart.sha256).ok_or(QueryError::Missing)
}

impl WinitApp {
    // Capture the cursor on the window thread without opening files or a database.
    fn chart_query_snapshot(&self, query: Query) -> Result<Snapshot, QueryError> {
        if self.viewer_mode
            || self.viewer_waiting
            || self.deferred_boot.is_some()
            || self.jobs.profile_change.is_some()
            || self.shutdown_requested.load(Ordering::SeqCst)
        {
            return Err(QueryError::Busy);
        }
        let sha256 = match query {
            Query::Lookup(hash) => hash,
            Query::Selected => selected_hash(
                self.select_scene_ready() && !self.search_text_active(),
                self.selected_chart_row(),
            )?,
        };
        Ok(Snapshot {
            library_path: self.boot.app_paths.library_db.clone(),
            profile_root: self.boot.profile_paths.root_dir.clone(),
            blocked_roots: self
                .boot
                .app_config
                .songs
                .roots
                .iter()
                .filter(|root| root.disable_ir)
                .cloned()
                .collect(),
            sha256,
        })
    }
}

impl Snapshot {
    /// Run off the window thread. Fail closed on unreadable settings, database
    /// errors and excluded folders, without disclosing which case occurred.
    fn resolve(&self) -> Option<ChartInfo> {
        let db = LibraryDatabase::open_read_only(&self.library_path).ok()?;
        // A concurrent rescan must not change the set of paths between the
        // availability and privacy checks. Both use the same read transaction.
        let _read = db.conn().unchecked_transaction().ok()?;
        let chart = db.available_chart_by_sha256(self.sha256).ok()??;
        let sha256 = hash_to_hex(&self.sha256);
        // An edit may still be waiting for the asynchronous config saver.
        // Check all registered copies, including those under disabled roots.
        let saved = FolderPrivacy::saved_roots(&self.profile_root).ok()?;
        let policy = if self.blocked_roots.is_empty() || self.blocked_roots == saved.as_ref() {
            FolderPrivacy::new(&saved)
        } else {
            let mut roots = saved.to_vec();
            roots.extend_from_slice(&self.blocked_roots);
            FolderPrivacy::new(&roots)
        };
        if policy.blocks_chart(&db, None, Some(&sha256), Some(&hash_to_hex(&chart.md5))).ok()? {
            return None;
        }
        Some(ChartInfo {
            sha256,
            title: chart.title.chars().take(512).collect(),
            length_ms: chart.length_ms,
            has_bms_random: chart.has_bms_random,
        })
    }
}
