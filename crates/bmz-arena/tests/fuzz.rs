//! Random delivery (drop, duplicate, reorder, delay, disconnect) with fixed seeds, with the host
//! application restarting in some runs.
//!
//! Each seed runs a "chaos" phase of 60 s with random player operations and random network
//! faults, then a "heal" phase: faults stop, every connection comes back, the players behave.
//! After the heal the test checks that every device is quiet (no waiting, no reservation, no
//! deadline), that the member's room equals the host's room and that the outcomes announced by
//! both agree, then plays one more round.
//!
//! Restarts: `Restarts::Notified` replaces the host application after its link dropped (the relay
//! reports the loss and the return); `Restarts::Silent` replaces it without any report (only the
//! `Beat` shows it).
//!
//! Closing: in the chaos the host's link is away for 12 s at most per drop (a restart: 10 s), so a
//! member that closes with `HostLost` while the host is up or has been away less than 30 s
//! (`Fuzz::wrong_closes`) is a finding. Silent restarts are no exception: the `Beat` of the new
//! host reaches the member, which takes the new state. A closing is right only when the host
//! was really away for 30 s.
//!
//! `FUZZ_SEEDS` sets the number of seeds of the ignored runs; `FUZZ_SEED` runs one seed with a
//! trace.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use bmz_arena::{
    Action, ArenaCommand, ArenaEvent, CloseReason, Input, Member, Output, Recipient, Session,
    SessionConfig, Timeouts,
};
use bmz_arena_proto::{
    AttemptId, ErrorCode, Outcome, PeerMessage, Phase, RoomId, RoomRules, RoomSettings, Scene, Seat,
};
use common::sim::{Load, OnRelease, Play, Resp, SimPlayer, chart, options};

pub struct Rng(u64);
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

struct Pkt {
    at: Instant,
    seq: u64,
    from: Seat,
    to: Seat,
    msg: PeerMessage,
}

/// Which applications restart during the chaos.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mode {
    pub host: Restarts,
    pub member: bool,
}

/// How the host application restarts during the chaos.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Restarts {
    None,
    /// After its link dropped, the relay reporting the loss and the return.
    Notified,
    /// Without any report.
    Silent,
}

#[derive(Debug, Clone, Copy)]
enum Act {
    Decide(usize),
    Back(usize),
    Scene(usize, Scene),
    Down(usize, u64),
    NextRound,
    Sync(usize),
    /// The host application restarts; `true` when the relay reports it.
    Restart(u64, bool),
    /// The member application restarts and comes back to the same seat after `ms`.
    MemberRestart(u64),
}

pub struct Fuzz {
    pub now: Instant,
    t0: Instant,
    pub sess: Vec<Session>,
    pub sims: Vec<SimPlayer>,
    up: [bool; 2],
    q: Vec<Pkt>,
    seq: u64,
    rng: Rng,
    pub p_drop: f64,
    pub p_dup: f64,
    pub max_delay_ms: u64,
    next_req: [u64; 2],
    reconnect_at: [Option<Instant>; 2],
    pub trace: Vec<String>,
    pub tracing: bool,
    pub closed: [bool; 2],
    pub decode_errors: usize,
    pub disconnect_outputs: usize,
    /// Keep the order per (sender, receiver), as one relay connection does.
    pub fifo: bool,
    last_at: BTreeMap<(Seat, Seat), Instant>,
    host_down_at: Option<Instant>,
    member_down_at: Option<Instant>,
    /// (device, starts of that device, host epoch, attempt) of every `RoundFinished`.
    finished_keys: BTreeSet<(usize, u64, u64, u64)>,
    /// An attempt that a device announced more than once.
    pub twice_finished: Vec<String>,
    pub wrong_closes: Vec<String>,
    restart_pending: bool,
    restarts: u64,
    member_restart_pending: bool,
    member_restarts: u64,
    /// Every `RoundFinished` of a device: (device, host epoch it belongs to, attempt, outcome).
    pub finished_log: Vec<(usize, u64, AttemptId, Outcome)>,
    /// The host `epoch` each device had taken when it last handled something.
    known_epoch: [u64; 2],
    pub close_reasons: Vec<String>,
}

const SEATS: [Seat; 2] = [1, 2];

fn ids(seed: u64) -> bmz_arena::IdSource {
    let mut n = seed;
    Box::new(move || {
        n += 1;
        n.wrapping_mul(0x9E37_79B9_7F4A_7C15)
    })
}

impl Fuzz {
    pub fn new(seed: u64) -> Fuzz {
        let now = Instant::now();
        let mut sess = Vec::new();
        let mut sims = Vec::new();
        for (i, seat) in SEATS.iter().enumerate() {
            let other = SEATS[1 - i];
            let config = SessionConfig {
                generation: 1,
                room_id: RoomId("room".into()),
                capacity: 2,
                my_seat: *seat,
                host_seat: 1,
                my_name: format!("p{seat}"),
                members: vec![Member { seat: other, name: format!("p{other}") }],
                settings: RoomSettings::default(),
                rules: RoomRules::default(),
                version: "t".into(),
                timeouts: Timeouts::default(),
            };
            sess.push(Session::new(config, ids(u64::from(*seat) * 100), now));
            sims.push(SimPlayer::new(*seat));
        }
        let mut f = Fuzz {
            now,
            t0: now,
            sess,
            sims,
            up: [true, true],
            q: Vec::new(),
            seq: 0,
            rng: Rng(seed),
            p_drop: 0.0,
            p_dup: 0.0,
            max_delay_ms: 0,
            next_req: [0, 0],
            reconnect_at: [None, None],
            trace: Vec::new(),
            tracing: false,
            closed: [false, false],
            decode_errors: 0,
            disconnect_outputs: 0,
            fifo: true,
            last_at: BTreeMap::new(),
            restart_pending: false,
            restarts: 0,
            member_restart_pending: false,
            member_restarts: 0,
            finished_log: Vec::new(),
            known_epoch: [0, 0],
            host_down_at: None,
            member_down_at: None,
            finished_keys: BTreeSet::new(),
            twice_finished: Vec::new(),
            wrong_closes: Vec::new(),
            close_reasons: Vec::new(),
        };
        for i in 0..2 {
            let outs = f.sess[i].poll(now);
            f.process(i, outs);
        }
        for i in 0..2 {
            let c = f.sims[i].status_command();
            f.cmd(i, c);
        }
        f.settle();
        f
    }

    fn t(&self) -> f64 {
        self.now.duration_since(self.t0).as_secs_f64()
    }

    fn log(&mut self, s: String) {
        if self.tracing {
            let line = format!("{:8.3} {}", self.t(), s);
            self.trace.push(line);
        }
    }

    pub fn handle(&mut self, i: usize, input: Input) {
        let now = self.now;
        let outs = self.sess[i].handle(now, input);
        self.process(i, outs);
    }

    fn cmd(&mut self, i: usize, c: ArenaCommand) {
        if self.tracing {
            let s = format!("seat{} <- bmz {:?}", SEATS[i], short_cmd(&c));
            self.log(s);
        }
        self.handle(i, Input::Command(c));
    }

    fn process(&mut self, i: usize, outs: Vec<Output>) {
        let was_closed = self.closed[i];
        // A member that takes the state of a restarted host ends the round of the old host as void
        // itself; the old host may have decided it otherwise, and that decision is lost with it. Such
        // an announcement belongs to no epoch and is not compared.
        let before = self.known_epoch[i];
        let after = self.sess[i].snapshot().room.epoch;
        self.known_epoch[i] = after;
        let announcing_epoch = if before != 0 && before != after { u64::MAX } else { before };
        for out in outs {
            match out {
                Output::Event(e) => {
                    if let ArenaEvent::RoundFinished { attempt_id, outcome } = &e {
                        let lives = if i == 0 { self.restarts } else { self.member_restarts };
                        if !self.finished_keys.insert((i, lives, before, attempt_id.0)) {
                            self.twice_finished.push(format!(
                                "seat{} announced {attempt_id:?} of epoch {before} twice",
                                SEATS[i]
                            ));
                        }
                        self.finished_log.push((i, announcing_epoch, *attempt_id, outcome.clone()));
                    }
                    if let ArenaEvent::Closed { reason } = &e {
                        self.closed[i] = true;
                        self.close_reasons.push(format!("seat{} {reason:?}", SEATS[i]));
                        if i == 1 && *reason == CloseReason::OwnLinkLost {
                            let down = self
                                .member_down_at
                                .map(|at| self.now.saturating_duration_since(at));
                            if down.is_none_or(|d| d < Duration::from_secs(60)) {
                                self.wrong_closes.push(format!("own link down for {down:?}"));
                            }
                        }
                        if i == 1 && *reason == CloseReason::HostLost {
                            let away =
                                self.host_down_at.map(|at| self.now.saturating_duration_since(at));
                            if away.is_none_or(|d| d < Duration::from_secs(30)) {
                                self.wrong_closes.push(format!("host away for {away:?}"));
                            }
                        }
                    }
                    if self.tracing && !matches!(e, ArenaEvent::StateChanged) {
                        let s = format!("seat{} -> bmz {:?}", SEATS[i], short_ev(&e));
                        self.log(s);
                    }
                    self.sims[i].push_event(e);
                }
                Output::Leave => {}
                Output::Disconnect { .. } => {
                    self.disconnect_outputs += 1;
                    // A real client drops the link and connects again shortly after.
                    if self.up[i] {
                        self.go_down(i);
                        self.reconnect_at[i] = Some(self.now + Duration::from_secs(1));
                    }
                }
                Output::Send { to, message } => {
                    let from = SEATS[i];
                    if !self.up[i] {
                        self.log(format!("seat{from} send while down: {}", kind(&message)));
                        continue;
                    }
                    let targets: Vec<Seat> = match to {
                        Recipient::All => SEATS.iter().copied().filter(|s| *s != from).collect(),
                        Recipient::Seat(s) => vec![s],
                    };
                    for target in targets {
                        self.enqueue(from, target, (*message).clone());
                    }
                }
            }
        }
        // A device that closed leaves the room; the relay tells the other one.
        if !was_closed && self.closed[i] {
            let gone = SEATS[i];
            self.handle(1 - i, Input::MemberLeft { seat: gone });
        }
    }

    fn enqueue(&mut self, from: Seat, to: Seat, msg: PeerMessage) {
        let text = serde_json::to_string(&msg).expect("serialize");
        let msg: PeerMessage = match serde_json::from_str(&text) {
            Ok(m) => m,
            Err(_) => {
                self.decode_errors += 1;
                return;
            }
        };
        let copies = if self.rng.chance(self.p_dup) { 2 } else { 1 };
        for _ in 0..copies {
            if self.rng.chance(self.p_drop) {
                self.log(format!("DROP {from}->{to} {}", kind(&msg)));
                continue;
            }
            let delay = Duration::from_millis(self.rng.range(0, self.max_delay_ms + 1));
            let mut at = self.now + delay;
            if self.fifo {
                let last = self.last_at.entry((from, to)).or_insert(at);
                at = at.max(*last);
                *last = at;
            }
            self.seq += 1;
            self.q.push(Pkt { at, seq: self.seq, from, to, msg: msg.clone() });
        }
    }

    pub fn go_down(&mut self, i: usize) {
        if !self.up[i] {
            return;
        }
        self.log(format!("seat{} DOWN", SEATS[i]));
        self.up[i] = false;
        if i == 0 {
            self.host_down_at = Some(self.now);
        }
        if i == 1 {
            self.member_down_at = Some(self.now);
        }
        self.handle(i, Input::ConnectionLost);
        let other = 1 - i;
        self.handle(other, Input::MemberDisconnected { seat: SEATS[i] });
    }

    pub fn go_up(&mut self, i: usize) {
        if self.up[i] {
            return;
        }
        self.log(format!("seat{} UP", SEATS[i]));
        if i == 0 && self.restart_pending {
            self.restart_pending = false;
            self.replace_host();
        }
        if i == 1 && self.member_restart_pending {
            self.member_restart_pending = false;
            self.replace_member();
        }
        self.up[i] = true;
        if i == 0 {
            self.host_down_at = None;
        }
        if i == 1 {
            self.member_down_at = None;
        }
        self.reconnect_at[i] = None;
        let other = 1 - i;
        if self.up[other] {
            self.handle(other, Input::MemberResumed { seat: SEATS[i] });
        }
        let connected = if self.up[other] { vec![SEATS[other]] } else { vec![] };
        self.handle(i, Input::ConnectionResumed { connected });
        if self.sims[i].history.iter().all(|e| matches!(e, ArenaEvent::StateChanged)) {
            let c = self.sims[i].status_command();
            self.cmd(i, c);
        }
    }

    // A fresh host application (same room, the guest as member).
    fn replace_host(&mut self) {
        self.restarts += 1;
        self.log("HOST RESTART".into());
        let config = SessionConfig {
            generation: 1 + self.restarts,
            room_id: RoomId("room".into()),
            capacity: 2,
            my_seat: 1,
            host_seat: 1,
            my_name: "p1".into(),
            members: vec![Member { seat: 2, name: "p2".into() }],
            settings: RoomSettings::default(),
            rules: RoomRules::default(),
            version: "t".into(),
            timeouts: Timeouts::default(),
        };
        self.sess[0] = Session::new(config, ids(5_000 + 100 * self.restarts), self.now);
        self.known_epoch[0] = 0;
        let mut sim = SimPlayer::new(1);
        sim.scene = self.sims[0].scene;
        sim.can_start = self.sims[0].can_start;
        self.sims[0] = sim;
        self.closed[0] = false;
    }

    /// A fresh member application for seat 2 (it comes back to the same seat).
    fn replace_member(&mut self) {
        let was_closed = self.closed[1];
        self.member_restarts += 1;
        self.log("MEMBER RESTART".into());
        let config = SessionConfig {
            generation: 100 + self.member_restarts,
            room_id: RoomId("room".into()),
            capacity: 2,
            my_seat: 2,
            host_seat: 1,
            my_name: "p2".into(),
            members: vec![Member { seat: 1, name: "p1".into() }],
            settings: RoomSettings::default(),
            rules: RoomRules::default(),
            version: "t".into(),
            timeouts: Timeouts::default(),
        };
        self.sess[1] = Session::new(config, ids(9_000 + 100 * self.member_restarts), self.now);
        self.known_epoch[1] = 0;
        let mut sim = SimPlayer::new(2);
        sim.scene = self.sims[1].scene;
        sim.can_start = self.sims[1].can_start;
        self.sims[1] = sim;
        self.closed[1] = false;
        if was_closed {
            // The seat had been given up (the host was told); the relay lets it join again.
            self.handle(0, Input::MemberJoined { seat: SEATS[1], name: "p2".into() });
        }
    }

    fn restart_member(&mut self, ms: u64) {
        if self.up[1] {
            self.go_down(1);
        }
        self.member_restart_pending = true;
        self.reconnect_at[1] = Some(self.now + Duration::from_millis(ms));
    }

    fn restart_host(&mut self, ms: u64, notify: bool) {
        if notify {
            if self.up[0] {
                self.go_down(0);
            }
            self.restart_pending = true;
            self.reconnect_at[0] = Some(self.now + Duration::from_millis(ms));
        } else {
            self.replace_host();
            let c = self.sims[0].status_command();
            self.cmd(0, c);
        }
    }

    pub fn settle(&mut self) {
        for _ in 0..200_000 {
            let mut progress = false;
            for i in 0..2 {
                let cmds = self.sims[i].step(self.now);
                for c in cmds {
                    progress = true;
                    self.cmd(i, c);
                }
            }
            for i in 0..2 {
                if self.reconnect_at[i].is_some_and(|t| t <= self.now) {
                    self.reconnect_at[i] = None;
                    self.go_up(i);
                    progress = true;
                }
            }
            let now = self.now;
            let next = self
                .q
                .iter()
                .enumerate()
                .filter(|(_, p)| p.at <= now)
                .min_by_key(|(_, p)| (p.at, p.seq))
                .map(|(k, _)| k);
            if let Some(k) = next {
                let p = self.q.remove(k);
                progress = true;
                let ti = SEATS.iter().position(|s| *s == p.to).unwrap();
                if self.up[ti] && self.up[SEATS.iter().position(|s| *s == p.from).unwrap()] {
                    self.log(format!("deliver {}->{} {}", p.from, p.to, kind(&p.msg)));
                    self.handle(ti, Input::Peer { from: p.from, message: p.msg });
                } else {
                    self.log(format!("lost(link down) {}->{} {}", p.from, p.to, kind(&p.msg)));
                }
            }
            for i in 0..2 {
                if self.sess[i].next_deadline().is_some_and(|d| d <= now) {
                    progress = true;
                    let outs = self.sess[i].poll(now);
                    self.process(i, outs);
                }
            }
            if !progress {
                return;
            }
        }
        panic!("livelock: the network did not settle at t={:.3}", self.t());
    }

    fn next_time(&self) -> Option<Instant> {
        let mut all: Vec<Instant> = Vec::new();
        for i in 0..2 {
            all.extend(self.sess[i].next_deadline());
            all.extend(self.sims[i].next_deadline());
            all.extend(self.reconnect_at[i]);
        }
        all.extend(self.q.iter().map(|p| p.at));
        all.into_iter().min()
    }

    pub fn advance_to(&mut self, target: Instant) {
        for _ in 0..200_000 {
            match self.next_time() {
                Some(at) if at <= target => {
                    self.now = self.now.max(at);
                    self.settle();
                }
                _ => break,
            }
        }
        self.now = self.now.max(target);
        self.settle();
    }

    pub fn advance(&mut self, d: Duration) {
        let target = self.now + d;
        self.advance_to(target);
    }

    pub fn act(&mut self, i: usize, action: Action) -> u64 {
        self.next_req[i] += 1;
        let request_id = self.next_req[i];
        let expected_revision = self.sess[i].revision();
        self.cmd(i, ArenaCommand::Action { request_id, expected_revision, action });
        request_id
    }

    pub fn answer(&self, i: usize, request_id: u64) -> Option<Result<(), ErrorCode>> {
        self.sims[i].history.iter().rev().find_map(|e| match e {
            ArenaEvent::ActionResult { request_id: id, ok, error, .. } if *id == request_id => {
                Some(if *ok { Ok(()) } else { Err(error.unwrap_or(ErrorCode::Failed)) })
            }
            _ => None,
        })
    }

    pub fn decide(&mut self, i: usize) -> u64 {
        let snap = self.sess[i].snapshot();
        if matches!(snap.room.phase, Phase::Idle | Phase::Finished) {
            self.act(i, Action::Propose { chart: chart(), options: options(), ready: true })
        } else {
            let attempt_id = snap.room.attempt.map(|a| a.attempt_id).unwrap_or_default();
            self.act(i, Action::Ready { attempt_id, ready: true, options: Some(options()) })
        }
    }

    pub fn back(&mut self, i: usize) -> u64 {
        let snap = self.sess[i].snapshot();
        let attempt_id = snap.room.attempt.map(|a| a.attempt_id);
        if snap.room.picker == SEATS[i] {
            self.act(i, Action::Cancel { attempt_id })
        } else {
            self.act(
                i,
                Action::Ready {
                    attempt_id: attempt_id.unwrap_or_default(),
                    ready: false,
                    options: None,
                },
            )
        }
    }

    pub fn set_scene(&mut self, i: usize, scene: Scene) {
        self.sims[i].scene = scene;
        self.sims[i].can_start = scene == Scene::Select;
        let c = self.sims[i].status_command();
        self.cmd(i, c);
    }

    fn run_act(&mut self, a: Act) {
        self.log(format!("ACT {a:?}"));
        match a {
            Act::Decide(i) => {
                self.decide(i);
            }
            Act::Back(i) => {
                self.back(i);
            }
            Act::Scene(i, s) => self.set_scene(i, s),
            Act::Down(i, ms) => {
                if self.up[i] {
                    self.go_down(i);
                    self.reconnect_at[i] = Some(self.now + Duration::from_millis(ms));
                }
            }
            Act::NextRound => {
                self.act(0, Action::NextRound);
            }
            Act::Sync(i) => self.cmd(i, ArenaCommand::Sync),
            Act::Restart(ms, notify) => self.restart_host(ms, notify),
            Act::MemberRestart(ms) => self.restart_member(ms),
        }
    }

    fn behave(&mut self, i: usize, rng: &mut Rng) {
        let s = &mut self.sims[i];
        s.on_prepare = match rng.range(0, 10) {
            0 => Resp::Reject(ErrorCode::NotInSelect),
            1 => Resp::Silent,
            _ => Resp::Accept,
        };
        s.on_start_chart = match rng.range(0, 12) {
            0 => Resp::Reject(ErrorCode::NotInSelect),
            1 => Resp::Silent,
            _ => Resp::Accept,
        };
        s.load = match rng.range(0, 12) {
            0 => Load::Fail(ErrorCode::LoadFailed),
            1 => Load::Never,
            _ => Load::Complete(Duration::from_millis(rng.range(0, 3000))),
        };
        s.on_release = match rng.range(0, 12) {
            0 => OnRelease::Fail(ErrorCode::Failed),
            1 => OnRelease::Silent,
            _ => OnRelease::Start,
        };
        s.play = match rng.range(0, 8) {
            0 => Play::Quit { notes: 50 },
            1 => Play::GaugeOut { notes: 80, ex: 100 },
            2 => Play::NoResult { ex: 200 },
            _ => Play::Finish { ex: rng.range(0, 400) as u32 },
        };
    }

    pub fn heal_players(&mut self) {
        for s in &mut self.sims {
            s.on_prepare = Resp::Accept;
            s.on_start_chart = Resp::Accept;
            s.load = Load::Complete(Duration::from_millis(200));
            s.on_release = OnRelease::Start;
            s.play = Play::Finish { ex: 300 };
            s.ack_cancel = true;
        }
    }

    /// How many rounds the host has announced as finished.
    fn finished_rounds(&self) -> usize {
        self.sims[0]
            .history
            .iter()
            .filter(|e| matches!(e, ArenaEvent::RoundFinished { .. }))
            .count()
    }

    /// The outcome of the round that finished after `before` rounds had finished.
    fn last_outcome_after(&self, before: usize) -> Option<Outcome> {
        self.sims[0]
            .history
            .iter()
            .filter_map(|e| match e {
                ArenaEvent::RoundFinished { outcome, .. } => Some(outcome.clone()),
                _ => None,
            })
            .nth(before)
    }

    /// Problems found after the heal.
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        for (i, seat) in SEATS.iter().enumerate() {
            if self.closed[i] {
                continue;
            }
            let s = self.sess[i].snapshot();
            let who = format!("seat{seat}");
            // `Confirm` waits for a person (no deadline by design); everything else must rest.
            if !matches!(s.room.phase, Phase::Idle | Phase::Finished | Phase::Confirm) {
                out.push(format!("{who}: phase {:?}", s.room.phase));
            }
            let me = s.room.seats.iter().find(|v| v.seat == SEATS[i]);
            let decided = s.room.phase == Phase::Confirm && me.is_some_and(|v| v.ready);
            if s.locked && !decided {
                out.push(format!(
                    "{who}: locked without a decision in the room ({:?})",
                    s.room.phase
                ));
            }
            if s.room.attempt.as_ref().is_some_and(|a| a.stage.is_some()) {
                out.push(format!("{who}: stage left"));
            }
            if s.cancelling {
                out.push(format!("{who}: cancelling"));
            }
            if s.reconnecting {
                out.push(format!("{who}: reconnecting"));
            }
            if !self.sims[i].is_clear() {
                out.push(format!("{who}: player holds a reservation/wait"));
            }
            if let Some(d) = self.sess[i].pending_deadline() {
                out.push(format!(
                    "{who}: deadline left (+{:?})",
                    d.saturating_duration_since(self.now)
                ));
            }
            if s.allowed.leave != Ok(()) && !s.locked {
                out.push(format!("{who}: leave refused {:?}", s.allowed.leave));
            }
            for v in &s.room.seats {
                if v.link == bmz_arena_proto::SeatLink::Unconfirmed && i == 0 {
                    out.push(format!("{who}: seat {} unconfirmed", v.seat));
                }
            }
        }
        if !self.closed[0] && !self.closed[1] {
            let h = self.sess[0].snapshot().room;
            let g = self.sess[1].snapshot().room;
            if h != g {
                out.push(format!(
                    "room differs: host seq {} {:?} / guest seq {} {:?}",
                    h.host_seq, h.phase, g.host_seq, g.phase
                ));
            }
        }
        out
    }
}

pub fn kind(m: &PeerMessage) -> String {
    serde_json::to_value(m)
        .ok()
        .and_then(|v| v.get("type").and_then(|t| t.as_str()).map(str::to_string))
        .unwrap_or_default()
        + &match m {
            PeerMessage::State(s) => format!(
                "(seq {} {:?} att {:?} out {})",
                s.host_seq,
                s.phase,
                s.attempt.as_ref().map(|a| a.attempt_id.0),
                s.attempt.as_ref().is_some_and(|a| a.outcome.is_some())
            ),
            PeerMessage::ActionResult { request_id, ok, error, host_seq } => {
                format!("(req {request_id} {ok} {error:?} seq {host_seq})")
            }
            PeerMessage::Abort { attempt_id, reason } => {
                format!("({} {:?})", attempt_id.0, reason.code)
            }
            _ => String::new(),
        }
}

fn short_cmd(c: &ArenaCommand) -> String {
    let s = format!("{c:?}");
    s.chars().take(140).collect()
}

fn short_ev(e: &ArenaEvent) -> String {
    let s = format!("{e:?}");
    s.chars().take(140).collect()
}

/// One seed: chaos, heal, check, one more round, check.
pub fn run_seed_with(
    seed: u64,
    with_sync: bool,
    tracing: bool,
    fifo: bool,
    mode: Mode,
) -> (Vec<String>, Vec<String>, Fuzz) {
    let mut f = Fuzz::new(seed);
    f.tracing = tracing;
    f.fifo = fifo;
    let mut rng = Rng(seed ^ 0xDEAD_BEEF);
    f.p_drop = [0.0, 0.05, 0.15, 0.3][rng.range(0, 4) as usize];
    f.p_dup = [0.0, 0.05, 0.2][rng.range(0, 3) as usize];
    f.max_delay_ms = [0, 50, 400, 3000][rng.range(0, 4) as usize];
    for i in 0..2 {
        f.behave(i, &mut rng);
    }
    // Chaos: 60 s of random operations.
    let mut t = 0u64;
    let mut acts: BTreeMap<u64, Act> = BTreeMap::new();
    while t < 60_000 {
        t += rng.range(100, 3000);
        let i = rng.range(0, 2) as usize;
        let a = match rng.range(0, 20) {
            0..=6 => Act::Decide(i),
            7..=8 => Act::Back(i),
            9 => Act::Scene(i, Scene::Play),
            10 => Act::Scene(i, Scene::Result),
            11..=13 => Act::Scene(i, Scene::Select),
            14 => Act::Down(i, rng.range(100, 12_000)),
            15 => Act::NextRound,
            16 if with_sync => Act::Sync(i),
            17 if mode.host == Restarts::Notified => Act::Restart(rng.range(500, 10_000), true),
            17 if mode.host == Restarts::Silent => Act::Restart(0, false),
            18 if mode.member => Act::MemberRestart(rng.range(500, 10_000)),
            _ => Act::Decide(1 - i),
        };
        acts.insert(t, a);
    }
    let t0 = f.t0;
    for (ms, a) in acts {
        f.advance_to(t0 + Duration::from_millis(ms));
        f.run_act(a);
    }
    f.advance_to(t0 + Duration::from_secs(60));
    // Heal.
    f.log("HEAL".into());
    f.p_drop = 0.0;
    f.p_dup = 0.0;
    f.max_delay_ms = 20;
    f.heal_players();
    for i in 0..2 {
        f.go_up(i);
    }
    f.settle();
    for i in 0..2 {
        f.set_scene(i, Scene::Select);
    }
    f.advance(Duration::from_secs(120));
    let after_heal = f.problems();
    // One more round.
    if !f.closed[0] && !f.closed[1] {
        f.log("ROUND".into());
        if matches!(f.sess[0].snapshot().room.phase, Phase::Proposed | Phase::Confirm) {
            let picker = f.sess[0].snapshot().room.picker;
            let p = SEATS.iter().position(|s| *s == picker).unwrap();
            f.back(p);
            f.advance(Duration::from_secs(2));
        }
        if f.sess[0].snapshot().room.phase == Phase::Finished {
            f.act(0, Action::NextRound);
            f.settle();
        }
        let finished_before = f.finished_rounds();
        let picker = f.sess[0].snapshot().room.picker;
        let p = SEATS.iter().position(|s| *s == picker).unwrap();
        let req = f.decide(p);
        f.advance(Duration::from_secs(2));
        let first = f.answer(p, req);
        let req2 = f.decide(1 - p);
        f.advance(Duration::from_secs(2));
        let second = f.answer(1 - p, req2);
        f.advance(Duration::from_secs(60));
        let mut round = Vec::new();
        let outcome = f.last_outcome_after(finished_before);
        if !matches!(outcome, Some(Outcome::Decided { .. })) {
            round.push(format!(
                "next round did not finish: propose {first:?}, ready {second:?}, phase {:?}, outcome {outcome:?}",
                f.sess[0].snapshot().room.phase
            ));
        }
        round.extend(f.problems());
        return (after_heal, round, f);
    }
    (after_heal, Vec::new(), f)
}

fn classify(p: &str) -> String {
    let mut s: String = p.chars().filter(|c| !c.is_ascii_digit()).collect();
    if let Some(k) = s.find("(+") {
        s.truncate(k);
    }
    if let Some(k) = s.find(", phase") {
        s.truncate(k);
    }
    s
}

/// The outcomes both devices announced for the same attempt are equal. An attempt id counts
/// only within one start of the applications: the host's and the member's starts at the time of
/// the announcement are part of the key (attempt ids start from 1 again after a restart).
fn outcome_disagreements(f: &Fuzz) -> Vec<String> {
    let mut out = Vec::new();
    for (device, lives, attempt, outcome) in &f.finished_log {
        if *device != 1 {
            continue;
        }
        if let Some((_, _, _, other)) =
            f.finished_log.iter().find(|(d, l, a, _)| *d == 0 && l == lives && a == attempt)
            && other != outcome
        {
            out.push(format!("attempt {attempt:?}: host {other:?}, guest {outcome:?}"));
        }
    }
    out
}

/// Every problem of one seed: after the heal, in the next round, outcomes that differ, and
/// closings of the member that the host's absence does not explain.
fn problems_of(seed: u64, with_sync: bool, fifo: bool, mode: Mode) -> Vec<String> {
    let (after_heal, round, f) = run_seed_with(seed, with_sync, false, fifo, mode);
    let mut problems = after_heal;
    problems.extend(round);
    problems.extend(outcome_disagreements(&f));
    problems.extend(f.twice_finished.iter().cloned());
    problems.extend(f.wrong_closes.iter().map(|c| format!("member closed wrongly: {c}")));
    problems
}

fn run_seeds(seeds: std::ops::RangeInclusive<u64>, with_sync: bool, fifo: bool, mode: Mode) {
    let mut failures = Vec::new();
    for seed in seeds {
        let problems = problems_of(seed, with_sync, fifo, mode);
        if !problems.is_empty() {
            failures.push(format!("seed {seed}: {problems:?}"));
        }
    }
    assert!(
        failures.is_empty(),
        "{} seeds with problems:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

const NONE: Mode = Mode { host: Restarts::None, member: false };
const HOST_NOTIFIED: Mode = Mode { host: Restarts::Notified, member: false };
const HOST_SILENT: Mode = Mode { host: Restarts::Silent, member: false };
const MEMBER: Mode = Mode { host: Restarts::None, member: true };
const BOTH_NOTIFIED: Mode = Mode { host: Restarts::Notified, member: true };
const BOTH_SILENT: Mode = Mode { host: Restarts::Silent, member: true };

/// Fixed seeds with random drops, duplicates, delays and disconnections for 60 s, then the
/// faults stop and time passes: every device is quiet (nothing waits, nothing is reserved, no
/// deadline is left), both show the same room, the outcomes agree, and one more round finishes.
/// The delivery keeps the order of each sender (the relay's promise).
#[test]
fn fixed_seeds_end_with_nothing_waiting() {
    run_seeds(1..=300, false, true, NONE);
}

/// The same with a device that also asks for the state by itself now and then.
#[test]
fn fixed_seeds_with_sync_calls_end_with_nothing_waiting() {
    run_seeds(1..=100, true, true, NONE);
}

/// The same with the host application restarting, the relay reporting the loss and the return.
#[test]
fn fixed_seeds_with_notified_host_restarts_end_with_nothing_waiting() {
    run_seeds(1..=300, false, true, HOST_NOTIFIED);
}

/// The same with the host application restarting without any report of the relay.
#[test]
fn fixed_seeds_with_silent_host_restarts_end_with_nothing_waiting() {
    run_seeds(1..=300, false, true, HOST_SILENT);
}

/// The same with the member application restarting (the relay reports the loss and the return).
#[test]
fn fixed_seeds_with_member_restarts_end_with_nothing_waiting() {
    run_seeds(1..=300, false, true, MEMBER);
}

/// Both applications restart.
#[test]
fn fixed_seeds_with_host_and_member_restarts_end_with_nothing_waiting() {
    run_seeds(1..=200, false, true, BOTH_NOTIFIED);
    run_seeds(1..=200, false, true, BOTH_SILENT);
}

/// Seeds that once failed, under every restart condition: 206073 (restarts in short succession,
/// 25 s apart, without notice), 202488 (the host drops, then the member's link, and the host is
/// back while the member cannot hear it).
#[test]
fn seeds_that_failed_before_pass_under_every_condition() {
    for seed in [206_073, 202_488] {
        for mode in [NONE, HOST_NOTIFIED, HOST_SILENT, MEMBER, BOTH_NOTIFIED, BOTH_SILENT] {
            run_seeds(seed..=seed, false, true, mode);
        }
    }
}

/// The same with delivery that does not keep the order of a sender.
#[test]
fn fixed_seeds_with_reordered_delivery_end_with_nothing_waiting() {
    run_seeds(1..=200, false, false, NONE);
}

/// Reordered delivery together with both applications restarting.
#[test]
fn fixed_seeds_with_reordered_delivery_and_restarts_end_with_nothing_waiting() {
    run_seeds(1..=200, false, false, BOTH_NOTIFIED);
    run_seeds(1..=200, false, false, BOTH_SILENT);
}

/// The first seed of the ignored runs (`FUZZ_START`, default 1).
fn first() -> u64 {
    std::env::var("FUZZ_START").ok().and_then(|v| v.parse().ok()).unwrap_or(1)
}

fn many() -> u64 {
    std::env::var("FUZZ_SEEDS").ok().and_then(|v| v.parse().ok()).unwrap_or(10_000)
}

/// Larger runs: `cargo test -p bmz-arena --test fuzz -- --ignored`.
#[test]
#[ignore = "a long run"]
fn many_seeds_end_with_nothing_waiting() {
    run_seeds(first()..=first() + many() - 1, false, true, NONE);
}

#[test]
#[ignore = "a long run"]
fn many_seeds_with_notified_host_restarts_end_with_nothing_waiting() {
    run_seeds(first()..=first() + many() - 1, false, true, HOST_NOTIFIED);
}

#[test]
#[ignore = "a long run"]
fn many_seeds_with_silent_host_restarts_end_with_nothing_waiting() {
    run_seeds(first()..=first() + many() - 1, false, true, HOST_SILENT);
}

#[test]
#[ignore = "a long run"]
fn many_seeds_with_member_restarts_end_with_nothing_waiting() {
    run_seeds(first()..=first() + many() - 1, false, true, MEMBER);
}

#[test]
#[ignore = "a long run"]
fn many_seeds_with_notified_host_and_member_restarts_end_with_nothing_waiting() {
    run_seeds(first()..=first() + many() - 1, false, true, BOTH_NOTIFIED);
}

#[test]
#[ignore = "a long run"]
fn many_seeds_with_silent_host_and_member_restarts_end_with_nothing_waiting() {
    run_seeds(first()..=first() + many() - 1, false, true, BOTH_SILENT);
}

#[test]
#[ignore = "a long run"]
fn many_seeds_with_reordered_delivery_end_with_nothing_waiting() {
    run_seeds(first()..=first() + many() - 1, false, false, NONE);
}

#[test]
#[ignore = "a long run"]
fn many_seeds_with_reordered_delivery_and_notified_restarts_end_with_nothing_waiting() {
    run_seeds(first()..=first() + many() - 1, false, false, BOTH_NOTIFIED);
}

#[test]
#[ignore = "a long run"]
fn many_seeds_with_reordered_delivery_and_silent_restarts_end_with_nothing_waiting() {
    run_seeds(first()..=first() + many() - 1, false, false, BOTH_SILENT);
}

/// Prints what goes wrong, by kind, over many seeds; asserts nothing. `FUZZ_REORDER` (any
/// value) delivers out of order, `FUZZ_SYNC` adds `Sync` calls, `FUZZ_RESTART=notify|silent`
/// restarts the host, `FUZZ_MEMBER_RESTART` restarts the member, `FUZZ_SEED=n` runs one seed
/// with a trace. `cargo test -p bmz-arena --test fuzz -- --ignored --nocapture summary`.
#[test]
#[ignore = "a long run and a summary only"]
fn summary() {
    let fifo = std::env::var("FUZZ_REORDER").is_err();
    let with_sync = std::env::var("FUZZ_SYNC").is_ok();
    let host = match std::env::var("FUZZ_RESTART").as_deref() {
        Ok("notify") => Restarts::Notified,
        Ok("silent") => Restarts::Silent,
        _ => Restarts::None,
    };
    let mode = Mode { host, member: std::env::var("FUZZ_MEMBER_RESTART").is_ok() };
    if let Ok(seed) = std::env::var("FUZZ_SEED") {
        let seed: u64 = seed.parse().unwrap();
        let (a, b, f) = run_seed_with(seed, with_sync, true, fifo, mode);
        for line in &f.trace {
            println!("{line}");
        }
        println!("after heal: {a:?}");
        println!("next round: {b:?}");
        println!("outcomes: {:?}", outcome_disagreements(&f));
        println!("closed: {:?} wrong: {:?}", f.close_reasons, f.wrong_closes);
        return;
    }
    let mut kinds: BTreeMap<String, Vec<u64>> = BTreeMap::new();
    let start = first();
    let mut bad = 0;
    for seed in start..start + many() {
        let problems = problems_of(seed, with_sync, fifo, mode);
        bad += usize::from(!problems.is_empty());
        for p in problems {
            kinds.entry(classify(&p)).or_default().push(seed);
        }
    }
    println!("RESULT {mode:?} fifo={fifo}: seeds from {start}, {bad} with problems");
    println!("kinds:");
    for (k, v) in &kinds {
        println!("  {:4} {k}   e.g. seeds {:?}", v.len(), &v[..v.len().min(8)]);
    }
}
