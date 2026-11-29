//! Replay seek scores every 1 ms tick up to the target. Between replay inputs, most
//! ticks change nothing. This finds the next tick that can, so seek skips the rest and
//! keeps the same scoring state as processing every tick.
use super::*;

pub(super) struct IdleTicks {
    /// Sorted, merged spans where an HCN updates timers and the gauge on every tick.
    busy: Vec<(TimeUs, TimeUs)>,
    /// Sorted times where judge windows change.
    points: Vec<TimeUs>,
}

impl IdleTicks {
    /// Only full replays without features that act on every tick outside a hold.
    pub fn new(session: &GameSession) -> Option<Self> {
        let chart = &session.chart;
        let long_mode = |pair: &bmz_chart::model::LongNotePair| {
            pair.mode.unwrap_or(chart.metadata.long_note_mode)
        };
        if session.replay_player.is_none()
            || session.replay_lane_mask.is_some()
            || session.autoplay.is_some()
            || super::input::uses_ordered_inputs(session)
            || !chart.metadata.free_zones.is_empty()
            || chart.metadata.kaleid.effective.hln
            || chart.long_notes.iter().any(|pair| long_mode(pair) == LongNoteMode::Hln)
        {
            return None;
        }
        let mut spans: Vec<_> = chart
            .long_notes
            .iter()
            .filter(|pair| long_mode(pair) == LongNoteMode::Hcn)
            .map(|pair| (pair.start_time, pair.end_time))
            .collect();
        spans.sort_unstable();
        let mut busy: Vec<(TimeUs, TimeUs)> = Vec::with_capacity(spans.len());
        for (start, end) in spans {
            match busy.last_mut() {
                Some((_, last)) if start <= *last => *last = (*last).max(end),
                _ => busy.push((start, end)),
            }
        }
        let mut points: Vec<_> = chart.judge_rank_events.iter().map(|event| event.time).collect();
        points.sort_unstable();
        Some(Self { busy, points })
    }

    /// The earliest time after `now` at which a scoring tick can change the session,
    /// or `None` while every tick can.
    pub fn next_due(&self, session: &GameSession, now: TimeUs) -> Option<TimeUs> {
        // A held key matters only to holds and Mines. Holds keep every tick. Mines are a
        // deadline below. Scratch suppression is consulted only by inputs.
        if session.state != PlayState::Playing
            || session.scoring_closed_at.is_some()
            || !session.conditional.pending_inputs.is_empty()
            || session.lane_hcn_timer.iter().any(Option::is_some)
            || session.judge.lanes.iter().any(|lane| lane.active_long.is_some())
        {
            return None;
        }
        let mut due = TimeUs(i64::MAX);
        let span = self.busy.partition_point(|&(_, end)| end < now);
        if let Some(&(start, _)) = self.busy.get(span) {
            if start <= now {
                return None;
            }
            due = due.min(start);
        }
        if let Some(&point) = self.points.get(self.points.partition_point(|&time| time <= now)) {
            due = due.min(point);
        }
        let replay = session.replay_player.as_ref()?;
        if let Some(event) = replay.events.get(replay.next_index) {
            due = due.min(event.delivery_time());
        }
        if let Some(miss) = session.judge.next_miss_due(&session.chart) {
            due = due.min(miss);
        }
        if let Some(mine) =
            session.judge.next_held_mine_due(&session.chart, &session.lane_keyon_started_at)
        {
            due = due.min(mine);
        }
        Some(due)
    }
}
