use super::*;
use crate::app::chart_query::{ChartInfo, Query, QueryError};
use crate::app::{SelectListAction, WinitApp};
use serde::Serialize;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot};

type Response = Result<u64, &'static str>;

#[cfg(test)]
mod tests;

pub(in crate::app) struct Request {
    edit: Edit,
    reply: oneshot::Sender<Response>,
}

impl Request {
    pub(in crate::app) async fn send(tx: &mpsc::Sender<Self>, edit: Edit) -> Option<Response> {
        let (reply, rx) = oneshot::channel();
        tx.send(Self { edit, reply }).await.ok()?;
        rx.await.ok()
    }
}

pub(in crate::app) struct Client {
    pub requests: mpsc::Sender<Request>,
    pub events: mpsc::Receiver<Event>,
}

#[derive(Clone, Serialize)]
struct Focus {
    folder: String,
    item: String,
    revision: u64,
}

#[derive(Serialize)]
pub(in crate::app) struct Event {
    event: &'static str,
    #[serde(flatten)]
    focus: Focus,
    #[serde(skip_serializing_if = "Option::is_none")]
    code: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<String>,
}

struct Check {
    rx: oneshot::Receiver<Result<ChartInfo, QueryError>>,
    started: Instant,
    generation: u64,
    browse: Option<(i64, [u8; 32])>,
}

fn chart_key(row: Option<&SelectItem>) -> Option<(i64, [u8; 32])> {
    let SelectItem::Chart(row) = row? else { return None };
    row.chart.as_ref().map(|chart| (chart.chart_id, chart.sha256))
}

pub(in crate::app) struct Session {
    catalog: Arc<Catalog>,
    installed: u64,
    visible: bool,
    refresh: bool,
    requests: mpsc::Receiver<Request>,
    events: Option<mpsc::Sender<Event>>,
    observed: Option<Focus>,
    pending: Option<Check>,
}

pub(in crate::app) fn channel() -> (Session, Client) {
    let (requests, rx) = mpsc::channel(1);
    let (tx, events) = mpsc::channel(16);
    (
        Session {
            catalog: Arc::default(),
            installed: 0,
            visible: true,
            refresh: false,
            requests: rx,
            events: Some(tx),
            observed: None,
            pending: None,
        },
        Client { requests, events },
    )
}

impl Session {
    pub(in crate::app) fn cancel_check(&mut self) {
        self.pending = None;
    }

    pub(in crate::app) fn installed(
        &mut self,
        revision: u64,
        stack: &[String],
        titles: &mut [Option<String>],
    ) {
        self.installed = revision;
        self.sync_view(stack, titles);
    }

    fn sync_view(&mut self, stack: &[String], titles: &mut [Option<String>]) {
        let view = View::resolve(self.visible.then_some(&self.catalog), stack);
        self.refresh = view.revision() != Some(self.installed);
        if self.refresh {
            return;
        }
        if let View::Menu(folder) | View::Browse(folder, _) = view
            && let Some(title) = titles.first_mut()
        {
            *title = Some(folder.definition.title.clone());
        }
        if let View::Browse(_, entry) = view
            && let Some(title) = titles.get_mut(1)
        {
            title.clone_from(&entry.title);
        }
    }

    fn connected(&self) -> bool {
        self.events.as_ref().is_some_and(|tx| !tx.is_closed())
    }

    pub(in crate::app) fn edit(&mut self) -> bool {
        let Ok(Request { edit, reply }) = self.requests.try_recv() else { return false };
        if reply.is_closed() {
            return false;
        }
        let result = Arc::make_mut(&mut self.catalog).apply(edit);
        let _ = reply.send(result);
        if result.is_ok()
            && let Some(focus) = &self.observed
        {
            match self.catalog.folders.get(&focus.folder) {
                None => self.close(),
                Some(folder) if folder.revision != focus.revision => self.pending = None,
                _ => {}
            }
        }
        result.is_ok()
    }

    fn notify(
        &mut self,
        event: &'static str,
        code: Option<&'static str>,
        chart: Option<ChartInfo>,
    ) {
        let (Some(tx), Some(focus)) = (&self.events, &self.observed) else { return };
        let (sha256, title) = match chart {
            Some(chart) => (Some(chart.sha256), Some(chart.title)),
            None => (None, None),
        };
        if tx.try_send(Event { event, focus: focus.clone(), code, sha256, title }).is_err() {
            // Never silently discard a confirmation or block the window thread.
            self.events = None;
        }
    }

    fn close(&mut self) {
        self.notify("folder.closed", None, None);
        self.observed = None;
        self.pending = None;
    }

    fn observe(&mut self, stack: &[String], row: Option<&SelectItem>, generation: u64) {
        // All native rows below a browse item have the same external focus.
        // The cursor can move away and back, or a rescan can replace its row.
        if self.pending.as_ref().is_some_and(|check| {
            check.generation != generation
                || (check.browse.is_some() && check.browse != chart_key(row))
        }) {
            self.cancel_check();
        }
        let view = View::resolve(Some(&self.catalog), stack);
        if view.revision() != Some(self.installed) {
            return;
        }
        let (folder, entry) = match (view, row) {
            (View::Browse(folder, entry), _) => (folder, entry),
            (View::Menu(folder), Some(SelectItem::Folder { path, .. }))
                if let Some(entry) = folder.entry(path) =>
            {
                (folder, entry)
            }
            _ => {
                if self.observed.is_some() {
                    self.close();
                }
                return;
            }
        };
        if self
            .observed
            .as_ref()
            .is_some_and(|focus| focus.revision == folder.revision && focus.item == entry.item)
        {
            return;
        }
        let focus = Focus {
            folder: folder.definition.folder.clone(),
            item: entry.item.clone(),
            revision: folder.revision,
        };
        let opened = self.observed.as_ref().is_none_or(|old| old.folder != focus.folder);
        if opened {
            self.close();
        }
        self.observed = Some(focus);
        self.pending = None;
        if opened {
            self.notify("folder.opened", None, None);
        }
        self.notify("folder.selection_changed", None, None);
    }

    /// Returns true if a confirmed native chart should return to the tool menu.
    fn complete(&mut self) -> bool {
        let Some(pending) = &mut self.pending else { return false };
        let result = if pending.started.elapsed() >= Duration::from_secs(3) {
            Err(QueryError::Busy)
        } else {
            match pending.rx.try_recv() {
                Ok(result) => result,
                Err(oneshot::error::TryRecvError::Empty) => return false,
                Err(oneshot::error::TryRecvError::Closed) => Err(QueryError::Busy),
            }
        };
        let browse = pending.browse.is_some();
        self.pending = None;
        match result {
            Ok(chart) => {
                self.notify("folder.activated", None, Some(chart));
                return browse;
            }
            Err(QueryError::Missing) => self.notify("folder.error", Some("missing"), None),
            Err(QueryError::Busy) => self.notify("folder.error", Some("busy"), None),
        }
        false
    }
}

impl WinitApp {
    fn tool_folders_allowed(&self) -> bool {
        !self.arena_blocks_ordinary_play()
            && self.arena.cursor.is_none()
            && self.select.course_builder.is_none()
    }

    pub(in crate::app) fn external_folder_catalog(&self) -> Option<&Arc<Catalog>> {
        let session = self.integrations.external_folders.as_ref()?;
        (session.connected() && self.tool_folders_allowed()).then_some(&session.catalog)
    }

    pub(in crate::app) fn selecting_external_item(&self) -> bool {
        in_picker(&self.select.folder_stack)
            || matches!(self.select.select_items.get(self.select.selected_index),
                Some(SelectItem::Folder { path, .. }) if is_external_path(path))
    }

    pub(in crate::app) fn poll_external_folders(&mut self) {
        let visible = self.tool_folders_allowed();
        let ready = visible && self.select_scene_ready() && !self.search_text_active();
        let Some(session) = &mut self.integrations.external_folders else { return };
        if !session.connected() {
            let refresh = session.installed != 0
                || in_tool_folder(&self.select.folder_stack)
                || (session.catalog.revision != 0 && self.select.list_loader.loading());
            self.integrations.external_folders = None;
            if refresh {
                self.reload_select_items();
            }
            return;
        }
        let edited = !session.requests.is_empty() && session.edit();
        if edited || session.visible != visible {
            session.visible = visible;
            session.sync_view(&self.select.folder_stack, &mut self.select.entered_folder_titles);
        }
        if !visible {
            if session.observed.is_some() {
                session.close();
            }
        } else if !ready {
            session.cancel_check();
        } else {
            session.observe(
                &self.select.folder_stack,
                self.select.select_items.get(self.select.selected_index),
                self.select.selection_generation,
            );
            if session.complete() {
                // Keep the old view until the return to the menu succeeds.
                self.change_select_list_from_depth(SelectListAction::Exit, 2);
                return;
            }
        }
        // Coalesce edits while navigation or a previous refresh is in flight.
        // A fast tool must not continually invalidate the worker's current job.
        if (ready || !visible) && session.refresh && !self.select.list_loader.loading() {
            session.refresh = false;
            self.reload_select_items();
        }
    }

    /// Consume every confirmation inside a tool folder, except navigation.
    /// This also covers disconnected/stale views still on screen during refresh.
    pub(in crate::app) fn confirm_external_folder(&mut self) -> bool {
        let stack = &self.select.folder_stack;
        let row = self.select.select_items.get(self.select.selected_index);
        if !in_tool_folder(stack) {
            let Some(SelectItem::Folder { path, .. }) = row else { return false };
            return is_external_path(path)
                && self
                    .external_folder_catalog()
                    .is_none_or(|catalog| catalog.folder(path).is_none());
        }
        if in_settings_stack(stack) || stack.get(1).is_some_and(|p| parse_search_query(p).is_some())
        {
            return false;
        }
        if !self.tool_folders_allowed() || !self.select_scene_ready() || self.search_text_active() {
            return true;
        }
        let Some(session) = &mut self.integrations.external_folders else { return true };
        if !session.connected()
            || list_revision(Some(&session.catalog), stack) != Some(session.installed)
        {
            return true;
        }
        let generation = self.select.selection_generation;
        session.observe(stack, row, generation);
        if session.pending.is_some() {
            return true;
        }
        let Some(focus) = &session.observed else { return true };
        let Some(entry) = session
            .catalog
            .folder(&stack[0])
            .and_then(|folder| folder.definition.items.iter().find(|e| e.item == focus.item))
        else {
            return true;
        };
        let browse = chart_key(row);
        let query = match entry.kind {
            Kind::Label => return true,
            Kind::Action => {
                session.notify("folder.activated", None, None);
                return true;
            }
            Kind::Chart => {
                let Some(hash) = entry.sha256.as_deref().and_then(|h| hex_to_hash(h).ok()) else {
                    return true;
                };
                Query::Lookup(hash)
            }
            Kind::Browse => match row {
                Some(SelectItem::Folder { .. }) => return false,
                Some(SelectItem::Chart(_)) if browse.is_some() => Query::Selected,
                _ => return true,
            },
        };
        let rx = query.capture_on_window(self);
        if let Some(session) = &mut self.integrations.external_folders {
            session.pending = Some(Check { rx, started: Instant::now(), generation, browse });
        }
        true
    }
}
