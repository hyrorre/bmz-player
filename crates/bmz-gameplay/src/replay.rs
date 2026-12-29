use bmz_core::input::InputEvent;
use bmz_core::judge::{Judge, TimingSide};
use bmz_core::lane::Lane;
use bmz_core::replay::{ReplayEvent, ReplayScorePosition};
use bmz_core::time::TimeUs;

use crate::judge::model::JudgeAlgorithm;
use crate::judge::window::DxPopJudgeRevision;

#[derive(Debug, Clone, Default)]
pub struct ReplayRecorder {
    pub ready_holds: Vec<bmz_core::replay::ReplayReadyHold>,
    pub events: Vec<ReplayEvent>,
    /// Indices into events followed by post_settlement_events, in delivery order.
    pub late_batch_starts: Vec<usize>,
    /// Late edges delivered while a negative offset still allowed input.
    pub input_grace: Vec<ReplayScorePosition>,
    /// Furthest passive clock reached before early inputs advanced the
    /// judge. Changing the offset cannot reopen an expired window.
    pub previous_passive: Option<TimeUs>,
    /// Only the previous update can grant an allowance to the next batch.
    pub previous_input_delayed: bool,
    /// Inputs delivered to a wider comparison window after primary scoring settled.
    pub post_settlement_events: Vec<ReplayEvent>,
    /// Custom rates that the primary rule ignores but other rules can use on playback.
    pub configured_judge_window_rates: Option<crate::judge::window::JudgeWindowRates>,
}

/// Only a pair of late inputs delivered at the same boundary needs
/// an explicit batch split. The primary event count stays independent.
pub fn valid_late_batch_start(
    events: &[ReplayEvent],
    post_settlement: &[ReplayEvent],
    index: usize,
) -> bool {
    let event = |i: usize| events.get(i).or_else(|| post_settlement.get(i - events.len()));
    let Some(before) = index.checked_sub(1).and_then(event) else { return false };
    let Some(after) = event(index) else { return false };
    after
        .applied_after
        .is_some_and(|at| before.applied_after == Some(at) && before.time <= at && after.time <= at)
}

/// The suffix of an LR2 repoll denotes order. A conventional comparison
/// can already have reached a later fraction of that same millisecond.
pub fn in_delivery_allowance(time: TimeUs, boundary: TimeUs, lr2: bool) -> bool {
    time < boundary || (lr2 && time.0.div_euclid(1000) == boundary.0.div_euclid(1000))
}

impl ReplayRecorder {
    pub fn record(&mut self, input: InputEvent) {
        self.record_after(input, None, false);
    }

    pub(crate) fn record_after(
        &mut self,
        input: InputEvent,
        applied_after: Option<TimeUs>,
        lr2: bool,
    ) {
        self.record_grace(applied_after, lr2);
        self.events.push(Self::event(input, applied_after));
    }

    fn record_grace(&mut self, applied_after: Option<TimeUs>, lr2: bool) {
        if self.previous_input_delayed
            && let Some(time) = self.previous_passive
            && applied_after.is_some_and(|at| in_delivery_allowance(time, at, lr2))
        {
            self.input_grace.push(ReplayScorePosition {
                input_count: self.events.len() + self.post_settlement_events.len(),
                time,
            });
        }
    }

    /// A negative offset can hold the primary clock still over several
    /// deliveries. Keep the split without changing the recorded times.
    pub(crate) fn finish_input_batch(&mut self, start: usize) {
        if valid_late_batch_start(&self.events, &self.post_settlement_events, start) {
            self.late_batch_starts.push(start);
        }
    }

    pub(crate) fn record_post_settlement(
        &mut self,
        input: InputEvent,
        applied_after: Option<TimeUs>,
    ) {
        self.record_grace(applied_after, false);
        self.post_settlement_events.push(Self::event(input, applied_after));
    }

    fn event(input: InputEvent, applied_after: Option<TimeUs>) -> ReplayEvent {
        ReplayEvent {
            applied_after,
            lane: input.lane,
            kind: input.kind,
            time: input.time,
            device_kind: input.device_kind,
            scratch_direction: input.scratch_direction,
        }
    }
}

/// Keep the timestamp used by the judge separate from the hold/passage timeline.
#[derive(Clone, Copy)]
pub(crate) struct TimedInput {
    /// Live display metadata only; never part of the recorded InputEvent.
    pub analog: bool,
    pub input: InputEvent,
    pub applied_after: Option<TimeUs>,
    /// Successive replay deliveries can share a single scoring time.
    pub late_batch: usize,
    /// Only the first edge of a late delivery can settle the previous
    /// update. Its remaining strokes must reach LR2 in the same poll.
    pub continues_late_batch: bool,
    pub passive_before: Option<TimeUs>,
    pub collected_at: Option<std::time::Instant>,
    /// A later note or an earlier delivery in the lane can delay the poll.
    /// Keep the original judgement time in input.time.
    pub poll_due: TimeUs,
    pub auto_note: Option<bmz_core::ids::NoteId>,
}

impl TimedInput {
    pub(crate) fn new(input: InputEvent, processed: Option<TimeUs>) -> Self {
        Self {
            analog: false,
            applied_after: processed.filter(|&at| at >= input.time),
            late_batch: 0,
            continues_late_batch: false,
            passive_before: None,
            poll_due: input.time,
            input,
            collected_at: None,
            auto_note: None,
        }
    }

    /// An LR2 AUTO input for the note of `edge`.
    pub(crate) fn auto(edge: crate::autoplay::AutoEdge) -> Self {
        Self {
            auto_note: Some(edge.note_id),
            poll_due: edge.input.time.max(edge.due),
            ..Self::new(edge.input, None)
        }
    }

    pub(crate) fn order(&self) -> (TimeUs, bool) {
        // Keep recording order for backdated edges delivered after the same boundary.
        (self.delivery_time(), self.applied_after.is_some())
    }

    pub(crate) fn same_input_time(&self, other: &Self) -> bool {
        self.input.time == other.input.time && self.applied_after == other.applied_after
    }

    pub(crate) fn delivery_time(&self) -> TimeUs {
        self.applied_after.unwrap_or(self.input.time).max(self.poll_due)
    }

    pub(crate) fn before_input(&self) -> TimeUs {
        self.applied_after.unwrap_or_else(|| TimeUs(self.input.time.0.saturating_sub(1)))
    }
}

/// Full replay scores on a fixed 1ms chart-time cadence.
pub const REPLAY_SCORING_STEP_US: i64 = 1_000;

/// A press processed by the replay judge, in chart time and on its projected lane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReplayPress {
    pub lane: Lane,
    pub time: TimeUs,
    pub judgement: Option<(Judge, TimingSide)>,
}

#[derive(Debug, Clone, Default)]
pub struct ReplayPlayer {
    pub ready_holds: Vec<bmz_core::replay::ReplayReadyHold>,
    /// Effective playback rule, including any fallback from the slot.
    pub recorded_rule_mode: Option<crate::rule::RuleMode>,
    /// Eligibility is computed from all source rates before course limits
    /// or key-only window projection discard the scratch rates.
    pub recorded_judge_assist: bool,
    pub judge_window_rates: Option<crate::judge::window::JudgeWindowRates>,
    pub configured_judge_window_rates: Option<crate::judge::window::JudgeWindowRates>,
    pub kaleid: Option<bmz_chart::kaleid::KaleidPlayEvidence>,
    pub branch_decisions: Option<Vec<bmz_core::replay::BranchDecision>>,
    /// ED-rian stores one index per block without an evaluation timestamp.
    pub conditional_branches: Option<Vec<usize>>,
    pub events: Vec<ReplayEvent>,
    pub late_batch_starts: Vec<usize>,
    pub input_grace: Vec<ReplayScorePosition>,
    /// Kept outside the primary input count, including at branch boundaries.
    pub post_settlement_events: Vec<ReplayEvent>,
    pub judge_algorithm: Option<JudgeAlgorithm>,
    pub dx_pop_judge_revision: DxPopJudgeRevision,
    /// Preserve BMZ's earlier recovery rounding and FiveKeys EX-HARD / GAUGE_LR2 damage.
    pub legacy_beatoraja_gauge: bool,
    /// LR2 course stages recorded before revision 11 used the LR2oraja class gauges.
    pub legacy_lr2_course_gauge: bool,
    /// The course table and starting gauge of an LR2 course stage, so that the
    /// stage is scored the same way when it is played as a single song.
    pub recorded_lr2_course: Option<(crate::gauge::LegacyCourseType, bmz_core::clear::GaugeType)>,
    /// The gauge auto-shift mode and lower limit of that stage, for scoring it
    /// as an opponent.
    pub recorded_lr2_course_auto_shift:
        Option<(crate::gauge::GaugeAutoShiftMode, bmz_core::clear::GaugeType)>,
    /// Recorded setting for beatoraja ASSIST EASY, including when used as a comparison.
    pub assist_easy_equal_damage: bool,
    /// Older BMZ recordings interpreted BMSON rank indices as percentages.
    pub legacy_bmson_rank: bool,
    /// BMZ before revision 7 used unfiltered DEFEXRANK headers.
    pub legacy_rank_headers: bool,
    /// The source recorded input relative to the chart before the start-note margin.
    pub input_excludes_start_margin: bool,
    pub next_index: usize,
    pub next_post_settlement_index: usize,
    /// Runtime-only chart-time cursor of the next tick to process; never
    /// serialized into the replay file.
    pub next_scoring_time: Option<TimeUs>,
    /// Optional display data for this playback, shared across viewer seeks.
    pub display_presses: Option<std::sync::Arc<[ReplayPress]>>,
    /// Runtime-only scoring and display subset for a practice opponent.
    pub practice_section: Option<std::sync::Arc<crate::session::PracticeReplaySection>>,
}

impl ReplayPlayer {
    /// A split replay can reach a deadline while an accepted input is
    /// still waiting for the following whole tick.
    pub(crate) fn awaiting_input(&self, deadline: i64, include_post: bool) -> bool {
        let next = self.next_index.saturating_add(self.next_post_settlement_index);
        let i = self.input_grace.partition_point(|p| p.input_count < next);
        self.input_grace.get(i).is_some_and(|p| {
            (include_post || p.input_count < self.events.len()) && p.time.0 <= deadline
        })
    }

    pub(crate) fn explicit_finish_at(&self) -> Option<TimeUs> {
        self.kaleid
            .as_ref()
            .filter(|evidence| evidence.finished_early)
            .map(|evidence| evidence.scored_through.unwrap_or(evidence.ended_at))
    }

    /// Use a fixed chart-time cadence for replay misses and HCN integration, so
    /// batching inputs into different audio/render frames cannot change scoring.
    ///
    /// Listing the due ticks does not move the cursor. Each tick is marked by
    /// [`Self::complete_scoring_tick`] only after its processing has finished,
    /// so an interrupted batch never reports unprocessed ticks as scored.
    /// The owner's cutoff can include a recorded stop between regular ticks.
    pub(crate) fn scoring_times_through(
        &self,
        now: TimeUs,
        cutoff: Option<TimeUs>,
    ) -> impl Iterator<Item = TimeUs> + use<> {
        let finish = cutoff.filter(|end| *end <= now);
        let now = finish.unwrap_or(now);
        // READY does not run regular ticks before chart zero.
        let start = self.next_scoring_time.unwrap_or(TimeUs(0));
        let first = (now.0 >= 0 && start <= now).then_some(start);
        let last = finish.filter(|end| {
            if end.0 < 0 {
                // A live press after READY can have a negative judgement time. Preserve
                // that input if play stops before the delayed scoring clock reaches zero.
                self.scored_until().is_none()
                    && self.events.first().is_some_and(|e| e.delivery_time() <= *end)
            } else if let Some(first) = first {
                // Include a recorded stop that falls between regular ticks.
                end.0.rem_euclid(REPLAY_SCORING_STEP_US)
                    != first.0.rem_euclid(REPLAY_SCORING_STEP_US)
            } else {
                self.scored_until().is_none_or(|last| last < *end)
            }
        });
        std::iter::successors(first, move |time| {
            time.0.checked_add(REPLAY_SCORING_STEP_US).map(TimeUs).filter(|time| *time <= now)
        })
        .chain(last)
    }

    pub fn new(events: Vec<ReplayEvent>) -> Self {
        Self { events, ..Self::default() }
    }

    pub fn apply_chart_start_margin(&mut self, margin: TimeUs) {
        if self.input_excludes_start_margin {
            for position in &mut self.input_grace {
                position.time.0 = position.time.0.saturating_add(margin.0);
            }
            for event in self.events.iter_mut().chain(&mut self.post_settlement_events) {
                event.time.0 = event.time.0.saturating_add(margin.0);
                if let Some(after) = &mut event.applied_after {
                    after.0 = after.0.saturating_add(margin.0);
                }
            }
            self.input_excludes_start_margin = false;
        }
    }
    pub(crate) fn complete_scoring_tick(&mut self, time: TimeUs) {
        self.next_scoring_time = Some(TimeUs(time.0.saturating_add(REPLAY_SCORING_STEP_US)));
    }

    /// The last chart-time tick whose replay inputs, misses and HCN updates
    /// have all been applied. `None` until the first tick completes.
    pub fn scored_until(&self) -> Option<TimeUs> {
        self.next_scoring_time.map(|next| TimeUs(next.0.saturating_sub(REPLAY_SCORING_STEP_US)))
    }
    pub fn poll_until(&mut self, now: TimeUs) -> Vec<InputEvent> {
        self.poll_timed_until(now, usize::MAX).map(|timed| timed.input).collect()
    }

    pub(crate) fn poll_timed_until(
        &mut self,
        now: TimeUs,
        input_limit: usize,
    ) -> impl Iterator<Item = TimedInput> + '_ {
        let end = input_limit.min(self.events.len());
        Self::poll_events_until(
            &self.events[..end],
            &mut self.next_index,
            &self.late_batch_starts,
            &self.input_grace,
            0,
            now,
        )
    }

    pub(crate) fn poll_post_settlement_until(
        &mut self,
        now: TimeUs,
    ) -> impl Iterator<Item = TimedInput> + '_ {
        Self::poll_events_until(
            &self.post_settlement_events,
            &mut self.next_post_settlement_index,
            &self.late_batch_starts,
            &self.input_grace,
            self.events.len(),
            now,
        )
    }

    fn poll_events_until<'a>(
        events: &'a [ReplayEvent],
        next: &mut usize,
        splits: &'a [usize],
        grace: &'a [ReplayScorePosition],
        base: usize,
        now: TimeUs,
    ) -> impl Iterator<Item = TimedInput> + use<'a> {
        let start = base.saturating_add(*next);
        let remaining = events.get(*next..).unwrap_or_default();
        let due = remaining.iter().take_while(|event| event.delivery_time() <= now).count();
        *next += due;
        // The recorded boundary is kept as it is: an LR2 repoll can record a
        // boundary before the edge's own time in that millisecond.
        remaining[..due].iter().enumerate().map(move |(i, event)| TimedInput {
            analog: false,
            input: InputEvent {
                lane: event.lane,
                kind: event.kind,
                time: event.time,
                source: bmz_core::input::InputSource::Replay,
                device_kind: event.device_kind,
                scratch_direction: event.scratch_direction,
            },
            applied_after: event.applied_after,
            continues_late_batch: i > 0
                && event.applied_after.is_some()
                && remaining[i - 1].applied_after == event.applied_after
                && splits.binary_search(&(start + i)).is_err(),
            passive_before: grace
                .binary_search_by_key(&(start + i), |p| p.input_count)
                .ok()
                .map(|index| grace[index].time),
            late_batch: if event.applied_after.is_some() {
                splits.partition_point(|&pos| pos <= start + i)
            } else {
                0
            },
            poll_due: event.time,
            collected_at: None,
            auto_note: None,
        })
    }

    pub fn skip_before(&mut self, start_time: TimeUs) {
        // Late inputs can go back in time. Skip only the prefix that polling would consume.
        self.next_index =
            self.events.iter().take_while(|event| event.delivery_time() < start_time).count();
        self.next_post_settlement_index = self
            .post_settlement_events
            .iter()
            .take_while(|event| event.delivery_time() < start_time)
            .count();
        self.next_scoring_time = Some(start_time);
    }
}

#[cfg(test)]
mod tests {
    use bmz_core::input::{InputDeviceKind, InputKind, InputSource, ScratchDirection};
    use bmz_core::lane::Lane;

    use super::*;

    #[test]
    fn explicit_finish_scores_the_last_partial_tick_once() {
        let end = TimeUs(2_500);
        let mut replay = ReplayPlayer {
            kaleid: Some(bmz_chart::kaleid::KaleidPlayEvidence {
                ended_at: end,
                finished_early: true,
                ..Default::default()
            }),
            ..Default::default()
        };

        assert_eq!(
            replay.scoring_times_through(TimeUs(4_000), Some(end)).collect::<Vec<_>>(),
            [TimeUs(0), TimeUs(1_000), TimeUs(2_000), end]
        );
        replay.complete_scoring_tick(end);
        assert_eq!(replay.scoring_times_through(TimeUs(5_000), Some(end)).next(), None);
    }

    #[test]
    fn scoring_cursor_does_not_repeat_ticks_and_resumes_after_seek() {
        let mut replay = ReplayPlayer::default();
        let due = replay.scoring_times_through(TimeUs(2_500), None).collect::<Vec<_>>();
        assert_eq!(due, vec![TimeUs(0), TimeUs(1_000), TimeUs(2_000)]);
        for time in due {
            replay.complete_scoring_tick(time);
        }
        assert_eq!(replay.scoring_times_through(TimeUs(2_999), None).next(), None);
        assert_eq!(
            replay.scoring_times_through(TimeUs(4_000), None).collect::<Vec<_>>(),
            vec![TimeUs(3_000), TimeUs(4_000)]
        );
        replay.skip_before(TimeUs(10_000));
        assert_eq!(replay.scoring_times_through(TimeUs(10_000), None).next(), Some(TimeUs(10_000)));
    }

    #[test]
    fn scored_until_reports_only_completed_ticks() {
        let mut replay = ReplayPlayer::default();
        assert_eq!(replay.scored_until(), None);
        let due = replay.scoring_times_through(TimeUs(1_300_600), None);
        assert_eq!(due.last(), Some(TimeUs(1_300_000)));
        // Listing a batch does not count as processing it.
        assert_eq!(replay.scored_until(), None);
        replay.complete_scoring_tick(TimeUs(0));
        assert_eq!(replay.scored_until(), Some(TimeUs(0)));
        replay.complete_scoring_tick(TimeUs(1_300_000));
        assert_eq!(replay.scored_until(), Some(TimeUs(1_300_000)));
        assert_eq!(replay.scoring_times_through(TimeUs(1_300_600), None).next(), None);
        assert_eq!(
            replay.scoring_times_through(TimeUs(1_301_000), None).next(),
            Some(TimeUs(1_301_000))
        );
    }

    #[test]
    fn recorder_and_player_preserve_scratch_direction() {
        let input = InputEvent {
            lane: Lane::Scratch,
            kind: InputKind::Press,
            time: TimeUs(123_456),
            source: InputSource::Human,
            device_kind: InputDeviceKind::Controller,
            scratch_direction: Some(ScratchDirection::Up),
        };
        let mut recorder = ReplayRecorder::default();
        recorder.record(input);

        assert_eq!(recorder.events[0].scratch_direction, Some(ScratchDirection::Up));

        let mut player = ReplayPlayer::new(recorder.events);
        let replayed = player.poll_until(TimeUs(123_456));
        assert_eq!(replayed.len(), 1);
        assert_eq!(replayed[0].source, InputSource::Replay);
        assert_eq!(replayed[0].scratch_direction, Some(ScratchDirection::Up));
    }

    #[test]
    fn post_settlement_poll_preserves_late_input_boundaries_across_seeks() {
        let mut recorder = ReplayRecorder::default();
        let input = InputEvent {
            lane: Lane::Scratch,
            kind: InputKind::Press,
            time: TimeUs(100),
            source: InputSource::Human,
            device_kind: InputDeviceKind::Controller,
            scratch_direction: Some(ScratchDirection::Up),
        };
        recorder.record_post_settlement(input, Some(TimeUs(200)));
        assert!(recorder.events.is_empty());
        let mut player = ReplayPlayer {
            post_settlement_events: recorder.post_settlement_events,
            input_excludes_start_margin: true,
            ..Default::default()
        };
        player.apply_chart_start_margin(TimeUs(10));
        player.skip_before(TimeUs(211));
        assert_eq!(player.next_post_settlement_index, 1);
        player.skip_before(TimeUs(210));
        assert_eq!(player.poll_post_settlement_until(TimeUs(209)).count(), 0);
        let edge = player.poll_post_settlement_until(TimeUs(210)).next().unwrap();
        assert_eq!(edge.input.time, TimeUs(110));
        assert_eq!(edge.input.source, InputSource::Replay);
        assert_eq!(edge.input.scratch_direction, input.scratch_direction);
        assert_eq!(edge.applied_after, Some(TimeUs(210)));
        assert_eq!(player.next_index, 0);
        assert_eq!(player.poll_post_settlement_until(TimeUs(210)).count(), 0);
    }

    #[test]
    fn player_skip_before_stops_at_first_pending_input_even_without_branch_metadata() {
        let events = [100, 400, 200, 500].map(|time| ReplayEvent {
            time: TimeUs(time),
            lane: Lane::Key1,
            kind: InputKind::Press,
            device_kind: InputDeviceKind::Keyboard,
            scratch_direction: None,
            applied_after: None,
        });
        let mut player = ReplayPlayer::new(events.to_vec());
        player.skip_before(TimeUs(300));
        assert_eq!(player.next_index, 1);
        assert!(player.poll_until(TimeUs(300)).is_empty());
        let due = player.poll_until(TimeUs(400));
        assert_eq!(
            due.iter().map(|event| event.time).collect::<Vec<_>>(),
            [TimeUs(400), TimeUs(200)]
        );
    }

    #[test]
    fn player_skip_before_keeps_boundary_event() {
        let mut player = ReplayPlayer {
            kaleid: None,
            branch_decisions: None,
            events: vec![
                ReplayEvent {
                    applied_after: None,
                    lane: bmz_core::lane::Lane::Key1,
                    kind: InputKind::Press,
                    time: TimeUs(1),
                    device_kind: InputDeviceKind::Keyboard,
                    scratch_direction: None,
                },
                ReplayEvent {
                    applied_after: None,
                    lane: bmz_core::lane::Lane::Key1,
                    kind: InputKind::Release,
                    time: TimeUs(2),
                    device_kind: InputDeviceKind::Keyboard,
                    scratch_direction: None,
                },
            ],
            ..Default::default()
        };

        player.skip_before(TimeUs(2));

        assert_eq!(player.poll_until(TimeUs(2)).len(), 1);
    }
}
