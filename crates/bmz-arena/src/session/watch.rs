//! What the local player is shown of the other seats' plays: their judge sequence, gauge and
//! result. It belongs to one attempt; letting the attempt go ends every display that began.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use bmz_arena_proto::{
    JudgeEvent, PlayEndReason, PlayId, PlayResult, PlayStart, Seat, SeatResult, Tick,
};

use super::decide::result_fits;
use super::plus;
use crate::api::ArenaEvent;
use crate::clean::{JUDGES_PER_MESSAGE, MAX_HELD_JUDGES, clean_play_start, clean_tick};

/// Most batches that may be missing between two received `Judges`.
const MAX_BATCH_JUMP: u32 = 1024;

/// Spacing of the gauge samples shown to the local player.
const GAUGE_INTERVAL: Duration = Duration::from_millis(100);

struct Shown {
    play_id: PlayId,
    /// The notes of the play (as cleaned), against which a result is checked.
    total_notes: u32,
    next_batch: u32,
    held: Vec<JudgeEvent>,
    emitted_codes: u32,
    last_gauge: Option<Instant>,
    pending_gauge: Option<(i64, f32, Option<String>)>,
    result_shown: bool,
    /// The seat quit this play: the room takes no result of it, so neither does the display.
    quit: bool,
}

#[derive(Default)]
pub(crate) struct Watch {
    seats: BTreeMap<Seat, Shown>,
}

fn emit_judges(shown: &mut Shown, seat: Seat, events: Vec<JudgeEvent>, out: &mut Vec<ArenaEvent>) {
    let codes: Vec<u8> =
        events.iter().filter(|e| e.advances && e.judge <= 4).map(|e| e.judge).collect();
    let start_index = shown.emitted_codes;
    shown.emitted_codes =
        shown.emitted_codes.saturating_add(u32::try_from(codes.len()).unwrap_or(u32::MAX));
    if !codes.is_empty() {
        out.push(ArenaEvent::OpponentJudges { seat, start_index, codes });
    }
    out.push(ArenaEvent::OpponentEvents { seat, events });
}

impl Watch {
    pub fn play_start(
        &mut self,
        seat: Seat,
        name: String,
        start: PlayStart,
        out: &mut Vec<ArenaEvent>,
    ) {
        if self.seats.contains_key(&seat) {
            return;
        }
        let start = clean_play_start(start);
        self.seats.insert(
            seat,
            Shown {
                play_id: start.play_id,
                total_notes: start.total_notes,
                next_batch: 0,
                held: Vec::new(),
                emitted_codes: 0,
                last_gauge: None,
                pending_gauge: None,
                result_shown: false,
                quit: false,
            },
        );
        out.push(ArenaEvent::OpponentBegin { seat, name, total_notes: start.total_notes });
    }

    pub fn judges(
        &mut self,
        seat: Seat,
        play_id: PlayId,
        batch: u32,
        events: &[JudgeEvent],
        live: bool,
        out: &mut Vec<ArenaEvent>,
    ) {
        let Some(shown) = self.seats.get_mut(&seat).filter(|s| s.play_id == play_id) else {
            return;
        };
        if batch < shown.next_batch || batch - shown.next_batch > MAX_BATCH_JUMP {
            return;
        }
        shown.next_batch = batch.saturating_add(1);
        let events = &events[..events.len().min(JUDGES_PER_MESSAGE)];
        if live && shown.held.is_empty() {
            emit_judges(shown, seat, events.to_vec(), out);
        } else if shown.held.len() < MAX_HELD_JUDGES {
            let room = MAX_HELD_JUDGES - shown.held.len();
            shown.held.extend_from_slice(&events[..events.len().min(room)]);
        }
    }

    pub fn tick(
        &mut self,
        seat: Seat,
        tick: Tick,
        live: bool,
        now: Instant,
        out: &mut Vec<ArenaEvent>,
    ) {
        let tick = clean_tick(tick);
        let Some(shown) = self.seats.get_mut(&seat).filter(|s| s.play_id == tick.play_id) else {
            return;
        };
        if !live {
            return;
        }
        let sample = (tick.time_us, tick.gauge, tick.gauge_type);
        if shown.last_gauge.is_none_or(|at| now.saturating_duration_since(at) >= GAUGE_INTERVAL) {
            shown.last_gauge = Some(now);
            shown.pending_gauge = None;
            let (time_us, gauge, gauge_type) = sample;
            out.push(ArenaEvent::OpponentGauge { seat, time_us, gauge, gauge_type });
        } else {
            shown.pending_gauge = Some(sample);
        }
    }

    pub fn result(&mut self, seat: Seat, result: PlayResult, out: &mut Vec<ArenaEvent>) {
        let Some(shown) = self.seats.get_mut(&seat) else {
            return;
        };
        // A value out of range is a result that did not arrive: it neither shows nor uses up the
        // one showing (Review 4, point 6).
        if !result_fits(&result, shown.play_id, shown.total_notes) {
            return;
        }
        if shown.result_shown || shown.quit {
            return;
        }
        shown.result_shown = true;
        out.push(ArenaEvent::OpponentResult { seat, clear: result.clear });
    }

    /// A seat ended its play. Quitting by hand is a forfeit: the room takes no result after it,
    /// so the display takes none either (Review 4, point 6).
    pub fn play_end(&mut self, seat: Seat, play_id: PlayId, reason: PlayEndReason) {
        if reason == PlayEndReason::Aborted
            && let Some(shown) = self.seats.get_mut(&seat).filter(|s| s.play_id == play_id)
            && !shown.result_shown
        {
            shown.quit = true;
        }
    }

    /// Shows the judges held for the seats that have started.
    pub fn release_live(&mut self, live: &dyn Fn(Seat) -> bool, out: &mut Vec<ArenaEvent>) {
        for (seat, shown) in &mut self.seats {
            if !shown.held.is_empty() && live(*seat) {
                let held = std::mem::take(&mut shown.held);
                emit_judges(shown, *seat, held, out);
            }
        }
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        self.seats
            .values()
            .filter(|s| s.pending_gauge.is_some())
            .filter_map(|s| s.last_gauge.map(|at| plus(at, GAUGE_INTERVAL)))
            .min()
    }

    pub fn on_time(&mut self, now: Instant, out: &mut Vec<ArenaEvent>) {
        for (seat, shown) in &mut self.seats {
            if shown.pending_gauge.is_some()
                && shown.last_gauge.is_some_and(|at| now >= plus(at, GAUGE_INTERVAL))
                && let Some((time_us, gauge, gauge_type)) = shown.pending_gauge.take()
            {
                shown.last_gauge = Some(now);
                out.push(ArenaEvent::OpponentGauge { seat: *seat, time_us, gauge, gauge_type });
            }
        }
    }

    /// The attempt is let go: every display that began ends. A display that was never given its
    /// seat's lamp (the result was lost to the link, or to this device's own cut) gets the one the
    /// room has for that play first, so each `OpponentBegin` with a valid lamp has exactly one
    /// `OpponentResult` before its `OpponentEnd`. A seat that forfeited has no lamp.
    ///
    /// The exception is a device that could not start its own play: it lets the attempt go at
    /// that point (it was cut before `ReleaseStart`, or did not answer `PlayStarted` in time),
    /// and when the room had no lamp by then its display ends without one. The lamp is in the
    /// `RoundFinished.results[].clear` that comes later (Review 5, point 5).
    pub fn end(&mut self, lamps: &[(Seat, SeatResult)], out: &mut Vec<ArenaEvent>) {
        for (seat, shown) in std::mem::take(&mut self.seats) {
            if !shown.result_shown
                && let Some(clear) = lamps
                    .iter()
                    .find(|(s, r)| *s == seat && r.play_id == shown.play_id && !r.forfeited)
                    .and_then(|(_, r)| r.clear)
            {
                out.push(ArenaEvent::OpponentResult { seat, clear });
            }
            out.push(ArenaEvent::OpponentEnd { seat });
        }
    }
}
