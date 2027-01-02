use super::*;
use serde_json::json;

#[cfg(any(target_os = "linux", target_os = "windows"))]
mod window;

impl Client {
    fn send_edit(&self, edit: Edit) -> oneshot::Receiver<Response> {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        let (request, result) = Request::new(edit, deadline);
        self.requests.tx.try_send(request).unwrap();
        result
    }

    fn event(&mut self) -> Event {
        let Delivery::Event(event) = self.outgoing.try_recv().unwrap() else {
            panic!("expected a notification before the edit reply");
        };
        event
    }

    fn deliver_reply(&mut self) {
        let Delivery::Reply(tx, result) = self.outgoing.try_recv().unwrap() else {
            panic!("expected an edit reply before the notification");
        };
        tx.send(result).unwrap();
    }
}

#[test]
fn selector_preserves_the_menu_order_and_exits_an_obsolete_browse_branch() {
    use crate::app::{SelectModeFilter, prepare_select_list};
    use crate::config::app_config::PathEntry;
    let (session, _client, mut stack, items) = opened();
    let mut config = AppConfig::default();
    config.songs.roots = ["enabled", "disabled"]
        .into_iter()
        .map(|path| PathEntry {
            path: path.into(),
            enabled: path == "enabled",
            recursive: true,
            disable_ir: false,
        })
        .collect();
    let mut roots = vec![row("builtin".into(), "Built in")];
    session.catalog.prepend_roots(&mut roots);
    assert_eq!(
        roots.iter().map(SelectItem::display_name).collect::<Vec<_>>(),
        ["練習", "Built in"]
    );
    assert_eq!(items[0].display_name(), "Select");
    assert_eq!(items[3].display_name(), "ab".repeat(32));
    stack.push(format!("{ITEM}pick"));
    let rows = menu(Some(&session.catalog), &stack, &config).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].display_name(), "enabled");
    stack.push("enabled".into());
    assert!(menu(Some(&session.catalog), &stack, &config).is_none());
    let prepared =
        prepare_select_list(&SelectListAction::Refresh, &stack, &[0, 0, 0], 0, None, |stack| {
            let rows = menu(None, stack, &config)
                .unwrap_or_else(|| vec![row("builtin".into(), "Built in")]);
            Ok((rows, SelectModeFilter::All))
        })
        .unwrap()
        .unwrap();
    assert!(prepared.folder_stack.is_empty());
    assert!(prepared.selected_index_stack.is_empty());
    assert_eq!(prepared.items[0].display_name(), "Built in");
}

fn definition() -> Definition {
    serde_json::from_value(json!({
        "folder":"tool","title":"練習",
        "items":[{"type":"browse","item":"pick","title":"Select"},
                 {"type":"action","item":"reset","title":"Reset"},
                 {"type":"label","item":"tips","title":"Start here"},
                 {"type":"chart","item":"repeat","sha256":"ab".repeat(32)}]
    }))
    .unwrap()
}

#[test]
fn registration_lifetime_and_atomic_validation() {
    let mut catalog = Catalog::default();
    assert_eq!(catalog.apply(Edit::Update(definition())), Err("stale"));
    assert_eq!(catalog.apply(Edit::Register(definition())), Ok(1));
    assert_eq!(catalog.apply(Edit::Register(definition())), Err("stale"));
    let root = catalog.folders["tool"].path.clone();
    for invalid in ["", "a/b", ".", "漢字", &"a".repeat(65)] {
        let mut update = definition();
        update.items[1].item = invalid.into();
        if invalid == "." {
            update.items[2].item = invalid.into();
        }
        assert_eq!(catalog.apply(Edit::Update(update)), Err("invalid"));
    }
    for title in [
        "",
        "   ",
        "a\nb",
        "a\u{061c}b",
        "a\u{200e}b",
        "a\u{200f}b",
        "a\u{202e}b",
        "a\u{2067}b",
        &"曲".repeat(97),
    ] {
        let mut update = definition();
        update.title = title.into();
        assert_eq!(catalog.apply(Edit::Update(update)), Err("invalid"));
    }
    for hash in [None, Some("ab".repeat(31)), Some("xz".repeat(32))] {
        let mut update = definition();
        update.items[3].sha256 = hash;
        assert_eq!(catalog.apply(Edit::Update(update)), Err("invalid"));
    }
    let mut update = definition();
    update.items[1].sha256 = Some("ab".repeat(32));
    assert_eq!(catalog.apply(Edit::Update(update)), Err("invalid"));
    let mut update = definition();
    update.items[3].title = Some(String::new());
    assert_eq!(catalog.apply(Edit::Update(update)), Err("invalid"));
    assert_eq!(catalog.revision, 1);
    assert_eq!(catalog.folder(&root).unwrap().definition.title, "練習");
    assert_eq!(catalog.apply(Edit::Update(definition())), Ok(2));
    assert_eq!(catalog.folder(&root).unwrap().revision, 2);
    assert_eq!(catalog.apply(Edit::Remove("tool".into())), Ok(3));
    assert_eq!(catalog.apply(Edit::Remove("tool".into())), Err("stale"));
    assert_eq!(catalog.apply(Edit::Register(definition())), Ok(4));
    assert!(catalog.folder(&root).is_none());
}

#[test]
fn limits_do_not_prevent_existing_folder_updates() {
    let mut catalog = Catalog::default();
    for index in 0..9 {
        let def = Definition { folder: index.to_string(), ..definition() };
        let result = catalog.apply(Edit::Register(def));
        assert_eq!(result, if index == 8 { Err("limit") } else { Ok(index + 1) });
    }
    for size in [0, 33, 32] {
        let mut def = Definition { folder: "1".into(), ..definition() };
        def.items = (0..size)
            .map(|i| Entry {
                kind: Kind::Label,
                item: i.to_string(),
                title: Some("label".into()),
                sha256: None,
            })
            .collect();
        assert_eq!(
            catalog.apply(Edit::Update(def)),
            if size == 32 { Ok(9) } else { Err("invalid") }
        );
    }
}

fn opened() -> (Session, Client, Vec<String>, Vec<SelectItem>) {
    let (mut session, client) = channel(|| true);
    let catalog = Arc::make_mut(&mut session.catalog);
    catalog.apply(Edit::Register(definition())).unwrap();
    let stack = vec![catalog.folders["tool"].path.clone()];
    let items = menu(Some(catalog), &stack, &AppConfig::default()).unwrap();
    session.installed(1, &stack, &mut [None]);
    (session, client, stack, items)
}

#[test]
fn the_window_rejects_expired_edits_even_before_the_transport_timer_runs() {
    let (mut session, mut client, stack, rows) = opened();
    session.observe(&stack, rows.first(), 0);
    client.event();
    client.event();
    let prior = session.catalog.clone();
    let remove = Edit::Remove("tool".into());
    let (request, mut result) = Request::new(remove, tokio::time::Instant::now());
    client.requests.tx.try_send(request).unwrap();
    assert!(!session.edit());
    client.deliver_reply();
    assert_eq!(result.try_recv(), Ok(Err("busy")));
    assert!(Arc::ptr_eq(&session.catalog, &prior));
    assert!(session.observed.is_some());
    assert!(client.outgoing.is_empty());
}

#[tokio::test]
async fn repeated_timeouts_do_not_build_up_edits_while_the_window_is_blocked() {
    let (mut session, client, _, _) = opened();
    for _ in 0..2 {
        let remove = Edit::Remove("tool".into());
        assert_eq!(
            client.requests.send(remove, Duration::from_millis(10)).await,
            Some(Err("busy"))
        );
    }
    assert_eq!(session.requests.len(), 1);
    assert!(!session.edit());
    assert_eq!(session.catalog.revision, 1);
    assert!(client.outgoing.is_empty());
}

#[tokio::test]
async fn a_closed_event_loop_revokes_the_queued_edit() {
    let (mut session, client) = channel(|| false);
    let edit = Edit::Register(definition());
    assert_eq!(client.requests.send(edit, Duration::from_secs(3)).await, None);
    assert!(!session.edit());
    assert_eq!(session.catalog.revision, 0);
}

#[tokio::test]
async fn an_applied_edit_waits_for_earlier_notifications_even_after_its_deadline() {
    let (mut session, mut client, stack, rows) = opened();
    session.observe(&stack, rows.get(1), 0);
    client.event();
    client.event();
    session.notify("folder.activated", None, None);
    let wait = Duration::from_millis(100);
    let request = client.requests.send(Edit::Update(definition()), wait);
    tokio::pin!(request);
    assert!(futures_util::poll!(&mut request).is_pending());
    assert!(session.edit());
    tokio::time::sleep(wait).await;
    assert!(futures_util::poll!(&mut request).is_pending());
    let Delivery::Event(event) = client.outgoing.try_recv().unwrap() else { panic!() };
    assert_eq!((event.event, event.focus.revision), ("folder.activated", 1));
    let Delivery::Reply(tx, result) = client.outgoing.try_recv().unwrap() else { panic!() };
    tx.send(result).unwrap();
    assert_eq!(request.await, Some(Ok(2)));
}

#[test]
fn revisions_track_only_the_rows_visible_at_each_depth() {
    let (mut session, _client, menu, _) = opened();
    let picker = [menu[0].clone(), format!("{ITEM}pick"), "songs".into()];
    let catalog = Arc::make_mut(&mut session.catalog);
    assert_eq!(list_revision(Some(catalog), &[]), Some(1));
    assert_eq!(list_revision(Some(catalog), &menu), Some(1));
    assert_eq!(list_revision(Some(catalog), &picker), Some(0));
    let mut def = definition();
    def.items.swap(0, 1);
    catalog.apply(Edit::Update(def)).unwrap();
    assert_eq!(list_revision(Some(catalog), &[]), Some(1));
    assert_eq!(list_revision(Some(catalog), &menu), Some(2));
    assert_eq!(list_revision(Some(catalog), &picker), Some(0));
    let mut def = definition();
    def.title = "New".into();
    def.items[0].kind = Kind::Action;
    catalog.apply(Edit::Update(def)).unwrap();
    assert_eq!(list_revision(Some(catalog), &[]), Some(3));
    assert_eq!(list_revision(Some(catalog), &picker), None);
    catalog.apply(Edit::Remove("tool".into())).unwrap();
    assert_eq!(list_revision(Some(catalog), &[]), Some(0));
    catalog.apply(Edit::Register(definition())).unwrap();
    assert_eq!(list_revision(Some(catalog), &menu), None);
    assert_eq!(list_revision(Some(catalog), &picker), None);
}

#[test]
fn a_menu_edit_only_allows_commands_still_matching_the_presented_rows() {
    let (mut session, _client, stack, _) = opened();
    let mut titles = [None];
    session.menu_presented(&stack, 1);
    let mut update = definition();
    update.items[2].title = Some("Waiting".into());
    update.items[3].title = Some("Replay".into());
    Arc::make_mut(&mut session.catalog).apply(Edit::Update(update)).unwrap();
    session.sync_view(&stack, &mut titles);
    let rows = session.refresh_menu(&stack, &mut titles).unwrap();
    assert_eq!(rows[2].display_name(), "Waiting");
    assert_eq!(session.installed, 2);
    assert!(!session.refresh);
    assert!(!session.menu_presented(&stack, 1), "the action did not change");

    // The IDs and displayed titles alone do not identify a command.
    let mut update = definition();
    update.items[1].kind = Kind::Browse;
    update.items[3].title = Some("Replay".into());
    update.items[3].sha256 = Some("cd".repeat(32));
    Arc::make_mut(&mut session.catalog).apply(Edit::Update(update)).unwrap();
    session.sync_view(&stack, &mut titles);
    session.refresh_menu(&stack, &mut titles).unwrap();
    let current = &session.catalog.folders["tool"].definition.items;
    assert!(session.matches_presented_row(&stack[0], 0, &current[0]));
    assert!(!session.matches_presented_row(&stack[0], 1, &current[1]));
    assert!(!session.matches_presented_row(&stack[0], 3, &current[3]));
    assert!(session.menu_presented(&stack, 1));
    assert!(!session.menu_presented(&stack, 1));
}

#[test]
fn a_label_edit_reply_cannot_overtake_a_queued_confirmation() {
    let (mut session, mut client, stack, rows) = opened();
    session.observe(&stack, rows.get(1), 0);
    assert_eq!(client.event().event, "folder.opened");
    assert_eq!(client.event().event, "folder.selection_changed");

    let mut update = definition();
    update.items[2].title = Some("Waiting".into());
    let mut result = client.send_edit(Edit::Update(update));
    session.notify("folder.activated", None, None);
    assert!(session.edit());
    session.installed(2, &stack, &mut [None]);
    session.observe(&stack, rows.get(1), 0);

    // The writer polls the request first if both sources are ready.
    assert_eq!(result.try_recv(), Err(oneshot::error::TryRecvError::Empty));
    let event = client.event();
    assert_eq!((event.event, event.focus.revision), ("folder.activated", 1));
    client.deliver_reply();
    assert_eq!(result.try_recv(), Ok(Ok(2)));
    let event = client.event();
    assert_eq!((event.event, event.focus.revision), ("folder.selection_changed", 2));
}

#[test]
fn failed_refreshes_wait_between_attempts_and_coalesce_edits_until_installed() {
    let (mut session, _client, _, _) = opened();
    session.installed(0, &[], &mut []);
    let now = Instant::now();
    let interval = Duration::from_secs(1);
    assert!(session.refresh_due(now));
    assert!(!session.refresh_failed(now));
    let update = Definition { title: "Changed".into(), ..definition() };
    Arc::make_mut(&mut session.catalog).apply(Edit::Update(update)).unwrap();
    session.sync_view(&[], &mut []);
    assert!(!session.refresh_due(now + interval / 2));
    assert!(session.refresh_due(now + interval));
    assert!(session.refresh_failed(now + interval));
    assert!(!session.refresh_due(now + interval + interval / 2));
    assert!(session.refresh_due(now + 2 * interval));
    session.installed(2, &[], &mut []);
    assert!(!session.refresh_due(now + 3 * interval));
    assert!(session.retry_after.is_none());
    assert!(!session.refresh_failed(now + 3 * interval));
    assert!(session.retry_after.is_none());
}

#[test]
fn browse_observation_does_not_forward_native_paths() {
    let (mut session, mut client, mut stack, items) = opened();
    session.observe(&stack, items.first(), 0);
    for event in ["folder.opened", "folder.selection_changed"] {
        let actual = serde_json::to_value(client.event()).unwrap();
        assert_eq!(actual, json!({"event":event,"folder":"tool","revision":1,"item":"pick"}));
    }
    stack.push(format!("{ITEM}pick"));
    stack.push("private".into());
    session.installed(0, &stack, &mut [None, None, None]);
    session.observe(&stack, Some(&row("local-path".into(), "do not forward")), 0);
    assert!(client.outgoing.try_recv().is_err());
    session.installed(1, &stack[..1], &mut [None]);
    session.observe(&stack[..1], items.get(2), 0);
    let changed = client.event();
    assert_eq!(changed.event, "folder.selection_changed");
    assert_eq!(changed.focus.item, "tips");
    session.observe(&[], None, 0);
    assert_eq!(client.event().event, "folder.closed");
    assert!(client.outgoing.try_recv().is_err());
}

#[test]
fn revisiting_or_replacing_a_browse_row_revokes_its_check() {
    use crate::app::tests::select_chart_row;
    let (mut session, mut client, mut stack, _) = opened();
    stack.extend([format!("{ITEM}pick"), "songs".into()]);
    session.installed(0, &stack, &mut [None, None, None]);
    let selected = SelectItem::Chart(select_chart_row(1));
    let replacement = SelectItem::Chart(select_chart_row(2));
    session.observe(&stack, Some(&selected), 1);
    assert_eq!(client.event().event, "folder.opened");
    assert_eq!(client.event().event, "folder.selection_changed");
    for (generation, row) in [(3, &selected), (1, &replacement)] {
        let (tx, rx) = oneshot::channel();
        session.pending = Some(Check {
            rx,
            started: Instant::now(),
            generation: 1,
            browse: chart_key(Some(&selected)),
        });
        session.observe(&stack, Some(&selected), 1);
        assert!(!tx.is_closed());
        session.observe(&stack, Some(row), generation);
        assert!(tx.is_closed());
        assert!(client.outgoing.is_empty());
    }
}

#[test]
fn editing_or_removing_an_open_folder_invalidates_pending_confirmations() {
    let (mut session, mut client, stack, items) = opened();
    session.observe(&stack, items.get(1), 0);
    client.event();
    client.event();
    let (tx, rx) = oneshot::channel();
    session.pending = Some(Check { rx, started: Instant::now(), generation: 0, browse: None });
    let prior = session.catalog.clone();
    let mut update = definition();
    update.items.swap(0, 1);
    update.title = "new".into();
    let mut result = client.send_edit(Edit::Update(update));
    assert!(session.edit());
    client.deliver_reply();
    assert_eq!(result.try_recv(), Ok(Ok(2)));
    assert!(tx.is_closed());
    assert_eq!(prior.folders["tool"].definition.title, "練習");
    session.observe(&stack, items.first(), 0);
    assert!(client.outgoing.try_recv().is_err());
    let mut titles = [None];
    session.installed(2, &stack, &mut titles);
    assert_eq!(titles[0].as_deref(), Some("new"));
    session.observe(&stack, items.get(1), 0);
    assert_eq!(client.event().focus.revision, 2);
    let _result = client.send_edit(Edit::Remove("tool".into()));
    assert!(session.edit());
    client.deliver_reply();
    assert_eq!(client.event().event, "folder.closed");
    assert!(menu(Some(&session.catalog), &stack, &AppConfig::default()).unwrap().is_empty());
}

#[test]
fn private_and_stalled_lookups_never_emit_chart_details() {
    let (mut session, mut client, stack, items) = opened();
    session.observe(&stack, items.get(3), 0);
    client.event();
    client.event();
    for (code, queued) in [("missing", true), ("busy", false), ("busy", true)] {
        let (tx, rx) = oneshot::channel();
        let mut started = Instant::now();
        if code == "busy" {
            started -= Duration::from_secs(5);
            if queued {
                assert!(
                    tx.send(Ok(ChartInfo {
                        sha256: "ab".repeat(32),
                        title: "Expired".into(),
                        length_ms: 1,
                        has_bms_random: false
                    }))
                    .is_ok()
                );
            }
        } else {
            assert!(tx.send(Err(QueryError::Missing)).is_ok());
        }
        session.pending = Some(Check { rx, started, generation: 0, browse: None });
        assert!(!session.complete());
        let actual = serde_json::to_value(client.event()).unwrap();
        assert_eq!(
            actual,
            json!({"event":"folder.error","folder":"tool","revision":1,"item":"repeat","code":code})
        );
    }
}

#[test]
fn slow_peer_stops_session_without_blocking_select() {
    let (mut session, mut client, stack, items) = opened();
    for index in 0..32 {
        session.observe(&stack, items.get(index % 2), 0);
    }
    assert!(!session.connected());
    assert_eq!(client.outgoing.len(), 16);
    while client.outgoing.try_recv().is_ok() {}
    assert!(client.outgoing.is_closed());
}
