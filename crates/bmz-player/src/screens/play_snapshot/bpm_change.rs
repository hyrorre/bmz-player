use std::sync::OnceLock;

use super::*;
use bmz_audio::clock::{
    MAX_PLAYBACK_RATE_PERCENT, MIN_PLAYBACK_RATE_PERCENT, clamp_playback_rate_percent,
};
use bmz_render::snapshot::{BpmChangePreviewSnapshot, UpcomingBpmChange};

/// Lane-clock time where the previewed BPM × SCROLL changes. STOP is zero.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct BpmChangePoint {
    pub(super) time: TimeUs,
    pub(super) from_bpm: f64,
    pub(super) to_bpm: f64,
}

/// Preview points of one chart. Refs 19061/19062 round the BPM after applying the
/// playback rate, so which changes smaller than one are shown depends on the rate.
/// Each rate's points are selected the first time that rate is used: a rate change
/// costs one linear pass, and every frame stays a binary search.
#[derive(Debug, Clone)]
pub(super) struct BpmChangePreviewPoints {
    candidates: Arc<[PreviewCandidate]>,
    /// Indexed by the clamped rate minus the minimum rate. A single entry serves every
    /// rate when no candidate depends on the rate.
    by_rate: Arc<[OnceLock<Box<[BpmChangePoint]>>]>,
}

impl BpmChangePreviewPoints {
    fn new(candidates: Vec<PreviewCandidate>) -> Self {
        let rates = if candidates.iter().any(|candidate| candidate.gradual) {
            usize::from(MAX_PLAYBACK_RATE_PERCENT - MIN_PLAYBACK_RATE_PERCENT) + 1
        } else {
            1
        };
        Self {
            candidates: candidates.into(),
            by_rate: (0..rates).map(|_| OnceLock::new()).collect(),
        }
    }

    /// Points shown at `playback_rate_percent`, in time order.
    pub(super) fn at_rate(&self, playback_rate_percent: u16) -> &[BpmChangePoint] {
        let rate = clamp_playback_rate_percent(playback_rate_percent);
        let slot =
            if self.by_rate.len() == 1 { 0 } else { usize::from(rate - MIN_PLAYBACK_RATE_PERCENT) };
        self.by_rate[slot].get_or_init(|| {
            self.candidates
                .iter()
                .filter(|candidate| candidate.is_shown_at(rate))
                .map(|candidate| candidate.point)
                .collect()
        })
    }
}

#[derive(Debug, Clone, Copy)]
struct PreviewCandidate {
    point: BpmChangePoint,
    /// A change smaller than one in a qualifying run, shown only at rates where the
    /// displayed BPM changes.
    gradual: bool,
}

impl PreviewCandidate {
    fn is_shown_at(self, playback_rate_percent: u16) -> bool {
        !self.gradual
            || displayed_bpm(self.point.from_bpm, playback_rate_percent)
                != displayed_bpm(self.point.to_bpm, playback_rate_percent)
    }
}

/// The integer refs 19061/19062 show: the playback rate is applied before rounding.
fn displayed_bpm(bpm: f64, playback_rate_percent: u16) -> i64 {
    bmz_core::freq::bpm_at_playback_rate(bpm, playback_rate_percent).round() as i64
}

/// One lane-clock instant after all simultaneous updates are applied.
#[derive(Debug, Clone, Copy)]
struct EffectiveChange {
    point: BpmChangePoint,
    /// STOP edges and non-finite values use only the step threshold and split gradual runs.
    isolated: bool,
}

impl EffectiveChange {
    fn delta(self) -> f64 {
        self.point.to_bpm - self.point.from_bpm
    }

    fn is_step(self) -> bool {
        self.point.from_bpm.is_finite()
            && self.point.to_bpm.is_finite()
            && self.delta().abs() >= 1.0
    }

    /// `Some(rising)` for a change smaller than one that can join a gradual run.
    fn gradual_direction(self) -> Option<bool> {
        let delta = self.delta();
        (!self.isolated && delta != 0.0 && delta.abs() < 1.0).then_some(delta > 0.0)
    }
}

#[derive(Debug, Clone, Copy)]
enum PreviewEvent {
    Bpm(f64),
    Scroll(f64),
    StopStart,
    StopEnd,
}

/// Merge changes on the same lane clock used by rendering. Timing-map gaps
/// between STOP markers and following segments are the actual stopped intervals.
pub(super) fn build_bpm_change_points(chart: &PlayableChart) -> BpmChangePreviewPoints {
    let timing_map =
        TimingMap::from_chart_timing_events(chart.metadata.initial_bpm, &chart.timing_events);
    let mut events = Vec::new();
    for segment in &timing_map.segments {
        events.push((segment.start_time, PreviewEvent::Bpm(segment.bpm)));
    }
    for pair in timing_map.segments.windows(2) {
        let start = pair[0].end_time;
        let end = pair[1].start_time;
        if start < end {
            events.push((start, PreviewEvent::StopStart));
            events.push((end, PreviewEvent::StopEnd));
        }
    }
    for event in &chart.scroll_events {
        // Use the imported time even when several positions share a tick across a STOP.
        // Legacy hand-built events may only specify an integer tick.
        let time = if event.time == TimeUs(0) && event.sub_tick == 0 && event.tick.0 != 0 {
            timing_map.tick_to_time(event.tick)
        } else {
            event.time
        };
        events.push((time, PreviewEvent::Scroll(event.factor)));
    }
    events.sort_by_key(|(time, _)| *time);

    let mut changes = Vec::new();
    let mut bpm = timing_map.initial_bpm.max(1.0);
    let mut scroll = 1.0;
    let mut stops = 0usize;
    let effective_bpm = |bpm: f64, scroll: f64, stops: usize| {
        if stops > 0 { 0.0 } else { bpm * scroll }
    };
    let mut index = 0;
    while let Some(&(time, _)) = events.get(index) {
        let from_bpm = effective_bpm(bpm, scroll, stops);
        let mut stop_edge = false;
        // Compare the state before and after all simultaneous events, including
        // adjacent STOP end/start pairs and BPM/SCROLL changes that cancel out.
        while let Some(&(event_time, event)) = events.get(index) {
            if event_time != time {
                break;
            }
            match event {
                PreviewEvent::Bpm(value) => bpm = value,
                PreviewEvent::Scroll(value) => scroll = value,
                PreviewEvent::StopStart => {
                    stops = stops.saturating_add(1);
                    stop_edge = true;
                }
                PreviewEvent::StopEnd => {
                    stops = stops.saturating_sub(1);
                    stop_edge = true;
                }
            }
            index += 1;
        }
        let to_bpm = effective_bpm(bpm, scroll, stops);
        let isolated = stop_edge || !from_bpm.is_finite() || !to_bpm.is_finite();
        // A change that cancels out on the same instant neither previews nor splits a run.
        if isolated || to_bpm != from_bpm {
            changes.push(EffectiveChange {
                point: BpmChangePoint { time, from_bpm, to_bpm },
                isolated,
            });
        }
    }
    BpmChangePreviewPoints::new(preview_candidates(&changes))
}

/// A change of at least one is always previewed. A smaller change is a candidate when the
/// run of smaller changes in the same direction it belongs to moves by at least one in
/// total at 1.0x, and is shown at rates where its displayed BPM changes. Cancelling
/// jitter stays hidden while a gradual ramp shows each displayed step. One linear pass.
fn preview_candidates(changes: &[EffectiveChange]) -> Vec<PreviewCandidate> {
    let mut candidates = Vec::new();
    let mut index = 0;
    while let Some(&change) = changes.get(index) {
        let Some(rising) = change.gradual_direction() else {
            if change.is_step() {
                candidates.push(PreviewCandidate { point: change.point, gradual: false });
            }
            index += 1;
            continue;
        };
        let run_len = changes[index..]
            .iter()
            .take_while(|next| next.gradual_direction() == Some(rising))
            .count();
        let run = &changes[index..index + run_len];
        let total = run[run_len - 1].point.to_bpm - change.point.from_bpm;
        if total.abs() >= 1.0 {
            candidates.extend(
                run.iter().map(|step| PreviewCandidate { point: step.point, gradual: true }),
            );
        }
        index += run_len;
    }
    candidates
}

/// `lane_now` is the visual-offset lane clock used for `now_bpm`. The points and
/// durations follow the playback rate.
pub(super) fn bpm_change_preview(
    points: &BpmChangePreviewPoints,
    lane_now: TimeUs,
    playback_rate_percent: u16,
) -> BpmChangePreviewSnapshot {
    let points = points.at_rate(playback_rate_percent);
    let rate = i64::from(clamp_playback_rate_percent(playback_rate_percent));
    let real_ms = |chart_us: i64| {
        (chart_us.saturating_mul(100) / rate / 1_000).clamp(0, i64::from(i32::MAX)) as i32
    };
    let index = points.partition_point(|point| point.time <= lane_now);
    BpmChangePreviewSnapshot {
        next: points.get(index).map(|point| UpcomingBpmChange {
            remaining_ms: real_ms(point.time.0.saturating_sub(lane_now.0)),
            from_bpm: point.from_bpm,
            to_bpm: point.to_bpm,
        }),
        since_last_change_ms: index
            .checked_sub(1)
            .map(|last| real_ms(lane_now.0.saturating_sub(points[last].time.0))),
    }
}
