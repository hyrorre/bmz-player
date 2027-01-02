use super::*;
use crate::judge::model::{HoldGaugeEvent, HoldSoundEvent};

use crate::judge::hold::{INTERVAL_US, integrate};

#[derive(Debug, Clone)]
pub(super) struct HlnState {
    initialized: bool,
    bodies: Vec<HlnBody>,
    by_lane: Vec<Vec<usize>>,
    /// Latest chart head whose body has already been activated.
    pub(super) latest_captured_head: Option<TimeUs>,
    /// 鍵盤、方向未記録スクラッチ、上、下の押下を独立に保持する。
    held: [[u16; 3]; LANE_COUNT],
}

#[derive(Debug, Clone)]
struct HlnBody {
    pair_index: usize,
    active: Option<ActiveLongNote>,
    activated: Option<TimeUs>,
    last: TimeUs,
    counter: i64,
    held: bool,
    reactive: bool,
    since: TimeUs,
    sound_started: bool,
    ended: bool,
}

impl Default for HlnState {
    fn default() -> Self {
        Self {
            initialized: false,
            bodies: Vec::new(),
            by_lane: Vec::new(),
            latest_captured_head: None,
            held: [[0; 3]; LANE_COUNT],
        }
    }
}

impl HlnState {
    fn body_index(&self, pair_index: usize) -> Option<usize> {
        self.bodies.binary_search_by_key(&pair_index, |body| body.pair_index).ok()
    }

    /// Capture the provisional grade at the actual edge, even when the
    /// judgement clock used to compute the delta differs from it.
    pub(super) fn capture(
        &mut self,
        head: LongHead<'_>,
        edge: InputEvent,
        judge: Judge,
        delta: TimeUs,
    ) -> bool {
        let Some(index) = self.body_index(head.index) else { return false };
        let body = &mut self.bodies[index];
        let mut active = make_active_long(head, judge, delta, edge.time);
        active.scratch_direction = edge.scratch_direction;
        body.active = Some(active);
        self.latest_captured_head = self.latest_captured_head.max(Some(head.pair.start_time));
        body.activated = Some(edge.time);
        body.last = edge.time.max(head.pair.start_time);
        body.since = edge.time;
        body.held = true;
        body.reactive = judge == Judge::Bad;
        body.sound_started = true;
        true
    }

    pub(super) fn pending_note(&self, chart: &PlayableChart, id: NoteId) -> bool {
        self.bodies.iter().any(|body| {
            chart.long_notes[body.pair_index].start_note_id == id && body.active.is_some()
        })
    }
    pub(super) fn rebind(&mut self, old: &PlayableChart, new: &PlayableChart) {
        let previous = std::mem::take(&mut self.bodies);
        self.initialized = false;
        self.ensure(new);
        self.latest_captured_head = None;
        for body in &mut self.bodies {
            let id = new.long_notes[body.pair_index].start_note_id;
            if let Some(saved) = previous.iter().find(|p| {
                old.long_notes[p.pair_index].start_note_id == id
                    && (p.activated.is_some() || p.ended)
            }) {
                let index = body.pair_index;
                *body = saved.clone();
                body.pair_index = index;
                if !body.ended {
                    self.latest_captured_head =
                        self.latest_captured_head.max(Some(new.long_notes[index].start_time));
                }
                if let Some(active) = &mut body.active {
                    active.pair_index = index;
                }
            }
        }
    }
    pub(super) fn is_exhausted(&self) -> bool {
        self.bodies.iter().all(|body| body.ended && body.active.is_none())
    }

    fn ensure(&mut self, chart: &PlayableChart) {
        if self.initialized {
            return;
        }
        self.initialized = true;
        self.bodies = chart
            .long_notes
            .iter()
            .enumerate()
            .filter_map(|(pair_index, pair)| {
                (!chart.is_dummy_long(pair)
                    && pair.mode.unwrap_or(chart.metadata.long_note_mode) == LongNoteMode::Hln)
                    .then_some(HlnBody {
                        pair_index,
                        active: None,
                        activated: None,
                        last: pair.start_time,
                        counter: 0,
                        held: false,
                        reactive: false,
                        since: pair.start_time,
                        sound_started: false,
                        ended: false,
                    })
            })
            .collect();
        self.by_lane.clear();
        if !self.bodies.is_empty() {
            self.by_lane.resize_with(LANE_COUNT, Vec::new);
            for (i, body) in self.bodies.iter().enumerate() {
                self.by_lane[chart.long_notes[body.pair_index].lane.index()].push(i);
            }
        }
    }
}

impl JudgeCore {
    pub(super) fn next_hln_end(&self, chart: &PlayableChart) -> Option<TimeUs> {
        self.hln
            .bodies
            .iter()
            .filter_map(|body| {
                let active = body.active?;
                let pair = &chart.long_notes[body.pair_index];
                let end = pair.end_time.max(active.started_at);
                let margin = long_release_margin_us(
                    self.window_set,
                    self.scratch_lane_mask[pair.lane.index()],
                );
                Some(
                    active
                        .pending_release
                        .and_then(|p| p.deadline(margin))
                        .map_or(end, |at| at.min(end)),
                )
            })
            .min()
    }

    /// Preview the next gauge crossing without advancing any body. An edge
    /// can have integrated a body past the lane's last integer poll.
    pub(crate) fn next_hln_tick(&self, chart: &PlayableChart, until: TimeUs) -> Option<TimeUs> {
        self.hln
            .bodies
            .iter()
            .filter(|body| !body.ended && body.activated.is_some())
            .filter_map(|body| {
                let pair = &chart.long_notes[body.pair_index];
                if chart.is_free_zone_inner(pair.start_note_id) {
                    return None;
                }
                let mut counter = body.counter;
                integrate(&mut counter, body.held, body.last, until.min(pair.end_time))
            })
            .min()
    }

    /// Collect one repeating period in a quiet gap. Several HLNs may
    /// overlap on one lane, so its display timer alone is insufficient.
    pub(crate) fn append_hln_cycle(
        &self,
        chart: &PlayableChart,
        from: TimeUs,
        to: TimeUs,
        ticks: &mut Vec<HoldGaugeEvent>,
    ) -> bool {
        if !self.hln.initialized {
            return false;
        }
        for body in self.hln.bodies.iter().filter(|body| !body.ended) {
            let pair = &chart.long_notes[body.pair_index];
            if body.activated.is_none() && pair.start_time >= to {
                continue;
            }
            if body.activated.is_none()
                || body.last != from
                || pair.end_time <= to
                || body.active.is_some_and(|active| active.pending_release.is_some())
            {
                return false;
            }
            let mut counter = body.counter;
            let end = TimeUs(from.0 + INTERVAL_US);
            let Some(time) = integrate(&mut counter, body.held, from, end) else {
                return false;
            };
            if counter != body.counter {
                return false;
            }
            if !chart.is_free_zone_inner(pair.start_note_id) {
                ticks.push(HoldGaugeEvent {
                    start_note_id: pair.start_note_id,
                    lane: pair.lane,
                    time,
                    increase: body.held,
                });
            }
        }
        true
    }

    /// Only after checking the complete cycle, including the other holds.
    pub(crate) fn skip_hln_cycles(&mut self, to: TimeUs) {
        for body in &mut self.hln.bodies {
            if !body.ended && body.activated.is_some() {
                body.last = to;
            }
        }
    }

    /// Lane holds own LN/CN/HCN. Each HLN owns its pending grade separately.
    pub(crate) fn active_longs(&self, lane: Lane) -> impl Iterator<Item = &ActiveLongNote> {
        self.lanes[lane.index()].active_long.iter().chain(
            self.hln
                .by_lane
                .get(lane.index())
                .into_iter()
                .flatten()
                .filter_map(|&index| self.hln.bodies[index].active.as_ref()),
        )
    }

    /// Read-only representative for timers, key beams and lane routing.
    pub fn representative_long(&self, lane: Lane) -> Option<&ActiveLongNote> {
        self.active_longs(lane).next()
    }

    // A new press can reach another note during an HLN except when cancelling a release.
    pub(super) fn blocks_press(&self, lane: Lane) -> bool {
        self.active_longs(lane)
            .any(|active| active.mode != LongNoteMode::Hln || active.pending_release.is_some())
    }

    /// Seed the three scoring slots (undirected, up, down) without an attack.
    pub(crate) fn seed_hln_hold(&mut self, lane: Lane, slots: [bool; 3]) {
        self.hln.held[lane.index()] = slots.map(u16::from);
    }

    pub fn hln_body_visuals(
        &self,
    ) -> impl Iterator<Item = crate::judge::model::HlnBodyVisualState> + '_ {
        self.hln.bodies.iter().filter(|body| !body.ended).filter_map(|body| {
            Some(crate::judge::model::HlnBodyVisualState {
                pair_index: body.pair_index,
                activated: body.activated?,
                held: body.held,
                reactive: body.reactive,
            })
        })
    }
    /// 表示状態 (押下中、再保持/失敗後、切替時刻、符号付き保持時間)。
    pub fn hln_body_state(
        &self,
        pair_index: usize,
        now: TimeUs,
    ) -> Option<(bool, bool, TimeUs, i64)> {
        let index = self.hln.body_index(pair_index)?;
        let body = &self.hln.bodies[index];
        (body.activated.is_some_and(|at| at <= now) && !body.ended).then_some((
            body.held,
            body.reactive,
            body.since,
            body.counter,
        ))
    }

    pub(super) fn restore_hln_seek(&mut self, chart: &PlayableChart, at: TimeUs) {
        self.hln.ensure(chart);
        for body in &mut self.hln.bodies {
            let pair = &chart.long_notes[body.pair_index];
            if pair.end_time < at {
                body.ended = true;
                self.judged_notes.insert(pair.start_note_id, Judge::PGreat);
            } else if pair.start_time < at {
                self.judged_notes.insert(pair.start_note_id, Judge::PGreat);
                body.active = Some(make_active_long(
                    LongHead::at(chart, body.pair_index),
                    Judge::PGreat,
                    TimeUs(0),
                    at,
                ));
                body.activated = Some(at);
                body.last = at;
                body.since = at;
                body.held = true;
                // Viewer は開始位置から自動入力を復元する。過去の音声は再生しない。
                body.sound_started = true;
                self.hln.held[pair.lane.index()][0] = 1;
            }
        }
    }

    /// Both judges indexed the same chart. Keep the seek defaults for holds outside the zones.
    pub(super) fn restore_free_zone_hlns(
        &mut self,
        scratch: &Self,
        lane: Lane,
        inner: &HashSet<NoteId>,
    ) {
        let idx = lane.index();
        // Count the holds seeded by skip_before, before replacing their grades. AUTO
        // releases each crossing hold even when an earlier LN blocked its head.
        let mut holds = u16::from(self.lanes[idx].active_long.is_some());
        let mut restored = false;
        for &i in self.hln.by_lane.get(idx).into_iter().flatten() {
            let body = &mut self.hln.bodies[i];
            let Some(hold) = body.active else { continue };
            holds = holds.saturating_add(1);
            if !inner.contains(&hold.start_note_id) {
                continue;
            }
            // Drop the synthetic PGREAT. A head still waiting for its miss has no grade yet.
            self.judged_notes.remove(&hold.start_note_id);
            body.clone_from(&scratch.hln.bodies[i]);
            if let Some(active) = &mut body.active {
                active.scratch_direction = None;
            }
            restored = true;
        }
        if restored {
            // AutoplayController::skip_before uses undirected releases for these holds.
            self.hln.held[idx] = [holds, 0, 0];
        }
    }

    /// Moves the HLNs on to `now`: one lane's, or every lane's with `None`. An LR2 poll
    /// advances the lane of an edge alone, so another lane's edge in the same
    /// millisecond cannot settle a missed head, a release margin or an end before
    /// that lane's own edges are applied.
    pub(crate) fn advance_hln_in(
        &mut self,
        chart: &PlayableChart,
        now: TimeUs,
        only: Option<Lane>,
    ) -> JudgeOutcome {
        self.hln.ensure(chart);
        let mut outcome = JudgeOutcome::default();
        // Keep chart order across lanes, including ties at the same time.
        let lane_indices = only.and_then(|lane| self.hln.by_lane.get(lane.index()));
        let count = lane_indices.map_or(self.hln.bodies.len(), Vec::len);
        for pos in 0..count {
            let index = lane_indices.map_or(pos, |indices| indices[pos]);
            let body = &mut self.hln.bodies[index];
            let pair = &chart.long_notes[body.pair_index];
            let idx = pair.lane.index();
            if body.activated.is_none()
                && let Some(missed_at) = miss_due(
                    pair.start_time,
                    press_window(self.window_set, self.scratch_lane_mask[idx]),
                )
                && now >= missed_at
                && !self.judged_notes.contains_key(&pair.start_note_id)
            {
                self.judged_notes.insert(pair.start_note_id, Judge::Poor);
                outcome.events.push(JudgementEvent {
                    note_id: Some(pair.start_note_id),
                    lane: pair.lane,
                    judge: Judge::Poor,
                    side: TimingSide::Slow,
                    delta: TimeUs(missed_at.0 - pair.start_time.0),
                    time: missed_at,
                    affects_score: true,
                    advances_score: true,
                });
                body.activated = Some(missed_at);
                body.last = missed_at;
                body.since = missed_at;
                body.reactive = true;
                body.held = self.hln.held[idx].iter().any(|count| *count != 0);
                if body.held && missed_at < pair.end_time {
                    body.sound_started = true;
                    outcome.hold_sounds.push(HoldSoundEvent {
                        note_id: pair.start_note_id,
                        time: missed_at,
                        start_at: Some(pair.start_time),
                        audible: true,
                    });
                }
            }
            if let Some(active) = body.active {
                let deadline = active.pending_release.and_then(|pending| {
                    pending.deadline(long_release_margin_us(
                        self.window_set,
                        self.scratch_lane_mask[idx],
                    ))
                });
                let end = pair.end_time.max(active.started_at);
                let final_at = deadline.map_or(end, |deadline| deadline.min(end));
                if now >= final_at {
                    let (judge, delta) = if deadline.is_some_and(|deadline| deadline <= end) {
                        let pending = active.pending_release.expect("release deadline");
                        (pending.judge, pending.delta)
                    } else {
                        (active.start_judge, active.start_delta)
                    };
                    body.active = None;
                    self.judged_notes.insert(pair.start_note_id, judge);
                    outcome.events.push(ln_final_event(pair.lane, active, judge, delta, final_at));
                }
            }
            if body.ended {
                continue;
            }
            if body.activated.is_some() {
                // [開始, 終点) の全経過時間を積分し、終点で残量を捨てる。
                let until = now.min(pair.end_time);
                let first = integrate(&mut body.counter, body.held, body.last, until);
                body.last = body.last.max(until);
                if let Some(first) = first
                    && !chart.is_free_zone_inner(pair.start_note_id)
                {
                    for time in (first.0..=until.0).step_by(INTERVAL_US as usize) {
                        outcome.hold_ticks.push(HoldGaugeEvent {
                            start_note_id: pair.start_note_id,
                            lane: pair.lane,
                            time: TimeUs(time),
                            increase: body.held,
                        });
                    }
                }
            }
            if now >= pair.end_time {
                body.ended = true;
                outcome.keysounds.push(KeySoundEvent {
                    note_id: pair.end_note_id,
                    time: pair.end_time,
                    trigger: KeySoundTrigger::NoteJudged,
                });
            }
        }
        outcome.hold_ticks.sort_by_key(|event| (event.time, event.lane.index()));
        outcome.events.sort_by_key(|event| (event.time, event.lane.index()));
        outcome
    }

    pub(super) fn update_hln_input(
        &mut self,
        chart: &PlayableChart,
        input: InputEvent,
        outcome: &mut JudgeOutcome,
        legacy: bool,
        hold_only: bool,
    ) {
        let idx = input.lane.index();
        let direction = match input.scratch_direction {
            None => 0,
            Some(ScratchDirection::Up) => 1,
            Some(ScratchDirection::Down) => 2,
        };
        let count = &mut self.hln.held[idx][direction];
        match input.kind {
            InputKind::Press => *count = count.saturating_add(1),
            InputKind::Release => *count = count.saturating_sub(1),
        }
        // LR2 merges the scratch directions into one key: its hold ends when every direction is
        // up, whichever direction started it.
        let all_released = legacy && self.hln.held[idx].iter().all(|count| *count == 0);
        let mut passing = false;
        for &index in self.hln.by_lane.get(idx).into_iter().flatten() {
            let body = &mut self.hln.bodies[index];
            let pair = &chart.long_notes[body.pair_index];
            // An edge the poll does not judge only moves the key state of the hold.
            if let Some(mut active) = body.active.filter(|_| !hold_only) {
                if input.kind == InputKind::Press && active.pending_release.is_some() {
                    active.pending_release = None;
                    body.active = Some(active);
                    outcome.consumed_input = true;
                } else if input.kind == InputKind::Release
                    // advance_hln already closed the automatic tail at its exact
                    // time. An overlapping body is still held until its own end.
                    && input.source != InputSource::Auto
                    && (all_released
                        || input.scratch_direction.is_none()
                        || active.scratch_direction.is_none()
                        || input.scratch_direction == active.scratch_direction)
                {
                    let end_delta = TimeUs(input.time.0 - pair.end_time.0);
                    let (judge, delta) = if end_delta.0 >= 0 {
                        (active.start_judge, active.start_delta)
                    } else {
                        combine_ln_judgement(
                            active,
                            classify_normal_delta(
                                end_delta.0,
                                long_end_window(
                                    self.window_set,
                                    self.scratch_lane_mask[idx],
                                    end_delta.0,
                                ),
                            )
                            .unwrap_or(Judge::Poor),
                            end_delta,
                        )
                    };
                    if end_delta.0 < 0
                        && judge == Judge::Bad
                        && long_release_margin_us(self.window_set, self.scratch_lane_mask[idx]) > 0
                    {
                        // 二重 Release で猶予を延長しない。
                        active.pending_release.get_or_insert(PendingLongRelease {
                            released_at: input.time,
                            judge,
                            delta,
                        });
                        body.active = Some(active);
                    } else {
                        body.active = None;
                        self.judged_notes.insert(pair.start_note_id, judge);
                        outcome
                            .events
                            .push(ln_final_event(pair.lane, active, judge, delta, input.time));
                    }
                    outcome.consumed_input = true;
                }
            }
            if body.ended || body.activated.is_none() {
                continue;
            }
            passing |= input.time >= pair.start_time && input.time < pair.end_time;
            let held = self.hln.held[idx].iter().any(|count| *count != 0);
            if body.held != held {
                body.held = held;
                body.since = input.time;
                body.reactive = true;
                let start_at = (held && !body.sound_started).then_some(pair.start_time);
                body.sound_started |= held;
                outcome.hold_sounds.push(HoldSoundEvent {
                    note_id: pair.start_note_id,
                    time: input.time,
                    start_at,
                    audible: held,
                });
            }
        }
        if passing
            && !hold_only
            && input.kind == InputKind::Press
            && outcome.events.iter().all(|event| event.judge == Judge::EmptyPoor)
        {
            outcome.events.clear();
            outcome.keysounds.clear();
            outcome.consumed_input = true;
        }
        // 短い HLN の終点を過ぎて始点を捕捉した場合も、その入力内で一度だけ確定。
        let only = legacy.then_some(input.lane);
        if !hold_only {
            append_outcome(outcome, self.advance_hln_in(chart, input.time, only));
        }
    }
}
