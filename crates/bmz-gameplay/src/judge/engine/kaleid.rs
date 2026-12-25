use super::*;

impl JudgeCore {
    /// What a viewer seek takes over from `scratch`, a judge that played AUTO's presses of the
    /// zones' lanes from the start up to the seek (the seek itself restores everything else).
    /// Only the state the zones need is copied; the rest of the lane state stays as
    /// `skip_before` left it (mine cursor, scratch state, the hold of a note outside the zones).
    /// - the lane cursor of `lanes`, when `scratch` still waits at an earlier note;
    /// - a hold of an inner note of `zones` on those lanes (`scratch`'s, or none if it ended);
    /// - the grades and the attempted flag of the inner notes, and the zones' scratched flag.
    pub(super) fn restore_free_zone_lanes_from(
        &mut self,
        scratch: &Self,
        lanes: &[Lane],
        zones: &[&bmz_chart::model::FreeZone],
    ) {
        let inner: HashSet<NoteId> =
            zones.iter().flat_map(|zone| zone.inner_notes.iter().copied()).collect();
        for &lane in lanes {
            self.restore_free_zone_hlns(scratch, lane, &inner);
            let (real, from) = (&mut self.lanes[lane.index()], &scratch.lanes[lane.index()]);
            real.next_note_index = real.next_note_index.min(from.next_note_index);
            if real.active_long.is_some_and(|active| inner.contains(&active.start_note_id)) {
                real.active_long = None;
            }
            if let Some(active) = from.active_long
                && inner.contains(&active.start_note_id)
            {
                real.active_long = Some(active);
            }
        }
        for &id in &inner {
            if let Some(&grade) = scratch.judged_notes.get(&id) {
                self.judged_notes.insert(id, grade);
            }
            if scratch.attempted_notes.contains(&id) {
                self.attempted_notes.insert(id);
            }
        }
        for zone in zones {
            if scratch.free_zone_scratched.contains(&zone.note_id) {
                self.free_zone_scratched.insert(zone.note_id);
            }
        }
    }

    /// Counts the press notes of `lanes` before `from` as judged, as AUTO left them in the play
    /// from the start. `skip_before` only moves the cursors, so a press candidate search would
    /// else let such a note absorb the first press of a zone right after it.
    /// Inner notes of a zone, a hold across `from` and the judged ones stay as they are.
    pub(super) fn mark_free_zone_lanes_passed(
        &mut self,
        chart: &PlayableChart,
        lanes: &[Lane],
        from: TimeUs,
    ) {
        let held: HashSet<NoteId> = chart
            .long_notes
            .iter()
            .filter(|pair| pair.end_time >= from)
            .map(|pair| pair.start_note_id)
            .collect();
        for &lane in lanes {
            for note in chart.notes_for_lane(lane) {
                if note.time >= from
                    || !is_press_reference_note(note)
                    || chart.is_free_zone_inner(note.id)
                    || held.contains(&note.id)
                {
                    continue;
                }
                self.judged_notes.entry(note.id).or_insert(Judge::PGreat);
            }
        }
    }

    pub(super) fn mark_free_zone_input(&mut self, chart: &PlayableChart, input: InputEvent) {
        if input.kind == InputKind::Press {
            for zone in &chart.metadata.free_zones {
                if zone.lane == input.lane
                    && input.time >= zone.start_time
                    && input.time <= zone.end_time
                {
                    self.free_zone_scratched.insert(zone.note_id);
                }
            }
        }
    }

    pub(super) fn filter_free_zone_outcome(
        &mut self,
        chart: &PlayableChart,
        outcome: &mut JudgeOutcome,
    ) {
        outcome.events.retain_mut(|event| {
            let inside = chart.metadata.free_zones.iter().any(|zone| {
                zone.lane == event.lane
                    && event.time >= zone.start_time
                    && event.time <= zone.end_time
            });
            let inner = event.note_id.is_some_and(|id| chart.is_free_zone_inner(id));
            if event.judge == Judge::EmptyPoor && (inside || inner) {
                return false;
            }
            if inner {
                event.affects_score = false;
                event.advances_score = false;
                if matches!(event.judge, Judge::PGreat | Judge::Great | Judge::Good | Judge::Bad) {
                    for zone in &chart.metadata.free_zones {
                        if event.note_id.is_some_and(|id| zone.inner_notes.contains(&id)) {
                            self.free_zone_scratched.insert(zone.note_id);
                        }
                    }
                }
                // Judge state is retained for the final zone grade, but the inner
                // note must not reach score/gauge, bombs, ghost or result graphs.
                return false;
            }
            true
        });
        outcome.keysounds.retain(|sound| {
            if sound.trigger == KeySoundTrigger::Miss && chart.is_free_zone_inner(sound.note_id) {
                return false;
            }
            sound.trigger != KeySoundTrigger::Fallback
                || self.note_by_id(chart, sound.note_id).is_none_or(|note| {
                    !chart.metadata.free_zones.iter().any(|zone| {
                        zone.lane == note.lane
                            && sound.time >= zone.start_time
                            && sound.time <= zone.end_time
                    })
                })
        });
    }

    pub(super) fn settle_free_zones(
        &mut self,
        chart: &PlayableChart,
        now: TimeUs,
        outcome: &mut JudgeOutcome,
    ) {
        for zone in &chart.metadata.free_zones {
            if now < zone.end_time || self.judged_notes.contains_key(&zone.note_id) {
                continue;
            }
            let mut grades = Vec::new();
            let mut pending = false;
            for &id in &zone.inner_notes {
                let Some(note) = self.note_by_id(chart, id) else { continue };
                if note.kind == NoteKind::LongEnd {
                    let pair = chart.long_notes.iter().find(|pair| pair.end_note_id == id);
                    if pair.is_some_and(|pair| {
                        matches!(
                            pair.mode.unwrap_or(chart.metadata.long_note_mode),
                            LongNoteMode::Ln | LongNoteMode::Hln
                        )
                    }) {
                        continue;
                    }
                }
                if self.lanes[note.lane.index()]
                    .active_long
                    .is_some_and(|ln| ln.start_note_id == id)
                    || self.hln.pending_note(chart, id)
                {
                    pending = true;
                }
                match self.judged_notes.get(&id) {
                    Some(judge) => grades.push(*judge),
                    None => pending = true,
                }
            }
            if pending {
                continue;
            }
            let auto = self.auto_lanes[zone.lane.index()];
            let scratched = auto || self.free_zone_scratched.contains(&zone.note_id);
            let judge = if (grades.is_empty() && auto)
                || (!grades.is_empty() && grades.iter().all(|j| *j == Judge::PGreat))
            {
                Judge::PGreat
            } else if !grades.is_empty()
                && grades.iter().all(|j| matches!(j, Judge::PGreat | Judge::Great))
            {
                Judge::Great
            } else if scratched {
                Judge::Good
            } else {
                Judge::Poor
            };
            self.judged_notes.insert(zone.note_id, judge);
            outcome.events.push(JudgementEvent {
                note_id: Some(zone.note_id),
                lane: zone.lane,
                judge,
                side: TimingSide::Slow,
                delta: TimeUs(0),
                time: now,
                affects_score: true,
                advances_score: true,
            });
        }
    }
}
