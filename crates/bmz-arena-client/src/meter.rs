//! The TCP stream under the WebSocket, watching the bytes that pass.
//!
//! A frame is a message only when all of it arrived, and a large one takes seconds on a slow
//! link. The `ping`s queued behind a large frame being written do not reach the relay, and so no
//! `pong` comes, until it is through. A connection is therefore judged by bytes: it is alive
//! while bytes arrive, or while the socket goes on taking the bytes of a large frame.

use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use futures_util::stream::{FuturesUnordered, StreamExt};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpSocket, TcpStream, lookup_host};
use tokio::time::{Instant, sleep};

/// A frame of at least this many bytes is large: what the socket takes of it counts as progress.
/// A `ping` and the messages of a play are far smaller, so that a socket that only buffers them
/// for a relay that is gone is not taken as alive.
pub(crate) const LARGE_FRAME_BYTES: usize = 64 * 1024;

/// The socket is given at most this much at once, so that progress is seen as it happens and not
/// only when the whole frame was taken.
const WRITE_CHUNK_BYTES: usize = 16 * 1024;

/// The send buffer of the socket. What the socket took and has not sent yet is about this much
/// at most, so the `pong` of a `ping` behind a large frame is not held up for long after the
/// frame was handed over. A buffer the system sizes by itself can take the whole frame at once.
const SEND_BUFFER_BYTES: u32 = 64 * 1024;

/// How long each address of a host waits for the one before it. A refused connection to this
/// computer takes about 2 seconds on Windows, and a relay listens on only one of the addresses of
/// `localhost` more often than not.
const NEXT_ADDRESS_AFTER: Duration = Duration::from_millis(100);

#[derive(Debug)]
struct Times {
    /// When bytes last arrived.
    heard: Instant,
    /// When the first bytes after the last whole message arrived.
    partial_since: Option<Instant>,
    /// A large frame is being written.
    large: bool,
    /// When the socket last took bytes of a large frame.
    wrote: Instant,
    /// The count was started anew for a stopped task, and no byte has arrived since.
    forgiven: bool,
}

#[derive(Debug)]
pub(crate) struct Activity(Mutex<Times>);

impl Activity {
    fn new() -> Self {
        let now = Instant::now();
        Self(Mutex::new(Times {
            heard: now,
            partial_since: None,
            large: false,
            wrote: now,
            forgiven: false,
        }))
    }

    fn times(&self) -> MutexGuard<'_, Times> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts the count anew, for a connection that has just been entered.
    pub(crate) fn reset(&self) {
        let now = Instant::now();
        let mut times = self.times();
        times.heard = now;
        times.partial_since = None;
        times.forgiven = false;
    }

    /// Starts the count anew after the task stood still: it did not send its `ping`s, so that
    /// nothing may have been on its way, and it did not look at what arrived. Only once until
    /// bytes arrive: a task that stops again and again still gives a dead connection up, at the
    /// next time it finds the count run out. `false` when it was not started anew.
    pub(crate) fn forgive(&self) -> bool {
        let now = Instant::now();
        let mut times = self.times();
        if times.forgiven {
            return false;
        }
        times.forgiven = true;
        times.heard = now;
        times.partial_since = times.partial_since.map(|_| now);
        true
    }

    /// A whole message was read.
    pub(crate) fn delivered(&self) {
        self.times().partial_since = None;
    }

    pub(crate) fn large_frame(&self, writing: bool) {
        let mut times = self.times();
        times.large = writing;
        // Handed over: what is left in the send buffer has `idle` to get through.
        times.wrote = Instant::now();
    }

    /// When the connection is taken as lost if nothing more happens: `idle` after the last sign
    /// of life, or `frame` after a message began to arrive that is still not whole.
    pub(crate) fn deadline(&self, idle: Duration, frame: Duration) -> Instant {
        let times = self.times();
        let quiet = times.heard.max(times.wrote) + idle;
        match times.partial_since {
            Some(since) => quiet.min(since + frame),
            None => quiet,
        }
    }
}

async fn open(address: SocketAddr) -> io::Result<TcpStream> {
    let socket = if address.is_ipv4() { TcpSocket::new_v4()? } else { TcpSocket::new_v6()? };
    socket.set_send_buffer_size(SEND_BUFFER_BYTES)?;
    let stream = socket.connect(address).await?;
    stream.set_nodelay(true)?;
    Ok(stream)
}

pub(crate) struct Metered {
    stream: TcpStream,
    activity: Arc<Activity>,
}

impl Metered {
    /// Connects to the first address of `host` that answers. IPv4 is tried first, and the next
    /// address does not wait for the one before to fail.
    pub(crate) async fn connect(host: &str, port: u16) -> io::Result<Self> {
        let mut addresses: Vec<_> = lookup_host(format!("{host}:{port}")).await?.collect();
        addresses.sort_by_key(SocketAddr::is_ipv6);
        let mut attempts: FuturesUnordered<_> = (0..)
            .zip(addresses)
            .map(|(place, address)| async move {
                sleep(NEXT_ADDRESS_AFTER * place).await;
                open(address).await
            })
            .collect();
        let mut last = io::Error::from(io::ErrorKind::AddrNotAvailable);
        while let Some(attempt) = attempts.next().await {
            match attempt {
                Ok(stream) => return Ok(Self { stream, activity: Arc::new(Activity::new()) }),
                Err(error) => last = error,
            }
        }
        Err(last)
    }

    pub(crate) fn activity(&self) -> Arc<Activity> {
        self.activity.clone()
    }
}

impl AsyncRead for Metered {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buffer.filled().len();
        let result = Pin::new(&mut self.stream).poll_read(cx, buffer);
        if buffer.filled().len() > before {
            let now = Instant::now();
            let mut times = self.activity.times();
            times.heard = now;
            times.forgiven = false;
            times.partial_since.get_or_insert(now);
        }
        result
    }
}

impl AsyncWrite for Metered {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &[u8],
    ) -> Poll<io::Result<usize>> {
        let chunk = &buffer[..buffer.len().min(WRITE_CHUNK_BYTES)];
        let result = Pin::new(&mut self.stream).poll_write(cx, chunk);
        if matches!(result, Poll::Ready(Ok(taken)) if taken > 0) {
            let mut times = self.activity.times();
            if times.large {
                times.wrote = Instant::now();
            }
        }
        result
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}
