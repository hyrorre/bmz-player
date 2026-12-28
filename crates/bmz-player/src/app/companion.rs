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
use super::playback;
use super::start_control::{Action, MAX_DELAY_MS, Outcome};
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
    Selected { id: u64 },
    Lookup { id: u64, sha256: String },
    CanStart { id: u64 },
    Select { id: u64, sha256: String },
    Play { id: u64, sha256: String },
    Release { id: u64, delay_ms: u32 },
    Cancel { id: u64 },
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
    Some(tokio::spawn(async move {
        let connect = TcpStream::connect((Ipv4Addr::LOCALHOST, port));
        let Ok(Ok(stream)) = timeout(IO_TIMEOUT, connect).await else {
            return;
        };
        let _ = exchange(stream, token, |query| query.execute(&proxy), events, control).await;
    }))
}

async fn exchange<F: Future<Output = Result<ChartInfo, QueryError>> + Send>(
    mut stream: TcpStream,
    token: String,
    query: impl FnMut(Query) -> F,
    events: Option<playback::Receiver>,
    control: Option<EventLoopProxy<AppUserEvent>>,
) -> anyhow::Result<()> {
    let (read, write) = stream.split();
    let reader = BufReader::new(read);
    if control.is_none() {
        return serve(Input::Direct(reader), write, token, query, events, None).await;
    }
    // EOF must revoke a delayed release even while a lookup is awaiting storage.
    // Never queue an unbounded number of commands or process a backlog after EOF.
    let (tx, rx) = mpsc::channel(32);
    tokio::select! {
        biased;
        result = watch_connection(reader, tx) => result,
        result = serve(Input::Queued(rx), write, token, query, events, control) => result,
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

async fn serve<F: Future<Output = Result<ChartInfo, QueryError>> + Send>(
    mut reader: Input<'_>,
    mut write: WriteHalf<'_>,
    token: String,
    mut query: impl FnMut(Query) -> F,
    mut events: Option<playback::Receiver>,
    control: Option<EventLoopProxy<AppUserEvent>>,
) -> anyhow::Result<()> {
    let mut hello =
        json!({"event":"hello","version":1,"token":token,"commands":["selected","lookup"]});
    if events.is_some() {
        hello["events"] = json!(["ready", "started", "progress", "finished", "aborted"]);
    }
    if control.is_some() {
        hello["commands"] =
            json!(["selected", "lookup", "can_start", "select", "play", "release", "cancel"]);
        hello["events"].as_array_mut().unwrap().push(json!("cancelled"));
    }
    // A request may still own a partial input line while we send progress.
    let mut line = Vec::with_capacity(256);
    write_line(&mut write, &mut line, hello).await?;
    let mut buf = Vec::new();
    let mut next_request = Instant::now();
    loop {
        // Keep the whole request alive across notifications, including a partial
        // line, the pacing delay and the timeout of a running query.
        let request =
            next_reply(&mut reader, &mut buf, &mut next_request, &mut query, control.as_ref());
        tokio::pin!(request);
        let reply = if let Some(events) = &mut events {
            loop {
                tokio::select! {
                    biased;
                    reply = &mut request => break reply?,
                    event = events.recv() => {
                        let Some(event) = event else { return Ok(()) };
                        write_line(&mut write, &mut line, event.into_message()).await?;
                    }
                }
            }
        } else {
            request.await?
        };
        let Some(reply) = reply else { return Ok(()) };
        write_line(&mut write, &mut line, reply).await?;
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

async fn next_reply<F: Future<Output = Result<ChartInfo, QueryError>>>(
    reader: &mut Input<'_>,
    buf: &mut Vec<u8>,
    next_request: &mut Instant,
    query: &mut impl FnMut(Query) -> F,
    control: Option<&EventLoopProxy<AppUserEvent>>,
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
    // A polling client must not wake the window once per buffered line
    // in a burst, even when the current scene immediately returns busy.
    if *next_request > Instant::now() {
        sleep_until(*next_request).await;
    }
    *next_request = Instant::now() + MIN_INTERVAL;
    let (id, target) = match serde_json::from_slice(buf) {
        Ok(Command::Selected { id }) => (id, Query::Selected),
        Ok(Command::Lookup { id, sha256 }) => {
            let Ok(hash) = hex_to_hash(&sha256) else {
                return Ok(Some(json!({"event":"error","id":id,"code":"invalid"})));
            };
            (id, Query::Lookup(hash))
        }
        Ok(command) if let Some(proxy) = control => {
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
        Command::Release { id, .. } | Command::Selected { id } | Command::Lookup { id, .. } => {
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
        Outcome::Cancelled => json!({"event":"cancelled","id":id}),
        Outcome::Busy => json!({"event":"error","id":id,"code":"busy"}),
        Outcome::Missing => json!({"event":"error","id":id,"code":"missing"}),
        Outcome::Stale => json!({"event":"error","id":id,"code":"stale"}),
    }
}
