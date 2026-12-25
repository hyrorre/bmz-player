use super::*;

/// Position a history of consumed judgements on the chart clock. The original
/// lane and input offset are unavailable, including the order within a chord.
pub struct BattleGhost {
    judges: Arc<[Judge]>,
    notes: Vec<JudgementEvent>,
    next_judge: usize,
    next_note: usize,
    /// DST_NOTE2 can outlive the transient judgement history by several measures.
    pub display_misses: Option<Arc<BattleGhostMisses>>,
}

pub type BattleGhostMisses = HashMap<(Lane, TimeUs), Judge>;

impl GameSession {
    /// Map only missed taps once, after the primary arrangement and its note index are fixed.
    pub fn prepare_battle_ghost_misses(&mut self) {
        let Some(opponent) =
            self.opponent.independent.as_mut().filter(|o| o.publish_display_judgements)
        else {
            return;
        };
        let Some(ghost) = &mut opponent.ghost else { return };
        let primary =
            opponent.display_uses_primary_arrangement.then_some((&self.judge, self.chart.as_ref()));
        let key_mode = self.chart.layout_key_mode();
        let judges = ghost.judges.iter().copied().filter(|&judge| judge != Judge::EmptyPoor);
        let misses = ghost.notes.iter().zip(judges).filter_map(|(event, judge)| {
            if !matches!(judge, Judge::Bad | Judge::Poor) {
                return None;
            }
            let note = opponent.judge.note_by_id(&opponent.chart, event.note_id?)?;
            (note.kind == NoteKind::Tap).then(|| {
                ((super::frame::battle_display_lane(event, primary, key_mode), event.time), judge)
            })
        });
        ghost.display_misses = Some(Arc::new(misses.collect()));
    }
}

impl BattleGhost {
    pub fn new(chart: &PlayableChart, judges: Arc<[Judge]>) -> Option<Self> {
        if chart.metadata.has_conditional() || chart.metadata.kaleid.source.conditional {
            // A judgement history cannot reconstruct the branch decisions.
            return None;
        }
        let count = judges.iter().filter(|&&judge| judge != Judge::EmptyPoor).count();
        if count == 0 || count != crate::score::scored_note_count(chart) as usize {
            return None;
        }
        let notes = super::frame::chart_scoring_events(chart, TimeUs(i64::MAX), |_| true);
        (notes.len() == count).then_some(Self {
            judges,
            notes,
            next_judge: 0,
            next_note: 0,
            display_misses: None,
        })
    }

    /// Keep the history for the notes that survive a practice cut. Time alone
    /// cannot distinguish a removed LN endpoint from a tap in the same chord.
    pub fn judges_for_section(&self, section: &PlayableChart) -> Arc<[Judge]> {
        let kept: std::collections::HashSet<_> = section
            .lane_notes
            .iter()
            .flatten()
            .filter(|note| note.kind != NoteKind::Invisible)
            .map(|note| note.id)
            .collect();
        let mut next = 0usize;
        self.judges
            .iter()
            .copied()
            .filter(|&judge| {
                // As in next_through, an empty POOR belongs to the following
                // note, or to the last one when the history ends with it.
                let note = &self.notes[next.min(self.notes.len() - 1)];
                next += usize::from(judge != Judge::EmptyPoor);
                note.note_id.is_some_and(|id| kept.contains(&id))
            })
            .collect()
    }

    pub(super) fn is_finished(&self) -> bool {
        self.next_judge == self.judges.len()
    }

    pub(super) fn next_through(&mut self, now: TimeUs) -> Option<JudgementEvent> {
        let &judge = self.judges.get(self.next_judge)?;
        // An LR2 empty POOR is between notes. Show it at the next placement
        // (the final placement for trailing empty POORs), without consuming it.
        let note = &self.notes[self.next_note.min(self.notes.len() - 1)];
        if note.time > now {
            return None;
        }
        self.next_judge += 1;
        let mut event = note.clone();
        event.judge = judge;
        if judge == Judge::EmptyPoor {
            event.note_id = None;
            event.advances_score = false;
        } else {
            self.next_note += 1;
        }
        Some(event)
    }
}

/// Battle presentation can retain display-only state alongside an independent
/// opponent. Independent judging remains the authority for opponent display.
#[derive(Default)]
pub struct OpponentRuntime {
    pub score: Option<ScoreState>,
    pub gauge: Option<GaugeState>,
    pub independent: Option<BattleOpponentSession>,
    pub gauge_increase_started_at: Option<TimeUs>,
    pub gauge_max_started_at: Option<TimeUs>,
    pub full_combo_started_at: Option<TimeUs>,
}

pub struct OpponentDisplayState<'a> {
    pub score: &'a ScoreState,
    pub gauge: &'a GaugeState,
    pub total_notes: u32,
    pub gauge_increase_started_at: Option<TimeUs>,
    pub gauge_max_started_at: Option<TimeUs>,
    full_combo_started_at: Option<TimeUs>,
    independent: bool,
}

impl OpponentRuntime {
    pub fn display_state(&self, primary_total_notes: u32) -> Option<OpponentDisplayState<'_>> {
        if let Some(opponent) = &self.independent {
            return Some(OpponentDisplayState {
                score: &opponent.score,
                gauge: &opponent.gauge,
                total_notes: opponent.scored_total_notes,
                gauge_increase_started_at: opponent.gauge_increase_started_at,
                gauge_max_started_at: opponent.gauge_max_started_at,
                full_combo_started_at: opponent.full_combo_started_at,
                independent: true,
            });
        }
        Some(OpponentDisplayState {
            score: self.score.as_ref()?,
            gauge: self.gauge.as_ref()?,
            total_notes: primary_total_notes,
            gauge_increase_started_at: self.gauge_increase_started_at,
            gauge_max_started_at: self.gauge_max_started_at,
            full_combo_started_at: self.full_combo_started_at,
            independent: false,
        })
    }
}

impl OpponentDisplayState<'_> {
    pub fn full_combo_elapsed_ms(&self, now: TimeUs) -> Option<i32> {
        let started_at = self.full_combo_started_at?;
        let elapsed = now.0 - started_at.0;
        // Preserve the display-only future-timer gate and independent timer clamp.
        (self.independent || elapsed >= 0)
            .then_some((elapsed / 1_000).clamp(0, i32::MAX as i64) as i32)
    }
}
