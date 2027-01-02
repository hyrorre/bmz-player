use super::*;
use crate::app::chart_query::{ChartInfo, Query, QueryError};
use crate::app::{
    AppUserEvent, SelectListAction, WinitApp, restored_select_index, select_item_key,
};
use serde::Serialize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot};

type Response = Result<u64, &'static str>;

#[cfg(test)]
mod tests;

struct Request {
    edit: Edit,
    reply: oneshot::Sender<Response>,
    deadline: tokio::time::Instant,
    claimed: Arc<AtomicBool>,
}

impl Request {
    fn new(edit: Edit, deadline: tokio::time::Instant) -> (Self, oneshot::Receiver<Response>) {
        let (reply, rx) = oneshot::channel();
        (Self { edit, reply, deadline, claimed: Arc::default() }, rx)
    }
}

pub(in crate::app) struct Requests {
    tx: mpsc::Sender<Request>,
    wake: Box<dyn Fn() -> bool + Send + Sync>,
}

impl Requests {
    pub(in crate::app) async fn send(&self, edit: Edit, wait: Duration) -> Option<Response> {
        let deadline = tokio::time::Instant::now() + wait;
        let (request, mut reply) = Request::new(edit, deadline);
        let claimed = Arc::clone(&request.claimed);
        let pending = async {
            // Only the wake-up goes through winit. Keep definitions in the bounded queue.
            self.tx.send(request).await.ok()?;
            if !(self.wake)() {
                return None;
            }
            (&mut reply).await.ok()
        };
        // Only one side can claim the edit. Once the window owns it, its actual
        // result must follow any earlier confirmations, even after the deadline.
        match tokio::time::timeout_at(deadline, pending).await {
            Ok(result) => result,
            Err(_) if !claimed.swap(true, Ordering::AcqRel) => Some(Err("busy")),
            Err(_) => reply.await.ok(),
        }
    }
}

pub(in crate::app) struct Client {
    pub requests: Requests,
    pub outgoing: mpsc::Receiver<Delivery>,
}

/// A confirmation must reach the tool before a later edit makes its revision
/// obsolete. Only the writer completes the edit, in the same FIFO as events.
pub(in crate::app) enum Delivery {
    Event(Event),
    Reply(oneshot::Sender<Response>, Response),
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
    presented_menu: Option<Arc<Folder>>,
    visible: bool,
    refresh: bool,
    retry_after: Option<Instant>,
    requests: mpsc::Receiver<Request>,
    outgoing: Option<mpsc::Sender<Delivery>>,
    observed: Option<Focus>,
    pending: Option<Check>,
}

pub(in crate::app) fn channel(
    wake: impl Fn() -> bool + Send + Sync + 'static,
) -> (Session, Client) {
    let (requests, rx) = mpsc::channel(1);
    let (tx, outgoing) = mpsc::channel(16);
    (
        Session {
            catalog: Arc::default(),
            installed: 0,
            presented_menu: None,
            visible: true,
            refresh: false,
            retry_after: None,
            requests: rx,
            outgoing: Some(tx),
            observed: None,
            pending: None,
        },
        Client { requests: Requests { tx: requests, wake: Box::new(wake) }, outgoing },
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
        self.retry_after = None;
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

    /// Only menu rows are bounded (32 entries) and need no library or profile I/O.
    /// Also replace an older worker snapshot before restoring its cursor.
    pub(in crate::app) fn refresh_menu(
        &mut self,
        stack: &[String],
        titles: &mut [Option<String>],
    ) -> Option<Vec<SelectItem>> {
        if !self.refresh || !self.visible {
            return None;
        }
        let View::Menu(folder) = View::resolve(Some(&self.catalog), stack) else { return None };
        let rows = folder.rows();
        self.installed(folder.revision, stack, titles);
        Some(rows)
    }

    fn matches_presented_row(&self, path: &str, index: usize, entry: &Entry) -> bool {
        self.presented_menu.as_ref().is_some_and(|menu| {
            menu.path == path && menu.definition.items.get(index) == Some(entry)
        })
    }

    /// Return whether buffered input could now activate a different command.
    pub(in crate::app) fn menu_presented(&mut self, stack: &[String], index: usize) -> bool {
        let [path] = stack else {
            self.presented_menu = None;
            return false;
        };
        if self.presented_menu.as_ref().is_some_and(|menu| menu.revision == self.installed) {
            return false;
        }
        let Some(folder) = self.catalog.folder(path).filter(|f| f.revision == self.installed)
        else {
            self.presented_menu = None;
            return false;
        };
        let changed = folder.definition.items.get(index).is_some_and(|entry| {
            entry.kind != Kind::Label && !self.matches_presented_row(path, index, entry)
        });
        self.presented_menu = Some(Arc::clone(folder));
        changed
    }

    /// Keep the request pending. Return true for repeat failures so that only
    /// the first one displays a toast.
    pub(in crate::app) fn refresh_failed(&mut self, now: Instant) -> bool {
        if !self.refresh {
            return false;
        }
        self.retry_after.replace(now + Duration::from_secs(1)).is_some()
    }

    fn refresh_due(&self, now: Instant) -> bool {
        self.refresh && self.retry_after.is_none_or(|retry| now >= retry)
    }

    fn connected(&self) -> bool {
        self.outgoing.as_ref().is_some_and(|tx| !tx.is_closed())
    }

    pub(in crate::app) fn edit(&mut self) -> bool {
        let Ok(Request { edit, reply, deadline, claimed }) = self.requests.try_recv() else {
            return false;
        };
        if reply.is_closed() || claimed.swap(true, Ordering::AcqRel) {
            return false;
        }
        // The window can resume before the transport's timer gets polled.
        let result = if tokio::time::Instant::now() >= deadline {
            Err("busy")
        } else {
            Arc::make_mut(&mut self.catalog).apply(edit)
        };
        self.enqueue(Delivery::Reply(reply, result));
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

    fn enqueue(&mut self, delivery: Delivery) {
        if let Some(tx) = &self.outgoing
            && tx.try_send(delivery).is_err()
        {
            // Never silently discard a confirmation or block the window thread.
            self.outgoing = None;
        }
    }

    fn notify(
        &mut self,
        event: &'static str,
        code: Option<&'static str>,
        chart: Option<ChartInfo>,
    ) {
        let Some(focus) = &self.observed else { return };
        let (sha256, title) = match chart {
            Some(chart) => (Some(chart.sha256), Some(chart.title)),
            None => (None, None),
        };
        self.enqueue(Delivery::Event(Event { event, focus: focus.clone(), code, sha256, title }));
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
    pub(in crate::app) fn connect_external_folders(&mut self) -> Client {
        let proxy = self.event_proxy.clone();
        let (session, client) =
            channel(move || proxy.send_event(AppUserEvent::ExternalFolderEdit).is_ok());
        self.integrations.external_folders = Some(session);
        client
    }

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
        let can_refresh = ready || (!visible && self.select_list_load_allowed());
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
            // A shorter menu can clamp the cursor onto a row whose own
            // definition is unchanged. It wasn't the previous input target.
            if let Some(menu) = &session.presented_menu
                && session.catalog.folder(&menu.path).is_none_or(|updated| {
                    self.select.selected_index >= updated.definition.items.len()
                })
            {
                session.presented_menu = None;
            }
        }
        if !visible {
            if session.observed.is_some() {
                session.close();
            }
        } else if !ready {
            session.cancel_check();
        } else {
            if let Some(rows) = session
                .refresh_menu(&self.select.folder_stack, &mut self.select.entered_folder_titles)
            {
                let index = self.select.selected_index;
                let key = self.select.select_items.get(index).map(select_item_key);
                self.select.selected_index = restored_select_index(&rows, key.as_ref(), index);
                self.select.select_items = rows;
            }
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
        // Only installation satisfies the request. An in-flight load may fail,
        // be cancelled or install an older snapshot.
        if can_refresh && !self.select.list_loader.loading() && session.refresh_due(Instant::now())
        {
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
        // Input from a skin can arrive after an edit but before presentation.
        // A label changing elsewhere in the menu does not affect this row.
        if stack.len() == 1
            && !session.matches_presented_row(&stack[0], self.select.selected_index, entry)
        {
            return true;
        }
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
