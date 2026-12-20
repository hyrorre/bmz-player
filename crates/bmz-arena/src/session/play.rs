//! The plays of an attempt: forwarding the local player's data, tracking every seat's judges for
//! the host's decision, and showing the other seats to the local player.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use bmz_arena_proto::{
    JudgeEvent, PeerMessage, Phase, PlayEndReason, PlayId, PlayOptions, PlayResult, PlayStart,
    PlayTrack, Seat, SeatStart, Tick,
};

use super::local::{EndResend, ResultResend, Step};
use super::{Session, plus};
use crate::api::ArenaEvent;
use crate::clean::{
    JUDGES_PER_MESSAGE, MAX_HELD_JUDGES, clean_play_start, clean_result, clean_tick,
};
use crate::{Output, Recipient};

/// Most batches that may be missing between two received `Judges`.
const MAX_BATCH_JUMP: u32 = 1024;

/// Spacing of the gauge samples shown to the local player.
const GAUGE_INTERVAL: Duration = Duration::from_millis(100);

/// One seat's registered play.
pub(crate) struct PlayRec {
    pub play_id: PlayId,
    pub chart_sha: String,
    pub applied: PlayOptions,
    pub lane_hash: Option<String>,
    pub total_notes: u32,
    pub end_time_us: i64,
    pub rule_mode: String,
    pub ln_policy: String,
    /// The host checked the play against the attempt and the rules.
    pub checked: bool,
    pub track: PlayTrack,
    pub next_batch: u32,
    /// A batch of judges is missing.
    pub gap: bool,
    held: Vec<JudgeEvent>,
    emitted_codes: u32,
    last_gauge: Option<Instant>,
    pending_gauge: Option<(i64, f32, Option<String>)>,
    pub result: Option<PlayResult>,
    pub end: Option<PlayEndReason>,
}

impl PlayRec {
    fn new(start: &PlayStart) -> Self {
        Self {
            play_id: start.play_id,
            chart_sha: start.chart.sha256.clone(),
            applied: start.applied_options(),
            lane_hash: start.lane_hash.clone(),
            total_notes: start.total_notes,
            end_time_us: start.end_time_us,
            rule_mode: start.rule_mode.clone(),
            ln_policy: start.ln_policy.clone(),
            checked: false,
            track: PlayTrack::new(start.total_notes),
            next_batch: 0,
            gap: false,
            held: Vec::new(),
            emitted_codes: 0,
            last_gauge: None,
            pending_gauge: None,
            result: None,
            end: None,
        }
    }
}

#[derive(Default)]
pub(crate) struct PlaySide {
    pub attempt: Option<bmz_arena_proto::AttemptId>,
    pub recs: BTreeMap<Seat, PlayRec>,
    pub my_play: Option<PlayId>,
    pub my_batch: u32,
}

impl PlaySide {
    pub fn reset(&mut self) {
        self.recs.clear();
        self.my_play = None;
        self.my_batch = 0;
    }
}

impl Session {
    // ---------------------------------------------------------------------------------------
    // The local player's data
    // ---------------------------------------------------------------------------------------

    /// The attempt of the local play, when `play_id` is the registered one and it has started.
    fn started_play(&self, play_id: PlayId) -> Option<bmz_arena_proto::AttemptId> {
        let flow = self.local.flow.as_ref()?;
        (flow.step == Step::Started
            && flow.play_id == Some(play_id)
            && self.plays.my_play == Some(play_id))
        .then_some(flow.attempt)
    }

    pub(crate) fn cmd_judges(&mut self, play_id: PlayId, events: Vec<JudgeEvent>) {
        let Some(attempt_id) = self.started_play(play_id) else { return };
        for chunk in events.chunks(JUDGES_PER_MESSAGE) {
            let batch = self.plays.my_batch;
            self.plays.my_batch += 1;
            self.broadcast(PeerMessage::Judges {
                attempt_id,
                play_id,
                batch,
                events: chunk.to_vec(),
            });
        }
    }

    pub(crate) fn cmd_tick(&mut self, tick: Tick) {
        let Some(attempt_id) = self.started_play(tick.play_id) else { return };
        let tick = clean_tick(tick);
        self.broadcast(PeerMessage::Tick { attempt_id, tick });
    }

    pub(crate) fn cmd_play_end(&mut self, play_id: PlayId, reason: PlayEndReason) {
        if self.plays.my_play != Some(play_id) {
            return;
        }
        let Some(flow) = self.local.flow.as_ref().filter(|f| f.play_id == Some(play_id)) else {
            return;
        };
        let (attempt, step, stage) = (flow.attempt, flow.step, flow.stage);
        match step {
            Step::Loading | Step::Held | Step::Released if reason == PlayEndReason::Aborted => {
                self.broadcast(PeerMessage::PlayEnd { attempt_id: attempt, play_id, reason });
                self.report(PeerMessage::StartFailed {
                    attempt_id: attempt,
                    stage,
                    error: bmz_arena_proto::ErrorCode::Interrupted,
                });
                self.set_failed(true);
            }
            Step::Started => {
                self.broadcast(PeerMessage::PlayEnd { attempt_id: attempt, play_id, reason });
                if reason == PlayEndReason::Aborted && !self.is_host() {
                    // A forfeit is sent again until the state shows it.
                    let until = plus(self.now, self.cfg.timeouts.play_resume);
                    self.local.end_resend = Some(EndResend {
                        attempt,
                        play_id,
                        next: plus(self.now, self.cfg.timeouts.resend),
                        until,
                    });
                }
            }
            _ => {}
        }
    }

    pub(crate) fn cmd_result(&mut self, result: PlayResult) {
        let Some(attempt) = self.started_play(result.play_id) else { return };
        let result = clean_result(result);
        self.broadcast(PeerMessage::Result { attempt_id: attempt, result: result.clone() });
        if self.is_host() {
            return;
        }
        let timeouts = &self.cfg.timeouts;
        let (lead, grace, resend) = (
            Duration::from_millis(u64::from(timeouts.lead_ms)),
            timeouts.result_grace,
            timeouts.resend,
        );
        let Some(flow) = self.local.flow.as_ref() else { return };
        let end = Duration::from_micros(u64::try_from(flow.end_time_us.max(0)).unwrap_or(0));
        let base = flow.released_at.unwrap_or(self.now);
        let until = plus(plus(plus(base, lead), end), grace).max(plus(self.now, resend));
        self.local.resend =
            Some(ResultResend { attempt, result, next: plus(self.now, resend), until });
    }

    /// Sends the result again right now when the host's state does not show it.
    pub(crate) fn resend_result_now(&mut self) {
        let Some(resend) = self.local.resend.as_ref() else { return };
        let (attempt, result) = (resend.attempt, resend.result.clone());
        if self.current_attempt() == Some(attempt)
            && self.seat(self.my_seat).is_some_and(|v| v.result.is_none())
        {
            self.broadcast(PeerMessage::Result { attempt_id: attempt, result });
        }
    }

    // ---------------------------------------------------------------------------------------
    // The other seats' data
    // ---------------------------------------------------------------------------------------

    /// A play message of any seat. Every device keeps the plays to show them; the host also
    /// decides by them.
    pub(crate) fn on_play_message(&mut self, from: Seat, message: PeerMessage) {
        self.play_display(from, &message);
        if self.is_host() {
            self.host_on_play(from, &message);
        }
    }

    fn seat_live(&self, seat: Seat) -> bool {
        self.room.phase == Phase::Playing
            || self.seat(seat).is_some_and(|v| v.start == Some(SeatStart::Started))
    }

    fn play_display(&mut self, from: Seat, message: &PeerMessage) {
        let attempt_id = match message {
            PeerMessage::PlayStart { attempt_id, .. }
            | PeerMessage::Judges { attempt_id, .. }
            | PeerMessage::Tick { attempt_id, .. }
            | PeerMessage::PlayEnd { attempt_id, .. }
            | PeerMessage::Result { attempt_id, .. } => *attempt_id,
            _ => return,
        };
        if self.current_attempt() != Some(attempt_id) {
            return;
        }
        let mine = from == self.my_seat;
        let live = self.seat_live(from);
        let now = self.now;
        match message {
            PeerMessage::PlayStart { start, .. } => {
                if self.plays.recs.contains_key(&from) {
                    return;
                }
                if self.seat(from).is_none() || !self.attempt_has_player(from) {
                    return;
                }
                let start = clean_play_start(start.clone());
                self.plays.recs.insert(from, PlayRec::new(&start));
                if !mine {
                    let name = self.seat(from).map(|v| v.name.clone()).unwrap_or_default();
                    self.event(ArenaEvent::OpponentBegin {
                        seat: from,
                        name,
                        total_notes: start.total_notes,
                    });
                }
            }
            PeerMessage::Judges { play_id, batch, events, .. } => {
                let Some(rec) = self.plays.recs.get_mut(&from).filter(|r| r.play_id == *play_id)
                else {
                    return;
                };
                if *batch < rec.next_batch {
                    return;
                }
                // A number far ahead of the last one cannot come from a real play.
                if *batch - rec.next_batch > MAX_BATCH_JUMP {
                    return;
                }
                if *batch > rec.next_batch {
                    rec.gap = true;
                }
                rec.next_batch = batch.saturating_add(1);
                let events = &events[..events.len().min(JUDGES_PER_MESSAGE)];
                for event in events {
                    rec.track.apply(event);
                }
                if mine {
                    return;
                }
                if live && rec.held.is_empty() {
                    self.emit_judges(from, events.to_vec());
                } else if rec.held.len() < MAX_HELD_JUDGES {
                    let room = MAX_HELD_JUDGES - rec.held.len();
                    rec.held.extend_from_slice(&events[..events.len().min(room)]);
                }
            }
            PeerMessage::Tick { tick, .. } => {
                let tick = clean_tick(tick.clone());
                let Some(rec) =
                    self.plays.recs.get_mut(&from).filter(|r| r.play_id == tick.play_id)
                else {
                    return;
                };
                if mine || !live {
                    return;
                }
                let sample = (tick.time_us, tick.gauge, tick.gauge_type);
                if rec
                    .last_gauge
                    .is_none_or(|at| now.saturating_duration_since(at) >= GAUGE_INTERVAL)
                {
                    rec.last_gauge = Some(now);
                    rec.pending_gauge = None;
                    let (time_us, gauge, gauge_type) = sample;
                    self.event(ArenaEvent::OpponentGauge {
                        seat: from,
                        time_us,
                        gauge,
                        gauge_type,
                    });
                } else {
                    rec.pending_gauge = Some(sample);
                }
            }
            PeerMessage::PlayEnd { play_id, reason, .. } => {
                if let Some(rec) = self.plays.recs.get_mut(&from).filter(|r| r.play_id == *play_id)
                {
                    rec.end = Some(*reason);
                }
            }
            PeerMessage::Result { result, .. } => {
                let result = clean_result(result.clone());
                let Some(rec) =
                    self.plays.recs.get_mut(&from).filter(|r| r.play_id == result.play_id)
                else {
                    return;
                };
                if rec.result.is_some() {
                    return;
                }
                let clear = result.clear;
                rec.result = Some(result);
                if !mine {
                    self.event(ArenaEvent::OpponentResult { seat: from, clear });
                }
            }
            _ => {}
        }
    }

    /// Shows judge events of another seat: the advancing ones as codes, all of them as events.
    fn emit_judges(&mut self, seat: Seat, events: Vec<JudgeEvent>) {
        let Some(rec) = self.plays.recs.get_mut(&seat) else { return };
        let codes: Vec<u8> =
            events.iter().filter(|e| e.advances && e.judge <= 4).map(|e| e.judge).collect();
        let start_index = rec.emitted_codes;
        rec.emitted_codes =
            rec.emitted_codes.saturating_add(u32::try_from(codes.len()).unwrap_or(u32::MAX));
        if !codes.is_empty() {
            self.event(ArenaEvent::OpponentJudges { seat, start_index, codes });
        }
        self.event(ArenaEvent::OpponentEvents { seat, events });
    }

    /// Keeps the plays in line with the room: forgets them with the attempt, and shows the held
    /// judges of seats that have started.
    pub(crate) fn play_reconcile(&mut self) {
        let current = self.current_attempt();
        if self.plays.attempt != current {
            self.plays.attempt = current;
            self.plays.reset();
        }
        let over = self.room.attempt.as_ref().is_none_or(|a| a.outcome.is_some());
        if over {
            self.local.resend = None;
            self.local.end_resend = None;
        }
        let seats: Vec<Seat> = self
            .plays
            .recs
            .iter()
            .filter(|(seat, rec)| **seat != self.my_seat && !rec.held.is_empty())
            .map(|(seat, _)| *seat)
            .collect();
        for seat in seats {
            if self.seat_live(seat) {
                let held = self.plays.recs.get_mut(&seat).map(|r| std::mem::take(&mut r.held));
                if let Some(held) = held {
                    self.emit_judges(seat, held);
                }
            }
        }
    }

    // ---------------------------------------------------------------------------------------
    // Deadlines
    // ---------------------------------------------------------------------------------------

    pub(crate) fn play_deadlines(&self) -> Vec<Instant> {
        let mut all: Vec<Instant> = self
            .plays
            .recs
            .values()
            .filter(|rec| rec.pending_gauge.is_some())
            .filter_map(|rec| rec.last_gauge.map(|at| at + GAUGE_INTERVAL))
            .collect();
        all.extend(self.local.resend.as_ref().map(|r| r.next));
        all.extend(self.local.end_resend.as_ref().map(|r| r.next));
        all
    }

    pub(crate) fn play_timers(&mut self) {
        let now = self.now;
        let due: Vec<Seat> = self
            .plays
            .recs
            .iter()
            .filter(|(_, rec)| {
                rec.pending_gauge.is_some()
                    && rec.last_gauge.is_some_and(|at| now >= at + GAUGE_INTERVAL)
            })
            .map(|(seat, _)| *seat)
            .collect();
        for seat in due {
            if let Some(rec) = self.plays.recs.get_mut(&seat)
                && let Some((time_us, gauge, gauge_type)) = rec.pending_gauge.take()
            {
                rec.last_gauge = Some(now);
                self.event(ArenaEvent::OpponentGauge { seat, time_us, gauge, gauge_type });
            }
        }
        self.end_resend_timer();
        self.result_resend_timer();
    }

    fn end_resend_timer(&mut self) {
        let now = self.now;
        let Some(resend) = self.local.end_resend.as_ref() else { return };
        if now < resend.next {
            return;
        }
        let (attempt, play_id, until) = (resend.attempt, resend.play_id, resend.until);
        let shown = self.seat(self.my_seat).is_some_and(|v| v.result.is_some());
        if shown || now >= until || self.current_attempt() != Some(attempt) {
            self.local.end_resend = None;
            if !shown && self.current_attempt() == Some(attempt) {
                self.request_state();
            }
            return;
        }
        let next = plus(now, self.cfg.timeouts.resend);
        if let Some(resend) = self.local.end_resend.as_mut() {
            resend.next = next;
        }
        if !self.reconnecting && !self.mem.awaiting_sync {
            let reason = bmz_arena_proto::PlayEndReason::Aborted;
            self.broadcast(PeerMessage::PlayEnd { attempt_id: attempt, play_id, reason });
        }
    }

    fn result_resend_timer(&mut self) {
        let now = self.now;
        let Some(resend) = self.local.resend.as_ref() else { return };
        if now < resend.next {
            return;
        }
        let (attempt, result, until) = (resend.attempt, resend.result.clone(), resend.until);
        let shown = self.seat(self.my_seat).is_some_and(|v| v.result.is_some());
        if shown || now >= until || self.current_attempt() != Some(attempt) {
            self.local.resend = None;
            // The host did not confirm in time: ask what it decided.
            if !shown && self.current_attempt() == Some(attempt) {
                self.request_state();
            }
            return;
        }
        let next = plus(now, self.cfg.timeouts.resend);
        if let Some(resend) = self.local.resend.as_mut() {
            resend.next = next;
        }
        if !self.reconnecting && !self.mem.awaiting_sync {
            self.broadcast(PeerMessage::Result { attempt_id: attempt, result });
        }
    }

    /// Asks the host for its state (a member only).
    pub(crate) fn request_state(&mut self) {
        if !self.is_host() {
            self.out.push(Output::Send {
                to: Recipient::Seat(self.host_seat),
                message: Box::new(PeerMessage::Sync),
            });
        }
    }
}

impl Session {
    /// Whether the seat is one of the players of the current attempt.
    fn attempt_has_player(&self, seat: Seat) -> bool {
        self.room.attempt.as_ref().is_some_and(|a| a.players.contains(&seat))
    }
}
