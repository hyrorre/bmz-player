//! One WebSocket to the relay: opening it, reading its frames, and the task that writes to it.
//!
//! The frames hold the resume token and the host's ticket, so none of them is logged.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use bmz_arena_proto::{Conn, FromRelay, Seat, ToRelay};
use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde::de::IgnoredAny;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::{Instant, timeout};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::{Error, Message};
use tokio_tungstenite::{WebSocketStream, client_async_with_config};

use crate::meter::{Activity, LARGE_FRAME_BYTES, Metered};

pub(crate) type Socket = WebSocketStream<Metered>;

/// The relay's largest frame is 1 MiB of `body` plus the envelope.
const MAX_INCOMING_BYTES: usize = 2 * 1024 * 1024;

pub(crate) async fn open(url: &str, limit: Duration) -> Result<Socket, Option<Box<Error>>> {
    let config = WebSocketConfig {
        max_message_size: Some(MAX_INCOMING_BYTES),
        max_frame_size: Some(MAX_INCOMING_BYTES),
        ..Default::default()
    };
    match timeout(limit, connect(url, config)).await {
        Ok(Ok(socket)) => Ok(socket),
        Ok(Err(error)) => Err(Some(error)),
        Err(_) => Err(None),
    }
}

/// `url` is `ws://`: the relay is on this computer.
async fn connect(url: &str, config: WebSocketConfig) -> Result<Socket, Box<Error>> {
    let request = url.into_client_request()?;
    let uri = request.uri();
    let (host, port) = (uri.host().unwrap_or_default(), uri.port_u16().unwrap_or(80));
    let stream = Metered::connect(host, port).await.map_err(Error::Io)?;
    let (socket, _) = client_async_with_config(request, stream, Some(config)).await?;
    Ok(socket)
}

pub(crate) fn encode(message: &ToRelay) -> Option<String> {
    serde_json::to_string(message).ok()
}

/// What a text frame of the relay is.
pub(crate) enum Decoded {
    Frame(Box<FromRelay>),
    /// A `msg` whose envelope is readable and whose `body` is not: only this message is dropped,
    /// so that one device cannot cut the others off with what it sends.
    BadBody {
        from: Seat,
        conn: Conn,
    },
    Unreadable,
}

#[derive(Deserialize)]
struct Envelope {
    #[serde(rename = "type")]
    kind: String,
    from: Seat,
    conn: Conn,
    #[serde(rename = "body")]
    _body: IgnoredAny,
}

pub(crate) fn decode(text: &str) -> Decoded {
    if let Ok(frame) = serde_json::from_str::<FromRelay>(text) {
        return Decoded::Frame(Box::new(frame));
    }
    match serde_json::from_str::<Envelope>(text) {
        Ok(envelope) if envelope.kind == "msg" => {
            Decoded::BadBody { from: envelope.from, conn: envelope.conn }
        }
        _ => Decoded::Unreadable,
    }
}

/// The answer to `Join` or `Resume`: the first `Welcome` or `Closed`. `None` when the socket ends
/// or gives something else.
pub(crate) async fn answer(socket: &mut Socket) -> Option<FromRelay> {
    loop {
        match socket.next().await?.ok()? {
            Message::Text(text) if text == "pong" => {}
            Message::Text(text) => match decode(&text) {
                Decoded::Frame(frame) => match *frame {
                    frame @ (FromRelay::Welcome(_) | FromRelay::Closed { .. }) => {
                        return Some(frame);
                    }
                    FromRelay::Unknown => {}
                    _ => return None,
                },
                _ => return None,
            },
            Message::Ping(_) | Message::Pong(_) => {}
            _ => return None,
        }
    }
}

/// Reads until the relay's close frame. `true` when the relay closed as it does after a `Leave`,
/// or answered our close: not with a code of its own (4000 and up), with which it gives a
/// connection up for another reason, so that what was written last may not have reached it. A
/// socket that ends without a close frame tells nothing either.
async fn closed_by_relay(
    stream: &mut (impl StreamExt<Item = Result<Message, Error>> + Unpin),
) -> bool {
    while let Some(Ok(message)) = stream.next().await {
        if let Message::Close(frame) = message {
            return frame.is_none_or(|frame| u16::from(frame.code) < 4000);
        }
    }
    false
}

/// Gives the seat back on a socket that nothing else writes to, and waits for the relay to close
/// it. `false` when that was not seen within `limit`: the seat may still be taken.
pub(crate) async fn leave(mut socket: Socket, limit: Duration) -> bool {
    let Some(text) = encode(&ToRelay::Leave) else { return false };
    timeout(limit, async {
        socket.send(Message::Text(text)).await.is_ok() && closed_by_relay(&mut socket).await
    })
    .await
    .unwrap_or(false)
}

/// The frames that wait to be written, and the task that writes them.
struct Writer {
    frames: mpsc::Sender<String>,
    /// Bytes of the frames that are not written yet.
    waiting: Arc<AtomicUsize>,
    max_bytes: usize,
    /// Ends with whether everything given to it was written.
    task: JoinHandle<bool>,
}

impl Drop for Writer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn write(
    mut sink: SplitSink<Socket, Message>,
    mut frames: mpsc::Receiver<String>,
    waiting: Arc<AtomicUsize>,
    activity: Arc<Activity>,
) -> bool {
    while let Some(text) = frames.recv().await {
        let length = text.len();
        let large = length >= LARGE_FRAME_BYTES;
        if large {
            activity.large_frame(true);
        }
        if sink.send(Message::Text(text)).await.is_err() {
            return false;
        }
        if large {
            activity.large_frame(false);
        }
        waiting.fetch_sub(length, Ordering::Relaxed);
    }
    let _ = sink.close().await;
    true
}

/// What happened on a connection.
pub(crate) enum Wire {
    Message(Result<Message, Error>),
    /// The socket ended, or writing to it failed.
    Lost,
}

/// A connection that was entered. Its halves belong to it alone: dropping it ends both, so nothing
/// of it can reach the next one.
pub(crate) struct Connection {
    stream: SplitStream<Socket>,
    writer: Writer,
    activity: Arc<Activity>,
}

impl Connection {
    pub(crate) fn new(socket: Socket, max_frames: usize, max_bytes: usize) -> Self {
        let activity = socket.get_ref().activity();
        activity.reset();
        let (sink, stream) = socket.split();
        let (frames, receiver) = mpsc::channel(max_frames);
        let waiting = Arc::new(AtomicUsize::new(0));
        let task = tokio::spawn(write(sink, receiver, waiting.clone(), activity.clone()));
        Self { stream, writer: Writer { frames, waiting, max_bytes, task }, activity }
    }

    /// Queues a frame without waiting. `false` when the queue is over its limit or the writer
    /// ended: the connection can no longer deliver everything and has to be given up.
    pub(crate) fn send(&mut self, text: String) -> bool {
        let length = text.len();
        let waiting = self.writer.waiting.load(Ordering::Relaxed);
        if waiting.saturating_add(length) > self.writer.max_bytes {
            return false;
        }
        let Ok(slot) = self.writer.frames.try_reserve() else { return false };
        // Count only accepted frames, before the writer can take them.
        self.writer.waiting.fetch_add(length, Ordering::Relaxed);
        slot.send(text);
        true
    }

    /// See [`Activity::deadline`].
    pub(crate) fn deadline(&self, idle: Duration, frame: Duration) -> Instant {
        self.activity.deadline(idle, frame)
    }

    pub(crate) async fn next(&mut self) -> Wire {
        tokio::select! {
            message = self.stream.next() => {
                // A control frame can come between the fragments of a message.
                if matches!(message, Some(Ok(Message::Text(_) | Message::Binary(_)))) {
                    self.activity.delivered();
                }
                message.map_or(Wire::Lost, Wire::Message)
            }
            _ = &mut self.writer.task => Wire::Lost,
        }
    }

    /// See [`Activity::forgive`].
    pub(crate) fn forgive(&self) -> bool {
        self.activity.forgive()
    }

    /// Writes out what is queued, closes, and waits for the relay to close too, all within
    /// `limit`. `true` only when the relay was seen to close (see [`closed_by_relay`]): a write
    /// that the system took says nothing about a link that died without a word.
    pub(crate) async fn close(self, limit: Duration) -> bool {
        let Self { mut stream, mut writer, .. } = self;
        // The writer ends when its queue has no sender.
        writer.frames = mpsc::channel(1).0;
        timeout(limit, async {
            // Reading goes on while writing: closing a socket with data that was not read can
            // lose what was written to it.
            let (written, closed) = tokio::join!(&mut writer.task, closed_by_relay(&mut stream));
            written.unwrap_or(false) && closed
        })
        .await
        .unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::fake::{FakeRelay, ROOM, timing, until};

    #[tokio::test]
    async fn a_rejected_frame_does_not_add_to_the_waiting_bytes() {
        let relay = FakeRelay::new().await;
        let url = relay.url.socket(ROOM);
        let (socket, _peer) = tokio::join!(open(&url, timing().connect), relay.accept());
        let mut connection = Connection::new(socket.unwrap(), 1, 8);

        // Both fit the byte limit, but the writer cannot take the first frame until we yield.
        assert!(connection.send("ping".into()));
        assert!(!connection.send("ping".into()));
        assert_eq!(connection.writer.waiting.load(Ordering::Relaxed), 4);
        until("the queue to drain", || connection.writer.waiting.load(Ordering::Relaxed) == 0)
            .await;
    }
}
