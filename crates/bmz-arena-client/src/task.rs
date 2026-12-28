//! The task of one entry: it owns the session, the connection and the clock.

use std::collections::VecDeque;
use std::future::{Future, pending};
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};

use bmz_arena::{
    ArenaCommand, ArenaEvent, ArenaSnapshot, IdSource, Input, Output, Session, SessionConfig,
};
use bmz_arena_proto::{CloseReason, FromRelay, RoomId, Seat, ToRelay, Welcome};
use futures_util::{FutureExt, SinkExt};
use tokio::sync::{mpsc, watch};
use tokio::time::{Instant, sleep_until, timeout};
use tokio_tungstenite::tungstenite::Message;

use crate::connection::{self, Connection, Decoded, Socket, Wire};
use crate::endpoint::RelayUrl;
use crate::entry::{Entered, enter};
use crate::handle::{Alive, ArenaOptions, ArenaStatus, ClientEvent, EndReason, LinkStatus};
use crate::timing::Timing;

/// The task's ends of the queues of an [`ArenaHandle`](crate::ArenaHandle).
pub(crate) struct Channels {
    pub link_generation: u64,
    pub commands: mpsc::Receiver<ArenaCommand>,
    pub tick: watch::Receiver<Option<bmz_arena_proto::Tick>>,
    pub events: mpsc::Sender<ClientEvent>,
    pub display: Arc<Mutex<VecDeque<ClientEvent>>>,
    pub snapshot: watch::Sender<Option<Arc<ArenaSnapshot>>>,
    pub status: watch::Sender<ArenaStatus>,
    pub alive: Arc<Alive>,
}

/// An attempt to resume: the socket and the relay's answer on it.
type Attempt = Pin<Box<dyn Future<Output = Option<(Socket, FromRelay)>> + Send>>;

/// The connection is lost.
pub(crate) struct Down {
    since: Instant,
    failures: usize,
    next_try: Instant,
    trying: Option<Attempt>,
}

impl Down {
    pub(crate) fn new(since: Instant, timing: &Timing) -> Self {
        Self { since, failures: 0, next_try: since + timing.backoff[0], trying: None }
    }

    fn start(&mut self, url: String, request: String, timing: &Timing) {
        let (connect, wait) = (timing.connect, timing.join_wait);
        self.trying = Some(Box::pin(async move {
            let mut socket = connection::open(&url, connect).await.ok()?;
            let sent = timeout(connect, socket.send(Message::Text(request))).await;
            sent.ok()?.ok()?;
            let answer = timeout(wait, connection::answer(&mut socket)).await.ok()??;
            Some((socket, answer))
        }));
    }

    fn failed(&mut self, timing: &Timing) {
        self.failures += 1;
        let wait = timing.backoff[self.failures.min(timing.backoff.len() - 1)];
        self.next_try = Instant::now() + wait;
    }
}

async fn attempted(down: &mut Option<Down>) -> Option<(Socket, FromRelay)> {
    match down.as_mut().and_then(|down| down.trying.as_mut()) {
        Some(trying) => trying.await,
        None => pending().await,
    }
}

async fn wire(connection: &mut Option<Connection>) -> Wire {
    match connection {
        Some(connection) => connection.next().await,
        None => pending().await,
    }
}

/// Keeps at most `limit` events for display: the oldest go. The judges are numbered and the
/// scores are totals, so the display catches up with the next values.
fn push_dropping_oldest<T>(queue: &mut VecDeque<T>, limit: usize, event: T) {
    while queue.len() >= limit {
        queue.pop_front();
    }
    queue.push_back(event);
}

/// The latest value may be waiting for its turn after `changed()`, or still unread.
fn take_latest<T: Clone>(values: &mut watch::Receiver<Option<T>>, pending: bool) -> Option<T> {
    // Shutdown drops the sender. The borrowed value still reports unread changes
    // when Receiver::has_changed() would only report that the channel is closed.
    let latest = values.borrow_and_update();
    if pending || latest.has_changed() { latest.clone() } else { None }
}

/// Whether `welcome` answers a `Resume` of `seat`.
fn is_resume_of(welcome: &Welcome, seat: Seat) -> bool {
    welcome.resumed && welcome.seat == seat
}

/// Runs `future`, showing that the task is alive while it waits.
async fn while_alive<T>(alive: &Alive, timing: &Timing, future: impl Future<Output = T>) -> T {
    tokio::pin!(future);
    let mut beat = tokio::time::interval(timing.beat);
    loop {
        tokio::select! {
            output = &mut future => return output,
            _ = beat.tick() => alive.beat(),
        }
    }
}

/// The seat is to be given back and there is no connection to it: resumes it only to leave, as
/// long as the relay may still keep it (`give_up` after `down.since`). `request` is the `Resume`
/// of `seat`.
pub(crate) async fn give_back(
    url: String,
    request: String,
    seat: Seat,
    timing: &Timing,
    mut down: Down,
) {
    let _ = tokio::time::timeout_at(down.since + timing.give_up, async {
        loop {
            if down.trying.is_none() {
                sleep_until(down.next_try).await;
                down.start(url.clone(), request.clone(), timing);
            }
            let Some(trying) = down.trying.as_mut() else { return };
            let answer = trying.await;
            down.trying = None;
            match answer {
                Some((socket, FromRelay::Welcome(welcome))) if is_resume_of(&welcome, seat) => {
                    if connection::leave(socket, timing.leave_flush).await {
                        return;
                    }
                    down.failed(timing);
                }
                Some((_, FromRelay::Closed { .. })) => return,
                _ => down.failed(timing),
            }
        }
    })
    .await;
}

pub(crate) async fn run(channels: Channels, options: ArenaOptions, ids: IdSource, timing: Timing) {
    if let Some(mut task) = start(channels, options, ids, timing).await {
        task.run().await;
    }
}

async fn start(
    mut channels: Channels,
    options: ArenaOptions,
    ids: IdSource,
    timing: Timing,
) -> Option<Task> {
    let entered = {
        let Channels { commands, status, alive, .. } = &mut channels;
        let entering = enter(&options, &timing, commands, status);
        while_alive(alive, &timing, entering).await
    };
    let Entered { socket, room, welcome, name } = entered?;
    let now = Instant::now();
    let config = SessionConfig {
        room_id: room.clone(),
        my_name: name,
        version: options.version.clone(),
        settings: options.settings,
        rules: options.rules,
        timeouts: timing.session.clone(),
        welcome,
    };
    let seat = config.welcome.seat;
    let session = Session::new(config, ids, now.into_std());
    let mut task = Task {
        out: channels,
        relay: options.relay,
        room,
        seat,
        session,
        connection: Some(Connection::new(socket, timing.write_frames, timing.write_bytes)),
        down: None,
        outputs: VecDeque::new(),
        applying: false,
        ending: None,
        leave_owed: false,
        leave_sent: false,
        published: 0,
        tick_open: true,
        tick_pending: false,
        tick_sent: None,
        ping_at: now + timing.ping,
        polled: now,
        wake: now,
        timing,
    };
    task.show_room();
    Some(task)
}

struct Task {
    out: Channels,
    relay: RelayUrl,
    room: RoomId,
    seat: Seat,
    session: Session,
    timing: Timing,
    /// `None` while the connection is lost.
    connection: Option<Connection>,
    /// `Some` exactly while `connection` is `None`.
    down: Option<Down>,
    /// What the session asked for and was not done yet, in the order it asked.
    outputs: VecDeque<Output>,
    applying: bool,
    ending: Option<EndReason>,
    /// The entry ends and the relay was not told: the seat still has to be given back.
    leave_owed: bool,
    /// A `Leave` was queued for the relay.
    leave_sent: bool,
    /// The revision of the snapshot last published.
    published: u64,
    tick_open: bool,
    tick_pending: bool,
    tick_sent: Option<Instant>,
    ping_at: Instant,
    polled: Instant,
    /// When the loop planned to run again at the latest.
    wake: Instant,
}

impl Task {
    fn show_room(&mut self) {
        let room = self.room.clone();
        // The first poll sends the host's first `State`: what is published is as new as that.
        self.poll();
        if self.out.snapshot.borrow().is_none() {
            self.out.snapshot.send_replace(Some(Arc::new(self.session.snapshot())));
        }
        // An entry that is already ending is told by `finish`.
        let link = match (self.ending, &self.down) {
            (Some(_), _) => None,
            (None, Some(_)) => Some(LinkStatus::Reconnecting),
            (None, None) => Some(LinkStatus::Connected),
        };
        self.out.status.send_modify(|s| {
            s.room_id = Some(room);
            if let Some(link) = link {
                s.link = link;
            }
        });
    }

    async fn run(&mut self) {
        while self.ending.is_none() {
            self.out.alive.beat();
            // What is due comes before the queues, so that a busy queue cannot starve it.
            self.run_due();
            if self.ending.is_some() {
                break;
            }
            self.wake = self.next_wake().max(Instant::now());
            tokio::select! {
                command = self.out.commands.recv() => self.on_command(command),
                changed = self.out.tick.changed(), if self.tick_open => match changed {
                    Ok(()) => self.tick_pending = true,
                    Err(_) => self.tick_open = false,
                },
                event = wire(&mut self.connection) => self.on_wire(event),
                resumed = attempted(&mut self.down) => self.on_attempt(resumed),
                () = sleep_until(self.wake) => {}
            }
        }
        let (alive, timing) = (self.out.alive.clone(), self.timing.clone());
        while_alive(&alive, &timing, self.finish()).await;
    }

    /// Stops at the step that ends the entry: nothing may write on the connection after that, or
    /// drop it with the `Leave` still queued.
    fn run_due(&mut self) {
        let now = Instant::now();
        if self.session.next_deadline().is_some_and(|d| d <= now.into_std()) {
            self.poll();
        }
        if self.ending.is_some() {
            return;
        }
        // A task that stood still asks before it takes the connection as lost.
        if now > self.wake + self.timing.stall
            && self.connection.as_ref().is_some_and(Connection::forgive)
        {
            tracing::info!("the task stood still: asking the relay again");
            self.ping_at = now;
        }
        if self.connection.is_some() && now >= self.ping_at {
            self.ping_at = now + self.timing.ping;
            self.write("ping".to_string());
        }
        if self.ending.is_some() {
            return;
        }
        if self.quiet_since(now) {
            // Bytes may be waiting when it was the task that did not look.
            match self.connection.as_mut().and_then(|c| c.next().now_or_never()) {
                Some(event) => self.on_wire(event),
                None if self.quiet_since(now) => self.lose(),
                None => {}
            }
        }
        if self.ending.is_some() {
            return;
        }
        if let Some(down) = self.down.as_mut() {
            if now >= down.since + self.timing.give_up {
                self.down = Some(Down::new(down.since, &self.timing));
                self.input(Input::Relay(FromRelay::Closed { reason: CloseReason::RelayError }));
            } else if down.trying.is_none()
                && now >= down.next_try
                && let Some(request) = connection::encode(&self.session.resume_request())
            {
                down.start(self.relay.socket(&self.room.0), request, &self.timing);
            }
        }
        if self.ending.is_some() {
            return;
        }
        if self.tick_pending && self.tick_due().is_none_or(|at| now >= at) {
            self.send_tick();
        }
    }

    fn connection_deadline(&self) -> Option<Instant> {
        let (idle, frame) = (self.timing.idle, self.timing.frame_receive);
        self.connection.as_ref().map(|c| c.deadline(idle, frame))
    }

    /// Whether the connection showed no life for too long at `now`.
    fn quiet_since(&self, now: Instant) -> bool {
        self.connection_deadline().is_some_and(|deadline| now >= deadline)
    }

    fn tick_due(&self) -> Option<Instant> {
        self.tick_sent.map(|at| at + self.timing.tick_interval)
    }

    fn next_wake(&self) -> Instant {
        let now = Instant::now();
        let mut wake = now + self.timing.beat;
        // Not at once again when a deadline stays in the past.
        if let Some(deadline) = self.session.next_deadline() {
            let soonest = self.polled + std::time::Duration::from_millis(10);
            wake = wake.min(Instant::from_std(deadline).max(soonest));
        }
        if let Some(deadline) = self.connection_deadline() {
            wake = wake.min(self.ping_at).min(deadline);
        }
        if let Some(down) = &self.down {
            wake = wake.min(down.since + self.timing.give_up);
            if down.trying.is_none() {
                wake = wake.min(down.next_try);
            }
        }
        if self.tick_pending {
            wake = wake.min(self.tick_due().unwrap_or(now));
        }
        wake
    }

    fn poll(&mut self) {
        let now = Instant::now();
        self.polled = now;
        let outputs = self.session.poll(now.into_std());
        self.apply(outputs);
    }

    fn input(&mut self, input: Input) {
        let outputs = self.session.handle(Instant::now().into_std(), input);
        self.apply(outputs);
    }

    fn send_tick(&mut self) {
        let tick = take_latest(&mut self.out.tick, self.tick_pending);
        self.tick_pending = false;
        // A `Tick` that is ahead of its `PlayStarted` stays where it is until that comes.
        let playing = self.session.playing();
        if let Some(tick) = tick.filter(|tick| Some(tick.play_id) == playing) {
            // Without a connection nothing goes out that the interval would count from.
            if self.connection.is_some() {
                self.tick_sent = Some(Instant::now());
            }
            self.input(Input::Command(ArenaCommand::Tick(tick)));
        }
    }

    fn on_command(&mut self, command: Option<ArenaCommand>) {
        let Some(command) = command else {
            // The handle is gone. `Leave` goes straight to the relay: the session would refuse
            // it while a decision is in force.
            self.ending = Some(EndReason::Closed(CloseReason::Left));
            self.leave_owed = true;
            self.give_seat_back();
            return;
        };
        // Only the current play's own end can send its last tick ahead of the interval.
        let before = self.session.playing();
        let ends_current = match &command {
            ArenaCommand::PlayEnd { play_id, .. } => before == Some(*play_id),
            ArenaCommand::Result(result) => before == Some(result.play_id),
            _ => false,
        };
        if ends_current {
            self.send_tick();
            if self.ending.is_some() {
                return;
            }
        }
        self.input(Input::Command(command));
        // A play that started just now: its `Tick` may be waiting. Not for a `PlayStarted` the
        // session did not take (a second one, or one of an earlier play).
        let after = self.session.playing();
        if after.is_some() && after != before {
            self.tick_pending = true;
        }
    }

    fn on_wire(&mut self, event: Wire) {
        let message = match event {
            Wire::Message(Ok(message)) => message,
            Wire::Message(Err(error)) => {
                tracing::debug!(%error, "the connection to the relay failed");
                return self.lose();
            }
            Wire::Lost => return self.lose(),
        };
        match message {
            Message::Text(text) if text == "pong" => {}
            Message::Text(text) => match connection::decode(&text) {
                Decoded::Frame(frame) => self.input(Input::Relay(*frame)),
                Decoded::BadBody { from, conn } => tracing::warn!(
                    from,
                    conn = conn.0,
                    bytes = text.len(),
                    "dropped a message with a body that cannot be read"
                ),
                Decoded::Unreadable => {
                    tracing::warn!(bytes = text.len(), "a frame of the relay cannot be read");
                    self.lose();
                }
            },
            Message::Ping(_) | Message::Pong(_) => {}
            _ => self.lose(),
        }
    }

    fn on_attempt(&mut self, resumed: Option<(Socket, FromRelay)>) {
        let Some(down) = self.down.as_mut() else { return };
        down.trying = None;
        match resumed {
            Some((socket, FromRelay::Welcome(welcome))) if is_resume_of(&welcome, self.seat) => {
                self.down = None;
                let (frames, bytes) = (self.timing.write_frames, self.timing.write_bytes);
                self.connection = Some(Connection::new(socket, frames, bytes));
                self.ping_at = Instant::now() + self.timing.ping;
                // A `Tick` given while disconnected is not sent late. It stays in the channel for
                // a play that has not started yet.
                self.out.tick.borrow_and_update();
                self.tick_pending = false;
                // Publish the snapshot of the resumed connection before `Connected`.
                self.input(Input::Relay(FromRelay::Welcome(welcome)));
                // Not when what followed lost the connection again or ended the entry.
                if self.connection.is_some() && self.ending.is_none() {
                    self.out.status.send_modify(|s| s.link = LinkStatus::Connected);
                }
            }
            Some((_, closed @ FromRelay::Closed { .. })) => self.input(Input::Relay(closed)),
            // No answer, or a `Welcome` that is not the one asked for.
            _ => down.failed(&self.timing),
        }
    }

    /// Gives up the connection and goes on to resume.
    fn lose(&mut self) {
        if self.connection.take().is_none() {
            return;
        }
        tracing::info!("lost the connection to the relay");
        // A queued `Leave` may not have been written. The relay refuses the `Resume` if it was.
        if self.leave_sent {
            self.leave_owed = true;
        }
        self.down = Some(Down::new(Instant::now(), &self.timing));
        // A failed Leave can precede its Closed event in the output queue. Keep the loss
        // time for giving the seat back, but the session is already over.
        if self.session.is_closed() {
            return;
        }
        self.input(Input::LinkDown);
        // Publish the snapshot of the lost connection before `Reconnecting`.
        if self.ending.is_none() && self.connection.is_none() {
            self.out.status.send_if_modified(|s| {
                // Before the room is shown, `run` shows both together.
                let shown = s.room_id.is_some();
                if shown {
                    s.link = LinkStatus::Reconnecting;
                }
                shown
            });
        }
    }

    /// Queues a frame. A queue that is over its limit gives the connection up: nothing is
    /// dropped from a connection that stays.
    fn write(&mut self, text: String) {
        if let Some(connection) = self.connection.as_mut()
            && !connection.send(text)
        {
            self.lose();
        }
    }

    fn publish_snapshot(&mut self) {
        let revision = self.session.revision();
        if self.published != revision {
            self.published = revision;
            self.out.snapshot.send_replace(Some(Arc::new(self.session.snapshot())));
        }
    }

    /// Does what the session asked for. What doing it makes the session ask for in turn (a lost
    /// connection) waits behind what is still to be done, so that the events keep their order.
    fn apply(&mut self, outputs: Vec<Output>) {
        self.outputs.extend(outputs);
        // Before the events, so that whoever reads an event finds its state.
        self.publish_snapshot();
        if self.applying {
            return;
        }
        self.applying = true;
        while let Some(output) = self.outputs.pop_front() {
            if self.ending == Some(EndReason::EventQueueFull) {
                break;
            }
            match output {
                Output::Event(event) => self.emit(event),
                Output::Relay(message) => {
                    let leaving = matches!(*message, ToRelay::Leave);
                    match connection::encode(&message) {
                        Some(text) => self.write(text),
                        None => tracing::error!("a message for the relay cannot be written"),
                    }
                    // Not taken by a connection that was given up just now.
                    if leaving && self.connection.is_some() {
                        self.leave_sent = true;
                        self.leave_owed = false;
                    }
                }
                Output::Disconnect { reason } => {
                    tracing::info!(?reason, "the session asks to reconnect");
                    self.lose();
                }
            }
        }
        self.applying = false;
    }

    fn emit(&mut self, event: ArenaEvent) {
        match event {
            // The snapshot stands for it.
            ArenaEvent::StateChanged => {}
            ArenaEvent::OpponentBegin { .. }
            | ArenaEvent::OpponentJudges { .. }
            | ArenaEvent::OpponentEvents { .. }
            | ArenaEvent::OpponentGauge { .. }
            | ArenaEvent::OpponentResult { .. }
            | ArenaEvent::OpponentEnd { .. } => {
                let event = self.marked(event);
                let mut queue = self.out.display.lock().unwrap_or_else(PoisonError::into_inner);
                push_dropping_oldest(&mut queue, self.timing.display_queue, event);
            }
            event => {
                if let ArenaEvent::Closed { reason } = &event {
                    self.ending = Some(EndReason::Closed(*reason));
                    // No command is taken once the end can be seen.
                    self.out.commands.close();
                    // The session sends `Leave` itself only while it is connected.
                    self.leave_owed = *reason == CloseReason::Left && self.connection.is_none();
                } else if self.ending.is_none() && self.out.events.capacity() <= 2 {
                    return self.overflow();
                }
                // Fails only when the handle is gone.
                let _ = self.out.events.try_send(self.marked(event));
            }
        }
    }

    fn marked(&self, event: ArenaEvent) -> ClientEvent {
        ClientEvent { link_generation: self.out.link_generation, event }
    }

    fn overflow(&mut self) {
        tracing::warn!("the arena events are not taken: leaving the room");
        self.ending = Some(EndReason::EventQueueFull);
        self.out.commands.close();
        let closed = ArenaEvent::Closed { reason: CloseReason::RelayError };
        let _ = self.out.events.try_send(self.marked(closed));
        self.leave_owed = true;
        self.give_seat_back();
    }

    fn give_seat_back(&mut self) {
        if let Some(connection) = self.connection.as_mut()
            && let Some(text) = connection::encode(&ToRelay::Leave)
            && connection.send(text)
        {
            self.leave_owed = false;
            self.leave_sent = true;
        }
    }

    async fn finish(&mut self) {
        let Some(ending) = self.ending else { return };
        self.out.status.send_modify(|s| s.link = LinkStatus::Ended(ending));
        let since = self.down.as_ref().map_or_else(Instant::now, |down| down.since);
        if let Some(connection) = self.connection.take()
            && !connection.close(self.timing.leave_flush).await
            && self.leave_sent
        {
            // The relay refuses the `Resume` when the `Leave` did reach it.
            tracing::info!("the relay did not confirm that the seat was given back");
            self.leave_owed = true;
        }
        if self.leave_owed {
            self.resume_and_leave(since).await;
        }
    }

    /// The seat is to be given back and the connection is lost: see [`give_back`].
    async fn resume_and_leave(&mut self, since: Instant) {
        // Not borrowed from the session over an await: a `Session` cannot be shared by threads.
        let Some(request) = connection::encode(&self.session.resume_request()) else { return };
        let url = self.relay.socket(&self.room.0);
        let down = self.down.take().unwrap_or_else(|| Down::new(since, &self.timing));
        give_back(url, request, self.seat, &self.timing, down).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::fake::{self, FakeRelay};
    use bmz_arena::Action;
    use bmz_arena_proto::PeerMessage;

    #[tokio::test]
    async fn a_full_queue_during_leave_returns_the_seat_without_showing_reconnecting() {
        for seat in [1, 2] {
            let relay = FakeRelay::new().await;
            let timing = Timing { write_frames: 4, ..fake::timing() };
            let (_commands, commands) = mpsc::channel(1);
            let (_tick, tick) = watch::channel(None);
            let (events, mut received) = mpsc::channel(4);
            let (snapshot, view) = watch::channel(None);
            let (status, mut link) =
                watch::channel(ArenaStatus { link: LinkStatus::Connecting, room_id: None });
            let channels = Channels {
                link_generation: fake::GENERATION,
                commands,
                tick,
                events,
                display: Arc::new(Mutex::new(VecDeque::new())),
                snapshot,
                status,
                alive: Arc::new(Alive::now()),
            };
            let starting =
                start(channels, fake::options(&relay.url, fake::join()), fake::ids(), timing);
            let (task, mut socket) = tokio::join!(starting, relay.enter(seat));
            let mut task = task.unwrap();
            // Drain the initial Hello and, on the host, its first State.
            socket
                .receive_until(|msg| match msg {
                    ToRelay::Send { body: PeerMessage::State(_), .. } => seat == 1,
                    ToRelay::Send { body: PeerMessage::Hello { .. }, .. } => seat == 2,
                    _ => false,
                })
                .await;
            assert_eq!(link.borrow_and_update().link, LinkStatus::Connected);

            // On this single thread the writer cannot drain the queue until we yield.
            for _ in 0..task.timing.write_frames {
                task.write("ping".into());
            }
            assert!(task.connection.is_some());
            task.on_command(Some(ArenaCommand::Action {
                request_id: 1,
                expected_revision: task.session.revision(),
                action: Action::Leave,
            }));
            // Observe the interval before finish() publishes Ended, without racing the task.
            assert!(task.connection.is_none());
            assert!(task.session.is_closed());
            assert!(!link.has_changed().unwrap());
            let snapshot = view.borrow().clone().unwrap();
            assert!(snapshot.leaving && !snapshot.reconnecting);
            assert_eq!(
                received.try_recv().unwrap().event,
                ArenaEvent::Closed { reason: CloseReason::Left }
            );
            assert!(matches!(
                received.try_recv().unwrap().event,
                ArenaEvent::ActionResult { request_id: 1, ok: true, .. }
            ));
            tokio::join!(task.finish(), async { relay.resume(seat).await.expect_leave().await });
            assert_eq!(link.borrow().link, LinkStatus::Ended(EndReason::Closed(CloseReason::Left)));
        }
    }

    #[test]
    fn a_closed_watch_yields_the_last_update_once() {
        for pending in [false, true] {
            let (sender, mut receiver) = watch::channel(None);
            sender.send(Some(1)).unwrap();
            sender.send(Some(2)).unwrap();
            if pending {
                // The task already received the notification, but the interval has not elapsed.
                receiver.mark_unchanged();
            }
            drop(sender);
            assert_eq!(take_latest(&mut receiver, pending), Some(2));
            assert_eq!(take_latest(&mut receiver, false), None);
        }
    }

    #[test]
    fn the_oldest_display_events_are_dropped() {
        let mut queue = VecDeque::new();
        for i in 0..5 {
            push_dropping_oldest(&mut queue, 3, i);
        }
        assert_eq!(queue, [2, 3, 4]);
    }
}
