//! Play input history shared by the renderer and the skin VM. Times here use
//! the skin's scene clock, independently of the skin's column order.

use std::collections::VecDeque;
use std::sync::Arc;

use bmz_core::input::{InputEvent, InputKind, InputSource, ScratchDirection};
use bmz_core::judge::{Judge, TimingSide};
use bmz_core::key_mode::LayoutKeyMode;

pub const KEY_LOG_SLOTS: usize = 16;
const HISTORY: usize = 4096;

/// KEYON side and offset, including the scratch (0) and keyboard wheels (25, 26).
/// These positions are shared by all key modes, independent of skin column order.
pub type KeyPressCounts = [[u64; 27]; 2];

/// Profile totals are available at READY, before the play timer and live log start.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeyPressTotals {
    pub total: KeyPressCounts,
    pub today: KeyPressCounts,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SkinKeyLogFrame {
    pub log: Arc<SkinKeyLog>,
    pub now_us: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SkinKeyLog {
    mode: LayoutKeyMode,
    lanes: Vec<SkinKeyLogLane>,
    history: VecDeque<KeyLogPress>,
    total: u64,
    /// Survives copy-on-write snapshots, but not a retry or a seek.
    session: Arc<()>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct KeyLogPress {
    pub time_us: i64,
    pub side: usize,
    pub offset: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct KeyLogSlot {
    pub time_us: i64,
    pub release_us: Option<i64>,
    pub interval_us: Option<i64>,
    pub judge: u8,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SkinKeyLogLane {
    pub side: usize,
    pub offset: usize,
    pub slots: [Option<KeyLogSlot>; KEY_LOG_SLOTS],
    /// press, empty, pg, gr, gd, bd, pr, ms, fast, slow
    pub counts: [u64; 10],
    last_direction: Option<ScratchDirection>,
}

impl SkinKeyLogLane {
    pub fn latest(&self) -> Option<&KeyLogSlot> {
        let index = self.counts[0].checked_sub(1)? as usize % KEY_LOG_SLOTS;
        self.slots[index].as_ref()
    }

    fn press(&mut self, input: InputEvent, judgement: Option<(Judge, TimingSide)>) {
        let time_us = input.time.0;
        let interval_us = self.latest().map(|last| time_us.saturating_sub(last.time_us));
        let index = self.counts[0] as usize % KEY_LOG_SLOTS;
        self.counts[0] += 1;
        let judge = match judgement {
            None => {
                self.counts[1] += 1;
                0
            }
            Some((Judge::PGreat, _)) => {
                self.counts[2] += 1;
                1
            }
            Some((judge, side)) => {
                let bucket = judge.bucket() as usize;
                let slow = usize::from(side == TimingSide::Slow);
                self.counts[2 + bucket] += 1;
                self.counts[8 + slow] += 1;
                (bucket * 2 + slow) as u8
            }
        };
        self.last_direction = input.scratch_direction;
        self.slots[index] = Some(KeyLogSlot { time_us, release_us: None, interval_us, judge });
    }

    fn release(&mut self, input: InputEvent) {
        let Some(index) = self.counts[0].checked_sub(1) else { return };
        // Releasing the previous scratch direction must not close a newer press.
        if self.last_direction.is_some()
            && input.scratch_direction.is_some()
            && self.last_direction != input.scratch_direction
        {
            return;
        }
        if let Some(slot) = &mut self.slots[index as usize % KEY_LOG_SLOTS] {
            slot.release_us.get_or_insert(input.time.0);
        }
    }
}

impl SkinKeyLog {
    /// The key log includes visible opponent lanes.
    ///
    /// ```compile_fail,E0308
    /// use bmz_core::key_mode::PlayKeyModes;
    /// use bmz_skin_document::SkinKeyLog;
    /// fn key_log(modes: PlayKeyModes) -> SkinKeyLog {
    ///     SkinKeyLog::new(modes.source())
    /// }
    /// ```
    pub fn new(mode: LayoutKeyMode) -> Self {
        let lanes = mode
            .active_lanes()
            .iter()
            .map(|&lane| SkinKeyLogLane {
                side: usize::from(mode.is_second_player(lane)),
                offset: mode.side_key(lane),
                slots: [None; KEY_LOG_SLOTS],
                counts: [0; 10],
                last_direction: None,
            })
            .collect();
        Self { mode, lanes, history: VecDeque::new(), total: 0, session: Arc::new(()) }
    }

    pub fn mode(&self) -> LayoutKeyMode {
        self.mode
    }

    pub fn session(&self) -> &Arc<()> {
        &self.session
    }

    pub fn lanes(&self) -> &[SkinKeyLogLane] {
        &self.lanes
    }

    pub fn lane(&self, side: i32, offset: i32) -> Option<&SkinKeyLogLane> {
        self.lanes.iter().find(|lane| lane.side as i32 == side && lane.offset as i32 == offset)
    }

    pub fn history(&self) -> &VecDeque<KeyLogPress> {
        &self.history
    }

    pub fn total(&self) -> u64 {
        self.total
    }

    pub fn record(&mut self, input: InputEvent, judgement: Option<(Judge, TimingSide)>) {
        let Some(index) = self.mode.active_lanes().iter().position(|&lane| lane == input.lane)
        else {
            return;
        };
        let lane = &mut self.lanes[index];
        match input.kind {
            InputKind::Press => {
                lane.press(input, judgement);
                if self.history.len() == HISTORY {
                    self.history.pop_front();
                }
                self.history.push_back(KeyLogPress {
                    time_us: input.time.0,
                    side: lane.side,
                    offset: lane.offset,
                });
                self.total += 1;
            }
            // Autoplay's synthetic key-off ends the beam, but is not a
            // physical release in beatoraja's KeyPressLog.
            InputKind::Release if input.source == InputSource::Auto => {}
            InputKind::Release => lane.release(input),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bmz_core::input::InputDeviceKind;
    use bmz_core::lane::Lane;
    use bmz_core::time::TimeUs;

    fn press(lane: Lane, time: i64) -> InputEvent {
        InputEvent {
            lane,
            time: TimeUs(time),
            kind: InputKind::Press,
            source: InputSource::Human,
            device_kind: InputDeviceKind::Controller,
            scratch_direction: None,
        }
    }

    #[test]
    fn key_log_addresses_every_key_by_player_and_keyon_offset() {
        for (mode, players, first, last) in [
            (LayoutKeyMode::K4, 1, 1, 4),
            (LayoutKeyMode::K5, 1, 0, 5),
            (LayoutKeyMode::K6, 1, 1, 6),
            (LayoutKeyMode::K7, 1, 0, 7),
            (LayoutKeyMode::K8, 1, 1, 8),
            (LayoutKeyMode::K9, 1, 1, 9),
            (LayoutKeyMode::K10, 2, 0, 5),
            (LayoutKeyMode::K14, 2, 0, 7),
            (LayoutKeyMode::K24, 1, 1, 26),
            (LayoutKeyMode::K48, 2, 1, 26),
        ] {
            let mut log = SkinKeyLog::new(mode);
            for &lane in mode.active_lanes() {
                log.record(press(lane, 0), None);
            }
            for side in 0..players {
                for offset in first..=last {
                    assert_eq!(
                        log.lane(side, offset).map(|lane| lane.counts[0]),
                        Some(1),
                        "{mode:?}, {side}, {offset}"
                    );
                }
                assert!(log.lane(side, first - 1).is_none());
                assert!(log.lane(side, last + 1).is_none());
            }
            assert!(log.lane(players, first).is_none());
        }
    }

    #[test]
    fn key_log_wraps_slots_and_history_without_losing_lane_totals() {
        let mut log = SkinKeyLog::new(LayoutKeyMode::K7);
        log.record(press(Lane::Key8, 0), None);
        for time in 0..=HISTORY {
            let input = press(Lane::Key1, time as i64 * 7_001);
            log.record(input, None);
            if time == 0 {
                log.record(InputEvent { kind: InputKind::Release, ..input }, None);
            }
        }
        let lane = log.lane(0, 1).unwrap();
        assert_eq!(lane.latest(), lane.slots[0].as_ref());
        assert_eq!(lane.latest().unwrap().interval_us, Some(7_001));
        assert_eq!(lane.latest().unwrap().release_us, None);
        assert_eq!(lane.counts[1], HISTORY as u64 + 1);
        assert_eq!(log.total(), HISTORY as u64 + 1);
        assert_eq!(log.history().len(), HISTORY);
        assert_eq!(log.history().front().unwrap().time_us, 7_001);
    }

    #[test]
    fn key_log_auto_press_has_no_synthetic_release_timer() {
        let mut log = SkinKeyLog::new(LayoutKeyMode::K7);
        let input = InputEvent { source: InputSource::Auto, ..press(Lane::Key1, 10) };
        log.record(input, Some((Judge::PGreat, TimingSide::Fast)));
        log.record(InputEvent { kind: InputKind::Release, time: TimeUs(40), ..input }, None);
        let slot = log.lane(0, 1).unwrap().latest().unwrap();
        assert_eq!((slot.time_us, slot.judge, slot.release_us), (10, 1, None));
    }

    #[test]
    fn key_log_matches_only_the_latest_scratch_press_and_first_release() {
        use ScratchDirection::{Down, Up};
        let mut log = SkinKeyLog::new(LayoutKeyMode::K10);
        for (time, kind, direction) in [
            (10, InputKind::Press, Up),
            (20, InputKind::Press, Down),
            (30, InputKind::Release, Up),
            (40, InputKind::Release, Down),
            (50, InputKind::Release, Down),
        ] {
            let input = InputEvent {
                kind,
                scratch_direction: Some(direction),
                ..press(Lane::Scratch2, time)
            };
            log.record(input, None);
        }
        let lane = log.lane(1, 0).unwrap();
        assert_eq!(lane.slots[0].unwrap().release_us, None);
        assert_eq!(lane.slots[1].unwrap().release_us, Some(40));
        assert_eq!(lane.counts[0], 2);
    }

    #[test]
    fn key_log_judgement_codes_keep_empty_poor_and_unjudged_separate() {
        use Judge::*;
        let mut log = SkinKeyLog::new(LayoutKeyMode::K7);
        let input = press(Lane::Key1, 12_000);
        log.record(input, None);
        for judge in [PGreat, Great, Good, Bad, Poor, EmptyPoor] {
            for side in [TimingSide::Fast, TimingSide::Slow] {
                log.record(input, Some((judge, side)));
            }
        }
        let lane = log.lane(0, 1).unwrap();
        assert_eq!(lane.counts, [13, 1, 2, 2, 2, 2, 2, 2, 5, 5]);
        let codes: Vec<_> = lane.slots.iter().flatten().map(|slot| slot.judge).collect();
        assert_eq!(codes, [0, 1, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]);
    }
}
