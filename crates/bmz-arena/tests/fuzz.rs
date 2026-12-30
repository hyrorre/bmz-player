//! Random operations and random faults on the relay model, with fixed seeds.
//!
//! Each seed runs a "chaos" phase of 60 s of random player operations (and, per condition, random
//! faults), then a "heal" phase: faults stop, every connection comes back, the players behave.
//! After the heal the test checks the invariants below, plays one more round and checks again.
//!
//! Conditions (what the relay does to the messages; section 11.3 of the design):
//!
//! | condition | faults |
//! | --- | --- |
//! | `Guaranteed` | none: the relay delivers everything in order |
//! | `GuaranteedSync` | none, and the members call `Sync` at random |
//! | `Cut` | the relay cuts the delivery to a seat (an overflow) and the seat resumes |
//! | `MemberRestart` | the member application restarts and enters the room again |
//! | `HostEnd` | the host application ends for good; the room closes after the 30 s hold |
//! | `Loss` | outside the guarantee: loss, duplication, link drops (order kept) |
//! | `Reorder` | outside the guarantee: loss, duplication, link drops, delay that reorders |
//!
//! Invariants (every condition):
//!
//! 1. nothing is left waiting after the recovery (no stage, no pending request, no reservation,
//!    no deadline);
//! 2. when the room is not closed, the member's room equals the host's room;
//! 3. every seat that did not close or leave announces `RoundFinished` exactly once per attempt,
//!    with the same content as the other seats (a rebuilt session counts only its new attempts);
//! 4. no device announces the same attempt twice;
//! 5. when the room is not closed, another round runs to the end;
//! 6. a seat closes only when the relay says so.
//!
//! The four guaranteed conditions (`Guaranteed`, `GuaranteedSync`, `Cut`, `MemberRestart`) also
//! require that no session asked to drop the connection (`Output::Disconnect`).
//!
//! `FUZZ_SEEDS` sets the number of seeds of the ignored runs (default 10000); `FUZZ_FIRST` the
//! first seed (default 1); `FUZZ_SEED` runs one seed of every condition and prints its trace.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use bmz_arena::{Action, ArenaCommand, ArenaEvent, CloseReason, Input};
use bmz_arena_proto::{
    AttemptId, ErrorCode, KeyConversion, Outcome, Participant, Phase, PlayExtras, Scene, Seat,
    SeatLink, SeatResult, Standing,
};
use common::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cond {
    Guaranteed,
    GuaranteedSync,
    Cut,
    MemberRestart,
    HostEnd,
    Loss,
    Reorder,
}

const ALL: [Cond; 7] = [
    Cond::Guaranteed,
    Cond::GuaranteedSync,
    Cond::Cut,
    Cond::MemberRestart,
    Cond::HostEnd,
    Cond::Loss,
    Cond::Reorder,
];

impl Cond {
    /// The relay keeps its guarantee, so no session may ask to drop the connection.
    fn guaranteed(self) -> bool {
        matches!(self, Cond::Guaranteed | Cond::GuaranteedSync | Cond::Cut | Cond::MemberRestart)
    }
}

#[derive(Debug, Clone, Copy)]
enum Act {
    Decide(Seat),
    Back(Seat),
    Scene(Seat, Scene),
    NextRound,
    Sync(Seat),
    /// The link of the seat drops and comes back after the time.
    Down(Seat, u64),
    /// The relay cuts the delivery to the seat; it resumes after the time.
    Cut(Seat, u64),
    /// The member application restarts and enters the room again.
    Rejoin,
    /// The host application ends.
    KillHost,
}

type Fin = (AttemptId, Outcome, Vec<(Seat, SeatResult)>, Vec<Participant>, Option<Standing>);

struct Run {
    cond: Cond,
    net: Net,
    rng: Rng,
    /// The stream of [`vary`].
    values: Rng,
    /// The seed plays with a steady stream of ticks.
    seed_ticks: bool,
    t0: Instant,
    resume_at: BTreeMap<Seat, Instant>,
    /// The announcements of the sessions a seat had before it restarted: (seat, session, fin).
    archived: Vec<(Seat, usize, Fin)>,
    sessions: BTreeMap<Seat, usize>,
    /// The newest attempt of the room when the seat's current session began.
    birth: BTreeMap<Seat, u64>,
    seen_disconnects: BTreeMap<Seat, usize>,
    disconnect_outputs: usize,
    trace: Vec<String>,
    tracing: bool,
}

fn fins(events: &[ArenaEvent]) -> Vec<Fin> {
    events
        .iter()
        .filter_map(|e| match e {
            ArenaEvent::RoundFinished { attempt_id, outcome, results, participants, standing } => {
                Some((
                    *attempt_id,
                    outcome.clone(),
                    results.clone(),
                    participants.clone(),
                    standing.clone(),
                ))
            }
            _ => None,
        })
        .collect()
}

fn closed_reasons(events: &[ArenaEvent]) -> Vec<CloseReason> {
    events
        .iter()
        .filter_map(|e| match e {
            ArenaEvent::Closed { reason } => Some(*reason),
            _ => None,
        })
        .collect()
}

fn behave(sim: &mut SimPlayer, rng: &mut Rng) {
    sim.on_prepare = match rng.range(0, 10) {
        0 => Resp::Reject(ErrorCode::NotInSelect),
        1 => Resp::Silent,
        _ => Resp::Accept,
    };
    sim.on_start_chart = match rng.range(0, 12) {
        0 => Resp::Reject(ErrorCode::NotInSelect),
        1 => Resp::Silent,
        _ => Resp::Accept,
    };
    sim.load = match rng.range(0, 12) {
        0 => Load::Fail(ErrorCode::LoadFailed),
        1 => Load::Never,
        _ => Load::Complete(Duration::from_millis(rng.range(0, 3000))),
    };
    sim.on_release = match rng.range(0, 12) {
        0 => OnRelease::Fail(ErrorCode::Failed),
        1 => OnRelease::Silent,
        _ => OnRelease::Start,
    };
    sim.play = match rng.range(0, 8) {
        0 => Play::Quit { notes: 50 },
        1 => Play::GaugeOut { notes: 80, ex: 100 },
        2 => Play::NoResult { ex: 200 },
        _ => Play::Finish { ex: rng.range(0, 400) as u32 },
    };
}

/// The values a seat applies to its plays. They are drawn from their own stream, so that the
/// seeds keep their runs.
fn vary(sim: &mut SimPlayer, rng: &mut Rng) {
    let rule = ["beatoraja", "lr2", "dx"][rng.range(0, 3) as usize];
    sim.rule_mode = rule.into();
    sim.options.rule_mode = rule.into();
    sim.branch_hash = bmz_arena_proto::branch_hash(&[i32::from(rng.chance(0.25))], &[]);
    sim.options.extras = PlayExtras {
        freq: rng.range(0, 13) as i8,
        assists: rng.range(0, 1 << 10) as u32,
        key_mode_conversion: [KeyConversion::Off, KeyConversion::SevenToNine]
            [rng.range(0, 2) as usize],
    };
}

fn heal(sim: &mut SimPlayer) {
    sim.on_prepare = Resp::Accept;
    sim.on_start_chart = Resp::Accept;
    sim.load = Load::Complete(Duration::from_millis(200));
    sim.on_release = OnRelease::Start;
    sim.play = Play::Finish { ex: 300 };
    sim.ack_cancel = true;
    // Different choices under the same rule would abort the round that has to finish.
    sim.branch_hash = bmz_arena_proto::branch_hash(&[], &[]);
}

impl Run {
    fn new(cond: Cond, seed: u64, tracing: bool) -> Run {
        let mut net = Net::duel();
        let mut rng = Rng(seed ^ 0xDEAD_BEEF);
        for seat in [HOST, GUEST] {
            behave(net.sim(seat), &mut rng);
        }
        let mut values = Rng(seed ^ 0x5EED_CAFE);
        for seat in [HOST, GUEST] {
            vary(net.sim(seat), &mut values);
        }
        // One seed in four plays with a steady stream of ticks (every 100 ms), the load a real
        // player makes. It takes nothing from the random stream, so the other seeds keep their runs.
        if seed.is_multiple_of(4) {
            for seat in [HOST, GUEST] {
                net.sim(seat).tick_interval = Some(Duration::from_millis(100));
            }
        }
        if matches!(cond, Cond::Loss | Cond::Reorder) {
            let mut chaos = Chaos::new(seed);
            chaos.p_drop = [0.0, 0.05, 0.15, 0.3][rng.range(0, 4) as usize];
            chaos.p_dup = [0.0, 0.05, 0.2][rng.range(0, 3) as usize];
            chaos.max_delay_ms = [0, 50, 400, 3000][rng.range(0, 4) as usize];
            chaos.fifo = cond == Cond::Loss;
            net.chaos = Some(chaos);
        }
        let t0 = net.now;
        Run {
            seed_ticks: seed.is_multiple_of(4),
            cond,
            net,
            rng,
            values,
            t0,
            resume_at: BTreeMap::new(),
            archived: Vec::new(),
            sessions: BTreeMap::from([(HOST, 0), (GUEST, 0)]),
            birth: BTreeMap::from([(HOST, 0), (GUEST, 0)]),
            seen_disconnects: BTreeMap::new(),
            disconnect_outputs: 0,
            trace: Vec::new(),
            tracing,
        }
    }

    fn log(&mut self, line: String) {
        if self.tracing {
            let at = self.net.now.duration_since(self.t0).as_secs_f64();
            self.trace.push(format!("{at:8.3} {line}"));
        }
    }

    fn plan(&mut self) -> BTreeMap<u64, Act> {
        let mut acts: BTreeMap<u64, Act> = BTreeMap::new();
        let mut t = 0u64;
        while t < 60_000 {
            t += self.rng.range(100, 3000);
            let seat = if self.rng.chance(0.5) { HOST } else { GUEST };
            let other = if seat == HOST { GUEST } else { HOST };
            let act = match self.rng.range(0, 20) {
                0..=6 => Act::Decide(seat),
                7..=8 => Act::Back(seat),
                9 => Act::Scene(seat, Scene::Play),
                10 => Act::Scene(seat, Scene::Result),
                11..=13 => Act::Scene(seat, Scene::Select),
                14 => match self.cond {
                    Cond::Loss | Cond::Reorder => Act::Down(seat, self.rng.range(100, 12_000)),
                    Cond::Cut => Act::Cut(seat, self.rng.range(500, 8000)),
                    _ => Act::Decide(other),
                },
                15 => Act::NextRound,
                16 if matches!(
                    self.cond,
                    Cond::GuaranteedSync | Cond::Loss | Cond::Reorder | Cond::Cut
                ) =>
                {
                    Act::Sync(seat)
                }
                17 | 18 if self.cond == Cond::MemberRestart => Act::Rejoin,
                18 if self.cond == Cond::Cut => Act::Cut(seat, self.rng.range(500, 8000)),
                _ => Act::Decide(other),
            };
            acts.insert(t, act);
        }
        if self.cond == Cond::HostEnd {
            let at = self.rng.range(5_000, 50_000);
            acts.insert(at, Act::KillHost);
        }
        acts
    }

    fn alive(&self, seat: Seat) -> bool {
        !self.net.node(seat).gone
    }

    fn decide(&mut self, seat: Seat) {
        if self.alive(seat)
            && let Some(action) = self.net.decide_action(seat)
        {
            self.net.act_nowait(seat, action);
            self.net.settle();
        }
    }

    fn back(&mut self, seat: Seat) {
        if self.alive(seat)
            && let Some(action) = self.net.back_action(seat)
        {
            self.net.act_nowait(seat, action);
            self.net.settle();
        }
    }

    fn run_act(&mut self, act: Act) {
        self.log(format!("ACT {act:?}"));
        match act {
            Act::Decide(seat) => self.decide(seat),
            Act::Back(seat) => self.back(seat),
            Act::Scene(seat, scene) => {
                if self.alive(seat) {
                    self.net.set_scene(seat, scene);
                }
            }
            Act::NextRound => {
                if self.alive(HOST) {
                    self.net.act_nowait(HOST, Action::NextRound);
                    self.net.settle();
                }
            }
            Act::Sync(seat) => {
                if self.alive(seat) {
                    self.net.input(seat, Input::Command(ArenaCommand::Sync));
                    self.net.settle();
                }
            }
            Act::Down(seat, ms) => self.link_down(seat, Duration::from_millis(ms)),
            Act::Cut(seat, ms) => {
                if self.alive(seat) && self.net.node(seat).up && !self.closed(seat) {
                    self.net.overflow(seat);
                    let at = self.net.now + Duration::from_millis(ms);
                    self.resume_at.insert(seat, at);
                }
            }
            Act::Rejoin => self.rejoin(),
            Act::KillHost => {
                if self.alive(HOST) {
                    self.net.kill_host();
                    self.resume_at.remove(&HOST);
                }
            }
        }
    }

    fn link_down(&mut self, seat: Seat, after: Duration) {
        if self.alive(seat) && self.net.node(seat).up && !self.closed(seat) {
            self.net.disconnect(seat);
            let at = self.net.now + after;
            self.resume_at.insert(seat, at);
        }
    }

    fn rejoin(&mut self) {
        if !self.alive(GUEST) || self.closed(GUEST) {
            return;
        }
        let session = self.sessions[&GUEST];
        for fin in fins(self.net.events(GUEST)) {
            self.archived.push((GUEST, session, fin));
        }
        let newest = self.newest_attempt();
        self.net.rejoin(GUEST);
        self.resume_at.remove(&GUEST);
        self.sessions.insert(GUEST, session + 1);
        self.birth.insert(GUEST, newest);
        self.seen_disconnects.insert(GUEST, 0);
        behave(self.net.sim(GUEST), &mut self.rng);
        vary(self.net.sim(GUEST), &mut self.values);
        if self.seed_ticks {
            self.net.sim(GUEST).tick_interval = Some(Duration::from_millis(100));
        }
        self.log("GUEST RESTART".into());
    }

    /// The newest attempt id the room has shown so far.
    fn newest_attempt(&self) -> u64 {
        let mut newest = 0;
        for seat in [HOST, GUEST] {
            for (attempt_id, ..) in fins(self.net.events(seat)) {
                newest = newest.max(attempt_id.0);
            }
            if let Some(a) = self.net.snapshot(seat).room.attempt {
                newest = newest.max(a.attempt_id.0);
            }
        }
        for (_, _, (attempt_id, ..)) in &self.archived {
            newest = newest.max(attempt_id.0);
        }
        newest
    }

    fn closed(&self, seat: Seat) -> bool {
        !closed_reasons(self.net.events(seat)).is_empty()
    }

    /// What a client does with the session's own requests: a dropped link comes back after 1 s
    /// (conditions outside the guarantee); the others only count them.
    fn take_disconnect_outputs(&mut self) {
        for seat in [HOST, GUEST] {
            let total = self.net.node(seat).disconnects.len();
            let seen = self.seen_disconnects.entry(seat).or_insert(0);
            let new = total.saturating_sub(*seen);
            *seen = total;
            if new == 0 {
                continue;
            }
            self.disconnect_outputs += new;
            self.log(format!("seat{seat} asked to drop the link"));
            if !self.cond.guaranteed() {
                self.link_down(seat, Duration::from_secs(1));
            }
        }
    }

    fn resume_due(&mut self) {
        let now = self.net.now;
        let due: Vec<Seat> =
            self.resume_at.iter().filter(|(_, at)| **at <= now).map(|(s, _)| *s).collect();
        for seat in due {
            self.resume_at.remove(&seat);
            self.log(format!("seat{seat} resumes"));
            self.net.resume(seat);
        }
    }

    /// Moves time forward by `d` in steps, taking what the sessions ask on the way.
    fn run_for(&mut self, d: Duration, step: Duration) {
        let end = self.net.now + d;
        while self.net.now < end {
            let next = (self.net.now + step).min(end);
            let wait = next.duration_since(self.net.now);
            self.net.advance(wait);
            self.resume_due();
            self.take_disconnect_outputs();
        }
    }

    fn chaos(&mut self) {
        let acts = self.plan();
        for (ms, act) in acts {
            let target = self.t0 + Duration::from_millis(ms);
            if target > self.net.now {
                let d = target - self.net.now;
                self.run_for(d, Duration::from_millis(500));
            }
            self.run_act(act);
            self.take_disconnect_outputs();
        }
        let end = self.t0 + Duration::from_secs(60);
        if end > self.net.now {
            let d = end - self.net.now;
            self.run_for(d, Duration::from_millis(500));
        }
    }

    fn heal(&mut self) {
        self.log("HEAL".into());
        if let Some(chaos) = self.net.chaos.as_mut() {
            chaos.p_drop = 0.0;
            chaos.p_dup = 0.0;
            chaos.max_delay_ms = 20;
        }
        for seat in [HOST, GUEST] {
            heal(self.net.sim(seat));
        }
        let down: Vec<Seat> = self.resume_at.keys().copied().collect();
        for seat in down {
            self.resume_at.remove(&seat);
            self.net.resume(seat);
        }
        for seat in [HOST, GUEST] {
            if self.alive(seat) {
                self.net.set_scene(seat, Scene::Select);
            }
        }
        self.run_for(Duration::from_secs(120), Duration::from_secs(1));
    }

    /// Cancels a proposal nobody will accept and goes on to the next selection.
    fn settle_room(&mut self) {
        if !self.alive(HOST) || self.closed(HOST) {
            return;
        }
        let snapshot = self.net.snapshot(HOST);
        if matches!(snapshot.room.phase, Phase::Proposed | Phase::Confirm) {
            let picker = snapshot.room.picker;
            self.back(picker);
            self.run_for(Duration::from_secs(5), Duration::from_secs(1));
        }
    }

    // -----------------------------------------------------------------------------------------
    // Checks
    // -----------------------------------------------------------------------------------------

    fn room_open(&self) -> bool {
        !self.net.room_closed && self.alive(HOST) && !self.closed(HOST)
    }

    /// Seats that did not close and did not leave.
    fn present(&self) -> Vec<Seat> {
        [HOST, GUEST].into_iter().filter(|s| self.alive(*s) && !self.closed(*s)).collect()
    }

    fn rest_problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        // 1. Nothing is left waiting.
        for seat in self.present() {
            let node = self.net.node(seat);
            let snap = node.session.snapshot();
            let who = format!("seat{seat}");
            if !matches!(snap.room.phase, Phase::Idle | Phase::Finished) {
                out.push(format!("{who}: phase {:?}", snap.room.phase));
            }
            if snap.room.attempt.as_ref().is_some_and(|a| a.stage.is_some()) {
                out.push(format!("{who}: a start is still in progress"));
            }
            if snap.locked {
                out.push(format!("{who}: locked"));
            }
            if snap.cancelling {
                out.push(format!("{who}: cancelling"));
            }
            if !node.sim.is_clear() {
                out.push(format!("{who}: the player holds a reservation or a wait"));
            }
            if let Some(d) = node.session.pending_deadline() {
                out.push(format!(
                    "{who}: a deadline is left (+{:?})",
                    d.saturating_duration_since(self.net.now)
                ));
            }
            if seat == HOST {
                for view in &snap.room.seats {
                    if view.link == SeatLink::Unconfirmed {
                        out.push(format!("{who}: seat {} is unconfirmed", view.seat));
                    }
                }
            }
        }
        // 2. The member's room is the host's room.
        if self.room_open() && self.present().len() == 2 {
            let host = self.net.snapshot(HOST).room;
            let guest = self.net.snapshot(GUEST).room;
            if host != guest {
                out.push(format!(
                    "the rooms differ: host seq {} {:?} / guest seq {} {:?}",
                    host.host_seq, host.phase, guest.host_seq, guest.phase
                ));
            }
        }
        out
    }

    fn closing_problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        // 6. A seat closes only when the relay says so.
        for seat in [HOST, GUEST] {
            let reasons = closed_reasons(self.net.events(seat));
            if reasons.is_empty() {
                continue;
            }
            let node = self.net.node(seat);
            let told = self.net.room_closed || !self.net.relay_has(seat) || node.gone;
            if !told {
                out.push(format!("seat{seat} closed ({reasons:?}) without the relay closing it"));
            }
            if reasons.len() > 1 {
                out.push(format!("seat{seat} closed more than once: {reasons:?}"));
            }
        }
        if self.cond == Cond::HostEnd && self.net.room_closed {
            let guest = self.net.node(GUEST);
            if guest.up && !self.closed(GUEST) {
                out.push("the room is closed but the member is not".into());
            }
        }
        out
    }

    /// Every announcement: (seat, session, fin), the current sessions last.
    fn announcements(&self) -> Vec<(Seat, usize, Fin)> {
        let mut all = self.archived.clone();
        for seat in [HOST, GUEST] {
            let session = self.sessions[&seat];
            for fin in fins(self.net.events(seat)) {
                all.push((seat, session, fin));
            }
        }
        all
    }

    fn round_finished_problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        let all = self.announcements();
        // 4. No device announces the same attempt twice (per session).
        let mut seen: BTreeSet<(Seat, usize, u64)> = BTreeSet::new();
        for (seat, session, (attempt_id, ..)) in &all {
            if !seen.insert((*seat, *session, attempt_id.0)) {
                out.push(format!("seat{seat} announced attempt {} twice", attempt_id.0));
            }
        }
        // 3. Exactly once on every seat that is still there, with the same content.
        let present = self.present();
        let current: Vec<&(Seat, usize, Fin)> = all
            .iter()
            .filter(|(seat, session, _)| present.contains(seat) && *session == self.sessions[seat])
            .collect();
        let attempts: BTreeSet<u64> = current.iter().map(|(_, _, f)| f.0.0).collect();
        for attempt in attempts {
            let mut contents: Vec<(Seat, &Fin)> = Vec::new();
            for seat in &present {
                let own: Vec<&Fin> = current
                    .iter()
                    .filter(|(s, _, f)| s == seat && f.0.0 == attempt)
                    .map(|(_, _, f)| f)
                    .collect();
                match own.len() {
                    1 => contents.push((*seat, own[0])),
                    0 if attempt <= self.birth[seat] => {}
                    n => out.push(format!("seat{seat} announced attempt {attempt} {n} times")),
                }
            }
            if let Some((first_seat, first)) = contents.first() {
                for (seat, fin) in &contents[1..] {
                    // A seat that does not know where the match stood says nothing about it.
                    let standing_differs = fin.4.is_some() && first.4.is_some() && fin.4 != first.4;
                    if fin.1 != first.1 || fin.2 != first.2 || fin.3 != first.3 || standing_differs
                    {
                        out.push(format!(
                            "attempt {attempt}: seat{first_seat} {:?} / seat{seat} {:?}",
                            (&first.1, &first.2, &first.3),
                            (&fin.1, &fin.2, &fin.3)
                        ));
                    }
                }
            }
        }
        out
    }

    /// 5. Another round runs to the end.
    fn another_round(&mut self) -> Vec<String> {
        let mut out = Vec::new();
        self.log("ROUND".into());
        let before = self.newest_attempt();
        if self.net.snapshot(HOST).room.phase == Phase::Finished {
            self.net.act_nowait(HOST, Action::NextRound);
            self.run_for(Duration::from_secs(2), Duration::from_secs(1));
        }
        for seat in [HOST, GUEST] {
            self.net.set_scene(seat, Scene::Select);
        }
        self.run_for(Duration::from_secs(2), Duration::from_secs(1));
        let picker = self.net.snapshot(HOST).room.picker;
        let other = if picker == HOST { GUEST } else { HOST };
        self.decide(picker);
        self.run_for(Duration::from_secs(2), Duration::from_secs(1));
        self.decide(other);
        self.run_for(Duration::from_secs(90), Duration::from_secs(1));
        for seat in self.present() {
            let latest = fins(self.net.events(seat)).into_iter().rfind(|f| f.0.0 > before);
            match latest {
                Some((_, Outcome::Decided { .. }, ..)) => {}
                other => out.push(format!(
                    "seat{seat}: the next round did not finish ({other:?}, phase {:?})",
                    self.net.snapshot(seat).room.phase
                )),
            }
        }
        out
    }

    fn run(mut self) -> (Vec<String>, Vec<String>) {
        self.chaos();
        self.heal();
        self.settle_room();
        let mut problems = self.closing_problems();
        problems.extend(self.rest_problems());
        if self.room_open() {
            let round = self.another_round();
            problems.extend(round);
            problems.extend(self.rest_problems());
        }
        problems.extend(self.round_finished_problems());
        problems.extend(self.closing_problems());
        if self.cond.guaranteed() && self.disconnect_outputs > 0 {
            problems.push(format!(
                "a session asked to drop the link {} times under a guaranteed relay",
                self.disconnect_outputs
            ));
        }
        (problems, self.trace)
    }
}

fn run_seed(cond: Cond, seed: u64, tracing: bool) -> (Vec<String>, Vec<String>) {
    Run::new(cond, seed, tracing).run()
}

fn check_seeds(cond: Cond, seeds: impl Iterator<Item = u64>) {
    let mut failures = Vec::new();
    for seed in seeds {
        let (problems, _) = run_seed(cond, seed, false);
        if !problems.is_empty() {
            failures.push(format!("{cond:?} seed {seed}: {}", problems.join("; ")));
        }
    }
    assert!(failures.is_empty(), "{} failed seeds:\n{}", failures.len(), failures.join("\n"));
}

fn env_u64(name: &str, default: u64) -> u64 {
    std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

fn long(cond: Cond) {
    let first = env_u64("FUZZ_FIRST", 1);
    let count = env_u64("FUZZ_SEEDS", 10_000);
    check_seeds(cond, first..first + count);
}

// -------------------------------------------------------------------------------------------
// Fixed seeds
// -------------------------------------------------------------------------------------------

#[test]
fn guaranteed_delivery() {
    check_seeds(Cond::Guaranteed, 1..=300);
}

#[test]
fn guaranteed_delivery_with_sync_calls() {
    check_seeds(Cond::GuaranteedSync, 1..=100);
}

#[test]
fn delivery_cuts() {
    check_seeds(Cond::Cut, 1..=300);
}

#[test]
fn member_restarts() {
    check_seeds(Cond::MemberRestart, 1..=300);
}

#[test]
fn host_ends() {
    check_seeds(Cond::HostEnd, 1..=100);
}

#[test]
fn outside_the_guarantee_loss_and_duplication() {
    check_seeds(Cond::Loss, 1..=200);
}

#[test]
fn outside_the_guarantee_reordering() {
    check_seeds(Cond::Reorder, 1..=200);
}

/// Seeds that failed while the session was being reworked, under every condition.
const FAILED_BEFORE: &[u64] = &[];

#[test]
fn seeds_that_failed_before_pass_under_every_condition() {
    for cond in ALL {
        check_seeds(cond, FAILED_BEFORE.iter().copied());
    }
}

/// One seed with its trace: `FUZZ_SEED=12 cargo test -p bmz-arena --test fuzz one_seed -- --nocapture`.
#[test]
fn one_seed() {
    let seed = env_u64("FUZZ_SEED", 0);
    if seed == 0 {
        return;
    }
    for cond in ALL {
        let (problems, trace) = run_seed(cond, seed, true);
        if !problems.is_empty() {
            println!("{}", trace.join("\n"));
            panic!("{cond:?} seed {seed}: {}", problems.join("; "));
        }
    }
}

// -------------------------------------------------------------------------------------------
// Long runs
// -------------------------------------------------------------------------------------------

#[test]
#[ignore = "a long run"]
fn many_seeds_guaranteed_delivery() {
    long(Cond::Guaranteed);
}

#[test]
#[ignore = "a long run"]
fn many_seeds_guaranteed_delivery_with_sync_calls() {
    long(Cond::GuaranteedSync);
}

#[test]
#[ignore = "a long run"]
fn many_seeds_delivery_cuts() {
    long(Cond::Cut);
}

#[test]
#[ignore = "a long run"]
fn many_seeds_member_restarts() {
    long(Cond::MemberRestart);
}

#[test]
#[ignore = "a long run"]
fn many_seeds_host_ends() {
    long(Cond::HostEnd);
}

#[test]
#[ignore = "a long run"]
fn many_seeds_loss_and_duplication() {
    long(Cond::Loss);
}

#[test]
#[ignore = "a long run"]
fn many_seeds_reordering() {
    long(Cond::Reorder);
}

/// What the runs cover: attempts announced, settled outcomes and the closings, per condition.
#[test]
#[ignore = "a long run and a summary only"]
fn summary() {
    for cond in ALL {
        let (mut attempts, mut decided, mut void, mut closes, mut asked) = (0, 0, 0, 0, 0);
        for seed in 1..=env_u64("FUZZ_SEEDS", 200) {
            let mut run = Run::new(cond, seed, false);
            run.chaos();
            run.heal();
            run.settle_room();
            if run.room_open() {
                let _ = run.another_round();
            }
            asked += run.disconnect_outputs;
            for seat in [HOST, GUEST] {
                closes += closed_reasons(run.net.events(seat)).len();
            }
            let mut seen = BTreeSet::new();
            for (_, _, (id, outcome, ..)) in run.announcements() {
                if seen.insert(id.0) {
                    attempts += 1;
                    match outcome {
                        Outcome::Decided { .. } => decided += 1,
                        Outcome::Void { .. } => void += 1,
                    }
                }
            }
        }
        println!(
            "{cond:?}: attempts {attempts} (decided {decided}, void {void}), closings {closes}, drop requests {asked}"
        );
    }
}
