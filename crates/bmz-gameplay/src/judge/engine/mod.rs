use std::collections::{BTreeSet, HashMap, HashSet};

use bmz_chart::model::{LongNoteMode, NoteEvent, NoteKind, PlayableChart};
use bmz_core::ids::NoteId;
use bmz_core::input::{InputEvent, InputKind, InputSource, ScratchDirection};
use bmz_core::judge::{Judge, TimingSide};
use bmz_core::key_mode::RuleKeyMode;
use bmz_core::lane::{LANE_COUNT, LEGACY_LANE_COUNT, Lane};
use bmz_core::time::TimeUs;

use super::model::{
    ActiveLongNote, JudgeAlgorithm, JudgeOutcome, JudgeWindow, JudgeWindows, JudgementEvent,
    KeySoundEvent, KeySoundTrigger, LaneJudgeState, LongNoteEndRef, MineHitEvent,
    PendingLongRelease, ScratchPressSuppression,
};
use crate::rule::RuleMode;

mod chart_index;
mod core;
mod helpers;
mod hln;
mod kaleid;
mod legacy;
mod long;
mod standard;

pub use chart_index::ChartIndex;
use chart_index::LongHead;
pub use core::JudgeCore;
pub use legacy::{LEGACY_LANE_ORDER, LegacyJudge, LegacyPoll, Progression};
pub use standard::{StandardJudge, StandardRule};

use helpers::*;
pub(crate) use legacy::LegacyLaneKey;
use legacy::{legacy_exact_ms, legacy_ln_margin_us, legacy_note_expired, legacy_offset};
use long::*;
use standard::lr2oraja_multi_bad_candidates;

/// The rule-specific half of a [`JudgeEngine`].
#[derive(Debug, Clone)]
pub enum RuleJudge {
    /// Beatoraja / LR2oraja / DX MODE.
    Standard(StandardJudge),
    /// LR2.
    Legacy(Box<LegacyJudge>),
}

impl RuleJudge {
    fn new(rule_mode: RuleMode) -> Self {
        match rule_mode {
            RuleMode::Beatoraja => Self::Standard(StandardJudge::new(StandardRule::Beatoraja)),
            RuleMode::Lr2Oraja => Self::Standard(StandardJudge::new(StandardRule::Lr2Oraja)),
            RuleMode::Dx => Self::Standard(StandardJudge::new(StandardRule::Dx)),
            RuleMode::Lr2 => Self::Legacy(Box::new(LegacyJudge::new())),
        }
    }

    fn rule_mode(&self) -> RuleMode {
        match self {
            Self::Standard(standard) => standard.rule().rule_mode(),
            Self::Legacy(_) => RuleMode::Lr2,
        }
    }

    fn legacy(&self) -> Option<&LegacyJudge> {
        match self {
            Self::Legacy(legacy) => Some(legacy),
            Self::Standard(_) => None,
        }
    }

    fn is_legacy(&self) -> bool {
        matches!(self, Self::Legacy(_))
    }
}

#[derive(Debug, Clone)]
pub struct JudgeEngine {
    pub core: JudgeCore,
    rule: RuleJudge,
}

impl JudgeEngine {
    pub fn rule_mode(&self) -> RuleMode {
        self.rule.rule_mode()
    }

    pub fn rebind_chart(&mut self, old: &PlayableChart, new: &PlayableChart) {
        self.core.rebind_chart(old, new);
        if let RuleJudge::Legacy(legacy) = &mut self.rule {
            legacy.rebind_chart();
        }
    }

    pub fn is_note_started(&self, id: NoteId) -> bool {
        self.core.is_note_started(id)
    }
    pub fn new(windows: JudgeWindow) -> Self {
        Self::new_with_rule_mode(windows, RuleMode::Beatoraja)
    }

    pub fn new_with_rule_mode(windows: JudgeWindow, rule_mode: RuleMode) -> Self {
        Self::new_with_window_set(JudgeWindows::uniform(windows), rule_mode)
    }

    pub fn new_with_window_set(window_set: JudgeWindows, rule_mode: RuleMode) -> Self {
        Self::new_with_window_set_and_algorithm(window_set, rule_mode, JudgeAlgorithm::Combo)
    }

    pub fn new_with_window_set_and_algorithm(
        window_set: JudgeWindows,
        rule_mode: RuleMode,
        algorithm: JudgeAlgorithm,
    ) -> Self {
        Self::new_with_window_set_algorithm_and_keymode(
            window_set,
            rule_mode,
            algorithm,
            RuleKeyMode::K7,
        )
    }

    pub fn new_with_window_set_algorithm_and_keymode(
        window_set: JudgeWindows,
        rule_mode: RuleMode,
        algorithm: JudgeAlgorithm,
        key_mode: RuleKeyMode,
    ) -> Self {
        Self {
            core: JudgeCore::new(
                window_set,
                algorithm,
                bad_judge_vanish_for_keymode_and_rule_mode(key_mode, rule_mode),
            ),
            rule: RuleJudge::new(rule_mode),
        }
    }

    /// Applies `base` ranked by `percent` and scaled for the playback rate.
    pub fn set_ranked_window_set(
        &mut self,
        base: JudgeWindows,
        percent: i32,
        rule_mode: RuleMode,
        key_mode: RuleKeyMode,
        playback_rate_percent: u16,
    ) {
        self.core.set_ranked_window_set(base, percent, rule_mode, key_mode, playback_rate_percent);
    }

    pub fn set_window_set(&mut self, window_set: JudgeWindows) {
        self.core.set_window_set(window_set);
    }

    /// Overrides which chart lanes use the scratch press/LN windows. This is
    /// used when a source scratch is projected onto key lanes for 7K-to-9K.
    pub fn set_scratch_lane_mask(&mut self, scratch_lane_mask: [bool; LANE_COUNT]) {
        self.core.set_scratch_lane_mask(scratch_lane_mask);
    }

    /// Viewer の開始位置より前のノートを読み飛ばし、境界時刻のノートは残す。
    /// 開始位置をまたぐLN/CN/HCNはPGREAT始端として復元し、将来の終端入力を
    /// 通常どおり処理できる状態にする。
    pub fn skip_before(&mut self, chart: &PlayableChart, start_time: TimeUs) {
        if let RuleJudge::Legacy(legacy) = &mut self.rule {
            legacy.skip_before(chart, start_time);
        }
        self.core.skip_before(chart, start_time);
    }

    pub fn hln_body_visuals(
        &self,
    ) -> impl Iterator<Item = crate::judge::model::HlnBodyVisualState> + '_ {
        self.core.hln_body_visuals()
    }

    /// 表示状態 (押下中、再保持/失敗後、切替時刻、符号付き保持時間)。
    pub fn hln_body_state(
        &self,
        pair_index: usize,
        now: TimeUs,
    ) -> Option<(bool, bool, TimeUs, i64)> {
        self.core.hln_body_state(pair_index, now)
    }

    /// Moves every HLN on to `now`. The judgements it makes count as processed notes: this is the
    /// one place an LR2 poll's HLN judgements are added, so a caller does not add them again.
    pub(crate) fn advance_hln(&mut self, chart: &PlayableChart, now: TimeUs) -> JudgeOutcome {
        self.advance_hln_in(chart, now, None)
    }

    /// `advance_hln` for one lane's HLNs (`None`: every lane).
    pub(crate) fn advance_hln_in(
        &mut self,
        chart: &PlayableChart,
        now: TimeUs,
        only: Option<Lane>,
    ) -> JudgeOutcome {
        let outcome = self.core.advance_hln_in(chart, now, only);
        // An intermediate hold tick cannot settle the zone ahead of other lanes.
        self.finish_outcome(chart, outcome, None)
    }

    pub fn process_input(&mut self, chart: &PlayableChart, input: InputEvent) -> JudgeOutcome {
        self.process_input_at(chart, input, input.time, false)
    }

    pub(crate) fn process_input_at(
        &mut self,
        chart: &PlayableChart,
        input: InputEvent,
        judge_time: TimeUs,
        play_miss_keysound: bool,
    ) -> JudgeOutcome {
        self.process_input_with_auto_note(chart, input, judge_time, None, play_miss_keysound).0
    }

    /// `process_input_at`; an LR2 AUTO edge names the note it plays. Keep the press's own
    /// judgement separate from automatic hold endings and zone settlements at the same time.
    pub(crate) fn process_input_with_auto_note(
        &mut self,
        chart: &PlayableChart,
        input: InputEvent,
        judge_time: TimeUs,
        auto_note: Option<NoteId>,
        play_miss_keysound: bool,
    ) -> (JudgeOutcome, Option<JudgementEvent>) {
        self.core.mark_free_zone_input(chart, input);
        let mut outcome = self.advance_before_hold_edge(chart, input);
        let timed_input = InputEvent { time: judge_time, ..input };
        // An LR2 AUTO edge judges its note directly, apart from the paths
        // a manual press takes.
        let auto = self.rule.is_legacy() && input.source == InputSource::Auto;
        let empty_slot = if auto {
            None
        } else {
            self.process_legacy_free_slot(
                chart,
                input.lane,
                input.kind == InputKind::Press,
                judge_time,
                input.time,
            )
        };
        // A BSS reversal can earn POOR. Only the held charge end is eligible, never an
        // expired note or empty LR2 slot consumed by this poll.
        let bss_end = self.core.lanes[input.lane.index()]
            .active_long
            .as_ref()
            .and_then(|active| active.reverse_press_end(input));
        let mut input_outcome = if let Some(empty_slot) = empty_slot {
            empty_slot
        } else if auto {
            self.judge_auto_note(chart, timed_input, input.time, auto_note)
        } else {
            match input.kind {
                InputKind::Press => {
                    self.process_press(chart, timed_input, input.time, play_miss_keysound)
                }
                InputKind::Release => {
                    let mut expired = JudgeOutcome::default();
                    let mine = self.process_legacy_mine_head(
                        chart,
                        input.lane,
                        LegacyLaneKey::Release,
                        judge_time,
                        input.time,
                    );
                    if self.rule.is_legacy() && mine.is_none() {
                        self.settle_missed_notes_in_lane(
                            chart,
                            input.lane,
                            input.time,
                            judge_time,
                            play_miss_keysound,
                            true,
                            &mut expired,
                        );
                    }
                    if let Some(mine) = mine {
                        // A mine at the lane head takes this poll (OpenLR2 returns).
                        mine
                    } else if expired.events.is_empty() {
                        self.process_release(chart, timed_input, input.time)
                    } else {
                        expired.consumed_input = true;
                        expired
                    }
                }
            }
        };
        if judge_time != input.time {
            input_outcome.stamp_judgement_time(input.time);
        }
        // KeyPressLog latches the first judgement. In LR2 a BAD may
        // chain into a second hit without a second key press.
        let press = input_outcome
            .events
            .iter()
            .find(|event| {
                event.lane == input.lane
                    && event.time == input.time
                    && (event.judge != Judge::Poor
                        || bss_end.is_some_and(|id| event.note_id == Some(id)))
            })
            .filter(|event| input.kind == InputKind::Press && event.affects_score)
            .cloned();
        self.core.update_hln_input(chart, input, &mut input_outcome, self.rule.is_legacy(), false);
        outcome.press_judgement_note = input_outcome.press_judgement_note;
        append_outcome(&mut outcome, input_outcome);
        let outcome =
            self.finish_outcome(chart, outcome, (!self.rule.is_legacy()).then_some(input.time));
        (outcome, press)
    }

    // Integrate with the old key state even when the merged scratch edge is not scored.
    // An LR2 poll already advanced all lanes, so an edge advances its own lane alone.
    fn advance_before_hold_edge(
        &mut self,
        chart: &PlayableChart,
        input: InputEvent,
    ) -> JudgeOutcome {
        self.core.advance_hln_in(chart, input.time, self.rule.is_legacy().then_some(input.lane))
    }

    // Keep inner grades for zone settlement, but never count or publish them.
    fn finish_outcome(
        &mut self,
        chart: &PlayableChart,
        mut outcome: JudgeOutcome,
        settle_at: Option<TimeUs>,
    ) -> JudgeOutcome {
        self.core.filter_free_zone_outcome(chart, &mut outcome);
        if let Some(now) = settle_at {
            self.core.settle_free_zones(chart, now, &mut outcome);
        }
        self.count_legacy_judgements(&outcome);
        outcome
    }

    /// An LR2 poll judges a merged scratch edge only (see `legacy_scratch_edges`), but a long
    /// note's hold follows every edge of the key. This moves the hold state of HLN with an edge
    /// that is not judged; its sounds are in the outcome.
    pub fn process_unjudged_hold_edge(
        &mut self,
        chart: &PlayableChart,
        input: InputEvent,
    ) -> JudgeOutcome {
        let mut outcome = self.advance_before_hold_edge(chart, input);
        self.core.update_hln_input(chart, input, &mut outcome, self.rule.is_legacy(), true);
        self.finish_outcome(chart, outcome, (!self.rule.is_legacy()).then_some(input.time))
    }

    pub fn process_misses(&mut self, chart: &PlayableChart, now: TimeUs) -> JudgeOutcome {
        self.process_misses_with_keysounds(chart, now, false)
    }

    /// Optionally plays only notes missed without input, rather than every POOR
    /// score event (a missed CN head also scores its tail immediately).
    pub fn process_misses_with_keysounds(
        &mut self,
        chart: &PlayableChart,
        now: TimeUs,
        play_keysound: bool,
    ) -> JudgeOutcome {
        self.process_misses_at(chart, now, |_| now, play_keysound)
    }

    /// Settle expired press-reference notes. An LR2 press settles only the
    /// first expired note and consumes that press; frame maintenance settles
    /// every due note.
    ///
    /// LR2 の HLN 始点はここで確定しない。`advance_hln()` が
    /// `bad_slow_us + 1µs` で保持状態を初期化するため、先に POOR を入れると
    /// 初期化条件 (`!judged_notes.contains_key`) が崩れる。
    fn settle_missed_notes_in_lane(
        &mut self,
        chart: &PlayableChart,
        lane: Lane,
        now: TimeUs,
        judge_time: TimeUs,
        play_keysound: bool,
        stop_after_first: bool,
        outcome: &mut JudgeOutcome,
    ) {
        // An unconsumed LR2 inline mine blocks every later note of the lane.
        let mine_bound = self.legacy_pending_mine(chart, lane);
        let legacy = self.rule.legacy();
        let core = &mut self.core;
        let lane_state = &mut core.lanes[lane.index()];
        // OpenLR2 keeps a held LN as the lane's current note (`note.active > 0`): no later note
        // is looked at until it ends. (A HLN is the BMZ's own hold, with its own rules.)
        if legacy.is_some() && lane_state.active_long.is_some() {
            return;
        }
        while let Some((idx, note)) = next_unjudged_press_reference_note(
            chart,
            lane,
            lane_state.next_note_index,
            &core.judged_notes,
        ) {
            if mine_bound.is_some_and(|mine| mine < idx) {
                break;
            }
            let head = if note.kind == NoteKind::LongStart {
                LongHead::find(chart, core.chart_index.as_deref(), note.id)
            } else {
                None
            };
            if legacy.is_some() && head.is_some_and(|h| h.mode == LongNoteMode::Hln) {
                break;
            }
            // OpenLR2 never settles a passed single note once the cap is reached.
            // An AUTO lane judges its notes whatever the cap, so none waits on it.
            if note.kind == NoteKind::Tap
                && !core.auto_lanes[lane.index()]
                && legacy.is_some_and(|legacy| {
                    legacy.capped(chart, lane, legacy.scored_in(outcome, lane))
                })
            {
                break;
            }
            let windows = press_window(core.window_set, core.scratch_lane_mask[lane.index()]);
            let expired = if legacy.is_some() {
                legacy_note_expired(note, legacy_exact_ms(chart, note), judge_time, windows)
            } else {
                note_expired(judge_time, note.time, windows)
            };
            if !expired {
                break;
            }

            lane_state.next_note_index = idx + 1;
            let miss_was_already_scored = core.attempted_notes.remove(&note.id);
            core.judged_notes.insert(note.id, Judge::Poor);
            let miss_delta = TimeUs(judge_time.0 - note.time.0);
            if !miss_was_already_scored && play_keysound {
                outcome.keysounds.push(KeySoundEvent {
                    note_id: note.id,
                    time: now,
                    trigger: KeySoundTrigger::Miss,
                });
            }
            outcome.events.push(JudgementEvent {
                note_id: Some(note.id),
                lane,
                judge: Judge::Poor,
                side: TimingSide::Slow,
                delta: miss_delta,
                time: now,
                affects_score: !miss_was_already_scored,
                advances_score: true,
            });
            // beatoraja treats a missed CN/HCN head as two misses: both the
            // head and its paired tail become POOR immediately. If the head
            // had already produced a non-vanishing BAD, only the tail adds
            // another score event (MissCondition.ONE).
            if let Some(charge) = head.filter(|h| h.charge()) {
                let end_note_id = charge.pair.end_note_id;
                core.judged_notes.insert(end_note_id, Judge::Poor);
                outcome.events.push(JudgementEvent {
                    note_id: Some(end_note_id),
                    lane,
                    judge: Judge::Poor,
                    side: TimingSide::Slow,
                    delta: miss_delta,
                    time: now,
                    affects_score: true,
                    advances_score: true,
                });
            }
            if stop_after_first {
                break;
            }
        }
        advance_press_cursor(chart, lane, &mut lane_state.next_note_index, &core.judged_notes);
    }

    pub(crate) fn process_misses_at(
        &mut self,
        chart: &PlayableChart,
        now: TimeUs,
        lane_judge_time: impl Fn(Lane) -> TimeUs,
        play_keysound: bool,
    ) -> JudgeOutcome {
        self.process_misses_at_filtered(chart, now, lane_judge_time, play_keysound, None, true)
    }

    /// `held` is whether the lane's key is down. OpenLR2 ends an LN at its tail only on its
    /// hold call (`keypress == 2`), so an LR2 lane poll of a lane without the key down leaves
    /// the LN as it is.
    fn process_misses_at_filtered(
        &mut self,
        chart: &PlayableChart,
        now: TimeUs,
        lane_judge_time: impl Fn(Lane) -> TimeUs,
        play_keysound: bool,
        lane_filter: Option<Lane>,
        held: bool,
    ) -> JudgeOutcome {
        let is_legacy = self.rule.is_legacy();
        let mut outcome = self.core.advance_hln_in(chart, now, lane_filter.filter(|_| is_legacy));
        let is_beatoraja = self.rule_mode() == RuleMode::Beatoraja;

        let lanes = lane_filter
            .as_ref()
            .map_or(chart.layout_key_mode().active_lanes(), std::slice::from_ref);
        for &lane in lanes {
            let judge_time = lane_judge_time(lane);
            self.settle_missed_notes_in_lane(
                chart,
                lane,
                now,
                judge_time,
                play_keysound,
                is_legacy && lane_filter.is_some(),
                &mut outcome,
            );
            let lane_state = &mut self.core.lanes[lane.index()];

            let windows =
                press_window(self.core.window_set, self.core.scratch_lane_mask[lane.index()]);
            let orphan_ends = &mut self.core.orphan_charge_ends[lane.index()];
            while let Some(&(time, id)) = orphan_ends.first() {
                if !note_expired(judge_time, time, windows) {
                    break;
                }
                orphan_ends.pop_first();
                if let std::collections::hash_map::Entry::Vacant(entry) =
                    self.core.judged_notes.entry(id)
                {
                    entry.insert(Judge::Poor);
                    outcome.events.push(JudgementEvent {
                        note_id: Some(id),
                        lane,
                        judge: Judge::Poor,
                        side: TimingSide::Slow,
                        delta: TimeUs(judge_time.0 - time.0),
                        time: now,
                        affects_score: true,
                        advances_score: true,
                    });
                }
            }

            if let Some(active) = lane_state.active_long {
                let release_margin_us = long_release_margin_us(
                    self.core.window_set,
                    self.core.scratch_lane_mask[lane.index()],
                );
                if let Some(pending) = active.pending_release
                    && ((matches!(pending.judge, Judge::Bad | Judge::Poor)
                        && pending.deadline(release_margin_us).is_some_and(|at| now >= at))
                        || (is_beatoraja
                            && active.mode == LongNoteMode::Ln
                            && judge_time > active.end.end_time))
                {
                    lane_state.active_long = None;
                    let judged_note_id = active_scored_note_id(active);
                    self.core.judged_notes.insert(judged_note_id, pending.judge);
                    append_outcome(
                        &mut outcome,
                        finalize_long_release(
                            chart,
                            lane,
                            active,
                            pending.judge,
                            pending.delta,
                            pending.delta,
                            self.early_release_mute_limit(lane),
                            now,
                        ),
                    );
                    continue;
                }

                match active.mode {
                    LongNoteMode::Hln => unreachable!("HLN is scored per pair"),
                    LongNoteMode::Ln => {
                        // After a BPM reflection the clock can be negative
                        // while a distant tail is near the upper time limit.
                        // Compare positions in the rule's own time unit.
                        let passed_end = if is_legacy {
                            judge_time.0 / 1_000 > active.end.end_time.0 / 1_000
                        } else {
                            judge_time > active.end.end_time
                        };
                        if passed_end && (held || !is_legacy) {
                            lane_state.active_long = None;
                            self.core.judged_notes.insert(active.start_note_id, active.start_judge);
                            outcome.events.push(ln_final_event(
                                lane,
                                active,
                                active.start_judge,
                                active.start_delta,
                                now,
                            ));
                            // OpenLR2 finishes an LN without playing an end sound.
                            if !is_legacy {
                                outcome.keysounds.push(KeySoundEvent {
                                    note_id: active.end.end_note_id,
                                    time: now,
                                    trigger: KeySoundTrigger::NoteJudged,
                                });
                            }
                        }
                    }
                    LongNoteMode::Cn | LongNoteMode::Hcn => {
                        // beatoraja uses the normal note BAD-late boundary for
                        // an unreleased CN/HCN tail. The long-end window is only
                        // used when an actual Release input occurs.
                        let windows = press_window(
                            self.core.window_set,
                            self.core.scratch_lane_mask[lane.index()],
                        );
                        if note_expired(judge_time, active.end.end_time, windows) {
                            lane_state.active_long = None;
                            self.core.judged_notes.insert(active.end.end_note_id, Judge::Poor);
                            if play_keysound {
                                outcome.keysounds.push(KeySoundEvent {
                                    note_id: active.end.end_note_id,
                                    time: now,
                                    trigger: KeySoundTrigger::Miss,
                                });
                            }
                            outcome.events.push(JudgementEvent {
                                note_id: Some(active.end.end_note_id),
                                lane,
                                judge: Judge::Poor,
                                side: TimingSide::Slow,
                                delta: TimeUs(judge_time.0 - active.end.end_time.0),
                                time: now,
                                affects_score: true,
                                advances_score: true,
                            });
                        }
                    }
                }
            }
        }

        // An LR2 poll ends its FREE ZONEs once, after every lane.
        self.finish_outcome(chart, outcome, (!is_legacy || lane_filter.is_none()).then_some(now))
    }

    /// The earliest judgement time at which [`Self::process_misses_at`] misses a press
    /// note or an orphaned charge end with the current windows. Holds, HLN and free
    /// zones have their own deadlines, so callers check those separately.
    pub(crate) fn next_miss_due(&self, chart: &PlayableChart) -> Option<TimeUs> {
        self.core.next_miss_due(chart)
    }

    /// Active holds are no longer in the press-note queue. Match the
    /// non-LR2 deadlines in process_misses_at_filtered.
    pub(crate) fn next_hold_end_due(&self, chart: &PlayableChart) -> Option<TimeUs> {
        if chart.long_notes.is_empty() {
            return None;
        }
        chart
            .layout_key_mode()
            .active_lanes()
            .iter()
            .filter_map(|lane| {
                let active = self.core.lanes[lane.index()].active_long?;
                let scratch = self.core.scratch_lane_mask[lane.index()];
                let tail = match active.mode {
                    LongNoteMode::Ln => active.end.end_time.0.checked_add(1).map(TimeUs),
                    LongNoteMode::Cn | LongNoteMode::Hcn => {
                        miss_due(active.end.end_time, press_window(self.core.window_set, scratch))
                    }
                    LongNoteMode::Hln => None,
                };
                let release = active
                    .pending_release
                    .filter(|p| matches!(p.judge, Judge::Bad | Judge::Poor))
                    .and_then(|p| {
                        p.deadline(long_release_margin_us(self.core.window_set, scratch))
                    });
                tail.into_iter().chain(release).min()
            })
            .chain(self.core.next_hln_end(chart))
            .min()
    }

    /// `next_miss_due` for the notes of `lanes` alone.
    pub(crate) fn next_miss_due_in(&self, chart: &PlayableChart, lanes: &[Lane]) -> Option<TimeUs> {
        self.core.next_miss_due_in(chart, lanes)
    }

    /// `process_misses_at` at the judgement time `now` for `lanes` alone, silently (not LR2).
    pub(crate) fn process_misses_in_lanes(
        &mut self,
        chart: &PlayableChart,
        now: TimeUs,
        lanes: &[Lane],
    ) -> JudgeOutcome {
        let mut outcome = JudgeOutcome::default();
        for &lane in lanes {
            let part =
                self.process_misses_at_filtered(chart, now, |_| now, false, Some(lane), true);
            append_outcome(&mut outcome, part);
        }
        outcome
    }

    /// Takes over from `scratch` the state a viewer seek into FREE ZONEs needs (see
    /// `JudgeCore::restore_free_zone_lanes_from`).
    pub(crate) fn restore_free_zone_lanes_from(
        &mut self,
        scratch: &Self,
        lanes: &[Lane],
        zones: &[&bmz_chart::model::FreeZone],
    ) {
        self.core.restore_free_zone_lanes_from(&scratch.core, lanes, zones);
    }

    /// Counts the press notes of `lanes` before `from` as judged (see
    /// `JudgeCore::mark_free_zone_lanes_passed`).
    pub(crate) fn mark_free_zone_lanes_passed(
        &mut self,
        chart: &PlayableChart,
        lanes: &[Lane],
        from: TimeUs,
    ) {
        self.core.mark_free_zone_lanes_passed(chart, lanes, from);
    }

    /// The earliest time at which [`Self::process_mine_passes_at`] passes a Mine or
    /// Potion on a held lane. Other passes only advance the lane's cursor.
    pub(crate) fn next_held_mine_due(
        &self,
        chart: &PlayableChart,
        lane_keyon_started_at: &[Option<TimeUs>; LANE_COUNT],
    ) -> Option<TimeUs> {
        self.core.next_held_mine_due(chart, lane_keyon_started_at)
    }

    pub fn process_mine_passes(
        &mut self,
        chart: &PlayableChart,
        now: TimeUs,
        lane_keyon_started_at: &[Option<TimeUs>; LANE_COUNT],
    ) -> JudgeOutcome {
        self.process_mine_passes_at(chart, now, None, lane_keyon_started_at)
    }

    pub(crate) fn process_mine_passes_at(
        &mut self,
        chart: &PlayableChart,
        now: TimeUs,
        reflected_time: Option<TimeUs>,
        lane_keyon_started_at: &[Option<TimeUs>; LANE_COUNT],
    ) -> JudgeOutcome {
        self.core.process_mine_passes_at(chart, now, reflected_time, lane_keyon_started_at)
    }

    pub fn is_exhausted(&self, chart: &PlayableChart) -> bool {
        self.core.hln.is_exhausted()
            && self.core.orphan_charge_ends.iter().all(BTreeSet::is_empty)
            && chart
                .metadata
                .free_zones
                .iter()
                .all(|z| self.core.judged_notes.contains_key(&z.note_id))
            && chart.layout_key_mode().active_lanes().iter().copied().all(|lane| {
                let state = &self.core.lanes[lane.index()];
                state.active_long.is_none()
                    && next_unjudged_press_reference_note(
                        chart,
                        lane,
                        state.next_note_index,
                        &self.core.judged_notes,
                    )
                    .is_none_or(|(_, note)| {
                        // OpenLR2 never judges a single note past the cap, and
                        // the note blocks everything after it in its lane.
                        note.kind == NoteKind::Tap && self.legacy_capped(chart, lane, 0)
                    })
            })
    }

    /// A release-judged BSS still produces the reverse Press used by physical scratch
    /// controllers. Consumes only that first matching edge, and disarms the one-shot
    /// suppression on any other Press of the lane, exactly as the scored path does.
    ///
    /// The unscored path after the result settles uses this too, so the reverse edge
    /// stays silent instead of falling through to a fallback keysound.
    pub fn consume_scratch_press_suppression(&mut self, input: InputEvent) -> bool {
        self.core.consume_scratch_press_suppression(input)
    }

    fn process_press(
        &mut self,
        chart: &PlayableChart,
        input: InputEvent,
        event_time: TimeUs,
        play_miss_keysound: bool,
    ) -> JudgeOutcome {
        let mut outcome = JudgeOutcome::default();
        if let Some(mine) = self.process_legacy_mine_head(
            chart,
            input.lane,
            LegacyLaneKey::Press,
            input.time,
            event_time,
        ) {
            return mine;
        }
        if self.rule.is_legacy() {
            // OpenLR2 consumes this invocation after one expired POOR.
            // Only a tap BAD continues to the next note with the same press.
            self.settle_missed_notes_in_lane(
                chart,
                input.lane,
                event_time,
                input.time,
                play_miss_keysound,
                true,
                &mut outcome,
            );
            if !outcome.events.is_empty() {
                outcome.consumed_input = true;
                return outcome;
            }
        }
        let first = self.process_press_once(chart, input, event_time);
        // Only the press's own judgement is the one the input offset auto adjust reads; the
        // notes a BAD recurses into are not.
        outcome.press_judgement_note = first.press_judgement_note;
        append_outcome(&mut outcome, first);
        if !self.rule.is_legacy() {
            return outcome;
        }

        // A consumed tap BAD can expose another note within the same press window.
        let mut recurse = outcome.events.last().is_some_and(|event| {
            event.judge == Judge::Bad
                && event
                    .note_id
                    .and_then(|id| self.note_by_id(chart, id))
                    .is_some_and(|note| note.kind == NoteKind::Tap)
        });
        while recurse {
            recurse = self.process_legacy_recursive_single(chart, input, event_time, &mut outcome);
        }
        outcome
    }

    /// Whether a release at `release_time` (the reflected judge time) is at or after the start of
    /// the judgement range of the end of the long note in progress on `lane`: the end minus the
    /// BAD width of the end window (CN / HCN) or minus the GOOD margin (LN), in integer
    /// milliseconds.
    pub(crate) fn legacy_release_reaches_end_range(
        &self,
        lane: Lane,
        release_time: TimeUs,
    ) -> bool {
        let Some(active) = self.core.representative_long(lane) else {
            return false;
        };
        let scratch = self.core.scratch_lane_mask[lane.index()];
        let begin = match active.mode {
            LongNoteMode::Cn | LongNoteMode::Hcn => {
                long::long_end_window(self.core.window_set, scratch, -1).bad_fast_us
            }
            _ => legacy_ln_margin_us(press_window(self.core.window_set, scratch)),
        };
        legacy_offset(release_time, active.end.end_time) >= -begin
    }

    /// LR2 の LN 始点見逃し期限と早離し許容に使う幅。それ以外のルールでは
    /// 従来どおり「終点より前なら早離し」として扱う。
    fn early_release_mute_limit(&self, lane: Lane) -> i64 {
        if self.rule.is_legacy() {
            legacy_ln_margin_us(press_window(
                self.core.window_set,
                self.core.scratch_lane_mask[lane.index()],
            ))
        } else {
            0
        }
    }

    pub(super) fn process_press_once(
        &mut self,
        chart: &PlayableChart,
        input: InputEvent,
        event_time: TimeUs,
    ) -> JudgeOutcome {
        // Consume the BSS reverse edge before it can reach a note or Mine.
        if self.consume_scratch_press_suppression(InputEvent { time: event_time, ..input }) {
            self.core.lanes[input.lane.index()].scratch_press_absorbed_at = Some(event_time);
            return JudgeOutcome { consumed_input: true, ..Default::default() };
        }
        self.core.lanes[input.lane.index()].scratch_press_absorbed_at = None;

        if let Some(mut active) = self.core.lanes[input.lane.index()].active_long {
            if active.mode == LongNoteMode::Ln
                && let Some(mut poll) = self.legacy_poll()
            {
                return poll.ln_repress(chart, input, event_time, active);
            }
            if let Some(outcome) =
                self.core.press_charge_bss_end(chart, input, active, self.rule.is_legacy())
            {
                return outcome;
            }
            if active.pending_release.take().is_some() {
                self.core.lanes[input.lane.index()].active_long = Some(active);
                return JudgeOutcome { consumed_input: true, ..Default::default() };
            }
            return JudgeOutcome::default();
        }

        if self.core.blocks_press(input.lane) {
            // update_hln_input cancels the pending release on the pair itself.
            return JudgeOutcome { consumed_input: true, ..Default::default() };
        }
        let windows =
            press_window(self.core.window_set, self.core.scratch_lane_mask[input.lane.index()]);
        let candidate = match &self.rule {
            RuleJudge::Legacy(legacy) => legacy.press_candidate(&self.core, chart, input, windows),
            RuleJudge::Standard(standard) => {
                standard.select_press_candidate(&self.core, chart, input.lane, input.time, windows)
            }
        };
        let Some(candidate) = candidate else {
            return JudgeOutcome::default();
        };
        self.apply_press_candidate(chart, input, event_time, windows, candidate)
    }

    /// Judges the candidate's note: the multi-BAD of the rules that have it, an
    /// EMPTY POOR, the start of a long note, the keysound. A manual press
    /// reaches it through `process_press_once`; LR2's AUTO calls it with the
    /// note it chose itself.
    fn apply_press_candidate(
        &mut self,
        chart: &PlayableChart,
        input: InputEvent,
        event_time: TimeUs,
        windows: JudgeWindow,
        candidate: PressCandidate,
    ) -> JudgeOutcome {
        let note_id = candidate.note_id;
        // A regrab can restore the HCN body after its tail has already failed.
        if candidate.judge == Judge::EmptyPoor
            && self.hcn_pairs_at(chart, input.time).any(|(_, pair)| {
                pair.lane == input.lane
                    && pair.mode.unwrap_or(chart.metadata.long_note_mode) == LongNoteMode::Hcn
                    && pair.start_time <= input.time
                    && input.time < pair.end_time
                    && !chart.is_dummy_long(pair)
            })
        {
            return JudgeOutcome { consumed_input: true, ..Default::default() };
        }
        let Some(note) = self.note_by_id(chart, note_id) else {
            debug_assert!(false, "candidate note {note_id:?} must exist in chart");
            return JudgeOutcome::default();
        };
        let mut events = Vec::new();
        let mut extra_hlns = Vec::new();
        if matches!(&self.rule, RuleJudge::Standard(standard) if standard.judges_multi_bad()) {
            for extra in lr2oraja_multi_bad_candidates(
                chart,
                input.lane,
                input.time,
                windows,
                note,
                candidate,
                &self.core.judged_notes,
            ) {
                let head = LongHead::find(chart, self.core.chart_index.as_deref(), extra.note_id);
                let hln = head.filter(|h| h.mode == LongNoteMode::Hln);
                if let Some(head) = hln {
                    if input.time < head.pair.end_time {
                        continue;
                    }
                    extra_hlns.push((head, extra.delta));
                }
                if self.core.bad_judge_vanish || hln.is_some() {
                    self.core.judged_notes.insert(extra.note_id, Judge::Bad);
                    if let Some(pair) = head.filter(|h| h.charge()).map(|h| h.pair) {
                        self.core.orphan_charge_ends[input.lane.index()]
                            .insert((pair.end_time, pair.end_note_id));
                    }
                } else {
                    self.core.attempted_notes.insert(extra.note_id);
                }
                events.push(JudgementEvent {
                    note_id: Some(extra.note_id),
                    lane: input.lane,
                    judge: Judge::Bad,
                    side: side_from_delta(extra.delta.0),
                    delta: extra.delta,
                    time: input.time,
                    affects_score: hln.is_none(),
                    advances_score: self.core.bad_judge_vanish && hln.is_none(),
                });
            }
        }
        let edge = InputEvent { time: event_time, ..input };
        let mut outcome = self.apply_selected_press(chart, edge, note, candidate, events);
        // Play the selected sound first, then the extra HLNs in chart order.
        extra_hlns.sort_unstable_by_key(|(head, _)| head.index);
        for (head, delta) in extra_hlns {
            if self.core.hln.capture(head, edge, Judge::Bad, delta) {
                outcome.keysounds.push(KeySoundEvent {
                    note_id: head.pair.start_note_id,
                    time: event_time,
                    trigger: KeySoundTrigger::NoteJudged,
                });
            }
        }
        outcome
    }

    fn apply_selected_press(
        &mut self,
        chart: &PlayableChart,
        input: InputEvent,
        note: &NoteEvent,
        candidate: PressCandidate,
        mut events: Vec<JudgementEvent>,
    ) -> JudgeOutcome {
        let note_id = candidate.note_id;
        let side = side_from_delta(candidate.delta.0);
        if candidate.judge == Judge::EmptyPoor {
            if !self.core.bad_judge_vanish && candidate.delta.0 != 0 {
                self.core.attempted_notes.insert(note_id);
            }
            return empty_poor(input.lane, side, candidate.delta, input.time, note_id, events);
        }
        let head = if note.kind == NoteKind::LongStart {
            LongHead::find(chart, self.core.chart_index.as_deref(), note.id)
        } else {
            None
        };
        let scores_on_start = head.is_none_or(LongHead::charge);
        let note_vanishes = candidate.judge != Judge::Bad
            || self.core.bad_judge_vanish
            || self.rule.is_legacy()
            || head.is_some_and(|h| h.mode == LongNoteMode::Hln);
        let lane_state = &mut self.core.lanes[input.lane.index()];
        lane_state.last_press_time = Some(note.time);
        if note_vanishes {
            self.core.attempted_notes.remove(&note.id);
            self.core.judged_notes.insert(note.id, candidate.judge);
        } else {
            self.core.attempted_notes.insert(note.id);
        }

        if note_vanishes && let Some(head) = head {
            if head.mode == LongNoteMode::Hln {
                self.core.hln.capture(head, input, candidate.judge, candidate.delta);
            } else {
                let mut active =
                    make_active_long(head, candidate.judge, candidate.delta, input.time);
                if matches!(input.lane, Lane::Scratch | Lane::Scratch2) {
                    active.scratch_direction = input.scratch_direction;
                }
                lane_state.active_long = Some(active);
            }
        }
        advance_press_cursor(
            chart,
            input.lane,
            &mut lane_state.next_note_index,
            &self.core.judged_notes,
        );
        events.push(JudgementEvent {
            note_id: Some(note_id),
            lane: input.lane,
            judge: candidate.judge,
            side,
            delta: candidate.delta,
            time: input.time,
            affects_score: !note_vanishes || scores_on_start,
            advances_score: note_vanishes && scores_on_start,
        });

        JudgeOutcome {
            events,
            press_judgement_note: (matches!(note.kind, NoteKind::Tap | NoteKind::LongStart)
                && matches!(candidate.judge, Judge::PGreat | Judge::Great | Judge::Good)
                && !chart.is_free_zone_inner(note_id))
            .then_some(note_id),
            keysounds: vec![KeySoundEvent {
                note_id,
                time: input.time,
                trigger: KeySoundTrigger::NoteJudged,
            }],
            consumed_input: true,
            ..Default::default()
        }
    }

    fn process_release(
        &mut self,
        chart: &PlayableChart,
        input: InputEvent,
        event_time: TimeUs,
    ) -> JudgeOutcome {
        let lane_state = &mut self.core.lanes[input.lane.index()];
        let Some(mut active) = lane_state.active_long else {
            return JudgeOutcome::default();
        };
        // LR2 merges both scratch directions into one key state before
        // judging (as OpenLR2 does), so its release ends the LN whichever
        // direction started it.
        let is_legacy = self.rule.is_legacy();
        let merged_scratch = is_legacy && active.mode == LongNoteMode::Ln;
        if matches!(input.lane, Lane::Scratch | Lane::Scratch2)
            && !merged_scratch
            && input.scratch_direction.is_some()
            && active.scratch_direction.is_some()
            && input.scratch_direction != active.scratch_direction
        {
            lane_state.active_long = Some(active);
            return JudgeOutcome::default();
        }
        if let Some(outcome) =
            self.core.release_charge_bss(chart, input, event_time, active, is_legacy)
        {
            return outcome;
        }
        let release_margin_us = long_release_margin_us(
            self.core.window_set,
            self.core.scratch_lane_mask[input.lane.index()],
        );

        match active.mode {
            LongNoteMode::Hln => unreachable!("HLN is scored per pair"),
            LongNoteMode::Ln => {
                let end_delta = TimeUs(input.time.0 - active.end.end_time.0);
                let end_window = long_end_window(
                    self.core.window_set,
                    self.core.scratch_lane_mask[input.lane.index()],
                    end_delta.0,
                );
                let (judge, delta, release_delta, mute_limit) =
                    if is_legacy && active.mode == LongNoteMode::Ln {
                        legacy::ln_release_judgement(
                            active,
                            input.time,
                            press_window(
                                self.core.window_set,
                                self.core.scratch_lane_mask[input.lane.index()],
                            ),
                        )
                    } else if end_delta.0 >= 0 {
                        (active.start_judge, active.start_delta, active.start_delta, 0)
                    } else {
                        let end_judge =
                            classify_normal_delta(end_delta.0, end_window).unwrap_or(Judge::Poor);
                        let (judge, delta) = combine_ln_judgement(active, end_judge, end_delta);
                        (judge, delta, delta, 0)
                    };
                // beatoraja defers an early LN release until the tail, so a regrab
                // before the tail restores the start judgement.
                let beatoraja_defer = self.rule_mode() == RuleMode::Beatoraja
                    && active.mode == LongNoteMode::Ln
                    && end_delta.0 < 0
                    && delta.0 < 0
                    && !matches!(judge, Judge::Bad | Judge::Poor);
                let lane_state = &mut self.core.lanes[input.lane.index()];
                if beatoraja_defer {
                    active.pending_release = Some(PendingLongRelease {
                        released_at: event_time,
                        judge,
                        delta: end_delta,
                    });
                    lane_state.active_long = Some(active);
                    return JudgeOutcome { consumed_input: true, ..Default::default() };
                }
                if release_margin_us > 0
                    && end_delta.0 < 0
                    && matches!(judge, Judge::Bad | Judge::Poor)
                {
                    active.pending_release =
                        Some(PendingLongRelease { released_at: event_time, judge, delta });
                    lane_state.active_long = Some(active);
                    return JudgeOutcome { consumed_input: true, ..Default::default() };
                }
                lane_state.active_long = None;
                self.core.judged_notes.insert(active.start_note_id, judge);
                let mut outcome = finalize_long_release(
                    chart,
                    input.lane,
                    active,
                    judge,
                    delta,
                    release_delta,
                    mute_limit,
                    input.time,
                );
                if is_legacy && active.mode == LongNoteMode::Ln {
                    // OpenLR2 finishes an LN without playing an end sound.
                    outcome.keysounds.retain(|sound| sound.note_id != active.end.end_note_id);
                }
                outcome
            }
            LongNoteMode::Cn | LongNoteMode::Hcn => {
                self.core.release_charge_end(chart, input, event_time, active, is_legacy)
            }
        }
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
