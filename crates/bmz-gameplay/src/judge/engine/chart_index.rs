use super::*;
use bmz_chart::model::LongNotePair;
use bmz_chart::timing::{TickTimePoint, TimingMap};
use std::sync::Arc;

/// Own the immutable chart so pointer identity cannot be recycled. A different
/// chart (including Arc::make_mut edits) safely uses the uncached path.
#[derive(Debug)]
pub struct ChartIndex {
    chart: Arc<PlayableChart>,
    timing_map: Arc<TimingMap>,
    note_count: usize,
    notes: HashMap<NoteId, (usize, usize)>,
    long_starts: HashMap<NoteId, usize>,
    hcn: Vec<usize>,
    dummy_longs: Vec<bool>,
    hcn_prefix_end: Vec<TimeUs>,
    hcn_sorted: bool,
    has_hcn: bool,
    last_hln_end: Option<TimeUs>,
    result_end_time: TimeUs,
    has_mines: bool,
}

impl ChartIndex {
    /// Build during loading, after transforms and before timed input.
    pub fn new(chart: Arc<PlayableChart>) -> Self {
        let mut long_starts = HashMap::with_capacity(chart.long_notes.len());
        for (index, pair) in chart.long_notes.iter().enumerate() {
            long_starts.entry(pair.start_note_id).or_insert(index);
        }
        let count = chart.lane_notes.iter().map(Vec::len).sum();
        let mut notes = HashMap::with_capacity(count);
        for (lane, events) in chart.lane_notes.iter().enumerate() {
            for (offset, note) in events.iter().enumerate() {
                notes.entry(note.id).or_insert((lane, offset));
            }
        }
        let mut has_hcn = false;
        let mut last_hln_end = None;
        let hcn: Vec<_> = chart
            .long_notes
            .iter()
            .enumerate()
            .filter_map(|(i, pair)| {
                let mode = pair.mode.unwrap_or(chart.metadata.long_note_mode);
                has_hcn |= mode == LongNoteMode::Hcn;
                if mode == LongNoteMode::Hln {
                    last_hln_end = last_hln_end.max(Some(pair.end_time));
                }
                matches!(mode, LongNoteMode::Hcn | LongNoteMode::Hln).then_some(i)
            })
            .collect();
        let hcn_sorted = hcn.windows(2).all(|pair| {
            chart.long_notes[pair[0]].start_time <= chart.long_notes[pair[1]].start_time
        });
        let dummy_longs = if hcn.is_empty() { Vec::new() } else { chart.dummy_long_flags() };
        let mut end = TimeUs(i64::MIN);
        let hcn_prefix_end = hcn
            .iter()
            .map(|&i| {
                end = end.max(chart.long_notes[i].end_time);
                end
            })
            .collect();
        let result_end_time = result_end_time(&chart);
        let has_mines = contains_mines(&chart);
        let timing_map = Arc::new(TimingMap::from_chart_timing_events(
            chart.metadata.initial_bpm,
            &chart.timing_events,
        ));
        Self {
            chart,
            timing_map,
            note_count: count,
            notes,
            long_starts,
            hcn,
            dummy_longs,
            hcn_prefix_end,
            hcn_sorted,
            has_hcn,
            last_hln_end,
            result_end_time,
            has_mines,
        }
    }

    pub fn matches(&self, chart: &PlayableChart) -> bool {
        std::ptr::eq(self.chart.as_ref(), chart)
    }

    pub fn timing_map(&self) -> &Arc<TimingMap> {
        &self.timing_map
    }

    #[cfg(test)]
    pub(crate) fn without_dummy_long_index(mut self) -> Self {
        self.dummy_longs.clear();
        self
    }
}

#[derive(Clone, Copy)]
pub(super) struct LongHead<'a> {
    pub index: usize,
    pub pair: &'a LongNotePair,
    pub mode: LongNoteMode,
}

impl<'a> LongHead<'a> {
    pub fn at(chart: &'a PlayableChart, index: usize) -> Self {
        let pair = &chart.long_notes[index];
        Self { index, pair, mode: pair.mode.unwrap_or(chart.metadata.long_note_mode) }
    }

    pub fn find(chart: &'a PlayableChart, cache: Option<&ChartIndex>, id: NoteId) -> Option<Self> {
        let index = if let Some(cache) = cache.filter(|c| c.matches(chart)) {
            *cache.long_starts.get(&id)?
        } else {
            chart.long_notes.iter().position(|pair| pair.start_note_id == id)?
        };
        Some(Self::at(chart, index))
    }

    pub fn charge(self) -> bool {
        matches!(self.mode, LongNoteMode::Cn | LongNoteMode::Hcn)
    }
}

impl JudgeEngine {
    pub fn with_chart_index(self, chart: Arc<PlayableChart>) -> Self {
        self.with_shared_chart_index(Arc::new(ChartIndex::new(chart)))
    }

    pub fn with_shared_chart_index(mut self, index: Arc<ChartIndex>) -> Self {
        self.core
            .judged_notes
            .reserve(index.note_count.saturating_sub(self.core.judged_notes.len()));
        self.core.chart_index = Some(index);
        self
    }

    pub fn chart_index(&self) -> Option<&Arc<ChartIndex>> {
        self.core.chart_index.as_ref()
    }

    /// Branches replace the chart Arc. Reuse the primary's new index unless
    /// this judge preserved a different history or needed a lane copy.
    pub(crate) fn index_branch(
        &mut self,
        chart: &Arc<PlayableChart>,
        shared: Option<&Arc<ChartIndex>>,
    ) -> Arc<ChartIndex> {
        if let Some(index) = self.chart_index().filter(|index| index.matches(chart)) {
            return index.clone();
        }
        let index = shared
            .filter(|index| index.matches(chart))
            .cloned()
            .unwrap_or_else(|| Arc::new(ChartIndex::new(chart.clone())));
        self.core.chart_index = Some(index.clone());
        index
    }

    /// Conventional judges need the performed lanes in time order. OpenLR2
    /// can reverse sub-millisecond ties or keep 2P objects in a 7K branch.
    pub(crate) fn prepare_comparison_lanes(&mut self, chart: &mut Arc<PlayableChart>) {
        if self.is_legacy() || chart.metadata.legacy_note_ms.is_none() {
            return;
        }
        let lanes = chart.layout_key_mode().active_lanes();
        // HLN and FREE ZONE advance independently of the lane cursors. Omit
        // inactive objects from their lists as well as from the denominator.
        let inactive = Lane::ALL
            .iter()
            .any(|lane| !chart.notes_for_lane(*lane).is_empty() && !lanes.contains(lane))
            || chart.long_notes.iter().any(|pair| !lanes.contains(&pair.lane))
            || chart.metadata.free_zones.iter().any(|zone| !lanes.contains(&zone.lane));
        if inactive {
            let copy = Arc::make_mut(chart);
            for lane in Lane::ALL {
                if !lanes.contains(&lane) {
                    copy.lane_notes[lane.index()].clear();
                }
            }
            copy.long_notes.retain(|pair| lanes.contains(&pair.lane));
            copy.metadata.free_zones.retain(|zone| lanes.contains(&zone.lane));
        }
        let mut changed = inactive;
        for &lane in lanes {
            if !chart.notes_for_lane(lane).is_sorted_by_key(|note| note.time) {
                // Leave the primary's lane order intact and preserve ties.
                Arc::make_mut(chart).lane_notes[lane.index()].sort_by_key(|note| note.time);
                changed = true;
            }
        }
        if changed {
            self.core.chart_index = Some(Arc::new(ChartIndex::new(Arc::clone(chart))));
        }
    }

    fn matching_index(&self, chart: &PlayableChart) -> Option<&ChartIndex> {
        self.core.chart_index.as_deref().filter(|index| index.matches(chart))
    }

    pub(crate) fn is_dummy_long(
        &self,
        chart: &PlayableChart,
        index: usize,
        pair: &LongNotePair,
    ) -> bool {
        self.matching_index(chart)
            .and_then(|chart_index| chart_index.dummy_longs.get(index).copied())
            .unwrap_or_else(|| chart.is_dummy_long(pair))
    }

    pub(crate) fn has_mines(&self, chart: &PlayableChart) -> bool {
        self.matching_index(chart).map_or_else(|| contains_mines(chart), |index| index.has_mines)
    }

    pub(crate) fn has_hln(&self, chart: &PlayableChart) -> bool {
        self.matching_index(chart).map_or_else(
            || {
                chart
                    .long_notes
                    .iter()
                    .any(|p| p.mode.unwrap_or(chart.metadata.long_note_mode) == LongNoteMode::Hln)
            },
            |index| index.last_hln_end.is_some(),
        )
    }

    pub(crate) fn has_hln_after(&self, chart: &PlayableChart, now: TimeUs) -> bool {
        self.matching_index(chart).map_or_else(
            || {
                chart.long_notes.iter().any(|p| {
                    p.mode.unwrap_or(chart.metadata.long_note_mode) == LongNoteMode::Hln
                        && p.end_time > now
                })
            },
            |index| index.last_hln_end.is_some_and(|end| end > now),
        )
    }

    pub(crate) fn has_hcn(&self, chart: &PlayableChart) -> bool {
        self.matching_index(chart).map_or_else(
            || {
                chart
                    .long_notes
                    .iter()
                    .any(|p| p.mode.unwrap_or(chart.metadata.long_note_mode) == LongNoteMode::Hcn)
            },
            |index| index.has_hcn,
        )
    }

    /// Last event that can affect scoring or gauges. Invisible notes only change keysounds.
    /// Keep the presentation end separately, and retain its fallback for unscored charts.
    pub(crate) fn result_end_time(&self, chart: &PlayableChart) -> TimeUs {
        self.matching_index(chart)
            .map_or_else(|| result_end_time(chart), |index| index.result_end_time)
    }

    pub(crate) fn bpm_reflections<'a>(
        &'a self,
        chart: &PlayableChart,
    ) -> std::borrow::Cow<'a, [TickTimePoint]> {
        match self.matching_index(chart) {
            Some(index) => std::borrow::Cow::Borrowed(index.timing_map.bpm_reflections()),
            None => std::borrow::Cow::Owned(chart_reflections(chart)),
        }
    }

    pub fn note_by_id<'a>(&self, chart: &'a PlayableChart, id: NoteId) -> Option<&'a NoteEvent> {
        self.core.note_by_id(chart, id)
    }

    pub(crate) fn hcn_pairs_at<'a>(
        &'a self,
        chart: &'a PlayableChart,
        now: TimeUs,
    ) -> impl Iterator<Item = (usize, &'a LongNotePair)> + 'a {
        self.hcn_pairs_between(chart, now, now)
    }

    pub(crate) fn hold_timer_pairs_at<'a>(
        &'a self,
        chart: &'a PlayableChart,
        now: TimeUs,
    ) -> impl Iterator<Item = (usize, &'a LongNotePair)> + 'a {
        // A captured HLN can already drive its skin timer before its chart head.
        let through = self.core.hln.latest_captured_head.map_or(now, |head| now.max(head));
        self.hcn_pairs_between(chart, now, through)
    }

    /// Keep discrete judgements and mine damage in order with hold recovery, including
    /// when one owner update spans a whole HCN. Only inspect nearby notes on each lane.
    pub(crate) fn append_hcn_boundaries(
        &self,
        chart: &PlayableChart,
        previous: TimeUs,
        now: TimeUs,
        points: &mut Vec<TimeUs>,
    ) {
        if now <= previous {
            return;
        }
        let mut add = |at: TimeUs| {
            if previous < at && at < now {
                points.push(at);
            }
        };
        let mut passing = false;
        for (_, pair) in self.hcn_pairs_between(chart, previous, now) {
            if pair.mode.unwrap_or(chart.metadata.long_note_mode) == LongNoteMode::Hcn
                && pair.end_time > previous
                && pair.start_time <= now
            {
                passing = true;
                add(pair.start_time);
                add(pair.end_time);
            }
        }
        if !passing {
            return;
        }
        self.append_passage_boundaries(chart, previous, now, points);
    }

    /// Discrete events that can change the gauge when no more input arrives.
    pub(crate) fn append_passage_boundaries(
        &self,
        chart: &PlayableChart,
        previous: TimeUs,
        now: TimeUs,
        points: &mut Vec<TimeUs>,
    ) {
        let mut add = |at: TimeUs| {
            if previous < at && at < now {
                points.push(at);
            }
        };
        for &lane in chart.layout_key_mode().active_lanes() {
            let notes = chart.notes_for_lane(lane);
            if notes.is_empty() {
                continue;
            }
            let scratch = self.core.scratch_lane_mask[lane.index()];
            let windows = press_window(self.core.window_set, scratch);
            let first = notes.partition_point(|n| note_expired(previous, n.time, windows));
            for note in notes[first..].iter().take_while(|n| n.time <= now) {
                match note.kind {
                    NoteKind::Tap | NoteKind::LongStart | NoteKind::LongEnd => {
                        if note.kind == NoteKind::LongEnd {
                            add(TimeUs(note.time.0.saturating_add(1)));
                        }
                        if let Some(at) = miss_due(note.time, windows) {
                            add(at);
                        }
                    }
                    NoteKind::Mine | NoteKind::Potion | NoteKind::FreeZoneEnd => add(note.time),
                    _ => {}
                }
            }
            for active in self.core.active_longs(lane) {
                if let Some(release) = active.pending_release
                    && let Some(at) =
                        release.deadline(long_release_margin_us(self.core.window_set, scratch))
                {
                    add(at);
                }
            }
        }
    }

    fn hcn_pairs_between<'a>(
        &'a self,
        chart: &'a PlayableChart,
        previous: TimeUs,
        now: TimeUs,
    ) -> impl Iterator<Item = (usize, &'a LongNotePair)> + 'a {
        let (indices, range) = match self.matching_index(chart) {
            Some(index) if index.hcn_sorted => {
                let start = index.hcn_prefix_end.partition_point(|&end| end <= previous);
                let end = index.hcn.partition_point(|&i| chart.long_notes[i].start_time <= now);
                (Some(index.hcn.as_slice()), start.min(end)..end)
            }
            Some(index) => (Some(index.hcn.as_slice()), 0..index.hcn.len()),
            None => (None, 0..chart.long_notes.len()),
        };
        range.map(move |i| {
            let index = indices.map_or(i, |indices| indices[i]);
            (index, &chart.long_notes[index])
        })
    }
}

fn chart_reflections(chart: &PlayableChart) -> Vec<TickTimePoint> {
    if chart.timing_events.iter().any(|event| event.kind.is_bpm_reflection()) {
        TimingMap::from_chart_timing_events(chart.metadata.initial_bpm, &chart.timing_events)
            .bpm_reflections()
            .to_vec()
    } else {
        Vec::new()
    }
}

fn result_end_time(chart: &PlayableChart) -> TimeUs {
    chart
        .lane_notes
        .iter()
        .flatten()
        .filter(|note| note.kind != NoteKind::Invisible)
        .map(|note| note.time)
        // Missed/early-released HCNs can keep changing the gauge until their tail.
        .chain(chart.long_notes.iter().map(|pair| pair.end_time))
        .max()
        .unwrap_or(chart.end_time)
}

fn contains_mines(chart: &PlayableChart) -> bool {
    chart.lane_notes.iter().flatten().any(|note| note.kind == NoteKind::Mine)
}

impl JudgeCore {
    /// The note of `id`: an index lookup when the chart is the indexed one, else a linear scan.
    pub(super) fn note_by_id<'a>(
        &self,
        chart: &'a PlayableChart,
        id: NoteId,
    ) -> Option<&'a NoteEvent> {
        match self.chart_index.as_deref().filter(|index| index.matches(chart)) {
            Some(index) => {
                let &(lane, offset) = index.notes.get(&id)?;
                Some(&chart.lane_notes[lane][offset])
            }
            None => chart.note_by_id(id),
        }
    }
}
