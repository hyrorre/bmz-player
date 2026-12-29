//! Replay seek scores every 1 ms tick up to the target. Between replay inputs, most
//! ticks change nothing. This finds the next tick that can, so seek skips the rest and
//! keeps the same scoring state as processing every tick.
use super::*;

pub(super) struct IdleTicks {
    /// Sorted, merged spans where an HCN updates timers and the gauge on every tick.
    busy: Vec<(TimeUs, TimeUs)>,
    /// Sorted times where judge windows change or an HCN crosses an endpoint.
    points: Vec<TimeUs>,
    batch_hcn: bool,
}

impl IdleTicks {
    /// Only full replays without features that act on every tick outside a hold.
    pub fn new(session: &GameSession, batch_hcn: bool) -> Option<Self> {
        let chart = &session.chart;
        let long_mode = |pair: &bmz_chart::model::LongNotePair| {
            pair.mode.unwrap_or(chart.metadata.long_note_mode)
        };
        if session.replay_player.is_none()
            || session.replay_lane_mask.is_some()
            || session.autoplay.is_some()
            || super::input::uses_ordered_inputs(session)
            || super::input::uses_legacy_poll(session)
            || session.comparisons.iter().any(|c| super::input::uses_legacy_poll(&c.session))
            || (!session.comparisons.is_empty()
                && session
                    .replay_player
                    .as_ref()
                    .is_some_and(|p| !p.post_settlement_events.is_empty()))
            || !chart.metadata.free_zones.is_empty()
            || chart.metadata.kaleid.effective.hln
            || session.judge.has_hln(chart)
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
        let mut points: Vec<_> = chart.judge_rank_events.iter().map(|event| event.time).collect();
        if batch_hcn {
            points.extend(spans.iter().flat_map(|&(start, end)| [start, end]));
        }
        points.sort_unstable();
        points.dedup();
        let mut busy: Vec<(TimeUs, TimeUs)> = Vec::with_capacity(spans.len());
        for (start, end) in spans {
            match busy.last_mut() {
                Some((_, last)) if start <= *last => *last = (*last).max(end),
                _ => busy.push((start, end)),
            }
        }
        Some(Self { busy, points, batch_hcn })
    }

    /// The earliest time after `now` at which a scoring tick can change the session,
    /// or `None` while every tick can.
    pub fn next_due(&self, session: &GameSession, now: TimeUs) -> Option<TimeUs> {
        let mut due = self.next_rule_due(session, now)?;
        // The chart and inputs are shared, but miss deadlines, holds and HCN
        // gauge changes can precede the primary rule's next event.
        for comparison in &session.comparisons {
            if comparison.session.scoring_closed_at.is_none() {
                due = due.min(self.next_rule_due(&comparison.session, now)?);
            }
        }
        Some(due)
    }

    fn next_rule_due(&self, session: &GameSession, now: TimeUs) -> Option<TimeUs> {
        // A held key matters only to holds and Mines. Scratch suppression is consulted
        // only by inputs.
        if session.state != PlayState::Playing
            || session.scoring_closed_at.is_some()
            || !session.conditional.pending_inputs.is_empty()
        {
            return None;
        }
        let has_hold = session.lane_hcn_timer.iter().any(Option::is_some)
            || session.judge.core.lanes.iter().any(|lane| lane.active_long.is_some());
        let mut due = if has_hold { self.hcn_due(session, now)? } else { TimeUs(i64::MAX) };
        let span = self.busy.partition_point(|&(_, end)| end < now);
        if let Some(&(start, _)) = self.busy.get(span) {
            if start <= now && !has_hold {
                return None;
            }
            if start > now {
                due = due.min(start);
            }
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
        // Keep the grid tick immediately before an event as well as the event tick.
        Some(if has_hold {
            TimeUs(due.0.saturating_sub(crate::replay::REPLAY_SCORING_STEP_US))
        } else {
            due
        })
    }

    fn hcn_due(&self, session: &GameSession, now: TimeUs) -> Option<TimeUs> {
        if !self.batch_hcn
            || session.chart.metadata.conditional.is_some()
            || session.opponent.independent.is_some()
            || session.last_hcn_gauge_at != Some(now)
        {
            return None;
        }
        let passing = session.judge.hcn_pairs_at(&session.chart, now).filter(|(_, pair)| {
            pair.mode.unwrap_or(session.chart.metadata.long_note_mode) == LongNoteMode::Hcn
                && pair.start_time <= now
                && now < pair.end_time
        });
        let mut covered = [false; LANE_COUNT];
        let mut due = TimeUs(i64::MAX);
        for (index, pair) in passing {
            let lane = pair.lane.index();
            // When two pairs overlap on one lane, the timer can switch pairs.
            if std::mem::replace(&mut covered[lane], true) {
                return None;
            }
            let timer = session.lane_hcn_timer[lane]?;
            let key_held = session.scoring_keyon(lane).is_some();
            let muted = session.lane_hcn_keysound_muted[lane];
            let hold = session.judge.core.lanes[lane].active_long;
            let count = if timer.inclease {
                let hold = hold?;
                if !key_held
                    || muted.is_some()
                    || hold.mode != LongNoteMode::Hcn
                    || hold.pending_release.is_some()
                    || hold.pair_index != index
                {
                    return None;
                }
                timer.passing_count_us
            } else {
                // A released and muted charge has settled its hold and keysound transitions.
                if key_held || hold.is_some() || muted != Some(true) {
                    return None;
                }
                -timer.passing_count_us
            };
            let crossing = crate::judge::hold::INTERVAL_US + 1 - count;
            due = due.min(pair.end_time).min(TimeUs(now.0.saturating_add(crossing)));
        }
        covered
            .iter()
            .enumerate()
            .all(|(lane, &covered)| {
                covered
                    || (session.lane_hcn_timer[lane].is_none()
                        && session.judge.core.lanes[lane].active_long.is_none())
            })
            .then_some(due)
    }
}
