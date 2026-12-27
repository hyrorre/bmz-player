//! A simulated player application: it answers the events of a session with commands, as the
//! real player will, and it can be told to refuse or ignore any step.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use bmz_arena::{ArenaCommand, ArenaEvent, PlayerStatus};
use bmz_arena_proto::{
    AttemptId, ChartInfo, ErrorCode, JudgeEvent, LayoutNote, PlayEndReason, PlayExtras, PlayId,
    PlayOptions, PlayResult, PlayStart, PlayedLn, Scene, Seat, Tick,
};

/// What to do with a request of the session.
#[derive(Debug, Clone, PartialEq)]
pub enum Resp {
    Accept,
    Reject(ErrorCode),
    Silent,
}

/// How the chart loads.
#[derive(Debug, Clone, PartialEq)]
pub enum Load {
    Complete(Duration),
    Fail(ErrorCode),
    Never,
}

#[derive(Debug, Clone, PartialEq)]
pub enum OnRelease {
    Start,
    /// Answers `PlayStarted` this long after the `ReleaseStart`.
    Delayed(Duration),
    Fail(ErrorCode),
    Silent,
}

/// How the play goes once the clock runs.
#[derive(Debug, Clone, PartialEq)]
pub enum Play {
    /// Plays to the end with this EX score.
    Finish { ex: u32 },
    /// The gauge runs out after `notes` notes: a result follows.
    GaugeOut { notes: u32, ex: u32 },
    /// Quit by hand after `notes` notes: no result.
    Quit { notes: u32 },
    /// Plays to the end but never sends the result.
    NoResult { ex: u32 },
    /// Plays to the end, then quits after the last note: a result follows.
    QuitAfterEnd { ex: u32 },
}

pub fn chart() -> ChartInfo {
    ChartInfo {
        sha256: "a".repeat(64),
        md5: "b".repeat(32),
        title: "Test chart".into(),
        subtitle: String::new(),
        artist: "artist".into(),
        key_mode: "7k".into(),
        level: Some(12),
    }
}

pub fn options() -> PlayOptions {
    PlayOptions {
        arrange: "off".into(),
        arrange_2p: String::new(),
        double_option: "off".into(),
        rule_mode: "beatoraja".into(),
        ln_mode: "auto".into(),
        srandom_algorithm: None,
        constant: false,
        extras: Default::default(),
        sides: 1,
    }
}

struct ActivePlay {
    attempt: AttemptId,
    play_id: PlayId,
    first_half_at: Instant,
    end_at: Instant,
    sent_first: bool,
    done: bool,
    /// When the next periodic `Tick` is due (only with `tick_interval`).
    next_tick_at: Option<Instant>,
}

pub struct SimPlayer {
    pub seat: Seat,
    pub scene: Scene,
    pub can_start: bool,
    /// Whether a change of `scene` is reported to the session.
    pub report_status: bool,
    pub owns_chart: bool,
    pub options: PlayOptions,
    pub lane_hash: Option<String>,
    /// The branch hash put in `PlayStart` (default: the value of a chart without branches).
    pub branch_hash: String,
    /// The chart hash put in `PlayStart` (a wrong one tests the mismatch).
    pub play_sha: Option<String>,
    pub on_prepare: Resp,
    pub on_start_chart: Resp,
    pub load: Load,
    pub on_release: OnRelease,
    pub play: Play,
    /// Whether `AbortStart` is answered with `StartCancelled`.
    pub ack_cancel: bool,
    pub song: Duration,
    pub total_notes: u32,
    pub rule_mode: String,
    pub ln_policy: String,
    /// The applied values put in `PlayStart`; `None` takes those of `options`.
    pub extras: Option<PlayExtras>,
    /// The long note kind put in `PlayStart`.
    pub played_ln: PlayedLn,
    /// A last change to the `PlayStart`: what the chart load applied otherwise than planned.
    pub edit_start: Option<fn(&mut PlayStart)>,
    /// The values of a tick and of the result are NaN or infinite (a broken player).
    pub non_finite: bool,
    /// `None`: one `Tick` in the middle of the play. `Some(d)`: a `Tick` every `d` from the start
    /// of the play to its end, in place of that one.
    pub tick_interval: Option<Duration>,
    /// The `Tick` commands made so far (they do not show in `Net.log` while the link is down).
    pub ticks_made: u32,
    /// The clear lamp of the result.
    pub clear: u8,

    /// The player application holds a reservation of the chart.
    pub reserved: Option<AttemptId>,
    /// The chart is being loaded.
    pub loading: bool,
    /// The chart is loaded and waits for the release.
    pub held: bool,
    /// The play clock runs.
    pub started: bool,
    pub processed_notes: u32,
    pub history: Vec<ArenaEvent>,

    inbox: VecDeque<ArenaEvent>,
    pending_load: Option<(Instant, AttemptId, u64)>,
    pending_release: Option<(Instant, AttemptId, u32)>,
    active: Option<ActivePlay>,
    next_play: u64,
    attempt_start_id: Option<(AttemptId, u64)>,
}

impl SimPlayer {
    pub fn new(seat: Seat) -> Self {
        Self {
            seat,
            scene: Scene::Select,
            can_start: true,
            report_status: true,
            owns_chart: true,
            options: options(),
            lane_hash: Some("lane".into()),
            branch_hash: bmz_arena_proto::branch_hash(&[], &[]).to_string(),
            play_sha: None,
            on_prepare: Resp::Accept,
            on_start_chart: Resp::Accept,
            load: Load::Complete(Duration::from_millis(100)),
            on_release: OnRelease::Start,
            play: Play::Finish { ex: 300 },
            ack_cancel: true,
            song: Duration::from_secs(5),
            total_notes: 200,
            rule_mode: "beatoraja".into(),
            ln_policy: "auto".into(),
            extras: None,
            played_ln: PlayedLn::NoLn,
            edit_start: None,
            non_finite: false,
            tick_interval: None,
            ticks_made: 0,
            clear: 5,
            reserved: None,
            loading: false,
            held: false,
            started: false,
            processed_notes: 0,
            history: Vec::new(),
            inbox: VecDeque::new(),
            pending_load: None,
            pending_release: None,
            active: None,
            next_play: u64::from(seat) * 1000,
            attempt_start_id: None,
        }
    }

    pub fn status(&self) -> PlayerStatus {
        PlayerStatus {
            scene: self.scene,
            can_start: self.can_start,
            reason: None,
            extras: self.options.extras,
        }
    }

    pub fn status_command(&self) -> ArenaCommand {
        ArenaCommand::Status(self.status())
    }

    pub fn push_event(&mut self, event: ArenaEvent) {
        self.history.push(event.clone());
        self.inbox.push_back(event);
    }

    /// Nothing is reserved, loading, held or waiting.
    pub fn is_clear(&self) -> bool {
        self.reserved.is_none() && !self.loading && !self.held && self.pending_load.is_none()
    }

    pub fn count(&self, pred: impl Fn(&ArenaEvent) -> bool) -> usize {
        self.history.iter().filter(|e| pred(e)).count()
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        let load = self.pending_load.map(|(at, _, _)| at);
        let release = self.pending_release.map(|(at, _, _)| at);
        let play = self
            .active
            .as_ref()
            .filter(|a| !a.done)
            .map(|a| if a.sent_first { a.end_at } else { a.first_half_at });
        let tick = self.active.as_ref().filter(|a| !a.done).and_then(|a| a.next_tick_at);
        [load, release, play, tick].into_iter().flatten().min()
    }

    fn start_play(
        &mut self,
        attempt_id: AttemptId,
        lead_ms: u32,
        now: Instant,
        commands: &mut Vec<ArenaCommand>,
    ) {
        let Some(play_id) = self.active.as_ref().map(|a| a.play_id) else { return };
        self.held = false;
        self.reserved = None;
        self.started = true;
        commands.push(ArenaCommand::PlayStarted { attempt_id, play_id });
        let t0 = now + Duration::from_millis(u64::from(lead_ms));
        if let Some(active) = self.active.as_mut() {
            active.first_half_at = t0 + self.song / 2;
            active.end_at = match self.play {
                Play::Quit { notes } | Play::GaugeOut { notes, .. } => {
                    t0 + self.song.mul_f64(f64::from(notes) / f64::from(self.total_notes.max(1)))
                }
                _ => t0 + self.song,
            };
            active.first_half_at = active.first_half_at.min(active.end_at);
            active.next_tick_at = self.tick_interval.map(|d| t0 + d);
        }
    }

    fn release_everything(&mut self) {
        self.reserved = None;
        self.loading = false;
        self.held = false;
        self.pending_load = None;
        self.pending_release = None;
    }

    /// Reacts to the events received so far and to the time.
    pub fn step(&mut self, now: Instant) -> Vec<ArenaCommand> {
        let mut commands = Vec::new();
        while let Some(event) = self.inbox.pop_front() {
            self.on_event(event, now, &mut commands);
        }
        if let Some((at, attempt, _)) = self.pending_load
            && now >= at
        {
            self.pending_load = None;
            self.finish_loading(attempt, now, &mut commands);
        }
        if let Some((at, attempt, lead_ms)) = self.pending_release
            && now >= at
        {
            self.pending_release = None;
            self.start_play(attempt, lead_ms, now, &mut commands);
        }
        self.advance_play(now, &mut commands);
        commands
    }

    fn on_event(&mut self, event: ArenaEvent, now: Instant, commands: &mut Vec<ArenaCommand>) {
        match event {
            ArenaEvent::QueryChart { attempt_id, .. } => {
                commands.push(ArenaCommand::ChartStatus {
                    attempt_id,
                    available: self.owns_chart,
                    reason: (!self.owns_chart).then_some(ErrorCode::ChartNotFound),
                });
            }
            ArenaEvent::PrepareStart { attempt_id, .. } => match self.on_prepare.clone() {
                Resp::Accept => {
                    self.reserved = Some(attempt_id);
                    commands.push(ArenaCommand::PrepareResult {
                        attempt_id,
                        ok: true,
                        error: None,
                    });
                }
                Resp::Reject(error) => commands.push(ArenaCommand::PrepareResult {
                    attempt_id,
                    ok: false,
                    error: Some(error),
                }),
                Resp::Silent => {}
            },
            ArenaEvent::StartChart { attempt_id, start_id, .. } => {
                self.attempt_start_id = Some((attempt_id, start_id));
                match self.on_start_chart.clone() {
                    Resp::Accept => {
                        commands.push(ArenaCommand::StartResult {
                            attempt_id,
                            start_id,
                            ok: true,
                            error: None,
                        });
                        self.loading = true;
                        match self.load.clone() {
                            Load::Complete(delay) => {
                                self.pending_load = Some((now + delay, attempt_id, start_id));
                            }
                            Load::Fail(error) => {
                                self.loading = false;
                                commands.push(ArenaCommand::StartFailed { attempt_id, error });
                            }
                            Load::Never => {}
                        }
                    }
                    Resp::Reject(error) => commands.push(ArenaCommand::StartResult {
                        attempt_id,
                        start_id,
                        ok: false,
                        error: Some(error),
                    }),
                    Resp::Silent => {}
                }
            }
            ArenaEvent::ReleaseStart { attempt_id, lead_ms, .. } => match self.on_release.clone() {
                OnRelease::Start => self.start_play(attempt_id, lead_ms, now, commands),
                OnRelease::Delayed(delay) => {
                    self.pending_release = Some((now + delay, attempt_id, lead_ms));
                }
                OnRelease::Fail(error) => {
                    commands.push(ArenaCommand::StartFailed { attempt_id, error });
                }
                OnRelease::Silent => {}
            },
            ArenaEvent::AbortStart { attempt_id, .. } => {
                self.release_everything();
                if self.active.as_ref().is_some_and(|a| a.attempt == attempt_id && !self.started) {
                    self.active = None;
                }
                if self.ack_cancel {
                    commands.push(ArenaCommand::StartCancelled { attempt_id });
                }
            }
            _ => {}
        }
    }

    fn finish_loading(
        &mut self,
        attempt: AttemptId,
        now: Instant,
        commands: &mut Vec<ArenaCommand>,
    ) {
        self.loading = false;
        self.next_play += 1;
        let play_id = PlayId(self.next_play);
        let start = self.play_start(play_id);
        commands.push(ArenaCommand::PlayStart { attempt_id: attempt, start });
        commands.push(ArenaCommand::StartReady { attempt_id: attempt, play_id });
        self.held = true;
        let far = now + Duration::from_secs(86_400);
        self.active = Some(ActivePlay {
            attempt,
            play_id,
            first_half_at: far,
            end_at: far,
            sent_first: false,
            done: false,
            next_tick_at: None,
        });
    }

    /// The `PlayStart` this player registers.
    pub fn play_start(&self, play_id: PlayId) -> PlayStart {
        let mut chart = chart();
        if let Some(sha) = &self.play_sha {
            chart.sha256 = sha.clone();
        }
        let notes: Vec<LayoutNote> = (0..self.total_notes.min(40))
            .map(|i| LayoutNote {
                id: i,
                time_us: 1_000_000 + i64::from(i) * 10_000,
                lane: (i % 7 + 1) as u8,
                kind: 0,
                end_time_us: 0,
            })
            .collect();
        let mut start = PlayStart {
            played_ln: self.played_ln,
            sides: self.options.sides,
            play_id,
            chart,
            total_notes: self.total_notes,
            arrange: self.options.arrange.clone(),
            arrange_2p: self.options.arrange_2p.clone(),
            double_option: self.options.double_option.clone(),
            seed: 1,
            ln_policy: self.ln_policy.clone(),
            rule_mode: self.rule_mode.clone(),
            gauge: "normal".into(),
            srandom_algorithm: self.options.srandom_algorithm.clone(),
            constant: self.options.constant,
            extras: self.extras.unwrap_or(self.options.extras),
            end_time_us: i64::try_from(self.song.as_micros()).unwrap_or(i64::MAX),
            lane_count: 8,
            scratch_lanes: vec![0],
            layout_hash: "c".repeat(64),
            lane_hash: self.lane_hash.clone(),
            branch_hash: self.branch_hash.clone(),
            notes,
        };
        if let Some(edit) = self.edit_start {
            edit(&mut start);
        }
        start
    }

    fn judge_events(from: u32, to: u32, ex: u32) -> Vec<JudgeEvent> {
        (from..to)
            .map(|i| {
                let pgreat = ex / 2;
                let judge = if i < pgreat {
                    0
                } else if i == pgreat && ex % 2 == 1 {
                    1
                } else {
                    4
                };
                JudgeEvent {
                    seq: u64::from(i),
                    time_us: 1_000_000 + i64::from(i) * 10_000,
                    lane: (i % 7 + 1) as u8,
                    judge,
                    side: 0,
                    delta_us: 0,
                    advances: true,
                    note_id: Some(i),
                }
            })
            .collect()
    }

    fn make_tick(play_id: PlayId, half: u32, ex: u32, non_finite: bool) -> Tick {
        Tick {
            play_id,
            time_us: 2_500_000,
            ex: ex.min(half * 2),
            combo: half,
            max_combo: half,
            past_notes: half,
            gauge: if non_finite { f32::INFINITY } else { 80.0 },
            keys: 0,
            gauge_type: Some("normal".into()),
        }
    }

    fn advance_play(&mut self, now: Instant, commands: &mut Vec<ArenaCommand>) {
        let Some(active) = self.active.as_mut() else { return };
        if !self.started || active.done {
            return;
        }
        let (attempt, play_id) = (active.attempt, active.play_id);
        let total = self.total_notes;
        let (processed_target, ex) = match self.play {
            Play::Finish { ex } | Play::NoResult { ex } | Play::QuitAfterEnd { ex } => (total, ex),
            Play::GaugeOut { notes, ex } => (notes.min(total), ex),
            Play::Quit { notes } => (notes.min(total), 0),
        };
        if !active.sent_first && now >= active.first_half_at {
            active.sent_first = true;
            let half = processed_target / 2;
            let events = Self::judge_events(0, half, ex);
            self.processed_notes = half;
            commands.push(ArenaCommand::Judges { play_id, events });
            if self.tick_interval.is_none() {
                commands.push(ArenaCommand::Tick(Self::make_tick(
                    play_id,
                    half,
                    ex,
                    self.non_finite,
                )));
                self.ticks_made += 1;
            }
        }
        if let Some(interval) = self.tick_interval {
            let (end_at, half) = (active.end_at, self.processed_notes);
            while let Some(at) = active.next_tick_at
                && now >= at
                && at <= end_at
            {
                commands.push(ArenaCommand::Tick(Self::make_tick(
                    play_id,
                    half,
                    ex,
                    self.non_finite,
                )));
                self.ticks_made += 1;
                active.next_tick_at = Some(at + interval);
            }
        }
        if now >= active.end_at {
            active.done = true;
            let from = self.processed_notes;
            let events = Self::judge_events(from, processed_target, ex);
            commands.push(ArenaCommand::Judges { play_id, events });
            self.processed_notes = processed_target;
            let result = PlayResult {
                play_id,
                ex,
                max_combo: processed_target,
                bp: 0,
                counts: [ex / 2, ex % 2, 0, 0, 0, 0],
                clear: self.clear,
                gauge: if self.non_finite { f32::NEG_INFINITY } else { 80.0 },
                score_rate: if self.non_finite { f32::NAN } else { 50.0 },
            };
            match self.play.clone() {
                Play::Finish { .. } => {
                    commands
                        .push(ArenaCommand::PlayEnd { play_id, reason: PlayEndReason::Finished });
                    commands.push(ArenaCommand::Result(result));
                }
                Play::QuitAfterEnd { .. } => {
                    commands
                        .push(ArenaCommand::PlayEnd { play_id, reason: PlayEndReason::Finished });
                    commands.push(ArenaCommand::Result(result));
                }
                Play::GaugeOut { .. } => {
                    commands.push(ArenaCommand::PlayEnd { play_id, reason: PlayEndReason::Failed });
                    commands.push(ArenaCommand::Result(result));
                }
                Play::Quit { .. } => {
                    commands
                        .push(ArenaCommand::PlayEnd { play_id, reason: PlayEndReason::Aborted });
                }
                Play::NoResult { .. } => {
                    commands
                        .push(ArenaCommand::PlayEnd { play_id, reason: PlayEndReason::Finished });
                }
            }
            let _ = attempt;
            self.started = false;
        }
    }
}
