use bmz_chart::model::{NoteKind, PlayableChart};
use bmz_core::ids::NoteId;
use bmz_core::input::{InputDeviceKind, InputEvent, InputKind, InputSource, ScratchDirection};
use bmz_core::lane::{LANE_COUNT, Lane};
use bmz_core::time::TimeUs;

#[derive(Debug, Clone)]
pub struct AutoplayController {
    next_note_index: [usize; LANE_COUNT],
    lanes: [bool; LANE_COUNT],
    next_scratch_direction: [ScratchDirection; LANE_COUNT],
    /// The last time passed to `poll_until`. Notes at or before it have been
    /// emitted as inputs.
    polled_until: Option<TimeUs>,
    held_scratches: Vec<(Lane, NoteId, Option<ScratchDirection>)>,
    /// The position a seek resumed at. A note before it that is stored after the cursor (notes
    /// less than a millisecond apart can be stored out of time order) is never played.
    not_before: Option<TimeUs>,
}

impl Default for AutoplayController {
    fn default() -> Self {
        Self {
            next_note_index: [0; LANE_COUNT],
            lanes: [true; LANE_COUNT],
            next_scratch_direction: [ScratchDirection::Down; LANE_COUNT],
            polled_until: None,
            held_scratches: Vec::new(),
            not_before: None,
        }
    }
}

/// An AUTO input with the note it plays, for the LR2 poll.
#[derive(Debug, Clone, Copy)]
pub struct AutoEdge {
    pub input: InputEvent,
    pub note_id: NoteId,
    /// The first poll time at which the note is pressed. A note stored after one that is
    /// later in time waits for it, as it does in OpenLR2's lane cursor, so this is the
    /// latest time up to the note in its lane's storage order.
    pub due: TimeUs,
}

impl AutoplayController {
    pub fn for_lanes(lanes: &[Lane]) -> Self {
        let mut enabled = [false; LANE_COUNT];
        for lane in lanes {
            enabled[lane.index()] = true;
        }
        Self { lanes: enabled, ..Self::default() }
    }

    pub(crate) fn lane_mask(&self) -> [bool; LANE_COUNT] {
        self.lanes
    }

    pub fn is_full(&self) -> bool {
        self.lanes == [true; LANE_COUNT]
    }

    pub fn is_lane_enabled(&self, lane: Lane) -> bool {
        self.lanes[lane.index()]
    }

    /// The last time passed to `poll_until` (or just before the `skip_before`
    /// start position). Notes at or before it are not emitted again.
    pub fn polled_until(&self) -> Option<TimeUs> {
        self.polled_until
    }

    pub fn poll_until(&mut self, chart: &PlayableChart, now: TimeUs) -> Vec<InputEvent> {
        self.poll_edges_until(chart, now).into_iter().map(|edge| edge.input).collect()
    }

    /// `poll_until` with the note of each input. A lane's inputs come in the order its notes
    /// are stored, which is not their time order when the notes are less than a millisecond
    /// apart (OpenLR2 stores them by their truncated milliseconds).
    pub fn poll_edges_until(&mut self, chart: &PlayableChart, now: TimeUs) -> Vec<AutoEdge> {
        self.polled_until = Some(self.polled_until.map_or(now, |last| last.max(now)));
        let mut out = Vec::new();
        for &lane in chart.metadata.key_mode.active_lanes() {
            if !self.is_lane_enabled(lane) {
                continue;
            }
            let lane_index = lane.index();
            let notes = chart.notes_for_lane(lane);
            let mut due = TimeUs(i64::MIN);
            while let Some(note) = notes.get(self.next_note_index[lane_index]) {
                if note.time > now {
                    break;
                }
                self.next_note_index[lane_index] += 1;
                if self.not_before.is_some_and(|start| note.time < start) {
                    continue;
                }
                due = due.max(note.time);
                let edge = |input| AutoEdge { input, note_id: note.id, due };
                match note.kind {
                    NoteKind::Tap | NoteKind::LongStart => {
                        let scratch_direction = self.next_scratch_direction(lane);
                        if note.kind == NoteKind::LongStart && scratch_direction.is_some() {
                            self.held_scratches.push((lane, note.id, scratch_direction));
                        }
                        out.push(edge(InputEvent {
                            lane,
                            kind: InputKind::Press,
                            time: note.time,
                            source: InputSource::Auto,
                            device_kind: InputDeviceKind::Keyboard,
                            scratch_direction,
                        }));
                    }
                    NoteKind::LongEnd => out.push(edge(InputEvent {
                        lane,
                        kind: InputKind::Release,
                        time: note.time,
                        source: InputSource::Auto,
                        device_kind: InputDeviceKind::Keyboard,
                        scratch_direction: self.release_scratch(chart, lane, note.id),
                    })),
                    NoteKind::Invisible
                    | NoteKind::Mine
                    | NoteKind::Potion
                    | NoteKind::DummyTap
                    | NoteKind::DummyLongStart
                    | NoteKind::DummyLongEnd
                    | NoteKind::DummyMine
                    | NoteKind::DummyPotion
                    | NoteKind::FreeZoneEnd => {}
                }
            }
        }
        out
    }

    /// Viewer 再生の開始位置より前にある入力を、判定やキー音を発生させずに飛ばす。
    /// 境界時刻のノートはその位置からの再生対象として残す。
    pub fn skip_before(&mut self, chart: &PlayableChart, start_time: TimeUs) {
        // A hold restored by a viewer seek has no directional press.
        self.held_scratches.clear();
        for pair in &chart.long_notes {
            if matches!(pair.lane, Lane::Scratch | Lane::Scratch2)
                && self.is_lane_enabled(pair.lane)
                && pair.start_time < start_time
                && start_time <= pair.end_time
                && !chart.is_dummy_long(pair)
            {
                self.held_scratches.push((pair.lane, pair.start_note_id, None));
            }
        }
        self.resume_at(chart, start_time);
    }

    /// A conditional branch moves the cursors but retains already played heads.
    pub(crate) fn resume_at(&mut self, chart: &PlayableChart, start_time: TimeUs) {
        self.polled_until = Some(TimeUs(start_time.0.saturating_sub(1)));
        self.not_before = Some(start_time);
        for &lane in chart.metadata.key_mode.active_lanes() {
            self.next_note_index[lane.index()] =
                chart.first_note_index_at_or_after(lane, start_time);
        }
    }

    fn release_scratch(
        &mut self,
        chart: &PlayableChart,
        lane: Lane,
        end: NoteId,
    ) -> Option<ScratchDirection> {
        let mut held = self.held_scratches.iter().enumerate().filter(|(_, (l, ..))| *l == lane);
        let (mut index, _) = held.next()?;
        // Only overlapping holds require resolving a particular pair. The
        // ordinary case never scans the chart, even for very long songs.
        if held.next().is_some() {
            let pair = chart
                .long_notes
                .iter()
                .find(|pair| pair.lane == lane && pair.end_note_id == end)?;
            index = self
                .held_scratches
                .iter()
                .position(|&(l, id, _)| l == lane && id == pair.start_note_id)?;
        }
        self.held_scratches.swap_remove(index).2
    }

    fn next_scratch_direction(&mut self, lane: Lane) -> Option<ScratchDirection> {
        if !matches!(lane, Lane::Scratch | Lane::Scratch2) {
            return None;
        }
        let index = lane.index();
        let direction = self.next_scratch_direction[index];
        self.next_scratch_direction[index] = match direction {
            ScratchDirection::Up => ScratchDirection::Down,
            ScratchDirection::Down => ScratchDirection::Up,
        };
        Some(direction)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use bmz_chart::model::{
        BarLine, BgaArgbEvent, BgaAssetRef, BgaEvent, BgaKeyboundEvent, BgaOpacityEvent,
        ChartMetadata, ChartTextEvent, ChartVolumeEvent, JudgeRankEvent, LongNotePair, NoteEvent,
        ScrollEvent, SoundAssetRef, SoundEvent, SpeedEvent, SwBgaDefinition, TimingEvent,
    };
    use bmz_core::chart::ChartIdentity;
    use bmz_core::ids::NoteId;
    use bmz_core::time::ChartTick;

    use super::*;

    #[test]
    fn autoplay_alternates_scratch_press_directions() {
        let mut chart = chart_with_scratch_taps([TimeUs(0), TimeUs(1_000_000)]);
        let mut autoplay = AutoplayController::default();

        let inputs = autoplay.poll_until(&chart, TimeUs(2_000_000));

        assert_eq!(inputs.len(), 2);
        assert_eq!(inputs[0].scratch_direction, Some(ScratchDirection::Down));
        assert_eq!(inputs[1].scratch_direction, Some(ScratchDirection::Up));

        chart.lane_notes[Lane::Scratch.index()].push(NoteEvent {
            id: NoteId(3),
            lane: Lane::Scratch,
            kind: NoteKind::Tap,
            tick: ChartTick(384),
            sub_tick: 0,
            time: TimeUs(3_000_000),
            sound: None,
            layered_sounds: Vec::new(),
            damage: None,
        });
        let inputs = autoplay.poll_until(&chart, TimeUs(3_000_000));

        assert_eq!(inputs.len(), 1);
        assert_eq!(inputs[0].scratch_direction, Some(ScratchDirection::Down));
    }

    #[test]
    fn autoplay_keeps_non_scratch_press_directionless() {
        let mut chart = chart_with_scratch_taps([]);
        chart.lane_notes[Lane::Key1.index()].push(NoteEvent {
            id: NoteId(1),
            lane: Lane::Key1,
            kind: NoteKind::Tap,
            tick: ChartTick(0),
            sub_tick: 0,
            time: TimeUs(0),
            sound: None,
            layered_sounds: Vec::new(),
            damage: None,
        });
        let mut autoplay = AutoplayController::default();

        let inputs = autoplay.poll_until(&chart, TimeUs(0));

        assert_eq!(inputs.len(), 1);
        assert_eq!(inputs[0].scratch_direction, None);
    }

    #[test]
    fn autoplay_skip_before_keeps_boundary_note() {
        let chart =
            chart_with_scratch_taps([TimeUs(1_000_000), TimeUs(2_000_000), TimeUs(3_000_000)]);
        let mut autoplay = AutoplayController::default();

        autoplay.skip_before(&chart, TimeUs(2_000_000));
        let inputs = autoplay.poll_until(&chart, TimeUs(2_000_000));

        assert_eq!(inputs.len(), 1);
        assert_eq!(inputs[0].time, TimeUs(2_000_000));
    }

    /// A note stored behind the resume cursor that lies before the seek position is not played
    /// (and does not flip the scratch direction); the note at the position is played once.
    #[test]
    fn autoplay_seek_does_not_play_a_past_note_stored_after_the_cursor() {
        let chart =
            chart_with_scratch_taps([TimeUs(2_002_000), TimeUs(2_002_250), TimeUs(2_001_500)]);
        for (seek, expected) in [
            (
                2_002_000,
                vec![(2_002_000, ScratchDirection::Down), (2_002_250, ScratchDirection::Up)],
            ),
            (
                2_001_000,
                vec![
                    (2_002_000, ScratchDirection::Down),
                    (2_002_250, ScratchDirection::Up),
                    (2_001_500, ScratchDirection::Down),
                ],
            ),
            (2_002_100, vec![(2_002_250, ScratchDirection::Down)]),
        ] {
            let mut autoplay = AutoplayController::default();
            autoplay.skip_before(&chart, TimeUs(seek));
            let edges = autoplay.poll_edges_until(&chart, TimeUs(2_003_000));
            let got: Vec<_> = edges
                .iter()
                .map(|edge| (edge.input.time.0, edge.input.scratch_direction.unwrap()))
                .collect();
            assert_eq!(got, expected, "seek {seek}");
        }
    }

    fn chart_with_scratch_taps<const N: usize>(times: [TimeUs; N]) -> PlayableChart {
        let mut lane_notes = std::array::from_fn(|_| Vec::new());
        for (index, time) in times.into_iter().enumerate() {
            lane_notes[Lane::Scratch.index()].push(NoteEvent {
                id: NoteId(index as u32 + 1),
                lane: Lane::Scratch,
                kind: NoteKind::Tap,
                tick: ChartTick(index as u64 * 192),
                sub_tick: 0,
                time,
                sound: None,
                layered_sounds: Vec::new(),
                damage: None,
            });
        }

        PlayableChart {
            identity: ChartIdentity { file_md5: [0; 16], file_sha256: [0; 32] },
            metadata: ChartMetadata::default(),
            lane_notes,
            long_notes: Vec::<LongNotePair>::new(),
            bgm_events: Vec::<SoundEvent>::new(),
            bga_events: Vec::<BgaEvent>::new(),
            timing_events: Vec::<TimingEvent>::new(),
            scroll_events: Vec::<ScrollEvent>::new(),
            speed_events: Vec::<SpeedEvent>::new(),
            judge_rank_events: Vec::<JudgeRankEvent>::new(),
            bgm_volume_events: Vec::<ChartVolumeEvent>::new(),
            key_volume_events: Vec::<ChartVolumeEvent>::new(),
            text_events: Vec::<ChartTextEvent>::new(),
            bga_opacity_events: Vec::<BgaOpacityEvent>::new(),
            bga_argb_events: Vec::<BgaArgbEvent>::new(),
            swbga_definitions: Vec::<SwBgaDefinition>::new(),
            bga_keybound_events: Vec::<BgaKeyboundEvent>::new(),
            bga_asset_by_bmp_key: HashMap::new(),
            bar_lines: Vec::<BarLine>::new(),
            sounds: Vec::<SoundAssetRef>::new(),
            bga_assets: Vec::<BgaAssetRef>::new(),
            total_notes: times.len() as u32,
            end_time: times.last().copied().unwrap_or(TimeUs(0)),
        }
    }
}
