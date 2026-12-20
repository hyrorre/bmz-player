//! Test tools: two sessions wired through a controlled network with a controlled clock.
//!
//! Nothing here sleeps or reads the real clock: time moves only through [`Net::advance`], and a
//! message is delivered only when [`Net::settle`] runs. Every message goes through JSON before it
//! is delivered.
#![allow(dead_code)]

pub mod sim;

use std::time::{Duration, Instant};

use bmz_arena::{
    Action, ArenaCommand, ArenaEvent, ArenaSnapshot, CloseReason, Input, Member, Output, Recipient,
    Session, SessionConfig, Timeouts,
};
use bmz_arena_proto::{
    AbortReason, AttemptId, ErrorCode, PeerMessage, Phase, RoomId, RoomRules, RoomSettings, Scene,
    Seat,
};
pub use sim::*;

pub const HOST: Seat = 1;
pub const GUEST: Seat = 2;

pub struct Node {
    pub seat: Seat,
    pub session: Session,
    pub sim: SimPlayer,
    /// The connection to the relay is up.
    pub up: bool,
    pub leave_requests: u32,
    pub disconnects: Vec<ErrorCode>,
    pub peers_sent: Vec<(Recipient, PeerMessage)>,
    next_request: u64,
}

struct Packet {
    from: Seat,
    to: Seat,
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

pub struct Net {
    pub now: Instant,
    pub nodes: Vec<Node>,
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

pub fn kind_of(message: &PeerMessage) -> String {
    serde_json::to_value(message)
        .ok()
        .and_then(|v| v.get("type").and_then(|t| t.as_str()).map(str::to_string))
        .unwrap_or_default()
}

pub struct NetOptions {
    pub rules: RoomRules,
    pub settings: RoomSettings,
    pub timeouts: Timeouts,
    pub capacity: u8,
}

impl Default for NetOptions {
    fn default() -> Self {
        Self {
            rules: RoomRules::default(),
            settings: RoomSettings::default(),
            timeouts: Timeouts::default(),
            capacity: 2,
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
        let mut nodes = Vec::new();
        for seat in [HOST, GUEST] {
            let other = if seat == HOST { GUEST } else { HOST };
            let config = SessionConfig {
                generation: 1,
                room_id: RoomId("room".into()),
                capacity: options.capacity,
                my_seat: seat,
                host_seat: HOST,
                my_name: format!("player{seat}"),
                members: vec![Member { seat: other, name: format!("player{other}") }],
                settings: options.settings,
                rules: options.rules.clone(),
                version: "test".into(),
                timeouts: options.timeouts.clone(),
            };
            nodes.push(Node {
                seat,
                session: Session::new(config, ids(u64::from(seat) * 100), now),
                sim: SimPlayer::new(seat),
                up: true,
                leave_requests: 0,
                disconnects: Vec::new(),
                peers_sent: Vec::new(),
                next_request: 0,
            });
        }
        let mut net = Net {
            now,
            nodes,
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

    fn index(&self, seat: Seat) -> usize {
        self.nodes.iter().position(|n| n.seat == seat).expect("seat")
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

    /// Delivers `message` to `to` right now, as if `from` had sent it.
    pub fn inject(&mut self, to: Seat, from: Seat, message: PeerMessage) {
        self.input(to, Input::Peer { from, message });
        self.settle();
    }

    fn process(&mut self, index: usize, outs: Vec<Output>) {
        let from = self.nodes[index].seat;
        for out in outs {
            match out {
                Output::Event(event) => self.nodes[index].sim.push_event(event),
                Output::Leave => self.nodes[index].leave_requests += 1,
                Output::Disconnect { reason } => self.nodes[index].disconnects.push(reason),
                Output::Send { to, message } => {
                    let message = *message;
                    self.log.push((from, to, message.clone()));
                    self.log_at.push(self.now);
                    self.nodes[index].peers_sent.push((to, message.clone()));
                    if !self.nodes[index].up {
                        continue;
                    }
                    let targets: Vec<Seat> = match to {
                        Recipient::All => {
                            self.nodes.iter().map(|n| n.seat).filter(|s| *s != from).collect()
                        }
                        Recipient::Seat(seat) => vec![seat],
                    };
                    for target in targets {
                        self.enqueue(from, target, message.clone());
                    }
                }
            }
        }
    }

    fn enqueue(&mut self, from: Seat, to: Seat, message: PeerMessage) {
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
        let packet = Packet { from, to, message, kind: kind.clone(), at: self.now + delay };
        if self.holds.iter().any(|r| r.matches(from, to, &kind)) {
            self.held.push(packet);
        } else {
            self.queue.push(packet);
        }
    }

    // ---------------------------------------------------------------------------------------
    // Fault injection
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

    pub fn disconnect(&mut self, seat: Seat) {
        let index = self.index(seat);
        self.nodes[index].up = false;
        let others: Vec<Seat> = self.nodes.iter().map(|n| n.seat).filter(|s| *s != seat).collect();
        self.input(seat, Input::ConnectionLost);
        for other in others {
            self.input(other, Input::MemberDisconnected { seat });
        }
        self.settle();
    }

    pub fn resume(&mut self, seat: Seat) {
        let index = self.index(seat);
        self.nodes[index].up = true;
        let others: Vec<Seat> =
            self.nodes.iter().filter(|n| n.seat != seat && n.up).map(|n| n.seat).collect();
        for other in &others {
            self.input(*other, Input::MemberResumed { seat });
        }
        self.input(seat, Input::ConnectionResumed { connected: others });
        self.settle();
    }

    /// The seat leaves for good.
    pub fn leave(&mut self, seat: Seat) {
        let index = self.index(seat);
        self.nodes[index].up = false;
        let others: Vec<Seat> = self.nodes.iter().map(|n| n.seat).filter(|s| *s != seat).collect();
        for other in others {
            self.input(other, Input::MemberLeft { seat });
        }
        self.settle();
    }

    pub fn close(&mut self, seat: Seat, reason: CloseReason) {
        self.input(seat, Input::Closed { reason });
        self.settle();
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

    pub fn propose(&mut self, seat: Seat, ready: bool) -> Result<(), ErrorCode> {
        let options = self.node(seat).sim.options.clone();
        self.act(seat, Action::Propose { chart: chart(), options, ready })
    }

    pub fn attempt_id(&self) -> Option<AttemptId> {
        self.snapshot(HOST).room.attempt.map(|a| a.attempt_id)
    }

    /// The picker proposes (ready), anyone else accepts.
    pub fn decide(&mut self, seat: Seat) -> Result<(), ErrorCode> {
        let snapshot = self.snapshot(seat);
        if snapshot.room.picker == seat
            && matches!(snapshot.room.phase, Phase::Idle | Phase::Finished)
        {
            self.propose(seat, true)
        } else {
            let attempt_id =
                snapshot.room.attempt.as_ref().map(|a| a.attempt_id).expect("an attempt");
            let options = self.node(seat).sim.options.clone();
            self.act(seat, Action::Ready { attempt_id, ready: true, options: Some(options) })
        }
    }

    /// The picker cancels, anyone else takes the acceptance back.
    pub fn back(&mut self, seat: Seat) -> Result<(), ErrorCode> {
        let snapshot = self.snapshot(seat);
        let attempt_id = snapshot.room.attempt.as_ref().map(|a| a.attempt_id);
        if snapshot.room.picker == seat {
            self.act(seat, Action::Cancel { attempt_id })
        } else {
            self.act(
                seat,
                Action::Ready {
                    attempt_id: attempt_id.expect("an attempt"),
                    ready: false,
                    options: None,
                },
            )
        }
    }

    /// A full start: the picker proposes, the other accepts. Returns when both are on `Playing`
    /// (or whatever the sims do).
    pub fn start_round(&mut self) {
        let picker = self.snapshot(HOST).room.picker;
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
                if self.nodes[index].up {
                    let input = Input::Peer { from: packet.from, message: packet.message };
                    let outs = self.nodes[index].session.handle(now, input);
                    self.process(index, outs);
                }
            }
            for index in 0..self.nodes.len() {
                if self.nodes[index].session.next_deadline().is_some_and(|d| d <= now) {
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
        for node in &self.nodes {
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
                PeerMessage::Abort { reason, .. } => Some((*from, *to, *reason)),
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
