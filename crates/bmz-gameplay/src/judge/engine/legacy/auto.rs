//! AUTO on the LR2 clock.

use super::*;

impl JudgeEngine {
    /// OpenLR2's AUTO applies the judgement to the lane's next note directly,
    /// without `ProcNoteOnTiming`. An AUTO edge therefore skips the mines
    /// ahead of that note without damage, and meets no expired note, free
    /// slot or processed-note cap on the way: it judges the note, PGREAT at no
    /// offset, or ends the long note it holds.
    ///
    /// `note` is the note the edge plays. The edge's time is not compared with the note's:
    /// notes less than a millisecond apart can be stored in the reverse of their time order,
    /// and the edges follow the storage order.
    pub(in super::super) fn judge_auto_note(
        &mut self,
        chart: &PlayableChart,
        input: InputEvent,
        event_time: TimeUs,
        note: Option<NoteId>,
    ) -> JudgeOutcome {
        match input.kind {
            InputKind::Press => {
                if let Some(mut poll) = self.legacy_poll() {
                    poll.pass_mines_before_auto_note(chart, input.lane);
                }
                self.judge_auto_press(chart, input, event_time, note)
            }
            InputKind::Release => self.process_release(chart, input, event_time),
        }
    }
}

impl JudgeEngine {
    /// The press of an AUTO edge: the lane's next unjudged note is PGREAT at
    /// no offset. An edge that names its note judges that note; one that does not
    /// judges nothing when the next note is not at the edge's time.
    fn judge_auto_press(
        &mut self,
        chart: &PlayableChart,
        input: InputEvent,
        event_time: TimeUs,
        named: Option<NoteId>,
    ) -> JudgeOutcome {
        let lane_state = &self.core.lanes[input.lane.index()];
        let next = next_unjudged_press_reference_note(
            chart,
            input.lane,
            lane_state.next_note_index,
            &self.core.judged_notes,
        )
        .map(|(_, note)| note);
        let note_id = match (named, next) {
            (Some(id), next) => {
                debug_assert!(
                    next.is_none_or(|next| next.id == id)
                        || self.core.judged_notes.contains_key(&id),
                    "AUTO edge for {id:?} is not the next note of its lane"
                );
                if self.core.judged_notes.contains_key(&id) {
                    return JudgeOutcome::default();
                }
                id
            }
            (None, Some(note)) if note.time == input.time => note.id,
            (None, Some(_)) => {
                debug_assert!(false, "AUTO edge at {:?} has no note at that time", input.time);
                return JudgeOutcome::default();
            }
            (None, None) => return JudgeOutcome::default(),
        };
        let candidate = PressCandidate { note_id, judge: Judge::PGreat, delta: TimeUs(0) };
        let windows =
            press_window(self.core.window_set, self.core.scratch_lane_mask[input.lane.index()]);
        self.apply_press_candidate(chart, input, event_time, windows, candidate)
    }
}

impl LegacyPoll<'_> {
    /// The mines before the lane's next note, which an AUTO press passes.
    pub(super) fn pass_mines_before_auto_note(&mut self, chart: &PlayableChart, lane: Lane) {
        if !self.legacy.inline_mines || self.core.lanes[lane.index()].active_long.is_some() {
            return;
        }
        let Some(next_note) = next_unjudged_press_reference_note(
            chart,
            lane,
            self.core.lanes[lane.index()].next_note_index,
            &self.core.judged_notes,
        )
        .map(|(index, _)| index) else {
            return;
        };
        while let Some(mine) = self.pending_mine(chart, lane)
            && mine < next_note
        {
            self.core.lanes[lane.index()].next_mine_index = mine + 1;
        }
    }
}
