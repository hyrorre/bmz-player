//! State and processing shared by every judge rule.
//!
//! [`JudgeCore`] holds what Beatoraja, LR2oraja, DX MODE and LR2 have in
//! common: the windows, the lane cursors, the judged notes, HLN and FREE ZONE
//! state. Rule-specific state lives in [`super::StandardJudge`] and
//! [`super::LegacyJudge`].

use std::sync::Arc;

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RankedWindowInputs {
    base: JudgeWindows,
    rates: crate::judge::window::JudgeWindowRates,
    percent: i32,
    rule_mode: RuleMode,
    key_mode: KeyMode,
    playback_rate_percent: u16,
}

#[derive(Debug, Clone)]
pub struct JudgeCore {
    pub windows: JudgeWindow,
    pub window_set: JudgeWindows,
    pub algorithm: JudgeAlgorithm,
    pub window_rates: crate::judge::window::JudgeWindowRates,
    pub lanes: [LaneJudgeState; LANE_COUNT],
    pub judged_notes: HashMap<NoteId, Judge>,
    /// Lanes an autoplay controller plays (the FREE ZONE grades them as hit).
    pub auto_lanes: [bool; LANE_COUNT],
    pub(super) scratch_lane_mask: [bool; LANE_COUNT],
    pub(super) attempted_notes: HashSet<NoteId>,
    pub(super) bad_judge_vanish: bool,
    pub(super) orphan_charge_ends: [BTreeSet<(TimeUs, NoteId)>; LANE_COUNT],
    pub(super) hln: hln::HlnState,
    pub(super) free_zone_scratched: HashSet<NoteId>,
    pub(super) chart_index: Option<Arc<ChartIndex>>,
    /// Inputs and result of the last ranked window calculation. Replay and seek
    /// apply the same windows on every 1 ms tick, so most calls reuse it.
    ranked_windows: Option<(RankedWindowInputs, JudgeWindows)>,
}

impl JudgeCore {
    pub(super) fn new(
        window_set: JudgeWindows,
        algorithm: JudgeAlgorithm,
        bad_judge_vanish: bool,
    ) -> Self {
        let mut scratch_lane_mask = [false; LANE_COUNT];
        scratch_lane_mask[Lane::Scratch.index()] = true;
        scratch_lane_mask[Lane::Scratch2.index()] = true;
        Self {
            windows: window_set.note,
            window_set,
            algorithm,
            window_rates: Default::default(),
            lanes: [LaneJudgeState::default(); LANE_COUNT],
            judged_notes: HashMap::new(),
            auto_lanes: [false; LANE_COUNT],
            scratch_lane_mask,
            attempted_notes: HashSet::new(),
            bad_judge_vanish,
            orphan_charge_ends: std::array::from_fn(|_| BTreeSet::new()),
            hln: Default::default(),
            free_zone_scratched: HashSet::new(),
            chart_index: None,
            ranked_windows: None,
        }
    }

    pub(super) fn rebind_chart(&mut self, old: &PlayableChart, new: &PlayableChart) {
        for &lane in new.layout_key_mode().raw().active_lanes() {
            let state = &mut self.lanes[lane.index()];
            state.next_note_index = 0;
            state.next_mine_index = 0;
            state.active_long = state.active_long.and_then(|mut active| {
                let index =
                    new.long_notes.iter().position(|p| p.start_note_id == active.start_note_id)?;
                active.pair_index = index;
                Some(active)
            });
        }
        self.hln.rebind(old, new);
    }

    pub fn is_note_started(&self, id: NoteId) -> bool {
        self.judged_notes.contains_key(&id)
            || self.attempted_notes.contains(&id)
            || self
                .lanes
                .iter()
                .any(|lane| lane.active_long.as_ref().is_some_and(|p| p.start_note_id == id))
    }

    /// Applies `base` ranked by `percent` and scaled for the playback rate.
    pub fn set_ranked_window_set(
        &mut self,
        base: JudgeWindows,
        percent: i32,
        rule_mode: RuleMode,
        key_mode: KeyMode,
        playback_rate_percent: u16,
    ) {
        let inputs = RankedWindowInputs {
            base,
            rates: self.window_rates,
            percent,
            rule_mode,
            key_mode,
            playback_rate_percent,
        };
        let windows = match self.ranked_windows {
            Some((cached, windows)) if cached == inputs => windows,
            _ => {
                let ranked = self.window_rates.for_rank(base, percent, rule_mode, key_mode);
                let windows = crate::judge::window::scale_judge_windows_for_playback_rate(
                    ranked,
                    playback_rate_percent,
                );
                self.ranked_windows = Some((inputs, windows));
                windows
            }
        };
        self.set_window_set(windows);
    }

    pub fn set_window_set(&mut self, window_set: JudgeWindows) {
        self.windows = window_set.note;
        self.window_set = window_set;
    }

    /// Overrides which chart lanes use the scratch press/LN windows. This is
    /// used when a source scratch is projected onto key lanes for 7K-to-9K.
    pub fn set_scratch_lane_mask(&mut self, scratch_lane_mask: [bool; LANE_COUNT]) {
        self.scratch_lane_mask = scratch_lane_mask;
    }

    /// Viewer の開始位置より前のノートを読み飛ばし、境界時刻のノートは残す。
    /// 開始位置をまたぐLN/CN/HCNはPGREAT始端として復元し、将来の終端入力を
    /// 通常どおり処理できる状態にする。
    pub(super) fn skip_before(&mut self, chart: &PlayableChart, start_time: TimeUs) {
        self.judged_notes.clear();
        self.attempted_notes.clear();
        self.orphan_charge_ends.iter_mut().for_each(BTreeSet::clear);
        self.hln = Default::default();
        self.free_zone_scratched.clear();
        for &lane in chart.layout_key_mode().raw().active_lanes() {
            let next = chart.first_note_index_at_or_after(lane, start_time);
            self.lanes[lane.index()] = LaneJudgeState {
                next_note_index: next,
                next_mine_index: next,
                ..Default::default()
            };
        }
        for (index, pair) in chart.long_notes.iter().enumerate() {
            if pair.start_time >= start_time
                || pair.end_time < start_time
                || chart.is_dummy_long(pair)
                || pair.mode.unwrap_or(chart.metadata.long_note_mode) == LongNoteMode::Hln
            {
                continue;
            }
            let active =
                make_active_long(LongHead::at(chart, index), Judge::PGreat, TimeUs(0), start_time);
            self.judged_notes.insert(pair.start_note_id, Judge::PGreat);
            self.lanes[pair.lane.index()].active_long = Some(active);
        }
        self.restore_hln_seek(chart, start_time);
    }

    /// A release-judged BSS still produces the reverse Press used by physical scratch
    /// controllers. Consumes only that first matching edge, and disarms the one-shot
    /// suppression on any other Press of the lane, exactly as the scored path does.
    ///
    /// The unscored path after the result settles uses this too, so the reverse edge
    /// stays silent instead of falling through to a fallback keysound.
    pub fn consume_scratch_press_suppression(&mut self, input: InputEvent) -> bool {
        self.lanes[input.lane.index()].scratch_press_suppression.take().is_some_and(|suppression| {
            input.time.0 >= suppression.started_at.0
                && input.time.0 <= suppression.expires_at.0
                && input.scratch_direction == Some(suppression.direction)
        })
    }

    /// The earliest judgement time at which a miss pass settles a press note or
    /// an orphaned charge end with the current windows. Holds, HLN and free
    /// zones have their own deadlines, so callers check those separately.
    pub(super) fn next_miss_due(&self, chart: &PlayableChart) -> Option<TimeUs> {
        self.next_miss_due_in(chart, chart.layout_key_mode().raw().active_lanes())
    }

    /// `next_miss_due` for the notes of `lanes` alone.
    pub(super) fn next_miss_due_in(&self, chart: &PlayableChart, lanes: &[Lane]) -> Option<TimeUs> {
        let mut due = None;
        for &lane in lanes {
            let windows = press_window(self.window_set, self.scratch_lane_mask[lane.index()]);
            let state = &self.lanes[lane.index()];
            let note = next_unjudged_press_reference_note(
                chart,
                lane,
                state.next_note_index,
                &self.judged_notes,
            )
            .map(|(_, note)| note.time);
            let orphan = self.orphan_charge_ends[lane.index()].first().map(|&(time, _)| time);
            for time in note.into_iter().chain(orphan) {
                if let Some(at) = miss_due(time, windows) {
                    due = Some(due.map_or(at, |due: TimeUs| due.min(at)));
                }
            }
        }
        due
    }

    /// The earliest time at which [`Self::process_mine_passes_at`] passes a Mine or
    /// Potion on a held lane. Other passes only advance the lane's cursor.
    pub(super) fn next_held_mine_due(
        &self,
        chart: &PlayableChart,
        lane_keyon_started_at: &[Option<TimeUs>; LANE_COUNT],
    ) -> Option<TimeUs> {
        // Bound the scan. Without a Mine or Potion nearby, stop at the last note scanned.
        const SCAN: usize = 64;
        let mut due = None;
        for &lane in chart.layout_key_mode().raw().active_lanes() {
            if lane_keyon_started_at[lane.index()].is_none() {
                continue;
            }
            let ahead = chart.notes_for_lane(lane).get(self.lanes[lane.index()].next_mine_index..);
            let ahead = ahead.unwrap_or_default();
            let at = ahead
                .iter()
                .take(SCAN)
                .find(|note| matches!(note.kind, NoteKind::Mine | NoteKind::Potion))
                .or_else(|| ahead.get(SCAN - 1))
                .map(|note| note.time);
            if let Some(at) = at {
                due = Some(due.map_or(at, |due: TimeUs| due.min(at)));
            }
        }
        due
    }

    /// The recovery of a potion that a held key passes.
    pub(super) fn potion_hit(note: &NoteEvent) -> crate::judge::model::PotionHitEvent {
        crate::judge::model::PotionHitEvent {
            note_id: note.id,
            lane: note.lane,
            time: note.time,
            recovery: note.damage.unwrap_or_default(),
        }
    }

    pub(super) fn process_mine_passes_at(
        &mut self,
        chart: &PlayableChart,
        now: TimeUs,
        reflected_time: Option<TimeUs>,
        lane_keyon_started_at: &[Option<TimeUs>; LANE_COUNT],
    ) -> JudgeOutcome {
        let mut outcome = JudgeOutcome::default();

        for &lane in chart.layout_key_mode().raw().active_lanes() {
            let lane_index = lane.index();
            let lane_state = &mut self.lanes[lane.index()];
            let notes = chart.notes_for_lane(lane);
            while let Some(note) = notes.get(lane_state.next_mine_index) {
                let mine_time = reflected_time.filter(|_| note.kind == NoteKind::Mine);
                let evaluation_time = mine_time.unwrap_or(now);
                if note.time > evaluation_time {
                    break;
                }
                lane_state.next_mine_index += 1;
                let Some(keyon_started_at) = lane_keyon_started_at[lane_index] else {
                    continue;
                };
                if note.kind == NoteKind::Potion && keyon_started_at <= note.time {
                    outcome.potion_hits.push(Self::potion_hit(note));
                    continue;
                }
                if note.kind != NoteKind::Mine
                    || keyon_started_at > if mine_time.is_some() { now } else { note.time }
                    || (lane_state.scratch_press_absorbed_at == Some(keyon_started_at)
                        && keyon_started_at == if mine_time.is_some() { now } else { note.time })
                {
                    continue;
                }

                outcome.mine_hits.push(MineHitEvent {
                    note_id: note.id,
                    lane,
                    damage: note.damage.unwrap_or(0.0),
                    sound: note.sound,
                    time: if mine_time.is_some() { now } else { note.time },
                });
            }
        }

        outcome
    }
}
