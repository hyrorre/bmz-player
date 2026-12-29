use super::*;

/// Let the original chart resolve competing replay presses at both edges.
/// Only the surviving note IDs contribute to the round or appear on screen.
#[derive(Debug)]
pub struct PracticeReplaySection {
    pub chart: Arc<PlayableChart>,
    range: std::ops::Range<TimeUs>,
    notes: HashSet<NoteId>,
    pairs: HashMap<NoteId, usize>,
    source_indices: [Vec<usize>; LANE_COUNT],
    pub(super) has_hln: bool,
    pub(super) has_hcn: bool,
    pub(super) last_input: Option<TimeUs>,
}

impl ReplayPlayer {
    pub fn set_practice_section(
        &mut self,
        source: &PlayableChart,
        chart: Arc<PlayableChart>,
        range: std::ops::Range<TimeUs>,
    ) {
        self.apply_chart_start_margin(source.metadata.start_note_margin);
        let last_input =
            self.events.iter().filter(|e| range.contains(&e.time)).map(|e| e.delivery_time()).max();
        let notes = chart
            .lane_notes
            .iter()
            .flatten()
            .filter(|n| n.kind != NoteKind::Invisible && range.contains(&n.time))
            .map(|n| n.id)
            .collect();
        let mut pairs = HashMap::with_capacity(chart.long_notes.len());
        let (mut has_hln, mut has_hcn) = (false, false);
        for (i, pair) in chart.long_notes.iter().enumerate() {
            let mode = pair.mode.unwrap_or(chart.metadata.long_note_mode);
            has_hln |= mode == LongNoteMode::Hln;
            has_hcn |= mode == LongNoteMode::Hcn;
            pairs.insert(pair.start_note_id, i);
        }
        // A cut is an ordered subsequence, including original invisible notes.
        // Neither a fixed offset nor a timestamp handles holes within a chord.
        let source_indices = std::array::from_fn(|i| {
            let mut kept = chart.lane_notes[i].iter().peekable();
            source.lane_notes[i]
                .iter()
                .enumerate()
                .filter_map(|(index, note)| kept.next_if(|n| n.id == note.id).map(|_| index))
                .collect()
        });
        self.practice_section = Some(Arc::new(PracticeReplaySection {
            chart,
            range,
            notes,
            pairs,
            source_indices,
            has_hln,
            has_hcn,
            last_input,
        }));
    }
}

impl PracticeReplaySection {
    pub fn lane_cursor(&self, lane: Lane, source_cursor: usize) -> usize {
        self.source_indices[lane.index()].partition_point(|&index| index < source_cursor)
    }

    pub fn pair_index(&self, start: NoteId) -> Option<usize> {
        self.pairs.get(&start).copied()
    }

    pub(super) fn retain_effects(&self, outcome: &mut JudgeOutcome) {
        // Empty POORs and LR2 empty-slot judgements have no target note.
        outcome.events.retain(|e| match e.note_id {
            Some(id) => self.notes.contains(&id),
            None => self.range.contains(&e.time),
        });
        outcome.mine_hits.retain(|hit| self.notes.contains(&hit.note_id));
        outcome.potion_hits.retain(|hit| self.notes.contains(&hit.note_id));
        outcome.hold_ticks.retain(|tick| self.notes.contains(&tick.start_note_id));
    }
}

impl BattleOpponentSession {
    pub fn practice_section(&self) -> Option<&PracticeReplaySection> {
        self.replay_player.as_ref()?.practice_section.as_deref()
    }

    pub fn display_chart(&self) -> &Arc<PlayableChart> {
        self.practice_section().map_or(&self.chart, |section| &section.chart)
    }
}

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
    /// A second human on this machine owns a full SP judge and lane settings.
    pub local: Option<Box<LocalBattlePlayer>>,
    /// The other human's judge has no nested opponent of its own.
    pub local_secondary: bool,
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
        if let Some(player) = &self.local {
            let other = &player.session;
            return Some(OpponentDisplayState {
                score: &other.score,
                gauge: &other.gauge,
                total_notes: other.scored_total_notes,
                gauge_increase_started_at: other.gauge_increase_started_at,
                gauge_max_started_at: other.gauge_max_started_at,
                full_combo_started_at: other.full_combo_started_at,
                independent: true,
            });
        }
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
