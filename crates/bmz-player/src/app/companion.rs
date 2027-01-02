//! Opt-in JSON Lines adapter. The launcher listens; BMZ only connects to loopback.
use std::net::Ipv4Addr;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::net::tcp::{ReadHalf, WriteHalf};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep_until, timeout};

use super::chart_query::{ChartInfo, Query, QueryError};
use super::external_folders::{self as folders, Definition, Edit};
use super::playback;
use super::start_control::{Action, CancelReason, MAX_DELAY_MS, Outcome};
use super::{AppUserEvent, WinitApp};
use crate::storage::common::hex_to_hash;
use bmz_arena_proto::AttemptId;
use winit::event_loop::EventLoopProxy;

#[cfg(test)]
mod tests;

const MAX_LINE: u64 = 8192;
const IO_TIMEOUT: Duration = Duration::from_secs(3);
const QUERY_TIMEOUT: Duration = Duration::from_secs(10);
const MIN_INTERVAL: Duration = Duration::from_millis(50);

#[derive(Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case", deny_unknown_fields)]
enum Command {
    Selected {
        id: u64,
    },
    Lookup {
        id: u64,
        sha256: String,
    },
    CanStart {
        id: u64,
    },
    Select {
        id: u64,
        sha256: String,
    },
    Play {
        id: u64,
        sha256: String,
    },
    Release {
        id: u64,
        delay_ms: u32,
    },
    Cancel {
        id: u64,
    },
    #[serde(rename = "folder.register")]
    Register {
        id: u64,
        folder: String,
        title: String,
        items: Vec<folders::Entry>,
    },
    #[serde(rename = "folder.update")]
    Update {
        id: u64,
        folder: String,
        title: String,
        items: Vec<folders::Entry>,
    },
    #[serde(rename = "folder.remove")]
    Remove {
        id: u64,
        folder: String,
    },
}

fn endpoint(config: &str) -> Option<(u16, &str)> {
    let (port, token) = config.split_once(':')?;
    if !port.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let port = port.parse().ok()?;
    (port != 0 && token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit()))
        .then_some((port, token))
}

pub(super) fn connect(app: &mut WinitApp) -> Option<JoinHandle<()>> {
    if app.viewer_mode || app.viewer_resident {
        return None;
    }
    let config = std::env::var("BMZ_COMPANION_V1").ok()?;
    let (port, token) = endpoint(&config)?;
    let token = token.to_owned();
    let proxy = app.event_proxy.clone();
    // A V1 launcher expecting only request/reply pairs must never get unsolicited lines.
    let events = (std::env::var("BMZ_COMPANION_PLAYBACK").as_deref() == Ok("1")).then(|| {
        let (publisher, receiver) = playback::channel();
        app.integrations.playback = Some(publisher);
        receiver
    });
    let control = (events.is_some()
        && std::env::var("BMZ_COMPANION_CONTROL").as_deref() == Ok("1"))
    .then(|| proxy.clone());
    let folders = (std::env::var("BMZ_COMPANION_FOLDERS").as_deref() == Ok("1")).then(|| {
        let (session, client) = folders::channel();
        app.integrations.external_folders = Some(session);
        client
    });
    Some(tokio::spawn(async move {
        let connect = TcpStream::connect((Ipv4Addr::LOCALHOST, port));
        let Ok(Ok(stream)) = timeout(IO_TIMEOUT, connect).await else {
            return;
        };
        let _ =
            exchange(stream, token, |query| query.execute(&proxy), events, control, folders).await;
    }))
}

async fn exchange<F: Future<Output = Result<ChartInfo, QueryError>> + Send>(
    mut stream: TcpStream,
    token: String,
    query: impl FnMut(Query) -> F,
    events: Option<playback::Receiver>,
    control: Option<EventLoopProxy<AppUserEvent>>,
    folders: Option<folders::Client>,
) -> anyhow::Result<()> {
    let (read, write) = stream.split();
    let reader = BufReader::new(read);
    if control.is_none() && folders.is_none() {
        return serve(Input::Direct(reader), write, token, query, events, None, None).await;
    }
    // EOF must revoke a delayed release even while a lookup is awaiting storage.
    // Never queue an unbounded number of commands or process a backlog after EOF.
    let (tx, rx) = mpsc::channel(32);
    tokio::select! {
        biased;
        result = watch_connection(reader, tx) => result,
        result = serve(Input::Queued(rx), write, token, query, events, control, folders) => result,
    }
}

enum Input<'a> {
    Direct(BufReader<ReadHalf<'a>>),
    Queued(mpsc::Receiver<Vec<u8>>),
}

async fn watch_connection(
    mut reader: BufReader<ReadHalf<'_>>,
    tx: mpsc::Sender<Vec<u8>>,
) -> anyhow::Result<()> {
    loop {
        let mut line = Vec::new();
        (&mut reader).take(MAX_LINE).read_until(b'\n', &mut line).await?;
        if !line.ends_with(b"\n") || tx.try_send(line).is_err() {
            return Ok(());
        }
    }
}

fn hello(token: String, playback: bool, control: bool, folders: bool) -> anyhow::Result<Value> {
    let mut commands = vec!["selected", "lookup"];
    let mut advertised = Vec::new();
    if playback {
        advertised.extend(["ready", "started", "progress", "finished", "aborted"]);
    }
    if control {
        anyhow::ensure!(playback, "start control requires playback notifications");
        commands.extend(["can_start", "select", "play", "release", "cancel"]);
        advertised.push("cancelled");
    }
    if folders {
        commands.extend(["folder.register", "folder.update", "folder.remove"]);
        advertised.extend([
            "folder.opened",
            "folder.closed",
            "folder.selection_changed",
            "folder.activated",
            "folder.error",
        ]);
    }
    let mut hello = json!({"event":"hello","version":1,"token":token,"commands":commands});
    if !advertised.is_empty() {
        hello["events"] = json!(advertised);
    }
    Ok(hello)
}

async fn serve<F: Future<Output = Result<ChartInfo, QueryError>> + Send>(
    mut reader: Input<'_>,
    mut write: WriteHalf<'_>,
    token: String,
    mut query: impl FnMut(Query) -> F,
    mut events: Option<playback::Receiver>,
    control: Option<EventLoopProxy<AppUserEvent>>,
    folders: Option<folders::Client>,
) -> anyhow::Result<()> {
    let hello = hello(token, events.is_some(), control.is_some(), folders.is_some())?;
    let (edits, mut outgoing) = folders.map(|client| (client.requests, client.outgoing)).unzip();
    // A request may still own a partial input line while we send progress.
    let mut line = Vec::with_capacity(256);
    write_line(&mut write, &mut line, hello).await?;
    let mut buf = Vec::new();
    let mut pacing = RequestPacing::default();
    loop {
        // Keep the whole request alive across notifications, including a partial
        // line, the pacing delay and the timeout of a running query.
        let request = next_reply(
            &mut reader,
            &mut buf,
            &mut pacing,
            &mut query,
            control.as_ref(),
            edits.as_ref(),
        );
        tokio::pin!(request);
        let reply = loop {
            tokio::select! {
                biased;
                reply = &mut request => break reply?,
                event = receive(&mut events) => {
                    let Some(event) = event else { return Ok(()) };
                    write_line(&mut write, &mut line, event.into_message()).await?;
                }
                delivery = receive(&mut outgoing) => match delivery {
                    Some(folders::Delivery::Event(event)) => {
                        write_line(&mut write, &mut line, event).await?;
                    }
                    Some(folders::Delivery::Reply(tx, result)) => {
                        // Exactly one request is in flight. Finish its reply before
                        // sending notifications for the newly accepted definition.
                        let _ = tx.send(result);
                        break request.await?;
                    }
                    None => return Ok(()),
                },
            }
        };
        let Some(reply) = reply else { return Ok(()) };
        write_line(&mut write, &mut line, reply).await?;
    }
}

async fn receive<T>(rx: &mut Option<mpsc::Receiver<T>>) -> Option<T> {
    match rx {
        Some(rx) => rx.recv().await,
        None => std::future::pending().await,
    }
}

// Only one writer. Never race a partially written JSON line against another message.
async fn write_line(
    write: &mut WriteHalf<'_>,
    line: &mut Vec<u8>,
    event: impl serde::Serialize,
) -> anyhow::Result<()> {
    line.clear();
    serde_json::to_writer(&mut *line, &event)?;
    line.push(b'\n');
    timeout(IO_TIMEOUT, write.write_all(line)).await??;
    Ok(())
}

#[derive(Default)]
struct RequestPacing {
    regular: Option<Instant>,
    release: Option<Instant>,
    cancel: Option<Instant>,
}

impl RequestPacing {
    async fn command(&mut self, line: &[u8], control: bool) -> Option<Command> {
        let command = serde_json::from_slice(line).ok();
        // Keep FIFO order, but a poll must not postpone release, nor release
        // postpone cancellation. Repeated commands still share a limit across IDs.
        let next = match (control, &command) {
            (true, Some(Command::Release { delay_ms: ..=MAX_DELAY_MS, .. })) => &mut self.release,
            (true, Some(Command::Cancel { .. })) => &mut self.cancel,
            _ => &mut self.regular,
        };
        if let Some(at) = *next
            && at > Instant::now()
        {
            sleep_until(at).await;
        }
        *next = Some(Instant::now() + MIN_INTERVAL);
        command
    }
}

async fn next_reply<F: Future<Output = Result<ChartInfo, QueryError>>>(
    reader: &mut Input<'_>,
    buf: &mut Vec<u8>,
    pacing: &mut RequestPacing,
    query: &mut impl FnMut(Query) -> F,
    control: Option<&EventLoopProxy<AppUserEvent>>,
    edits: Option<&mpsc::Sender<folders::Request>>,
) -> anyhow::Result<Option<Value>> {
    match reader {
        Input::Direct(reader) => {
            buf.clear();
            reader.take(MAX_LINE).read_until(b'\n', buf).await?;
            if !buf.ends_with(b"\n") {
                return Ok(None);
            }
        }
        Input::Queued(rx) => {
            let Some(line) = rx.recv().await else { return Ok(None) };
            *buf = line;
        }
    }
    let (id, target) = match pacing.command(buf, control.is_some()).await {
        Some(Command::Selected { id }) => (id, Query::Selected),
        Some(Command::Lookup { id, sha256 }) => {
            let Ok(hash) = hex_to_hash(&sha256) else {
                return Ok(Some(json!({"event":"error","id":id,"code":"invalid"})));
            };
            (id, Query::Lookup(hash))
        }
        Some(Command::Register { id, folder, title, items }) => {
            return edit_folder(edits, id, Edit::Register(Definition { folder, title, items }))
                .await;
        }
        Some(Command::Update { id, folder, title, items }) => {
            return edit_folder(edits, id, Edit::Update(Definition { folder, title, items })).await;
        }
        Some(Command::Remove { id, folder }) => {
            return edit_folder(edits, id, Edit::Remove(folder)).await;
        }
        Some(command) if let Some(proxy) = control => {
            let (id, action) = match control_action(command) {
                Ok(request) => request,
                Err(id) => return Ok(Some(json!({"event":"error","id":id,"code":"invalid"}))),
            };
            let result = timeout(QUERY_TIMEOUT, action.execute(proxy)).await?;
            return Ok(Some(control_reply(id, result)));
        }
        _ => return Ok(Some(json!({"event":"error","id":null,"code":"invalid"}))),
    };
    // End the session on timeout. The worker keeps its only slot until
    // the pending I/O completes, even when the reply is dropped.
    Ok(Some(match timeout(QUERY_TIMEOUT, query(target)).await? {
        Ok(chart) => json!({
            "event":"chart", "id":id, "sha256":chart.sha256, "title":chart.title,
            "length_ms":chart.length_ms, "has_bms_random":chart.has_bms_random,
        }),
        Err(QueryError::Missing) => json!({"event":"error","id":id,"code":"missing"}),
        Err(QueryError::Busy) => json!({"event":"error","id":id,"code":"busy"}),
    }))
}

fn control_action(command: Command) -> Result<(u64, Action), u64> {
    Ok(match command {
        Command::CanStart { id } => (id, Action::CanStart),
        Command::Select { id, sha256 } => {
            (id, Action::Select(hex_to_hash(&sha256).map_err(|_| id)?))
        }
        Command::Play { id, sha256 } => {
            (id, Action::Play(AttemptId(id), hex_to_hash(&sha256).map_err(|_| id)?))
        }
        Command::Release { id, delay_ms } if delay_ms <= MAX_DELAY_MS => {
            (id, Action::Release(AttemptId(id), delay_ms))
        }
        Command::Cancel { id } => (id, Action::Cancel(AttemptId(id))),
        Command::Register { id, .. }
        | Command::Update { id, .. }
        | Command::Remove { id, .. }
        | Command::Release { id, .. }
        | Command::Selected { id }
        | Command::Lookup { id, .. } => {
            return Err(id);
        }
    })
}

fn control_reply(id: u64, result: Outcome) -> Value {
    match result {
        Outcome::Available(available) => json!({"event":"can_start","id":id,"available":available}),
        Outcome::Selected => json!({"event":"selected","id":id}),
        Outcome::Loading => json!({"event":"loading","id":id}),
        Outcome::Released => json!({"event":"released","id":id}),
        Outcome::Cancelled => {
            json!(playback::Event::Cancelled(AttemptId(id), CancelReason::Requested).into_message())
        }
        Outcome::Busy => json!({"event":"error","id":id,"code":"busy"}),
        Outcome::Missing => json!({"event":"error","id":id,"code":"missing"}),
        Outcome::Stale => json!({"event":"error","id":id,"code":"stale"}),
    }
}

async fn edit_folder(
    edits: Option<&mpsc::Sender<folders::Request>>,
    id: u64,
    edit: Edit,
) -> anyhow::Result<Option<Value>> {
    let Some(edits) = edits else {
        return Ok(Some(json!({"event":"error","id":null,"code":"invalid"})));
    };
    let (event, folder) = match &edit {
        Edit::Register(def) => ("folder.registered", def.folder.clone()),
        Edit::Update(def) => ("folder.updated", def.folder.clone()),
        Edit::Remove(id) => ("folder.removed", id.clone()),
    };
    let reply = timeout(IO_TIMEOUT, folders::Request::send(edits, edit)).await?;
    Ok(reply.map(|result| match result {
        Ok(revision) => json!({"event":event, "id":id, "folder":folder, "revision":revision}),
        Err(code) => json!({"event":"error", "id":id, "code":code}),
    }))
}
