//! Opt-in JSON Lines adapter. The launcher listens; BMZ only connects to loopback.
use std::net::Ipv4Addr;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::net::tcp::{ReadHalf, WriteHalf};
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep_until, timeout};

use super::WinitApp;
use super::chart_query::{ChartInfo, Query, QueryError};
use super::playback;
use crate::storage::common::hex_to_hash;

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
    Some(tokio::spawn(async move {
        let connect = TcpStream::connect((Ipv4Addr::LOCALHOST, port));
        let Ok(Ok(stream)) = timeout(IO_TIMEOUT, connect).await else {
            return;
        };
        let _ = exchange(stream, token, |query| query.execute(&proxy), events).await;
    }))
}

async fn exchange<F: Future<Output = Result<ChartInfo, QueryError>> + Send>(
    mut stream: TcpStream,
    token: String,
    mut query: impl FnMut(Query) -> F,
    mut events: Option<playback::Receiver>,
) -> anyhow::Result<()> {
    let (read, mut write) = stream.split();
    let mut reader = BufReader::new(read);
    let mut hello =
        json!({"event":"hello","version":1,"token":token,"commands":["selected","lookup"]});
    if events.is_some() {
        hello["events"] = json!(["ready", "started", "progress", "finished", "aborted"]);
    }
    // A request may still own a partial input line while we send progress.
    let mut line = Vec::with_capacity(256);
    write_line(&mut write, &mut line, hello).await?;
    let mut buf = Vec::new();
    let mut next_request = Instant::now();
    loop {
        // Keep the whole request alive across notifications, including a partial
        // line, the pacing delay and the timeout of a running query.
        let request = next_reply(&mut reader, &mut buf, &mut next_request, &mut query);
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
    reader: &mut BufReader<ReadHalf<'_>>,
    buf: &mut Vec<u8>,
    next_request: &mut Instant,
    query: &mut impl FnMut(Query) -> F,
) -> anyhow::Result<Option<Value>> {
    buf.clear();
    reader.take(MAX_LINE).read_until(b'\n', buf).await?;
    if !buf.ends_with(b"\n") {
        return Ok(None);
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
        Err(_) => return Ok(Some(json!({"event":"error","id":null,"code":"invalid"}))),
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
