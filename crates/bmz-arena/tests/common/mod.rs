//! Test tools: sessions wired through a model of the relay with a controlled clock.
//!
//! Nothing here sleeps or reads the real clock: time moves only through [`Net::advance`], and a
//! message is delivered only when [`Net::settle`] runs. Every message goes through JSON before it
//! is delivered. The relay is modelled as a real one behaves: a `conn` per seat connection
//! stamped on every `Msg`, `Down`/`Up`/`Left` notices, a 30 second hold of a dropped seat, and no
//! loss, duplication or reordering of the messages of a connection (the fault injections below
//! are outside that guarantee and say so).
#![allow(dead_code)]

pub mod sim;

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use bmz_arena::{
    Action, ArenaCommand, ArenaEvent, ArenaSnapshot, CloseReason, Input, Output, Recipient,
    Session, SessionConfig, Timeouts,
};
use bmz_arena_proto::{
    AbortReason, AttemptBody, AttemptId, Conn, ErrorCode, FromRelay, MembershipId, PeerMessage,
    Phase, RoomId, RoomRules, RoomSettings, Scene, Seat, SeatInfo, ToRelay, Welcome,
};
pub use sim::*;

/// A message of an attempt.
pub fn att(attempt_id: AttemptId, body: AttemptBody) -> PeerMessage {
    PeerMessage::Attempt { attempt_id, body }
}

/// The configuration of a standalone session on `seat` of a room with the host `host` and the
/// seats 1 and 2 (conn = seat), for tests that drive a `Session` without a `Net`.
pub fn config(seat: Seat, host: Seat, timeouts: Timeouts) -> SessionConfig {
    let others: Vec<SeatInfo> = [1, 2]
        .into_iter()
        .filter(|s| *s != seat)
        .map(|s| SeatInfo {
            seat: s,
            name: format!("player{s}"),
            conn: Conn(u64::from(s)),
            membership_id: MembershipId(u64::from(s)),
            down_ms: None,
            lapsed_conn: None,
        })
        .collect();
    SessionConfig {
        room_id: RoomId("room".into()),
        my_name: format!("player{seat}"),
        version: "test".into(),
        settings: RoomSettings::default(),
        rules: RoomRules::default(),
        timeouts,
        welcome: Welcome {
            seat,
            conn: Conn(u64::from(seat)),
            token: "token".into(),
            host,
            capacity: 2,
            resumed: false,
            membership_id: MembershipId(u64::from(seat)),
            seats: others,
        },
    }
}

pub const HOST: Seat = 1;
pub const GUEST: Seat = 2;
/// How long the relay keeps a dropped seat.
pub const HOLD: Duration = Duration::from_secs(30);

pub struct Node {
    pub seat: Seat,
    pub session: Session,
    pub sim: SimPlayer,
    /// The connection to the relay is up.
    pub up: bool,
    pub conn: Conn,
    /// The application was ended (`kill_host`) or the seat left: it takes no more part.
    pub gone: bool,
    pub leave_requests: u32,
    pub disconnects: Vec<ErrorCode>,
    pub peers_sent: Vec<(Recipient, PeerMessage)>,
    /// Events of the sessions this seat had before a `rejoin`.
    pub earlier: Vec<ArenaEvent>,
    next_request: u64,
}

struct Packet {
    from: Seat,
    from_conn: Conn,
    to: Seat,
    to_conn: Conn,
    message: PeerMessage,
    kind: String,
    at: Instant,
}

/// Matches packets by sender, receiver and kind.
#[derive(Clone)]
struct Rule {
    from: Option<Seat>,
    to: Option<Seat>,
    kind: Option<String>,
    /// How many more packets it applies to; `None` is without limit.
    remaining: Option<u32>,
    delay: Duration,
}

impl Rule {
    fn matches(&self, from: Seat, to: Seat, kind: &str) -> bool {
        self.from.is_none_or(|f| f == from)
            && self.to.is_none_or(|t| t == to)
            && self.kind.as_deref().is_none_or(|k| k == kind)
    }
}

struct RelaySeat {
    name: String,
    conn: Conn,
    token: String,
    down_since: Option<Instant>,
    /// The entry of the device in the seat: new at each `Join`, kept over a `Resume`.
    membership: MembershipId,
    /// The connection that was lost last in an outage of `PLAY_RESUME_MS` or longer, since this
    /// entry joined (one value, whatever the number of drops).
    lapsed_conn: Option<Conn>,
}

/// A small deterministic generator.
pub struct Rng(pub u64);

impl Rng {
    pub fn step(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub fn chance(&mut self, p: f64) -> bool {
        (self.step() % 1_000_000) as f64 / 1_000_000.0 < p
    }

    pub fn range(&mut self, lo: u64, hi: u64) -> u64 {
        if hi <= lo { lo } else { lo + self.step() % (hi - lo) }
    }
}

/// Faults outside the relay's guarantee, applied to every message: loss, duplication and delay.
/// With `fifo` the order of a sender-receiver pair is kept (a delay never overtakes).
pub struct Chaos {
    pub rng: Rng,
    pub p_drop: f64,
    pub p_dup: f64,
    pub max_delay_ms: u64,
    pub fifo: bool,
    last_at: BTreeMap<(Seat, Seat), Instant>,
}

impl Chaos {
    pub fn new(seed: u64) -> Self {
        Self {
            rng: Rng(seed),
            p_drop: 0.0,
            p_dup: 0.0,
            max_delay_ms: 0,
            fifo: true,
            last_at: BTreeMap::new(),
        }
    }
}

pub struct Net {
    pub now: Instant,
    pub chaos: Option<Chaos>,
    pub nodes: Vec<Node>,
    seats: BTreeMap<Seat, RelaySeat>,
    next_conn: u64,
    next_membership: u64,
    host: Seat,
    capacity: u8,
    options: NetOptions,
    /// The relay closed the room (the host is gone).
    pub room_closed: bool,
    queue: Vec<Packet>,
    drops: Vec<Rule>,
    holds: Vec<Rule>,
    delays: Vec<Rule>,
    held: Vec<Packet>,
    /// Every message a session produced: `(from, to, message)`.
    pub log: Vec<(Seat, Recipient, PeerMessage)>,
    /// Round, scores and draws a test wants to see unchanged.
    pub baseline: Option<(u32, Vec<bmz_arena_proto::Score>, u32)>,
    /// Counters a test wants to compare against.
    pub counts: [usize; 7],
    /// The time each entry of `log` was produced.
    pub log_at: Vec<Instant>,
}

/// The kind of a message: its `type`, and for a message of an attempt the `type` of its body.
pub fn kind_of(message: &PeerMessage) -> String {
    let value = serde_json::to_value(message).ok();
    let get =
        |v: &serde_json::Value, key: &str| v.get(key).and_then(|t| t.as_str()).map(str::to_string);
    match value {
        Some(v) => match v.get("body") {
            Some(body) if get(&v, "type").as_deref() == Some("attempt") => {
                get(body, "type").unwrap_or_default()
            }
            _ => get(&v, "type").unwrap_or_default(),
        },
        None => String::new(),
    }
}

#[derive(Clone)]
pub struct NetOptions {
    pub rules: RoomRules,
    pub settings: RoomSettings,
    pub timeouts: Timeouts,
    pub capacity: u8,
    /// The relay does not send entries: `Welcome.membership_id`, `SeatInfo.membership_id` and
    /// `Joined.membership_id` are 0 (an older relay).
    pub unknown_membership: bool,
}

impl Default for NetOptions {
    fn default() -> Self {
        Self {
            rules: RoomRules::default(),
            settings: RoomSettings::default(),
            timeouts: Timeouts::default(),
            capacity: 2,
            unknown_membership: false,
        }
    }
}

fn ids(seed: u64) -> bmz_arena::IdSource {
    let mut n = seed;
    Box::new(move || {
        n += 1;
        n.wrapping_mul(0x9E37_79B9_7F4A_7C15)
    })
}

impl Net {
    /// Two seats (1 is the host), both on SELECT, owning the chart, with the default rules; the
    /// `Hello` and the first `State` are delivered.
    pub fn duel() -> Net {
        Net::duel_with(NetOptions::default())
    }

    pub fn duel_with(options: NetOptions) -> Net {
        let now = Instant::now();
        let mut net = Net {
            now,
            nodes: Vec::new(),
            seats: BTreeMap::new(),
            next_conn: 0,
            next_membership: 0,
            host: HOST,
            capacity: options.capacity,
            options: options.clone(),
            room_closed: false,
            chaos: None,
            queue: Vec::new(),
            drops: Vec::new(),
            holds: Vec::new(),
            delays: Vec::new(),
            held: Vec::new(),
            log: Vec::new(),
            baseline: None,
            counts: [0; 7],
            log_at: Vec::new(),
        };
        // Both are in the room before either `Welcome` is built.
        for seat in [HOST, GUEST] {
            net.next_conn += 1;
            net.next_membership += 1;
            net.seats.insert(
                seat,
                RelaySeat {
                    name: format!("player{seat}"),
                    conn: Conn(net.next_conn),
                    token: format!("token{seat}"),
                    down_since: None,
                    membership: MembershipId(net.next_membership),
                    lapsed_conn: None,
                },
            );
        }
        for seat in [HOST, GUEST] {
            let node = net.make_node(seat, false);
            net.nodes.push(node);
        }
        for index in 0..net.nodes.len() {
            let outs = net.nodes[index].session.poll(now);
            net.process(index, outs);
        }
        for index in 0..net.nodes.len() {
            let command = net.nodes[index].sim.status_command();
            net.command(index, command);
        }
        net.settle();
        net
    }

    fn make_node(&self, seat: Seat, resumed: bool) -> Node {
        let welcome = self.welcome_for(seat, resumed);
        let conn = welcome.conn;
        let config = SessionConfig {
            room_id: RoomId("room".into()),
            my_name: format!("player{seat}"),
            version: "test".into(),
            settings: self.options.settings,
            rules: self.options.rules.clone(),
            timeouts: self.options.timeouts.clone(),
            welcome,
        };
        Node {
            seat,
            session: Session::new(config, ids(u64::from(seat) * 100), self.now),
            sim: SimPlayer::new(seat),
            up: true,
            conn,
            gone: false,
            leave_requests: 0,
            disconnects: Vec::new(),
            peers_sent: Vec::new(),
            earlier: Vec::new(),
            next_request: 0,
        }
    }

    /// The entry the relay tells devices (0 when it tells none).
    fn entry(&self, membership: MembershipId) -> MembershipId {
        if self.options.unknown_membership { MembershipId::default() } else { membership }
    }

    fn welcome_for(&self, seat: Seat, resumed: bool) -> Welcome {
        let me = &self.seats[&seat];
        Welcome {
            seat,
            conn: me.conn,
            token: me.token.clone(),
            host: self.host,
            capacity: self.capacity,
            resumed,
            membership_id: self.entry(me.membership),
            seats: self
                .seats
                .iter()
                .filter(|(s, _)| **s != seat)
                .map(|(s, r)| SeatInfo {
                    seat: *s,
                    name: r.name.clone(),
                    conn: r.conn,
                    membership_id: self.entry(r.membership),
                    down_ms: r.down_since.map(|since| {
                        u64::try_from(self.now.duration_since(since).as_millis()).unwrap_or(0)
                    }),
                    lapsed_conn: r.lapsed_conn,
                })
                .collect(),
        }
    }

    fn index(&self, seat: Seat) -> usize {
        self.nodes.iter().position(|n| n.seat == seat).expect("seat")
    }

    /// The entry the relay model issued to the device now in `seat`.
    pub fn membership(&self, seat: Seat) -> MembershipId {
        self.seats[&seat].membership
    }

    pub fn node(&self, seat: Seat) -> &Node {
        &self.nodes[self.index(seat)]
    }

    pub fn node_mut(&mut self, seat: Seat) -> &mut Node {
        let index = self.index(seat);
        &mut self.nodes[index]
    }

    pub fn sim(&mut self, seat: Seat) -> &mut SimPlayer {
        &mut self.node_mut(seat).sim
    }

    pub fn snapshot(&self, seat: Seat) -> ArenaSnapshot {
        self.node(seat).session.snapshot()
    }

    pub fn phase(&self) -> Phase {
        self.snapshot(HOST).room.phase
    }

    // ---------------------------------------------------------------------------------------
    // Plumbing
    // ---------------------------------------------------------------------------------------

    fn command(&mut self, index: usize, command: ArenaCommand) {
        let now = self.now;
        let outs = self.nodes[index].session.handle(now, Input::Command(command));
        self.process(index, outs);
    }

    pub fn input(&mut self, seat: Seat, input: Input) {
        let index = self.index(seat);
        let now = self.now;
        let outs = self.nodes[index].session.handle(now, input);
        self.process(index, outs);
    }

    /// Hands a notice of the relay to a device.
    pub fn relay_notice(&mut self, seat: Seat, notice: FromRelay) {
        self.input(seat, Input::Relay(notice));
    }

    /// Delivers `message` to `to` right now, as if `from` had sent it on its current connection.
    pub fn inject(&mut self, to: Seat, from: Seat, message: PeerMessage) {
        let conn = self.node(from).conn;
        self.inject_stale(to, from, conn, message);
    }

    /// Delivers a `Msg` of an old (or any) `conn`. Outside the relay's guarantee: it is for
    /// checking that the receiver compares the `conn`.
    pub fn inject_stale(&mut self, to: Seat, from: Seat, conn: Conn, message: PeerMessage) {
        self.input(to, Input::Relay(FromRelay::Msg { from, conn, body: message }));
        self.settle();
    }

    fn process(&mut self, index: usize, outs: Vec<Output>) {
        let from = self.nodes[index].seat;
        let mut leave = false;
        for out in outs {
            match out {
                Output::Event(event) => {
                    // The revision of an answer is the one of the room as the input leaves, so
                    // that the next action can use it (Review 4, point 7).
                    if let ArenaEvent::ActionResult { revision, request_id, .. } = &event {
                        assert_eq!(
                            *revision,
                            self.nodes[index].session.revision(),
                            "the answer to request {request_id} of seat {from} carries a revision \
                             other than the one of the session after the input",
                        );
                    }
                    self.nodes[index].sim.push_event(event)
                }
                Output::Disconnect { reason } => self.nodes[index].disconnects.push(reason),
                Output::Relay(request) => match *request {
                    ToRelay::Leave => {
                        self.nodes[index].leave_requests += 1;
                        leave = true;
                    }
                    ToRelay::Send { to, body } => {
                        self.log.push((from, to, body.clone()));
                        self.log_at.push(self.now);
                        self.nodes[index].peers_sent.push((to, body.clone()));
                        if !self.nodes[index].up {
                            continue;
                        }
                        let targets: Vec<Seat> = match to {
                            Recipient::All => {
                                self.seats.keys().copied().filter(|s| *s != from).collect()
                            }
                            Recipient::Seat(seat) => vec![seat],
                        };
                        for target in targets {
                            self.enqueue(from, target, body.clone());
                        }
                    }
                    _ => {}
                },
            }
        }
        if leave {
            self.relay_leave(from);
        }
    }

    fn enqueue(&mut self, from: Seat, to: Seat, message: PeerMessage) {
        // The relay delivers to a seat that is connected, on the connection it has now.
        let Some(target) = self.seats.get(&to).filter(|r| r.down_since.is_none()) else {
            return;
        };
        let to_conn = target.conn;
        let from_conn = self.nodes[self.index(from)].conn;
        let kind = kind_of(&message);
        // Through JSON, as on the wire.
        let text = serde_json::to_string(&message).expect("serialize");
        let message: PeerMessage = serde_json::from_str(&text).expect("deserialize");
        for rule in &mut self.drops {
            if rule.matches(from, to, &kind) && rule.remaining != Some(0) {
                if let Some(remaining) = rule.remaining.as_mut() {
                    *remaining -= 1;
                }
                return;
            }
        }
        let delay = self
            .delays
            .iter()
            .find(|r| r.matches(from, to, &kind))
            .map_or(Duration::ZERO, |r| r.delay);
        let mut copies = vec![self.now + delay];
        if let Some(chaos) = &mut self.chaos {
            if chaos.rng.chance(chaos.p_drop) {
                return;
            }
            let count = if chaos.rng.chance(chaos.p_dup) { 2 } else { 1 };
            copies.clear();
            for _ in 0..count {
                let mut at = self.now
                    + delay
                    + Duration::from_millis(chaos.rng.range(0, chaos.max_delay_ms + 1));
                if chaos.fifo {
                    let last = chaos.last_at.entry((from, to)).or_insert(at);
                    at = at.max(*last);
                    *last = at;
                }
                copies.push(at);
            }
        }
        for at in copies {
            let packet = Packet {
                from,
                from_conn,
                to,
                to_conn,
                message: message.clone(),
                kind: kind.clone(),
                at,
            };
            if self.holds.iter().any(|r| r.matches(from, to, &kind)) {
                self.held.push(packet);
            } else {
                self.queue.push(packet);
            }
        }
    }

    /// The relay still has the seat in the room (connected or on hold).
    pub fn relay_has(&self, seat: Seat) -> bool {
        self.seats.contains_key(&seat)
    }

    // ---------------------------------------------------------------------------------------
    // Fault injection (outside the relay's guarantee unless said otherwise)
    // ---------------------------------------------------------------------------------------

    pub fn drop_next(&mut self, from: Seat, to: Seat, kind: &str) {
        self.drops.push(Rule {
            from: Some(from),
            to: Some(to),
            kind: Some(kind.into()),
            remaining: Some(1),
            delay: Duration::ZERO,
        });
    }

    /// Drops every message of `kind` from now on, in both directions.
    pub fn drop_all(&mut self, kind: &str) {
        self.drops.push(Rule {
            from: None,
            to: None,
            kind: Some(kind.into()),
            remaining: None,
            delay: Duration::ZERO,
        });
    }

    /// Drops every message of `kind` from `from` to `to` from now on.
    pub fn drop_all_between(&mut self, from: Seat, to: Seat, kind: &str) {
        self.drops.push(Rule {
            from: Some(from),
            to: Some(to),
            kind: Some(kind.into()),
            remaining: None,
            delay: Duration::ZERO,
        });
    }

    /// Drops everything sent from `from` to `to`.
    pub fn block(&mut self, from: Seat, to: Seat) {
        self.drops.push(Rule {
            from: Some(from),
            to: Some(to),
            kind: None,
            remaining: None,
            delay: Duration::ZERO,
        });
    }

    /// Ends every drop rule.
    pub fn clear_drops(&mut self) {
        self.drops.clear();
    }

    /// Keeps the messages of `kind` until [`release_held`](Self::release_held).
    pub fn hold(&mut self, kind: &str) {
        self.holds.push(Rule {
            from: None,
            to: None,
            kind: Some(kind.into()),
            remaining: None,
            delay: Duration::ZERO,
        });
    }

    pub fn hold_between(&mut self, from: Seat, to: Seat, kind: &str) {
        self.holds.push(Rule {
            from: Some(from),
            to: Some(to),
            kind: Some(kind.into()),
            remaining: None,
            delay: Duration::ZERO,
        });
    }

    /// Stops holding and delivers what was held (in the order it was sent).
    pub fn release_held(&mut self) {
        self.holds.clear();
        let now = self.now;
        for mut packet in std::mem::take(&mut self.held) {
            packet.at = now;
            self.queue.push(packet);
        }
        self.settle();
    }

    pub fn held_count(&self) -> usize {
        self.held.len()
    }

    /// Delays the messages of `kind` from `from` to `to` by `delay`.
    pub fn delay(&mut self, from: Seat, to: Seat, kind: &str, delay: Duration) {
        self.delays.push(Rule {
            from: Some(from),
            to: Some(to),
            kind: Some(kind.into()),
            remaining: None,
            delay,
        });
    }

    pub fn clear_delays(&mut self) {
        self.delays.clear();
    }

    // ---------------------------------------------------------------------------------------
    // The relay's events
    // ---------------------------------------------------------------------------------------

    /// The seat's connection drops: what is in flight between it and the others is lost, the
    /// others are told `Down`, the seat itself `LinkDown`.
    pub fn disconnect(&mut self, seat: Seat) {
        if self.seats.get(&seat).is_none_or(|r| r.down_since.is_some()) {
            return;
        }
        let now = self.now;
        if let Some(r) = self.seats.get_mut(&seat) {
            r.down_since = Some(now);
        }
        self.queue.retain(|p| p.from != seat && p.to != seat);
        self.held.retain(|p| p.from != seat && p.to != seat);
        let index = self.index(seat);
        self.nodes[index].up = false;
        self.input(seat, Input::LinkDown);
        let others: Vec<Seat> =
            self.nodes.iter().filter(|n| n.seat != seat && n.up).map(|n| n.seat).collect();
        for other in others {
            self.input(other, Input::Relay(FromRelay::Down { seat }));
        }
        self.settle();
    }

    /// The seat's connection is back, on a new `conn`.
    pub fn resume(&mut self, seat: Seat) {
        let index = self.index(seat);
        if self.nodes[index].gone {
            return;
        }
        let kept = self.seats.get(&seat).is_some_and(|r| r.down_since.is_some());
        if !kept {
            // The relay no longer keeps the seat (or the room is closed).
            self.nodes[index].up = true;
            let reason =
                if seat == self.host { CloseReason::HostLost } else { CloseReason::ResumeRefused };
            self.input(seat, Input::Relay(FromRelay::Closed { reason }));
            self.settle();
            return;
        }
        // The outage is over: if it was `PLAY_RESUME_MS` or longer, the relay records the
        // connection that was lost (before a new one is made).
        let now = self.now;
        if let Some(r) = self.seats.get_mut(&seat)
            && let Some(since) = r.down_since
        {
            let ms = u64::try_from(now.duration_since(since).as_millis()).unwrap_or(0);
            if ms >= bmz_arena_proto::PLAY_RESUME_MS {
                r.lapsed_conn = Some(r.conn);
            }
        }
        self.next_conn += 1;
        let conn = Conn(self.next_conn);
        if let Some(r) = self.seats.get_mut(&seat) {
            r.conn = conn;
        }
        self.nodes[index].conn = conn;
        self.nodes[index].up = true;
        let welcome = self.welcome_for(seat, true);
        if let Some(r) = self.seats.get_mut(&seat) {
            r.down_since = None;
        }
        self.input(seat, Input::Relay(FromRelay::Welcome(welcome)));
        let others: Vec<Seat> =
            self.nodes.iter().filter(|n| n.seat != seat && n.up).map(|n| n.seat).collect();
        for other in others {
            self.input(other, Input::Relay(FromRelay::Up { seat, conn }));
        }
        self.settle();
    }

    /// The seat leaves for good (the host: the room is closed).
    pub fn leave(&mut self, seat: Seat) {
        self.relay_leave(seat);
        self.settle();
    }

    fn relay_leave(&mut self, seat: Seat) {
        if self.seats.remove(&seat).is_none() {
            return;
        }
        self.queue.retain(|p| p.from != seat && p.to != seat);
        self.held.retain(|p| p.from != seat && p.to != seat);
        let index = self.index(seat);
        self.nodes[index].up = false;
        self.nodes[index].gone = true;
        let others: Vec<Seat> =
            self.nodes.iter().filter(|n| n.seat != seat && n.up).map(|n| n.seat).collect();
        if seat == self.host {
            self.room_closed = true;
            for other in others {
                self.input(
                    other,
                    Input::Relay(FromRelay::Closed { reason: CloseReason::HostLeft }),
                );
            }
        } else {
            for other in others {
                self.input(other, Input::Relay(FromRelay::Left { seat }));
            }
        }
    }

    /// A device enters a free seat of a room of more than two (`NetOptions.capacity`).
    pub fn join(&mut self, seat: Seat) {
        assert!(!self.seats.contains_key(&seat), "the seat is taken");
        self.next_conn += 1;
        self.next_membership += 1;
        let conn = Conn(self.next_conn);
        let membership = MembershipId(self.next_membership);
        self.seats.insert(
            seat,
            RelaySeat {
                name: format!("player{seat}"),
                conn,
                token: format!("token{seat}"),
                down_since: None,
                membership,
                lapsed_conn: None,
            },
        );
        let node = self.make_node(seat, false);
        self.nodes.push(node);
        let others: Vec<Seat> =
            self.nodes.iter().filter(|n| n.seat != seat && n.up).map(|n| n.seat).collect();
        for other in others {
            self.input(
                other,
                Input::Relay(FromRelay::Joined {
                    seat,
                    name: format!("player{seat}"),
                    conn,
                    membership_id: self.entry(membership),
                }),
            );
        }
        let index = self.index(seat);
        let now = self.now;
        let outs = self.nodes[index].session.poll(now);
        self.process(index, outs);
        let command = self.nodes[index].sim.status_command();
        self.command(index, command);
        self.settle();
    }

    /// The application of the seat restarts and enters the room again: the old seat is left, a
    /// new `Session` and `SimPlayer` take the seat.
    pub fn rejoin(&mut self, seat: Seat) {
        assert_ne!(seat, self.host, "the host cannot rejoin a room it left");
        let index = self.index(seat);
        let old = self.nodes[index].sim.history.clone();
        let mut earlier = std::mem::take(&mut self.nodes[index].earlier);
        earlier.extend(old);
        // A node that is down is not told anything.
        self.relay_leave(seat);
        self.next_conn += 1;
        self.next_membership += 1;
        let conn = Conn(self.next_conn);
        let membership = MembershipId(self.next_membership);
        self.seats.insert(
            seat,
            RelaySeat {
                name: format!("player{seat}"),
                conn,
                token: format!("token{seat}-{}", self.next_conn),
                down_since: None,
                membership,
                lapsed_conn: None,
            },
        );
        let mut node = self.make_node(seat, false);
        node.earlier = earlier;
        self.nodes[index] = node;
        let others: Vec<Seat> =
            self.nodes.iter().filter(|n| n.seat != seat && n.up).map(|n| n.seat).collect();
        for other in others {
            self.input(
                other,
                Input::Relay(FromRelay::Joined {
                    seat,
                    name: format!("player{seat}"),
                    conn,
                    membership_id: self.entry(membership),
                }),
            );
        }
        let now = self.now;
        let outs = self.nodes[index].session.poll(now);
        self.process(index, outs);
        let command = self.nodes[index].sim.status_command();
        self.command(index, command);
        self.settle();
    }

    /// The host's application ends: its connection drops and does not come back; after the hold
    /// the room closes.
    pub fn kill_host(&mut self) {
        let host = self.host;
        self.disconnect(host);
        let index = self.index(host);
        self.nodes[index].gone = true;
    }

    /// The relay cuts the delivery to a seat (a queue that overflowed): what was on its way to the
    /// seat is lost and the seat is told the connection dropped. Same notices as `disconnect`;
    /// the caller resumes it.
    pub fn overflow(&mut self, seat: Seat) {
        self.queue.retain(|p| p.to != seat);
        self.held.retain(|p| p.to != seat);
        self.disconnect(seat);
    }

    pub fn close(&mut self, seat: Seat, reason: CloseReason) {
        self.input(seat, Input::Relay(FromRelay::Closed { reason }));
        self.settle();
    }

    /// Ends the hold of the seats whose connection has been down for 30 seconds.
    fn expire_holds(&mut self) {
        let now = self.now;
        let expired: Vec<Seat> = self
            .seats
            .iter()
            .filter(|(_, r)| r.down_since.is_some_and(|since| now >= since + HOLD))
            .map(|(s, _)| *s)
            .collect();
        for seat in expired {
            if self.seats.remove(&seat).is_none() {
                continue;
            }
            let others: Vec<Seat> = self
                .nodes
                .iter()
                .filter(|n| n.seat != seat && n.up && !n.gone)
                .map(|n| n.seat)
                .collect();
            if seat == self.host {
                self.room_closed = true;
                for other in others {
                    self.input(
                        other,
                        Input::Relay(FromRelay::Closed { reason: CloseReason::HostLost }),
                    );
                }
            } else {
                for other in others {
                    self.input(other, Input::Relay(FromRelay::Left { seat }));
                }
            }
        }
    }

    fn next_hold_end(&self) -> Option<Instant> {
        self.seats.values().filter_map(|r| r.down_since.map(|since| since + HOLD)).min()
    }

    // ---------------------------------------------------------------------------------------
    // Operations of the players
    // ---------------------------------------------------------------------------------------

    /// Changes the scene of a player; reports it to the session when `report_status` is on.
    pub fn set_scene(&mut self, seat: Seat, scene: Scene) {
        let index = self.index(seat);
        self.nodes[index].sim.scene = scene;
        self.nodes[index].sim.can_start = scene == Scene::Select;
        if self.nodes[index].sim.report_status {
            let command = self.nodes[index].sim.status_command();
            self.command(index, command);
        }
        self.settle();
    }

    pub fn act_nowait(&mut self, seat: Seat, action: Action) -> u64 {
        let index = self.index(seat);
        self.nodes[index].next_request += 1;
        let request_id = self.nodes[index].next_request;
        let expected_revision = self.nodes[index].session.revision();
        self.command(index, ArenaCommand::Action { request_id, expected_revision, action });
        request_id
    }

    /// Sends an action and returns its answer.
    pub fn act(&mut self, seat: Seat, action: Action) -> Result<(), ErrorCode> {
        let id = self.act_nowait(seat, action);
        self.settle();
        self.result(seat, id).expect("an answer")
    }

    pub fn result(&self, seat: Seat, request_id: u64) -> Option<Result<(), ErrorCode>> {
        self.node(seat).sim.history.iter().rev().find_map(|e| match e {
            ArenaEvent::ActionResult { request_id: id, ok, error, .. } if *id == request_id => {
                Some(if *ok { Ok(()) } else { Err(error.unwrap_or(ErrorCode::Failed)) })
            }
            _ => None,
        })
    }

    /// The revision the answer to `request_id` carried.
    pub fn result_revision(&self, seat: Seat, request_id: u64) -> Option<u64> {
        self.node(seat).sim.history.iter().rev().find_map(|e| match e {
            ArenaEvent::ActionResult { request_id: id, revision, .. } if *id == request_id => {
                Some(*revision)
            }
            _ => None,
        })
    }

    pub fn propose(&mut self, seat: Seat, ready: bool) -> Result<(), ErrorCode> {
        let options = self.node(seat).sim.options.clone();
        self.act(seat, Action::Propose { chart: chart(), options, ready })
    }

    pub fn attempt_id(&self) -> Option<AttemptId> {
        self.snapshot(HOST).room.attempt.map(|a| a.attempt_id)
    }

    /// What the decide button sends: a proposal while the room is between two rounds, an
    /// acceptance once something is proposed. Whether the player may is for the session to say:
    /// on a result the next picker is not `room.picker` yet.
    pub fn decide_action(&self, seat: Seat) -> Option<Action> {
        let room = self.snapshot(seat).room;
        let options = self.node(seat).sim.options.clone();
        if matches!(room.phase, Phase::Idle | Phase::Finished) {
            return Some(Action::Propose { chart: chart(), options, ready: true });
        }
        let attempt_id = room.attempt?.attempt_id;
        Some(Action::Ready { attempt_id, ready: true, options: Some(options) })
    }

    /// What the back button sends: a proposal is cancelled without naming an attempt (it may
    /// still wait for its answer, with an older attempt or none on the screen); an acceptance is
    /// taken back from the attempt it was given to. Between two rounds only a proposal can be
    /// waiting. As with decide, whether it is allowed is for the session to say.
    pub fn back_action(&self, seat: Seat) -> Option<Action> {
        let room = self.snapshot(seat).room;
        if room.picker == seat || matches!(room.phase, Phase::Idle | Phase::Finished) {
            return Some(Action::Cancel { attempt_id: None });
        }
        let attempt_id = room.attempt?.attempt_id;
        Some(Action::Ready { attempt_id, ready: false, options: None })
    }

    /// Presses decide and returns the answer.
    pub fn decide(&mut self, seat: Seat) -> Result<(), ErrorCode> {
        let action = self.decide_action(seat).expect("something to decide");
        self.act(seat, action)
    }

    /// Presses back and returns the answer.
    pub fn back(&mut self, seat: Seat) -> Result<(), ErrorCode> {
        let action = self.back_action(seat).expect("something to take back");
        self.act(seat, action)
    }

    /// A full start: the picker proposes, the other accepts. Returns when both are on `Playing`
    /// (or whatever the sims do). On a decided round the picker is the next one, which is not
    /// `room.picker` yet, so who may propose is what the session allows.
    pub fn start_round(&mut self) {
        let picker = [HOST, GUEST]
            .into_iter()
            .find(|seat| self.snapshot(*seat).allowed.propose.is_ok())
            .expect("a seat that may propose");
        let other = if picker == HOST { GUEST } else { HOST };
        self.decide(picker).expect("propose");
        self.decide(other).expect("accept");
    }

    pub fn next_round(&mut self) -> Result<(), ErrorCode> {
        self.act(HOST, Action::NextRound)
    }

    // ---------------------------------------------------------------------------------------
    // Running
    // ---------------------------------------------------------------------------------------

    /// Runs everything that can run at the current time.
    pub fn settle(&mut self) {
        for _ in 0..100_000 {
            let mut progress = false;
            for index in 0..self.nodes.len() {
                let now = self.now;
                if self.nodes[index].gone {
                    continue;
                }
                let commands = self.nodes[index].sim.step(now);
                for command in commands {
                    progress = true;
                    self.command(index, command);
                }
            }
            let now = self.now;
            if let Some(position) = self.queue.iter().position(|p| p.at <= now) {
                let packet = self.queue.remove(position);
                progress = true;
                let index = self.index(packet.to);
                if self.nodes[index].up && self.nodes[index].conn == packet.to_conn {
                    let input = Input::Relay(FromRelay::Msg {
                        from: packet.from,
                        conn: packet.from_conn,
                        body: packet.message,
                    });
                    let outs = self.nodes[index].session.handle(now, input);
                    self.process(index, outs);
                }
            }
            if self.next_hold_end().is_some_and(|at| at <= now) {
                progress = true;
                self.expire_holds();
            }
            for index in 0..self.nodes.len() {
                if !self.nodes[index].gone
                    && self.nodes[index].session.next_deadline().is_some_and(|d| d <= now)
                {
                    progress = true;
                    let outs = self.nodes[index].session.poll(now);
                    self.process(index, outs);
                }
            }
            if !progress {
                return;
            }
        }
        panic!("the network did not settle");
    }

    fn next_time(&self) -> Option<Instant> {
        let mut all: Vec<Instant> = Vec::new();
        all.extend(self.next_hold_end());
        for node in self.nodes.iter().filter(|n| !n.gone) {
            all.extend(node.session.next_deadline());
            all.extend(node.sim.next_deadline());
        }
        all.extend(self.queue.iter().map(|p| p.at));
        all.into_iter().min()
    }

    /// Moves time forward by `d`, running every deadline on the way in time order.
    pub fn advance(&mut self, d: Duration) {
        let target = self.now + d;
        for _ in 0..100_000 {
            match self.next_time() {
                Some(at) if at <= target => {
                    self.now = self.now.max(at);
                    self.settle();
                }
                _ => break,
            }
        }
        self.now = target;
        self.settle();
    }

    pub fn advance_secs(&mut self, secs: u64) {
        self.advance(Duration::from_secs(secs));
    }

    pub fn advance_ms(&mut self, ms: u64) {
        self.advance(Duration::from_millis(ms));
    }

    // ---------------------------------------------------------------------------------------
    // Checks
    // ---------------------------------------------------------------------------------------

    /// Nothing is left running anywhere: no reservation, loading, wait or pending request, no
    /// deadline, and the room is back at `Idle`.
    pub fn assert_quiescent(&self) {
        self.assert_quiescent_in(Phase::Idle);
    }

    pub fn assert_quiescent_in(&self, phase: Phase) {
        for node in &self.nodes {
            let snap = node.session.snapshot();
            let who = format!("seat {}", node.seat);
            assert_eq!(snap.room.phase, phase, "{who}: phase");
            assert!(
                snap.room.attempt.as_ref().is_none_or(|a| a.stage.is_none()),
                "{who}: a start is still in progress"
            );
            assert!(!snap.locked, "{who}: still locked");
            assert!(!snap.cancelling, "{who}: still cancelling");
            assert!(node.sim.is_clear(), "{who}: the player still holds a reservation or a wait");
            assert_eq!(node.session.pending_deadline(), None, "{who}: a deadline is left");
        }
    }

    /// The attempt of the room is void and nothing of the match was consumed: same round and
    /// picker, no win or draw, nothing in the history, no seat still ready, nothing running, and
    /// the next proposal gets a new attempt id (newer than `first`).
    pub fn assert_void_and_nothing_consumed(&mut self, round: u32, picker: Seat, first: AttemptId) {
        let room = self.snapshot(HOST).room;
        let outcome = room.attempt.as_ref().and_then(|a| a.outcome.clone());
        assert!(matches!(outcome, Some(bmz_arena_proto::Outcome::Void { .. })), "{outcome:?}");
        assert_eq!((room.round, room.picker), (round, picker), "round and picker are kept");
        assert_eq!(room.scores.iter().map(|s| s.wins).sum::<u32>(), 0, "a win was counted");
        assert_eq!(room.draws, 0, "a draw was counted");
        assert!(room.history.is_empty(), "the round entered the history");
        assert!(room.seats.iter().all(|s| !s.ready), "a seat is still ready");
        assert_eq!(room.phase, Phase::Finished);
        self.assert_quiescent_in(Phase::Finished);
        self.propose(picker, true).expect("propose again");
        let second = self.attempt_id().expect("a new attempt");
        assert!(second > first, "{second:?} is not newer than {first:?}");
    }

    /// The `participants` of every `RoundFinished` the seat was given, in order.
    pub fn round_participants(&self, seat: Seat) -> Vec<Vec<bmz_arena_proto::Participant>> {
        self.events(seat)
            .iter()
            .filter_map(|e| match e {
                ArenaEvent::RoundFinished { participants, .. } => Some(participants.clone()),
                _ => None,
            })
            .collect()
    }

    /// The `RoundFinished` outcomes the seat was given, in order.
    pub fn round_outcomes(&self, seat: Seat) -> Vec<bmz_arena_proto::Outcome> {
        self.events(seat)
            .iter()
            .filter_map(|e| match e {
                ArenaEvent::RoundFinished { outcome, .. } => Some(outcome.clone()),
                _ => None,
            })
            .collect()
    }

    /// The messages of `kind` sent by `from`.
    pub fn sent(&self, from: Seat, kind: &str) -> Vec<&PeerMessage> {
        self.log
            .iter()
            .filter(|(f, _, m)| *f == from && kind_of(m) == kind)
            .map(|(_, _, m)| m)
            .collect()
    }

    pub fn count_sent(&self, kind: &str) -> usize {
        self.log.iter().filter(|(_, _, m)| kind_of(m) == kind).count()
    }

    /// Every `Abort` that was sent, with the reason.
    pub fn aborts(&self) -> Vec<(Seat, Recipient, AbortReason)> {
        self.log
            .iter()
            .filter_map(|(from, to, m)| match m {
                PeerMessage::Attempt { body: AttemptBody::Abort { reason }, .. } => {
                    Some((*from, *to, *reason))
                }
                _ => None,
            })
            .collect()
    }

    pub fn events(&self, seat: Seat) -> &[ArenaEvent] {
        &self.node(seat).sim.history
    }

    pub fn count_events(&self, seat: Seat, pred: impl Fn(&ArenaEvent) -> bool) -> usize {
        self.node(seat).sim.count(pred)
    }

    /// How many times the player of `seat` was told to release or start.
    pub fn release_starts(&self, seat: Seat) -> usize {
        self.count_events(seat, |e| matches!(e, ArenaEvent::ReleaseStart { .. }))
    }

    pub fn start_charts(&self, seat: Seat) -> usize {
        self.count_events(seat, |e| matches!(e, ArenaEvent::StartChart { .. }))
    }

    pub fn round_finished(&self, seat: Seat) -> usize {
        self.count_events(seat, |e| matches!(e, ArenaEvent::RoundFinished { .. }))
    }
}
