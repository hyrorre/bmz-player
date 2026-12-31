//! LR2 (OpenLR2-compatible) judgement.
//!
//! [`LegacyJudge`] holds the state only LR2 has: OpenLR2's processed-note
//! counter, its per-lane free buffer slots and the inline mine switch. The
//! polling functions work on a [`LegacyPoll`], a pair of the shared
//! [`JudgeCore`] and the [`LegacyJudge`], so only an LR2 engine can reach
//! them.

use super::*;

mod auto;
pub(super) mod cap;
pub(super) mod mine;

pub(crate) use mine::LegacyLaneKey;

/// OpenLR2 polls P1 scratch/keys, then P2 scratch/keys.
pub const LEGACY_LANE_ORDER: [Lane; LEGACY_LANE_COUNT] = [
    Lane::Scratch,
    Lane::Key1,
    Lane::Key2,
    Lane::Key3,
    Lane::Key4,
    Lane::Key5,
    Lane::Key6,
    Lane::Key7,
    Lane::Scratch2,
    Lane::Key8,
    Lane::Key9,
    Lane::Key10,
    Lane::Key11,
    Lane::Key12,
    Lane::Key13,
    Lane::Key14,
];

/// Where a lane's cursor is among OpenLR2's free buffer slots.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct LegacyFreeSlots {
    /// The cursor is in the free slots after the lane's objects.
    pub(super) entered: bool,
    /// Free buffer slots judged so far.
    pub(super) used: u32,
    /// An invisible note was passed before any free slot was judged: OpenLR2 set the lane's last
    /// keysound, which no later call clears, so the lane judges no free slot. A BPM reflection that
    /// takes the judge time back before that note does not undo it.
    pub(super) silenced: bool,
}

/// State only the LR2 rule has.
#[derive(Debug, Clone)]
pub struct LegacyJudge {
    pub(super) inline_mines: bool,
    /// The lanes of the second player (G-BATTLE's 2P side). OpenLR2's `note_current` and
    /// `totalnotes` are per player; all `false` for a single player.
    pub(super) second_player_lanes: [bool; LANE_COUNT],
    /// OpenLR2's `note_current` of each player: LR2 judgements other than EMPTY POOR.
    pub(super) note_current: [u32; 2],
    /// Per lane, OpenLR2's free buffer slots and whether its objects are all mines
    /// (computed on use).
    pub(super) lane_buffers: [Option<(u32, bool)>; LANE_COUNT],
    pub(super) read_past_lane_buffer: bool,
    pub(super) free_slots: [LegacyFreeSlots; LANE_COUNT],
    /// Per lane, the position in the lane's notes up to which potions have
    /// passed. Mines have their own cursor, so neither loses the other.
    pub(super) potion_cursor: [usize; LANE_COUNT],
    /// The potions the cursors passed, whether a held key recovered them or not, in a chart with a
    /// dynamic `#CONDITIONAL`. A branch replaces the chart and the cursors start again from its
    /// notes; a potion that was passed is never passed twice.
    pub(super) passed_potions: std::collections::HashSet<NoteId>,
    /// The mines the lane cursors consumed (hit or let go), in a chart with a dynamic
    /// `#CONDITIONAL`, so that a mine a press hit before the branch is not hit again by the
    /// replaced chart's cursor.
    pub(super) consumed_mines: std::collections::HashSet<NoteId>,
    /// The first player's scored note count, which OpenLR2 keeps from loading (`totalnotes` is not
    /// counted again during play), when a battle chart's second player's lanes only show the
    /// opponent. Both players use it.
    scored_cap_override: Option<u32>,
    /// The scored note count of each player OpenLR2's cap compares `note_current` with, which
    /// counts the end of a CN / HCN as a note. Computed on first use.
    scored_cap: std::cell::Cell<[Option<u32>; 2]>,
}

impl LegacyJudge {
    pub(super) fn new() -> Self {
        Self {
            inline_mines: false,
            second_player_lanes: [false; LANE_COUNT],
            note_current: [0; 2],
            lane_buffers: [None; LANE_COUNT],
            read_past_lane_buffer: false,
            free_slots: [LegacyFreeSlots::default(); LANE_COUNT],
            potion_cursor: [0; LANE_COUNT],
            passed_potions: std::collections::HashSet::new(),
            consumed_mines: std::collections::HashSet::new(),
            scored_cap_override: None,
            scored_cap: std::cell::Cell::new([None; 2]),
        }
    }

    /// Forgets the buffers computed from a chart that was replaced.
    pub(super) fn rebind_chart(&mut self) {
        self.lane_buffers = [None; LANE_COUNT];
        self.scored_cap.set([None; 2]);
    }

    /// A viewer seek restarts the lanes' cursors and the processed-note counter.
    pub(super) fn skip_before(&mut self, chart: &PlayableChart, start_time: TimeUs) {
        self.note_current = [0; 2];
        self.free_slots = [LegacyFreeSlots::default(); LANE_COUNT];
        self.passed_potions.clear();
        self.consumed_mines.clear();
        for &lane in chart.layout_key_mode().active_lanes() {
            self.potion_cursor[lane.index()] = chart.first_note_index_at_or_after(lane, start_time);
        }
    }

    /// The player a lane belongs to: 1 for the second player's lanes.
    pub(super) fn player_of(&self, lane: Lane) -> usize {
        usize::from(self.second_player_lanes[lane.index()])
    }

    /// The scored judgements of `outcome` in the player of `lane`.
    pub(super) fn scored_in(&self, outcome: &JudgeOutcome, lane: Lane) -> u32 {
        let player = self.player_of(lane);
        outcome
            .events
            .iter()
            .filter(|e| {
                e.affects_score && e.judge != Judge::EmptyPoor && self.player_of(e.lane) == player
            })
            .count() as u32
    }

    /// The scored note count of a player: his lanes' scored notes (a single player has them all).
    fn scored_cap_of(&self, chart: &PlayableChart, player: usize) -> u32 {
        if let Some(cap) = self.scored_cap.get()[player] {
            return cap;
        }
        let cap = if let Some(cap) = self.scored_cap_override {
            cap
        } else if self.second_player_lanes.iter().any(|&second| second) {
            let excluded: [bool; LANE_COUNT] =
                std::array::from_fn(|i| self.second_player_lanes[i] != (player == 1));
            crate::score::scored_note_count_excluding_lanes(chart, &excluded)
        } else {
            crate::score::scored_note_count(chart)
        };
        let mut caps = self.scored_cap.get();
        caps[player] = Some(cap);
        self.scored_cap.set(caps);
        cap
    }

    /// Whether OpenLR2 refuses to judge a single note of `lane` now. `pending` counts
    /// judgements of the current call (in the lane's player) that are not yet in the total.
    pub(super) fn capped(&self, chart: &PlayableChart, lane: Lane, pending: u32) -> bool {
        if !cap::has_lane_buffer(chart) {
            return false;
        }
        let player = self.player_of(lane);
        self.note_current[player] + pending >= self.scored_cap_of(chart, player)
    }

    /// The candidate of a press on the lane's first note. A single note is
    /// not judged once the cap is reached.
    pub(super) fn press_candidate(
        &self,
        core: &JudgeCore,
        chart: &PlayableChart,
        input: InputEvent,
        windows: JudgeWindow,
    ) -> Option<PressCandidate> {
        let capped = self.capped(chart, input.lane, 0);
        next_unjudged_press_reference_note(
            chart,
            input.lane,
            core.lanes[input.lane.index()].next_note_index,
            &core.judged_notes,
        )
        .filter(|(_, note)| !(capped && note.kind == NoteKind::Tap))
        .and_then(|(_, note)| {
            legacy_press_candidate(note, legacy_exact_ms(chart, note), input.time, windows)
        })
    }
}

/// The shared state and the LR2 state of one engine, borrowed together.
pub struct LegacyPoll<'a> {
    pub(super) core: &'a mut JudgeCore,
    pub(super) legacy: &'a mut LegacyJudge,
}

/// How an engine's time advances, derived from its rule.
pub enum Progression<'a> {
    /// Inputs and passage in time order.
    Ordered,
    /// OpenLR2's integer-millisecond polls.
    LegacyPoll(LegacyPoll<'a>),
}

impl JudgeEngine {
    /// The LR2 view of this engine, or `None` for another rule.
    pub(super) fn legacy_poll(&mut self) -> Option<LegacyPoll<'_>> {
        match &mut self.rule {
            RuleJudge::Legacy(legacy) => Some(LegacyPoll { core: &mut self.core, legacy }),
            RuleJudge::Standard(_) => None,
        }
    }

    /// Whether OpenLR2 refuses to judge a single note now. `pending` counts
    /// judgements of the current call that are not yet in the total.
    pub(super) fn legacy_capped(&self, chart: &PlayableChart, lane: Lane, pending: u32) -> bool {
        self.rule.legacy().is_some_and(|legacy| legacy.capped(chart, lane, pending))
    }

    /// Sets the second player's lanes (G-BATTLE's 2P side, for the cap). Ignored outside LR2.
    pub fn set_legacy_second_player_lanes(&mut self, lanes: [bool; LANE_COUNT]) {
        if let RuleJudge::Legacy(legacy) = &mut self.rule
            && legacy.second_player_lanes != lanes
        {
            legacy.second_player_lanes = lanes;
            legacy.scored_cap.set([None; 2]);
        }
    }

    /// Sets the note count the cap compares with (see `LegacyJudge::scored_cap_override`).
    /// Ignored outside LR2.
    pub fn set_legacy_scored_cap(&mut self, cap: Option<u32>) {
        if let RuleJudge::Legacy(legacy) = &mut self.rule
            && legacy.scored_cap_override != cap
        {
            legacy.scored_cap_override = cap;
            legacy.scored_cap.set([None; 2]);
        }
    }

    /// The LR2 processed-note count (`note_current`) for the first player.
    #[cfg(test)]
    pub(crate) fn legacy_note_current_for_test(&self) -> Option<u32> {
        self.rule.legacy().map(|legacy| legacy.note_current[0])
    }

    /// Adds a finished call's judgements to OpenLR2's `note_current`.
    pub(super) fn count_legacy_judgements(&mut self, outcome: &JudgeOutcome) {
        if let RuleJudge::Legacy(legacy) = &mut self.rule {
            for event in
                outcome.events.iter().filter(|e| e.affects_score && e.judge != Judge::EmptyPoor)
            {
                legacy.note_current[legacy.player_of(event.lane)] += 1;
            }
        }
    }

    /// Counts the judgements a viewer seek filled in as PGREAT (the notes before the resume
    /// position) in OpenLR2's `note_current`, as the play from the start would have, so the
    /// processed-note cap does not restart from 0 after the seek. Ignored outside LR2.
    pub fn count_legacy_prefilled(&mut self, events: &[JudgementEvent]) {
        if let RuleJudge::Legacy(legacy) = &mut self.rule {
            for event in events.iter().filter(|e| e.affects_score && e.judge != Judge::EmptyPoor) {
                legacy.note_current[legacy.player_of(event.lane)] += 1;
            }
        }
    }

    /// Index of the first mine of the lane that has not been consumed yet.
    pub(super) fn legacy_pending_mine(
        &mut self,
        chart: &PlayableChart,
        lane: Lane,
    ) -> Option<usize> {
        self.legacy_poll()?.pending_mine(chart, lane)
    }

    pub(crate) fn process_legacy_mine_head(
        &mut self,
        chart: &PlayableChart,
        lane: Lane,
        key: LegacyLaneKey,
        judge_time: TimeUs,
        event_time: TimeUs,
    ) -> Option<JudgeOutcome> {
        self.legacy_poll()?.process_mine_head(chart, lane, key, judge_time, event_time)
    }

    /// One `ProcNoteOnTiming` call on a lane whose cursor is in the free slots.
    /// `None` when it is not. `press` is a new key-down edge.
    pub(super) fn process_legacy_free_slot(
        &mut self,
        chart: &PlayableChart,
        lane: Lane,
        press: bool,
        judge_time: TimeUs,
        event_time: TimeUs,
    ) -> Option<JudgeOutcome> {
        self.legacy_poll()?.process_free_slot(chart, lane, press, judge_time, event_time)
    }

    /// Enables the OpenLR2 inline mine handling. Ignored outside LR2.
    pub fn set_legacy_inline_mines(&mut self, enabled: bool) {
        if let RuleJudge::Legacy(legacy) = &mut self.rule {
            legacy.inline_mines = enabled;
        }
    }

    pub fn legacy_inline_mines(&self) -> bool {
        self.rule.legacy().is_some_and(|legacy| legacy.inline_mines)
    }

    /// A miss can leave a mine at the head of an otherwise exhausted lane.
    pub(crate) fn next_legacy_mine_time(&self, chart: &PlayableChart) -> Option<TimeUs> {
        let legacy = self.rule.legacy()?;
        chart
            .layout_key_mode()
            .active_lanes()
            .iter()
            .filter_map(|&lane| {
                let from = self.core.lanes[lane.index()].next_mine_index;
                chart
                    .notes_for_lane(lane)
                    .get(from..)?
                    .iter()
                    .find(|note| {
                        note.kind == NoteKind::Mine && !legacy.consumed_mines.contains(&note.id)
                    })
                    .map(|note| note.time)
            })
            .min()
    }

    /// Whether this play reached a lane state where OpenLR2 reads memory past
    /// a lane buffer, so its further result is undefined.
    pub fn legacy_read_past_lane_buffer(&self) -> bool {
        self.rule.legacy().is_some_and(|legacy| legacy.read_past_lane_buffer)
    }

    /// One idle-lane poll, as ProcNoteOnTiming does when there is no key edge.
    pub fn process_legacy_idle_lane(
        &mut self,
        chart: &PlayableChart,
        lane: Lane,
        now: TimeUs,
        play_keysound: bool,
    ) -> JudgeOutcome {
        self.process_legacy_lane_poll(chart, lane, now, false, play_keysound)
    }

    /// One poll of a lane without a key edge. `held` is OpenLR2's
    /// `keypress == 2`; it matters only for a passing inline mine.
    pub fn process_legacy_lane_poll(
        &mut self,
        chart: &PlayableChart,
        lane: Lane,
        now: TimeUs,
        held: bool,
        play_keysound: bool,
    ) -> JudgeOutcome {
        self.process_legacy_lane_poll_at(chart, lane, now, now, held, play_keysound)
    }

    /// [`Self::process_legacy_lane_poll`] with the poll's judgement time,
    /// which a BPM reflection folds back from `now`.
    pub fn process_legacy_lane_poll_at(
        &mut self,
        chart: &PlayableChart,
        lane: Lane,
        now: TimeUs,
        judge_time: TimeUs,
        held: bool,
        play_keysound: bool,
    ) -> JudgeOutcome {
        if chart.notes_for_lane(lane).is_empty() {
            return JudgeOutcome::default();
        }
        if let Some(empty_slot) = self.process_legacy_free_slot(chart, lane, false, judge_time, now)
        {
            self.count_legacy_judgements(&empty_slot);
            return empty_slot;
        }
        let key = if held { LegacyLaneKey::Hold } else { LegacyLaneKey::Idle };
        if let Some(mine) = self.process_legacy_mine_head(chart, lane, key, judge_time, now) {
            return mine;
        }
        self.process_misses_at_filtered(chart, now, |_| judge_time, play_keysound, Some(lane), held)
    }

    /// The potions of the lane that passed by `judge_time`. A held key
    /// recovers; an AUTO lane (`held == false`) only moves the cursor. A potion at or after
    /// `before` (the next branch evaluation, when one is left) does not pass yet: the chart that
    /// replaces this one decides which potions are there.
    pub fn pass_legacy_potions(
        &mut self,
        chart: &PlayableChart,
        lane: Lane,
        judge_time: TimeUs,
        held: bool,
        before: Option<TimeUs>,
    ) -> JudgeOutcome {
        match self.progression() {
            Progression::LegacyPoll(mut poll) => {
                poll.pass_potions(chart, lane, judge_time, held, before)
            }
            Progression::Ordered => JudgeOutcome::default(),
        }
    }

    /// FREE ZONEs that ended by `now`, at the end of a poll.
    pub fn settle_legacy_free_zones(&mut self, chart: &PlayableChart, now: TimeUs) -> JudgeOutcome {
        self.finish_outcome(chart, JudgeOutcome::default(), Some(now))
    }

    /// The potion cursors, to restore after a branch replaces the chart.
    pub fn potion_cursors(&self) -> [usize; LANE_COUNT] {
        self.rule.legacy().map_or([0; LANE_COUNT], |legacy| legacy.potion_cursor)
    }

    /// Resumes the potions at the cursors of the replaced chart, but no later
    /// than the first note at or after `at`. (`partition_point` needs time-sorted lanes; a chart in
    /// OpenLR2's order is restored by [`Self::restore_legacy_cursors`].)
    pub fn restore_potion_cursors(
        &mut self,
        chart: &PlayableChart,
        cursors: [usize; LANE_COUNT],
        at: TimeUs,
    ) {
        if let RuleJudge::Legacy(legacy) = &mut self.rule {
            for &lane in chart.layout_key_mode().active_lanes() {
                legacy.potion_cursor[lane.index()] = cursors[lane.index()]
                    .min(chart.notes_for_lane(lane).partition_point(|n| n.time < at));
            }
        }
    }

    /// Restores the potion and mine cursors of a chart in OpenLR2's order, which a branch
    /// replaced: each cursor stops at the first potion that has not passed and the first mine that
    /// has not been consumed. Returns whether this is an LR2 engine (nothing is restored
    /// otherwise).
    pub fn restore_legacy_cursors(&mut self, chart: &PlayableChart) -> bool {
        let RuleJudge::Legacy(legacy) = &mut self.rule else { return false };
        for &lane in chart.layout_key_mode().active_lanes() {
            let notes = chart.notes_for_lane(lane);
            legacy.potion_cursor[lane.index()] = notes
                .iter()
                .take_while(|n| n.kind != NoteKind::Potion || legacy.passed_potions.contains(&n.id))
                .count();
            self.core.lanes[lane.index()].next_mine_index = notes
                .iter()
                .take_while(|n| n.kind != NoteKind::Mine || legacy.consumed_mines.contains(&n.id))
                .count();
        }
        true
    }

    /// Whether this engine advances on OpenLR2's polling clock.
    pub fn is_legacy(&self) -> bool {
        self.rule.is_legacy()
    }

    /// How this engine's time advances.
    pub fn progression(&mut self) -> Progression<'_> {
        match self.legacy_poll() {
            Some(poll) => Progression::LegacyPoll(poll),
            None => Progression::Ordered,
        }
    }
}

impl LegacyPoll<'_> {
    /// Passes the lane's potions whose millisecond has been polled. The key
    /// state is the one after this poll's inputs, so a press and a release in
    /// the potion's millisecond decide by their order of polling.
    pub(super) fn pass_potions(
        &mut self,
        chart: &PlayableChart,
        lane: Lane,
        judge_time: TimeUs,
        held: bool,
        before: Option<TimeUs>,
    ) -> JudgeOutcome {
        let mut outcome = JudgeOutcome::default();
        let notes = chart.notes_for_lane(lane);
        let dynamic = chart.metadata.conditional.is_some();
        let cursor = &mut self.legacy.potion_cursor[lane.index()];
        let poll_ms = judge_time.0 / 1_000;
        while let Some(note) = notes.get(*cursor) {
            if note.time.0 / 1_000 > poll_ms {
                break;
            }
            let is_potion = note.kind == NoteKind::Potion;
            if is_potion && before.is_some_and(|before| note.time >= before) {
                break;
            }
            *cursor += 1;
            if is_potion {
                // A potion the replaced chart already passed is not recovered a second time.
                let first = !dynamic || self.legacy.passed_potions.insert(note.id);
                if first && held {
                    outcome.potion_hits.push(JudgeCore::potion_hit(note));
                }
            }
        }
        outcome
    }
}

impl JudgeEngine {
    /// BAD recursion uses the single-note window, including on a normal LN.
    /// Extended long notes still need the same hold state as a direct press.
    /// Returns true only when another single-note BAD can continue the chain.
    pub(super) fn process_legacy_recursive_single(
        &mut self,
        chart: &PlayableChart,
        input: InputEvent,
        event_time: TimeUs,
        outcome: &mut JudgeOutcome,
    ) -> bool {
        let pending = cap::legacy_scored(outcome);
        let Some(mut poll) = self.legacy_poll() else { return false };
        if let Some(mine) = poll.process_recursive_mine(chart, input, event_time) {
            append_outcome(outcome, mine);
            return false;
        }
        let state = &poll.core.lanes[input.lane.index()];
        let Some((index, note)) = next_unjudged_press_reference_note(
            chart,
            input.lane,
            state.next_note_index,
            &poll.core.judged_notes,
        ) else {
            if let Some(slots) = poll.recurse_into_free_slot(chart, input, event_time, pending) {
                append_outcome(outcome, slots);
            }
            return false;
        };
        if poll.legacy.capped(chart, input.lane, pending) {
            return false;
        }
        let mut single = note.clone();
        single.kind = NoteKind::Tap;
        let windows =
            press_window(self.core.window_set, self.core.scratch_lane_mask[input.lane.index()]);
        let Some(candidate) =
            legacy_press_candidate(&single, legacy_exact_ms(chart, note), input.time, windows)
                .filter(|candidate| candidate.judge != Judge::EmptyPoor)
        else {
            return false;
        };
        if note.kind == NoteKind::LongStart
            && LongHead::find(chart, self.core.chart_index.as_deref(), note.id)
                .is_some_and(|head| head.mode != LongNoteMode::Ln)
        {
            let hold = self.apply_press_candidate(chart, input, event_time, windows, candidate);
            append_outcome(outcome, hold);
            return false;
        }
        self.core.judged_notes.insert(note.id, candidate.judge);
        self.core.lanes[input.lane.index()].next_note_index = index + 1;
        self.core.lanes[input.lane.index()].last_press_time = Some(note.time);
        outcome.consumed_input = true;
        outcome.events.push(JudgementEvent {
            note_id: Some(note.id),
            lane: input.lane,
            judge: candidate.judge,
            side: side_from_delta(candidate.delta.0),
            delta: candidate.delta,
            time: event_time,
            affects_score: true,
            advances_score: true,
        });
        outcome.keysounds.push(KeySoundEvent {
            note_id: note.id,
            time: event_time,
            trigger: KeySoundTrigger::NoteJudged,
        });
        candidate.judge == Judge::Bad
    }
}

impl LegacyPoll<'_> {
    /// A new key edge while an LR2 LN is held. ProcLongnote evaluates it
    /// even while active; it overwrites the provisional head grade, not the
    /// score.
    pub(super) fn ln_repress(
        &mut self,
        chart: &PlayableChart,
        input: InputEvent,
        event_time: TimeUs,
        mut active: ActiveLongNote,
    ) -> JudgeOutcome {
        let head_time = chart.long_notes[active.pair_index].start_time;
        let delta = TimeUs(legacy_offset(input.time, head_time));
        let windows =
            press_window(self.core.window_set, self.core.scratch_lane_mask[input.lane.index()]);
        if let Some(grade) = classify_normal_delta(delta.0, windows) {
            active.start_judge = grade;
            active.start_delta = delta;
            self.core.judged_notes.insert(active.start_note_id, grade);
            self.core.lanes[input.lane.index()].active_long = Some(active);
            return JudgeOutcome {
                consumed_input: true,
                events: vec![JudgementEvent {
                    note_id: Some(active.start_note_id),
                    lane: input.lane,
                    judge: grade,
                    side: side_from_delta(delta.0),
                    delta,
                    time: event_time,
                    affects_score: false,
                    advances_score: false,
                }],
                keysounds: vec![KeySoundEvent {
                    note_id: active.start_note_id,
                    time: event_time,
                    trigger: KeySoundTrigger::NoteJudged,
                }],
                ..Default::default()
            };
        }
        if -delta.0 < windows.empty_poor_fast_us {
            return empty_poor(
                input.lane,
                TimingSide::Fast,
                delta,
                event_time,
                active.start_note_id,
                Vec::new(),
            );
        }
        JudgeOutcome::default()
    }
}

/// The judgement of releasing an LR2 LN: `(judge, reported delta, release
/// delta, early-release mute limit)`.
///
/// Releasing before the end minus the GOOD margin is BAD; otherwise the head
/// judgement stands. The margin comes from the start window, not from the
/// CN / HCN end window.
pub(super) fn ln_release_judgement(
    active: ActiveLongNote,
    release_time: TimeUs,
    start_window: JudgeWindow,
) -> (Judge, TimeUs, TimeUs, i64) {
    let margin = legacy_ln_margin_us(start_window);
    let release = TimeUs(legacy_offset(release_time, active.end.end_time));
    let grade = if release.0 < -margin { Judge::Bad } else { active.start_judge };
    // LR2 reports the head offset with the final judgement.
    // It stops the head keysound only in the early-release
    // branch, decided on the same integer milliseconds.
    (grade, active.start_delta, release, margin)
}

/// LR2 compares the integer millisecond positions of input and note.
pub(super) fn legacy_offset(input: TimeUs, note: TimeUs) -> i64 {
    (input.0 / 1_000 - note.0 / 1_000) * 1_000
}

/// LR2 の LN 始点見逃し期限と終端早離し許容に使う幅。
///
/// OpenLR2 はどちらも GOOD 幅を使うが、BMZ の NO GOOD / NO GREAT はタップの
/// GOOD / GREAT 帯だけを 0 にする。0 をそのまま LN へ流用すると、有効な
/// PGREAT / GREAT 帯の入力まで LN で失敗するため、有効な帯の最大幅を使う。
pub(super) fn legacy_ln_margin_us(windows: JudgeWindow) -> i64 {
    let [pgreat, great, good] = windows.bands(false);
    pgreat.max(great).max(good)
}

/// OpenLR2's double `realTiming` of an LR2 note, when the chart has it.
pub(super) fn legacy_exact_ms(chart: &PlayableChart, note: &NoteEvent) -> Option<f64> {
    chart.metadata.legacy_note_ms.as_ref()?.get(&note.id).copied()
}

/// OpenLR2: `(double)timing - realTiming > judgetime`. The double subtraction
/// rounds, so a note a few ulps below a whole millisecond can pass one poll
/// later than its µs-floored time says; `exact_ms` gives the same result.
pub(super) fn legacy_note_expired(
    note: &NoteEvent,
    exact_ms: Option<f64>,
    now: TimeUs,
    windows: JudgeWindow,
) -> bool {
    let late_limit = match note.kind {
        NoteKind::LongStart => legacy_ln_margin_us(windows),
        _ => windows.bad_slow_us,
    };
    match exact_ms {
        Some(ms) => (now.0 / 1_000) as f64 - ms > late_limit as f64 / 1_000.0,
        None => now.0 / 1_000 * 1_000 - note.time.0 > late_limit,
    }
}

pub(super) fn legacy_press_candidate(
    note: &NoteEvent,
    exact_ms: Option<f64>,
    input: TimeUs,
    windows: JudgeWindow,
) -> Option<PressCandidate> {
    if legacy_note_expired(note, exact_ms, input, windows) {
        return None;
    }

    let delta = legacy_offset(input, note.time);
    let judge = classify_normal_delta(delta, windows).or_else(|| {
        (delta > -windows.empty_poor_fast_us && delta < 0).then_some(Judge::EmptyPoor)
    })?;
    Some(PressCandidate { note_id: note.id, judge, delta: TimeUs(delta) })
}
