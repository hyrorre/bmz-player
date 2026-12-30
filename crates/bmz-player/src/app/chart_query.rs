//! Read-only chart queries shared by player integrations.
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, mpsc};

use tokio::sync::{Mutex, OwnedMutexGuard, oneshot};
use winit::event_loop::EventLoopProxy;

use super::{AppUserEvent, WinitApp};
use crate::config::app_config::PathEntry;
use crate::ir::folder_privacy::FolderPrivacy;
use crate::screens::select_model::SelectChartRow;
use crate::storage::common::hash_to_hex;
use crate::storage::library_db::{ChartSource, LibraryDatabase};

#[cfg(test)]
mod tests;

pub(super) enum Query {
    Selected,
    Lookup([u8; 32]),
    /// Only the player knows the source loaded before READY.
    Playback {
        sha256: [u8; 32],
        source: Arc<Path>,
    },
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

type Reply = oneshot::Sender<Result<ChartInfo, QueryError>>;

pub(super) struct Request {
    query: Query,
    reply: Reply,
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
        rx.await.map_err(|_| QueryError::Busy)?
    }
}

impl Request {
    pub(super) fn capture(self, app: &mut WinitApp) {
        if self.reply.is_closed() {
            return;
        }
        match app.chart_query_snapshot(self.query) {
            Ok(snapshot) => app.chart_queries.submit(snapshot, self.reply),
            Err(error) => {
                let _ = self.reply.send(Err(error));
            }
        }
    }
}

/// Start one thread on first use. Dropping the sender stops an idle worker.
/// Never join it or use Tokio's blocking pool: a stalled drive must not hold
/// up player shutdown, even after the caller has timed out.
#[derive(Default)]
pub(super) struct Worker {
    jobs: Option<mpsc::SyncSender<Job>>,
    slot: Arc<Mutex<()>>,
}

struct Job {
    snapshot: Snapshot,
    reply: Reply,
    slot: OwnedMutexGuard<()>,
}

impl Worker {
    fn submit(&mut self, snapshot: Snapshot, reply: Reply) {
        // The job owns the slot until I/O ends, even if the receiver goes away.
        let Ok(slot) = self.slot.clone().try_lock_owned() else {
            let _ = reply.send(Err(QueryError::Busy));
            return;
        };
        if self.jobs.is_none() {
            let (tx, rx) = mpsc::sync_channel::<Job>(1);
            let worker = std::thread::Builder::new().name("chart-query".into()).spawn(move || {
                for Job { snapshot, reply, slot } in rx {
                    if !reply.is_closed() {
                        let result = snapshot.resolve().ok_or(QueryError::Missing);
                        drop(slot);
                        let _ = reply.send(result);
                    }
                }
            });
            if worker.is_err() {
                let _ = reply.send(Err(QueryError::Busy));
                return;
            }
            self.jobs = Some(tx);
        }
        if let Some(tx) = &self.jobs
            && tx.try_send(Job { snapshot, reply, slot }).is_err()
        {
            // A dropped reply maps to Busy. Restart a failed worker on demand.
            self.jobs = None;
        }
    }
}

pub(super) struct Snapshot {
    library_path: PathBuf,
    profile_root: PathBuf,
    blocked_roots: Vec<PathEntry>,
    sha256: [u8; 32],
    play_source: Option<Arc<Path>>,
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
    pub(super) fn chart_query_snapshot(&self, query: Query) -> Result<Snapshot, QueryError> {
        if self.viewer_mode
            || self.viewer_waiting
            || self.deferred_boot.is_some()
            || self.jobs.profile_change.is_some()
            || self.shutdown_requested.load(Ordering::SeqCst)
            || self.integrations.exit_prepared
        {
            return Err(QueryError::Busy);
        }
        let (sha256, play_source) = match query {
            Query::Playback { sha256, source } => (sha256, Some(source)),
            Query::Lookup(hash) => (hash, None),
            Query::Selected => (
                selected_hash(
                    self.select_scene_ready() && !self.search_text_active(),
                    self.selected_chart_row(),
                )?,
                None,
            ),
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
            play_source,
        })
    }
}

impl Snapshot {
    /// Run off the window thread. Fail closed on unreadable settings, database
    /// errors and excluded folders, without disclosing which case occurred.
    fn resolve(&self) -> Option<ChartInfo> {
        self.resolve_with(ChartSource::readable)
    }

    fn resolve_with(&self, readable: impl FnMut(&ChartSource) -> bool) -> Option<ChartInfo> {
        // data_version is only comparable on the same connection. Sample it
        // before the snapshot. The transaction ends inside chart_query_snapshot
        // so slow file I/O never pins a WAL reader.
        let db = LibraryDatabase::open_read_only(&self.library_path).ok()?;
        let data_version =
            || db.conn().query_row("PRAGMA data_version", [], |r| r.get::<_, i64>(0)).ok();
        let version = data_version()?;
        let (candidates, paths) = db.chart_query_snapshot(self.sha256).ok()?;
        if candidates.is_empty() {
            return None;
        }
        // An edit may still be waiting for the asynchronous config saver.
        // Check all registered copies, including those under disabled roots.
        let saved = FolderPrivacy::saved_roots(&self.profile_root).ok()?;
        if self.blocks_any_copy(&saved, &paths) {
            return None;
        }
        let source = candidates.into_iter().find(readable)?;
        // Exclusions may have changed while opening a slow archive.
        let latest = FolderPrivacy::saved_roots(&self.profile_root).ok()?;
        if latest != saved && self.blocks_any_copy(&latest, &paths) {
            return None;
        }
        // A rescan can add a private copy even when neither policy changed.
        // Reuse the readability check only for the same registered source.
        let current = data_version()?;
        if current != version {
            let (candidates, paths) = db.chart_query_snapshot(self.sha256).ok()?;
            if !candidates.iter().any(|candidate| {
                candidate.chart.chart_id == source.chart.chart_id && candidate.path == source.path
            }) || self.blocks_any_copy(&latest, &paths)
            {
                return None;
            }
            // Bound the retry if the library or exclusions keep changing.
            if FolderPrivacy::saved_roots(&self.profile_root).ok()? != latest
                || data_version()? != current
            {
                return None;
            }
        }
        let chart = source.chart;
        Some(ChartInfo {
            sha256: hash_to_hex(&self.sha256),
            title: chart.title.chars().take(512).collect(),
            length_ms: chart.length_ms,
            has_bms_random: chart.has_bms_random,
        })
    }

    fn blocks_any_copy(&self, saved: &[PathEntry], paths: &[PathBuf]) -> bool {
        let policy = if self.blocked_roots.is_empty() || self.blocked_roots == saved {
            FolderPrivacy::new(saved)
        } else {
            let mut roots = saved.to_vec();
            roots.extend_from_slice(&self.blocked_roots);
            FolderPrivacy::new(&roots)
        };
        // A rescan can unlink the loaded source from its original hash.
        self.play_source.as_deref().is_some_and(|source| policy.blocks_path(source))
            || paths.iter().any(|path| policy.blocks_path(path))
    }
}
