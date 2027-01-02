pub(super) fn apply_input_offset_auto_adjust(session: &mut GameSession, error: TimeUs) {
    let Some(state) = &mut session.input_offset_auto_adjust else {
        return;
    };
    let batch_size = session.scored_total_notes / 50 + 10;
    state.sum_delta_us += error.0.clamp(-20_000, 20_000);
    state.count += 1;
    if state.count < batch_size {
        return;
    }

    // Compare the mean with the threshold without rounding.
    if state.sum_delta_us.unsigned_abs() >= 2_000 * u64::from(state.count) {
        let offset_delta = state.sum_delta_us.signum() * 1_000;
        session.offsets.visual_offset_us = session
            .offsets
            .visual_offset_us
            .saturating_add(offset_delta)
            .clamp(INPUT_OFFSET_AUTO_ADJUST_MIN_US, INPUT_OFFSET_AUTO_ADJUST_MAX_US);
    }
    *state = InputOffsetAutoAdjustState::default();
}

use super::judgement::{apply_judge_outcome_with_display_time, push_skin_runtime_event};
use super::legacy_poll::{
    legacy_auto_until, legacy_before_first_poll, legacy_replay_now, process_legacy_timed_inputs,
};
use crate::replay::TimedInput;

pub fn update_recent_judgements(session: &mut GameSession, events: &[JudgementEvent], now: TimeUs) {
    for event in events {
        if !event.affects_score {
            continue;
        }
        session.hit_error_ring.push_at(event.judge, event.delta.0, event.time.0);
        if is_misslayer_judge(event.judge) {
            // An older miss delivered later never replaces the latest one.
            if session.last_miss_judgement_time.is_none_or(|last| last <= event.time) {
                session.last_miss_judgement_time = Some(event.time);
                session.miss_hidden_by_good_time = None;
            }
        } else if matches!(event.judge, Judge::PGreat | Judge::Great | Judge::Good)
            && session.miss_hidden_by_good_time.is_none()
            && session.last_miss_judgement_time.is_some_and(|last| last <= event.time)
        {
            session.miss_hidden_by_good_time = Some(event.time);
        }
    }
    session.recent_judgements.extend(
        events
            .iter()
            .filter(|event| {
                event.affects_score || session.display_only_lane_mask[event.lane.index()]
            })
            .cloned(),
    );
    session.recent_judgements.retain(|event| now.0 <= event.time.0 + JUDGEMENT_DISPLAY_US);
    session
        .recent_display_judgements
        .retain(|event| now.0 <= event.display_time.0.saturating_add(JUDGEMENT_DISPLAY_US));
}

/// ミスレイヤー (ミス BGA) と BMS `#TEXT00` のミス表示を出す判定。BAD と POOR
/// (見逃し・早離し) が対象で、空 POOR は含めない。nanasi の `#TEXT00` の対象判定は
/// 未確認のため、BMZ ではミスレイヤーに合わせる。
pub fn is_misslayer_judge(judge: Judge) -> bool {
    matches!(judge, Judge::Bad | Judge::Poor)
}

pub fn update_recent_inputs(session: &mut GameSession, inputs: &[InputEvent], now: TimeUs) {
    session
        .recent_inputs
        .extend(inputs.iter().copied().filter(|input| input.kind == InputKind::Press));
    session.recent_inputs.retain(|input| now.0 <= input.time.0 + INPUT_DISPLAY_US);
}

/// A directionless key and the two scratch directions can be held independently.
#[derive(Debug, Clone, Copy, Default)]
pub struct LaneKeyHold {
    // Digital and replay holds. Live axis holds are tracked separately.
    held: [bool; 3],
    analog: [bool; 3],
    last_analog: [bool; 3],
    // Replay stores direction but no axis origin. The last edge per direction
    // controls scoring even when another source keeps the beam lit.
    scoring: [bool; 3],
    pub direction: Option<ScratchDirection>,
}

impl LaneKeyHold {
    pub(super) fn apply_input(
        &mut self,
        input: InputEvent,
        active: Option<&crate::judge::model::ActiveLongNote>,
        analog: bool,
    ) {
        // Autoplay owns one beam per lane. Each edge replaces the previous
        // state, including any tap whose 80 ms timer has not fired yet.
        if input.source == InputSource::Auto {
            *self = Self::default();
            if input.kind == InputKind::Release
                && let Some(remaining) = active
                && remaining.end.end_time > input.time
            {
                self.update(InputKind::Press, remaining.scratch_direction);
                return;
            }
        }
        self.update_with_origin(input.kind, input.scratch_direction, analog);
    }

    fn slot(direction: Option<ScratchDirection>) -> usize {
        use ScratchDirection::{Down, Up};
        match direction {
            None => 0,
            Some(Up) => 1,
            Some(Down) => 2,
        }
    }

    pub fn update(&mut self, kind: InputKind, direction: Option<ScratchDirection>) {
        self.update_with_origin(kind, direction, false);
    }

    pub fn is_analog(&self) -> bool {
        let slot = Self::slot(self.direction);
        self.analog[slot] && (!self.held[slot] || self.last_analog[slot])
    }

    fn any_held_at(&self, slot: usize) -> bool {
        self.held[slot] || self.analog[slot]
    }

    pub fn update_with_origin(
        &mut self,
        kind: InputKind,
        direction: Option<ScratchDirection>,
        analog: bool,
    ) {
        use ScratchDirection::{Down, Up};
        let slot = Self::slot(direction);
        self.scoring[slot] = kind == InputKind::Press;
        let source = if analog { &mut self.analog } else { &mut self.held };
        source[slot] = kind == InputKind::Press;
        if kind == InputKind::Press {
            self.last_analog[slot] = analog;
        }
        self.direction = if kind == InputKind::Press {
            direction
        } else if self.any_held_at(Self::slot(self.direction)) {
            self.direction
        } else if self.any_held_at(1) {
            Some(Up)
        } else if self.any_held_at(2) {
            Some(Down)
        } else {
            None
        };
    }

    pub fn is_held(self) -> bool {
        self.held.contains(&true) || self.analog.contains(&true)
    }
}

impl GameSession {
    pub(super) fn scoring_keyon(&self, lane: usize) -> Option<TimeUs> {
        let start = self.lane_keyon_started_at[lane]?;
        let hold = self.lane_key_hold[lane];
        // Viewer/autoplay can seed a timer without a physical hold.
        (!hold.is_held() || hold.scoring.contains(&true)).then_some(start)
    }

    /// Whether the lane's key is down for scoring: the last edge of a direction decides, as in
    /// `scoring_keyon`, so a live analog hold the replay does not share does not count.
    pub(super) fn scoring_held(&self, lane: usize) -> bool {
        let hold = self.lane_key_hold[lane];
        hold.is_held() && hold.scoring.contains(&true)
    }
}

/// レーンごとのキー押下/解放状態を更新する。beatoraja の KEYON/KEYOFF タイマー相当。
/// Press → keyon を新しい時刻にセット、keyoff をクリア(autoplay 入力なら 80ms 後の自動 release も予約)。
/// Release → 押下中だった場合のみ keyoff をセット、keyon と auto_release_at をクリア。
pub fn update_lane_key_states(session: &mut GameSession, inputs: &[InputEvent]) {
    update_lane_key_states_with(session, inputs, true);
}

/// `judged` は、この入力の判定が済んだ後の状態で呼ぶかどうか。LR2 のポーリングは判定の前に
/// 押下状態を更新するので、その時点の保持中の LN は、この入力が終わらせるものかもしれない。
/// そのときは AUTO の解放を、重なる次の LN の保持として扱わない。
pub(super) fn update_lane_key_states_with(
    session: &mut GameSession,
    inputs: &[InputEvent],
    judged: bool,
) {
    for input in inputs {
        update_lane_edge(session, *input, false, judged);
    }
}

pub(super) fn update_lane_edge(
    session: &mut GameSession,
    input: InputEvent,
    analog: bool,
    judged: bool,
) {
    let lane_index = input.lane.index();
    let held = &mut session.lane_key_hold[lane_index];
    let active = session.judge.core.representative_long(input.lane).filter(|_| judged);
    held.apply_input(input, active, analog);
    match input.kind {
        InputKind::Press => {
            session.lane_keyon_started_at[lane_index] = Some(input.time);
            session.lane_keyoff_started_at[lane_index] = None;
            session.lane_auto_release_at[lane_index] = match input.source {
                InputSource::Auto => Some(TimeUs(input.time.0 + AUTO_KEYBEAM_DURATION_US)),
                _ => None,
            };
        }
        InputKind::Release => {
            if held.is_held() {
                return;
            }
            if session.lane_keyon_started_at[lane_index].take().is_some() {
                session.lane_keyoff_started_at[lane_index] = Some(input.time);
            }
            session.lane_auto_release_at[lane_index] = None;
        }
    }
}

/// オートプレイで Press したレーンを `AUTO_KEYBEAM_DURATION_US` 経過後に自動で release する。
/// beatoraja の `auto_minduration` (80ms) 経過で `auto_presstime` を MIN_VALUE に戻す挙動に対応。
/// beatoraja 同様、LN ホールド中 (`state.processing != null`) は release しない。
pub fn apply_auto_key_release(session: &mut GameSession, audio_now: TimeUs) {
    for &lane in session.chart.layout_key_mode().active_lanes() {
        let lane_index = lane.index();
        if let Some(release_at) = session.lane_auto_release_at[lane_index]
            && audio_now.0 >= release_at.0
            && session.judge.core.representative_long(lane).is_none()
        {
            push_skin_runtime_event(
                session,
                SkinRuntimeEventKind::Input(InputEvent {
                    lane,
                    kind: InputKind::Release,
                    time: release_at,
                    source: InputSource::Auto,
                    device_kind: Default::default(),
                    scratch_direction: session.lane_key_hold[lane_index].direction,
                }),
            );
            session.lane_keyoff_started_at[lane_index] = Some(release_at);
            session.lane_keyon_started_at[lane_index] = None;
            session.lane_key_hold[lane_index] = Default::default();
            session.lane_auto_release_at[lane_index] = None;
        }
    }
}

/// Human inputs waiting for their offset-adjusted time, with the instant each batch was collected.
#[derive(Debug, Default)]
pub struct PendingInputs(Vec<(InputEvent, std::time::Instant, bool)>);

impl PendingInputs {
    pub fn push(&mut self, input: InputEvent) {
        self.0.push((input, std::time::Instant::now(), false));
    }

    pub fn iter(&self) -> impl Iterator<Item = &InputEvent> {
        self.0.iter().map(|(input, ..)| input)
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    fn take_due(&mut self, now: TimeUs, processed: Option<TimeUs>) -> Vec<TimedInput> {
        let mut due = Vec::new();
        self.0.retain(|&(input, collected_at, analog)| {
            if input.time > now {
                return true;
            }
            due.push(TimedInput {
                analog,
                collected_at: Some(collected_at),
                ..TimedInput::new(input, processed)
            });
            false
        });
        due.sort_by_key(|edge| edge.input.time);
        due
    }
}

impl Extend<InputEvent> for PendingInputs {
    fn extend<T: IntoIterator<Item = InputEvent>>(&mut self, inputs: T) {
        let at = std::time::Instant::now();
        self.0.extend(inputs.into_iter().map(|input| (input, at, false)));
    }
}

/// Collect once per owner update, before choosing its scoring horizon or evaluating branches.
pub(super) fn collect_player_inputs(session: &mut GameSession) {
    let mut offsets = session.offsets;
    if session.opponent.local.is_some() {
        // Translate the physical 10K/14K layout before applying either SP calibration.
        offsets.input_offset_us = 0;
    }
    let ctx = InputTimingContext {
        audio_clock: &session.audio_clock,
        offsets,
        timestamp_anchor: session.input_timestamp_anchor,
    };
    let (batch, collected_at) = session.input_system.collect_game_inputs_with_time(&ctx);
    if session.opponent.local.is_some() {
        for (mut input, analog) in batch {
            let player = if let Some(lane) = super::local_battle::single_lane(input.lane) {
                input.lane = lane;
                session.local_player_mut().unwrap()
            } else {
                &mut *session
            };
            if matches!(player.state, PlayState::Ready | PlayState::Playing)
                && !player.autoplay.as_ref().is_some_and(|auto| auto.is_lane_enabled(input.lane))
            {
                input.time.0 = input.time.0.saturating_add(player.offsets.input_offset_us);
                player.conditional.pending_inputs.0.push((input, collected_at, analog));
            }
        }
        return;
    }
    let inputs = &mut session.conditional.pending_inputs.0;
    inputs.extend(batch.into_iter().map(|(input, analog)| (input, collected_at, analog)));
    if let Some(autoplay) = &session.autoplay {
        inputs.retain(|(input, ..)| !autoplay.is_lane_enabled(input.lane));
    }
    if let Some(replay_lane_mask) = &session.replay_lane_mask {
        inputs.retain(|(input, ..)| !replay_lane_mask[input.lane.index()]);
    }
}

fn take_due_player_inputs(session: &mut GameSession, now: TimeUs) -> Vec<InputEvent> {
    collect_player_inputs(session);
    // Preserve later strokes only while another rule can still judge them.
    // The primary's input cursor, replay and branch positions stay frozen.
    // A pending stroke may lead the last complete poll. Later, backdated
    // inputs must stay behind the prefix already delivered by the primary.
    let delivered = session.conditional.processed_time.max(
        session.replay_recorder.post_settlement_events.last().map(|event| event.delivery_time()),
    );
    let previous_clock = delivered.max(session.replay_recorder.previous_passive);
    let mut open =
        session.comparisons.iter().filter(|c| c.session.scoring_closed_at.is_none()).peekable();
    // A comparison can accept input before its first poll has run.
    let has_open_comparison = open.peek().is_some();
    let last = open
        .filter_map(|c| {
            let at = c.session.conditional.processed_time?;
            if !uses_legacy_poll(&c.session) {
                return Some(at);
            }
            // A branch can force a partial poll. Until the end of that
            // millisecond, later strokes still wait for one shared repoll.
            if let Some(before) = previous_clock.filter(|t| t.0 < at.0.saturating_add(999)) {
                return Some(before.max(at));
            }
            // The next late batch follows the *whole* polled millisecond.
            // Keep separate repolls distinct even if only LR2 is still open.
            let boundary = super::legacy_poll::next_repoll_boundary(
                at,
                c.session.conditional.legacy_last_boundary,
            );
            Some(TimeUs(boundary.0.saturating_add(999)))
        })
        .max()
        .max(delivered);
    let start =
        session.replay_recorder.events.len() + session.replay_recorder.post_settlement_events.len();
    let inputs: Vec<_> = session
        .conditional
        .pending_inputs
        .take_due(now, last)
        .into_iter()
        .map(|edge| {
            update_lane_edge(session, edge.input, edge.analog, true);
            if has_open_comparison {
                record_human_edge(session, edge);
                queue_post_settlement_edge(&mut session.comparisons, edge);
            }
            edge.input
        })
        .collect();
    session.replay_recorder.finish_input_batch(start);
    update_recent_inputs(session, &inputs, now);
    inputs
}

/// A conventional judge may already have scored part of the next millisecond.
/// Only a *complete* millisecond can be repolled on LR2. A branch may have
/// forced an earlier poll even before all its inputs arrived.
fn set_comparison_repoll(edge: &mut TimedInput, comparison: &RuleComparison) {
    let polled = comparison.session.conditional.processed_time;
    let last = edge.applied_after.map(|at| TimeUs(at.0.saturating_sub(999)));
    // A backdated release must wait for the preceding press in its lane.
    // Waiting for an ordinary poll does not create a repoll. In particular,
    // the press's microseconds must not replace the order of later repolls.
    let previous = comparison.inputs.iter().rev().find(|p| p.input.lane == edge.input.lane);
    if let Some(previous) = previous {
        edge.poll_due = edge.poll_due.max(previous.poll_due);
    }
    let ms = edge.poll_due.0.div_euclid(1000);
    let pending = previous.and_then(|p| p.applied_after.map(|at| (at, p.late_batch)));
    let completed = last.max(polled).map(|at| {
        // A branch can force a partial poll. Its remaining strokes wait
        // together until the millisecond is complete, in live play and on
        // replay. Subsequent deliveries each trigger their own repoll.
        let batch = if last == Some(at) { edge.late_batch.saturating_add(1) } else { 0 };
        (at, batch)
    });
    let repoll = completed.max(pending).filter(|(at, _)| at.0 >= 0 && ms <= at.0 / 1000);
    edge.applied_after = repoll.map(|(at, _)| at);
    edge.late_batch = repoll.map_or(0, |(_, batch)| batch);
}

fn queue_post_settlement_edge(comparisons: &mut [RuleComparison], mut edge: TimedInput) {
    edge.collected_at = None;
    for comparison in comparisons {
        if comparison.session.scoring_closed_at.is_none()
            && edge.input.source == InputSource::Replay
            && !edge.continues_late_batch
            && let Some(at) = edge.applied_after
        {
            super::comparison::settle_before_repoll(comparison, at, edge.passive_before);
        }
        if comparison.session.scoring_closed_at.is_none() {
            let mut edge = edge;
            if uses_legacy_poll(&comparison.session) {
                set_comparison_repoll(&mut edge, comparison);
            }
            comparison.inputs.push(edge);
        }
    }
}

/// A replay frame can span the primary's natural settlement. Deliver its
/// remaining input by timestamp even when the main judge is still open.
pub(super) fn replay_post_settlement_inputs(session: &mut GameSession, through: TimeUs) {
    if !session.comparisons.is_empty()
        && session.replay_lane_mask.is_none()
        // Primary settlement requires the final branch decision. Its last
        // poll can share a timestamp with a later comparison-only stroke.
        && super::conditional::next_evaluation(session).is_none()
        && let Some(player) = &mut session.replay_player
        && player.next_post_settlement_index < player.post_settlement_events.len()
    {
        // The main replay may be waiting for a complete LR2 poll or a
        // branch. Keep the whole pending poll ahead of the later stream,
        // even when a repoll's fractional suffix only expresses order.
        let through = if let Some(next) = player.events.get(player.next_index) {
            let mut first = next.delivery_time().0;
            if session.judge.is_legacy() {
                first = first.saturating_sub(first.rem_euclid(1000));
            }
            let Some(before) = first.checked_sub(1) else { return };
            through.min(TimeUs(before))
        } else {
            through
        };
        for edge in player.poll_post_settlement_until(through) {
            queue_post_settlement_edge(&mut session.comparisons, edge);
        }
    }
}

pub fn process_human_inputs(session: &mut GameSession) -> Vec<JudgementEvent> {
    let now = session.audio_clock.now();
    collect_player_inputs(session);
    let inputs = take_human_scoring_inputs(session, now);
    apply_primary_inputs(session, inputs, now)
}

fn apply_primary_inputs(
    session: &mut GameSession,
    inputs: Vec<TimedInput>,
    now: TimeUs,
) -> Vec<JudgementEvent> {
    let start = session.replay_recorder.events.len();
    let events = apply_timed_inputs(session, inputs, now);
    session.replay_recorder.finish_input_batch(start);
    events
}

/// Whether the non-LR2 rules need inputs and passage in time order.
pub(super) fn uses_ordered_inputs(session: &GameSession) -> bool {
    super::conditional::uses_ordered_timeline(&session.chart)
        || !session.timing_map.bpm_reflections().is_empty()
}

/// Whether the session advances on OpenLR2's polling clock
/// ([`JudgeEngine::progression`]).
pub(super) fn uses_legacy_poll(session: &GameSession) -> bool {
    session.judge.is_legacy()
}

/// 採点を閉じた後の入力を、主ルールの判定・記録・ゲージへ渡さずに表示とキー音へ反映する。
///
/// 自然確定後の入力は判定窓の外にあるため、通常の処理でも対象ノーツを持たない。
/// その場合と同じく、キービーム・skin入力イベント・押鍵時のfallbackキー音だけを扱う。
pub fn present_inputs_after_scoring_closed(session: &mut GameSession, audio_now: TimeUs) {
    let full_replay = session.replay_player.is_some() && session.replay_lane_mask.is_none();
    if full_replay {
        drain_human_inputs(session);
    } else if session.autoplay.as_ref().is_some_and(AutoplayController::is_full) {
        discard_human_inputs(session);
    } else {
        let inputs = take_due_player_inputs(session, audio_now);
        for input in inputs {
            present_unscored_input(session, input);
        }
    }

    if session.replay_player.is_some() {
        let mut inputs = Vec::new();
        append_replay_inputs(session, audio_now, usize::MAX, &mut inputs);
        for timed in inputs {
            // A wider rule may still judge this edge. For the settled primary
            // only a release ending an existing hold can affect the display.
            queue_comparison_inputs(session, std::slice::from_ref(&timed));
            let mut input = timed.input;
            if input.kind != InputKind::Release {
                continue;
            }
            let Some(lane) = settled_replay_lane(session, input.lane, input.scratch_direction)
            else {
                continue;
            };
            input.lane = lane;
            update_lane_key_states(session, &[input]);
            present_unscored_input(session, input);
        }
    }

    let chart = &session.chart;
    if let Some(inputs) = session.autoplay.as_mut().map(|auto| auto.poll_until(chart, audio_now)) {
        update_recent_inputs(session, &inputs, session.audio_clock.now());
        update_lane_key_states(session, &inputs);
        for input in inputs {
            present_unscored_input(session, input);
        }
        apply_auto_key_release(session, audio_now);
    }
}

fn present_unscored_input(session: &mut GameSession, input: InputEvent) {
    push_skin_runtime_event(session, SkinRuntimeEventKind::Input(input));
    if input.kind != InputKind::Press
        || session.judge.consume_scratch_press_suppression(input)
        || hold_note_passing_at(session, input.lane, input.time)
    {
        return;
    }
    let Some(note_id) = fallback_keysound_note_id(session, input.lane, input.time) else {
        return;
    };
    let display_only = session
        .judge
        .note_by_id(&session.chart, note_id)
        .is_some_and(|note| session.display_only_lane_mask[note.lane.index()]);
    if !display_only {
        session.pending_keysounds.push(KeySoundEvent {
            note_id,
            time: input.time,
            trigger: KeySoundTrigger::Fallback,
        });
    }
}

/// リプレイ再生中は人間入力を判定に渡さない。視覚エフェクト用に recent_inputs だけ更新する。
pub fn drain_human_inputs(session: &mut GameSession) {
    let ctx = InputTimingContext {
        audio_clock: &session.audio_clock,
        offsets: session.offsets,
        timestamp_anchor: session.input_timestamp_anchor,
    };
    let inputs = session.input_system.collect_game_inputs(&ctx);
    update_recent_inputs(session, &inputs, session.audio_clock.now());
}

/// READY 開始前の play 導入中に、判定へは渡さず keybeam / lazer 用の lane key 状態だけ更新する。
/// 入力時刻は壁時計ベースの `visual_now` に揃える。
pub fn drain_pre_ready_visual_inputs(session: &mut GameSession, visual_now: TimeUs) {
    if session.autoplay.as_ref().is_some_and(AutoplayController::is_full) {
        discard_human_inputs(session);
        return;
    }

    let ctx = InputTimingContext {
        audio_clock: &session.audio_clock,
        offsets: session.offsets,
        timestamp_anchor: None,
    };
    let (mut inputs, _) = session.input_system.collect_game_inputs_with_time(&ctx);
    let restored_replay =
        session.replay_player.is_some() && session.conditional.processed_time.is_some();
    if let Some(local) = session.opponent.local.as_mut() {
        // AS releases are filtered during play. Ignore their presses during
        // READY too, so a held scratch cannot outlive its physical release.
        let other = &mut local.session;
        let mut second = Vec::new();
        inputs.retain(|(input, analog)| {
            let Some(lane) = super::local_battle::single_lane(input.lane) else {
                return !session.auto_scratch_lanes[input.lane.index()];
            };
            if !other.auto_scratch_lanes[lane.index()] {
                let input = InputEvent { lane, time: visual_now, ..*input };
                update_lane_edge(other, input, *analog, true);
                second.push(input);
            }
            false
        });
        update_recent_inputs(other, &second, visual_now);
        update_scratch_angle_phase(other, visual_now);
    }
    let visual_inputs: Vec<InputEvent> = inputs
        .into_iter()
        .map(|(mut input, analog)| {
            input.time = visual_now;
            if !restored_replay
                || session.replay_lane_mask.is_some_and(|mask| !mask[input.lane.index()])
            {
                update_lane_edge(session, input, analog, true);
            }
            input
        })
        .collect();
    update_recent_inputs(session, &visual_inputs, visual_now);
    update_scratch_angle_phase(session, visual_now);
}

// READY holds affect passage and LN release, but are not scored input edges.
pub(super) fn record_ready_holds(session: &mut GameSession) {
    if session.comparison_only || session.conditional.processed_time.is_some() {
        return;
    }
    for &lane in session.chart.layout_key_mode().active_lanes() {
        let i = lane.index();
        let Some(started_at) = session.scoring_keyon(i) else { continue };
        if session.display_only_lane_mask[i]
            || session.autoplay.as_ref().is_some_and(|auto| auto.is_lane_enabled(lane))
            || (session.replay_player.is_some()
                && session.replay_lane_mask.is_none_or(|mask| mask[i]))
        {
            continue;
        }
        let Some(source) =
            session.replay_lane_projection.as_ref().map_or(Some(lane), |p| p.record_to_source[i])
        else {
            continue;
        };
        let hold = session.lane_key_hold[i];
        // Restore the last active direction last, even when both directions are held.
        let mut directions = [None, Some(ScratchDirection::Up), Some(ScratchDirection::Down)];
        directions.swap(LaneKeyHold::slot(hold.direction), 2);
        for scratch_direction in directions {
            if hold.scoring[LaneKeyHold::slot(scratch_direction)] {
                session.replay_recorder.ready_holds.push(bmz_core::replay::ReplayReadyHold {
                    lane: source,
                    alternate_scratch: source == Lane::Scratch
                        && session
                            .replay_lane_projection
                            .as_ref()
                            .is_some_and(|p| p.playback_to_chart[source.index()] != lane),
                    started_at,
                    scratch_direction,
                });
            }
        }
    }
}

impl GameSession {
    pub(super) fn seed_hln_ready_holds(&mut self) {
        if self.conditional.processed_time.is_some() {
            return;
        }
        for &lane in self.chart.layout_key_mode().active_lanes() {
            let i = lane.index();
            if !self.display_only_lane_mask[i]
                && !self.autoplay.as_ref().is_some_and(|auto| auto.is_lane_enabled(lane))
            {
                self.judge.core.seed_hln_hold(lane, self.lane_key_hold[i].scoring);
            }
        }
    }
}

// Replace viewer input before scoring or seeking. Never overwrite a restored prefix.
pub(super) fn restore_ready_holds(session: &mut GameSession) {
    if session.state != PlayState::Ready || session.conditional.processed_time.is_some() {
        return;
    }
    if let Some(player) = &session.replay_player {
        let lanes = session.chart.layout_key_mode().active_lanes();
        let enabled = |lane: Lane| session.replay_lane_mask.is_none_or(|mask| mask[lane.index()]);
        for &lane in lanes {
            if enabled(lane) {
                let i = lane.index();
                session.lane_key_hold[i] = Default::default();
                session.lane_keyon_started_at[i] = None;
                session.lane_keyoff_started_at[i] = None;
                session.lane_auto_release_at[i] = None;
            }
        }
        for hold in &player.ready_holds {
            let lane = session.replay_lane_projection.as_ref().map_or(hold.lane, |p| {
                let primary = p.playback_to_chart[hold.lane.index()];
                if hold.lane == Lane::Scratch && hold.alternate_scratch {
                    lanes
                        .iter()
                        .copied()
                        .find(|&l| l != primary && p.playback_scratch_lane_mask[l.index()])
                        .unwrap_or(primary)
                } else {
                    primary
                }
            });
            if enabled(lane) && lanes.contains(&lane) {
                session.lane_key_hold[lane.index()]
                    .update(InputKind::Press, hold.scratch_direction);
                session.lane_keyon_started_at[lane.index()] = Some(hold.started_at);
                if hold.lane == Lane::Scratch
                    && let Some(p) = &mut session.replay_lane_projection
                {
                    p.active_playback_scratch_lane = Some(lane);
                }
            }
        }
    }
    session.seed_hln_ready_holds();
    // Silent replay seeks start scoring before the first visible frame. Seed
    // each judge here, and leave a restored prefix alone when READY ends.
    for comparison in &mut session.comparisons {
        let other = &mut comparison.session;
        other.lane_keyon_started_at = session.lane_keyon_started_at;
        other.lane_key_hold = session.lane_key_hold;
        other.replay_lane_projection.clone_from(&session.replay_lane_projection);
        other.seed_hln_ready_holds();
    }
    if let Some(rival) = &mut session.opponent.independent
        && rival.conditional.processed_time.is_none()
        && let Some(player) = &rival.replay_player
    {
        let lanes = rival.chart.layout_key_mode().active_lanes();
        for hold in &player.ready_holds {
            if !lanes.contains(&hold.lane) {
                continue;
            }
            let i = hold.lane.index();
            rival.lane_key_hold[i].update(InputKind::Press, hold.scratch_direction);
            rival.lane_keyon_started_at[i] = Some(hold.started_at);
        }
        for &lane in lanes {
            if !rival.autoplay.as_ref().is_some_and(|auto| auto.is_lane_enabled(lane)) {
                rival.judge.core.seed_hln_hold(lane, rival.lane_key_hold[lane.index()].scoring);
            }
        }
    }
}

pub fn is_wall_clock_lane_key_time(started_at: TimeUs, chart_time: TimeUs) -> bool {
    started_at.0 > chart_time.0 + CHART_KEY_FUTURE_SLACK_US
}

/// READY 開始時のwall-clockからchart-clockへの切替に合わせて、
/// pre-ready visual timer の経過時間を保ったまま時刻を移す。
///
/// 押下中のkeyonをchart 0で破棄すると、beatorajaと異なりkeybeamが
/// READY/PLAY境界で消える。最後のpre-ready frame時刻と現在のchart時刻の
/// 差を対象timerに加え、同じ経過時間でchart-clockへ引き継ぐ。
pub fn rebase_pre_ready_visual_times(session: &mut GameSession, chart_time: TimeUs) {
    let Some(wall_clock_now) = session.scratch_angle_last_render_at else {
        return;
    };
    // 通常のchart-clockは単調増加する。現在値が前frameより小さい場合だけ、
    // READY開始によるclock domain切替と扱う。短い導入でも検出できるよう
    // key timer判定用の1秒slackはここでは使わない。
    if wall_clock_now.0 <= chart_time.0 {
        return;
    }

    let clock_delta_us = chart_time.0.saturating_sub(wall_clock_now.0);
    for &lane in session.chart.layout_key_mode().active_lanes() {
        let lane_index = lane.index();
        for time in [
            &mut session.lane_keyon_started_at[lane_index],
            &mut session.lane_keyoff_started_at[lane_index],
            &mut session.lane_auto_release_at[lane_index],
        ]
        .into_iter()
        .flatten()
        {
            time.0 = time.0.saturating_add(clock_delta_us);
        }
    }
    for input in &mut session.recent_inputs {
        input.time.0 = input.time.0.saturating_add(clock_delta_us);
    }
    session.scratch_angle_last_render_at = Some(chart_time);
}

pub fn update_scratch_angle_phase(session: &mut GameSession, render_now: TimeUs) {
    update_scratch_angle_phase_for_frame(session, render_now, false);
}

pub(super) fn update_scratch_angle_phase_for_frame(
    session: &mut GameSession,
    render_now: TimeUs,
    offline: bool,
) {
    let Some(last_render_at) = session.scratch_angle_last_render_at.replace(render_now) else {
        return;
    };
    let elapsed_us = render_now.0.saturating_sub(last_render_at.0);
    // Sample-rate export crosses a millisecond every ~48 updates. Count boundaries
    // even before chart zero without rewinding the microsecond clock.
    let legacy_ms = if offline {
        render_now.0.div_euclid(1000) - last_render_at.0.div_euclid(1000)
    } else {
        elapsed_us / 1000
    };
    session.scratch_motion.advance_with_legacy_ms(
        session.chart.layout_key_mode(),
        elapsed_us,
        legacy_ms,
        &session.lane_keyon_started_at,
        &session.lane_key_hold,
        &mut session.lane_scratch_angle_delta_ms,
    );
}

/// 入力バックエンドを drain するだけで、判定にも視覚エフェクト(recent_inputs)にも反映しない。
/// オートプレイ中はキービームをノーツ処理側で発火させるため、人間入力はここで捨てる。
pub fn discard_human_inputs(session: &mut GameSession) {
    let ctx = InputTimingContext {
        audio_clock: &session.audio_clock,
        offsets: session.offsets,
        timestamp_anchor: session.input_timestamp_anchor,
    };
    let _ = session.input_system.collect_game_inputs(&ctx);
}

pub fn process_replay_inputs(session: &mut GameSession, audio_now: TimeUs) -> Vec<JudgementEvent> {
    if session.play_end_reached() {
        return Vec::new();
    }
    let mut inputs = Vec::new();
    append_replay_inputs(session, audio_now, usize::MAX, &mut inputs);
    apply_timed_inputs(session, inputs, audio_now)
}

pub(super) fn project_replay_input(session: &mut GameSession, input: InputEvent) -> InputEvent {
    project_replay_input_in(session, input, None)
}

/// Projects a replay input onto the chart's lanes. `legacy_held` is LR2's poll, which projects all
/// the inputs of a poll before judging any of them. It holds which projected scratch lanes are
/// pressed, counting the presses projected earlier in the poll. A scratch press then leaves out the
/// lane whose button is still held (`active_playback_scratch_lane`), unless no other lane is left.
/// A release goes to the one pressed lane with a long note in progress whose end judgement range has
/// begun by the release time, since the recording cannot tell the buttons apart; otherwise to the
/// active lane.
pub(super) fn project_replay_input_in(
    session: &mut GameSession,
    mut input: InputEvent,
    legacy_held: Option<&mut [bool; LANE_COUNT]>,
) -> InputEvent {
    let legacy = legacy_held.is_some();
    let Some(projection) = session.replay_lane_projection.as_ref() else {
        return input;
    };
    if input.lane != Lane::Scratch {
        input.lane = projection.playback_to_chart[input.lane.index()];
        return input;
    }

    let fallback = projection.playback_to_chart[Lane::Scratch.index()];
    let scratch_lane_mask = projection.playback_scratch_lane_mask;
    let active_lane = projection.active_playback_scratch_lane;
    let projected_lane = match input.kind {
        InputKind::Press => {
            let time = session.timing_map.reflected_judge_time(input.time);
            let held = active_lane.filter(|_| legacy);
            held.and_then(|held| {
                closest_pending_scratch_lane(
                    &session.chart,
                    &session.judge,
                    time,
                    &scratch_lane_mask,
                    Some(held),
                )
            })
            .or_else(|| {
                closest_pending_scratch_lane(
                    &session.chart,
                    &session.judge,
                    time,
                    &scratch_lane_mask,
                    None,
                )
            })
            .unwrap_or(fallback)
        }
        InputKind::Release => {
            let time = session.timing_map.reflected_judge_time(input.time);
            let in_progress = legacy_held.as_deref().and_then(|held| {
                let mut lanes = Lane::ALL.into_iter().filter(|lane| {
                    held[lane.index()]
                        && scratch_lane_mask[lane.index()]
                        && session.judge.legacy_release_reaches_end_range(*lane, time)
                });
                lanes.next().filter(|_| lanes.next().is_none())
            });
            in_progress.or(active_lane).unwrap_or(fallback)
        }
    };
    let mut next_active = match input.kind {
        InputKind::Press => Some(projected_lane),
        InputKind::Release => None,
    };
    if let Some(held) = legacy_held {
        held[projected_lane.index()] = input.kind == InputKind::Press;
        if input.kind == InputKind::Release {
            // The button of the other lane may still be down.
            next_active = Lane::ALL
                .into_iter()
                .find(|lane| held[lane.index()] && scratch_lane_mask[lane.index()]);
        }
    }
    if let Some(projection) = &mut session.replay_lane_projection {
        projection.active_playback_scratch_lane = next_active;
    }
    input.lane = projected_lane;
    input
}

// After settlement no press can change the source-to-chart mapping. Resolve
// releases against the direction still held, including alternating 7→9 keys.
fn settled_replay_lane(
    session: &GameSession,
    source: Lane,
    direction: Option<ScratchDirection>,
) -> Option<Lane> {
    let slot = LaneKeyHold::slot(direction);
    let held = |lane: Lane| session.lane_key_hold[lane.index()].held[slot];
    let Some(p) = &session.replay_lane_projection else {
        return held(source).then_some(source);
    };
    if source == Lane::Scratch {
        if let Some(active) = p.active_playback_scratch_lane.filter(|&lane| held(lane)) {
            return Some(active);
        }
        if let Some(lane) = Lane::ALL
            .into_iter()
            .find(|lane| p.playback_scratch_lane_mask[lane.index()] && held(*lane))
        {
            return Some(lane);
        }
    }
    let lane = p.playback_to_chart[source.index()];
    held(lane).then_some(lane)
}

/// 採点を閉じた時点の表示だけを解除する。入力・判定・記録にはイベントを追加しない。
pub(super) fn release_unpaired_replay_keys(session: &mut GameSession, end: TimeUs) {
    let Some(player) = &session.replay_player else { return };
    if !session.lane_key_hold.iter().any(|held| held.is_held()) {
        return;
    }
    let mut next = [[None; 3]; LANE_COUNT];
    // 同方向への再押下より後の Release は新しい押下に属する。
    for event in &player.events[player.next_index..] {
        if session.replay_lane_mask.is_some_and(|mask| !mask[event.lane.index()]) {
            continue;
        }
        let Some(lane) = settled_replay_lane(session, event.lane, event.scratch_direction) else {
            continue;
        };
        next[lane.index()][LaneKeyHold::slot(event.scratch_direction)].get_or_insert(event.kind);
    }
    for &lane in session.chart.layout_key_mode().active_lanes() {
        let i = lane.index();
        if session.replay_lane_mask.is_some_and(|mask| !mask[i]) {
            continue;
        }
        let held = &mut session.lane_key_hold[i];
        if !held.is_held() {
            continue;
        }
        for direction in [None, Some(ScratchDirection::Up), Some(ScratchDirection::Down)] {
            let slot = LaneKeyHold::slot(direction);
            if held.any_held_at(slot) && next[i][slot] != Some(InputKind::Release) {
                held.update(InputKind::Release, direction);
            }
        }
        if !held.is_held() && session.lane_keyon_started_at[i].take().is_some() {
            session.lane_keyoff_started_at[i] = Some(end);
        }
    }
}

fn closest_pending_scratch_lane(
    chart: &PlayableChart,
    judge: &JudgeEngine,
    time: TimeUs,
    scratch_lane_mask: &[bool; LANE_COUNT],
    exclude: Option<Lane>,
) -> Option<Lane> {
    chart
        .layout_key_mode()
        .active_lanes()
        .iter()
        .copied()
        .filter(|lane| scratch_lane_mask[lane.index()] && Some(*lane) != exclude)
        .flat_map(|lane| chart.notes_for_lane(lane).iter().enumerate())
        .filter(|(index, note)| match note.kind {
            NoteKind::Mine => *index >= judge.core.lanes[note.lane.index()].next_mine_index,
            NoteKind::Tap | NoteKind::LongStart => !judge.core.judged_notes.contains_key(&note.id),
            _ => false,
        })
        .min_by_key(|(_, note)| note.time.0.abs_diff(time.0))
        .map(|(_, note)| note.lane)
}

pub fn process_autoplay_inputs(
    session: &mut GameSession,
    audio_now: TimeUs,
) -> Vec<JudgementEvent> {
    if session.play_end_reached() {
        return Vec::new();
    }
    let Some(auto) = &mut session.autoplay else {
        return Vec::new();
    };

    let inputs = auto.poll_until(&session.chart, audio_now);
    // オートプレイのキービームはノーツ処理時(=この autoplay 入力)で発火させる。
    update_recent_inputs(session, &inputs, session.audio_clock.now());

    let mut judgements = Vec::new();
    for input in inputs {
        if session.play_end_reached() {
            break;
        }
        judgements.extend(process_session_input(session, input));
        update_lane_key_states(session, &[input]);
    }
    judgements
}

fn take_human_scoring_inputs(session: &mut GameSession, now: TimeUs) -> Vec<TimedInput> {
    let mut human =
        session.conditional.pending_inputs.take_due(now, session.conditional.processed_time);
    if session.replay_player.is_some() && session.replay_lane_mask.is_none() {
        for edge in &human {
            update_recent_inputs(session, &[edge.input], now);
        }
        human.clear();
    }
    human
}

fn append_replay_inputs(
    session: &mut GameSession,
    now: TimeUs,
    limit: usize,
    inputs: &mut Vec<TimedInput>,
) {
    if let Some(player) = &mut session.replay_player {
        inputs.extend(player.poll_timed_until(now, limit).filter(|timed| {
            session.replay_lane_mask.as_ref().is_none_or(|mask| mask[timed.input.lane.index()])
        }));
    }
}

/// 通過判定・時間積分のため、人間・Replay・Autoplay の入力を一本の時系列へまとめる。
pub(super) fn process_timed_inputs(
    session: &mut GameSession,
    now: TimeUs,
    input_limit: usize,
) -> Vec<JudgementEvent> {
    let legacy = matches!(session.judge.progression(), Progression::LegacyPoll(_));
    // The LR2 clock polls every lane each millisecond, misses and mines
    // included, so it runs even without an input.
    if !legacy
        && session.autoplay.is_none()
        && session.conditional.pending_inputs.is_empty()
        && session.replay_player.as_ref().is_none_or(|replay| {
            replay.next_index >= input_limit
                || replay
                    .events
                    .get(replay.next_index)
                    .is_none_or(|event| event.delivery_time() > now)
        })
    {
        return Vec::new();
    }
    if legacy && legacy_before_first_poll(session, now) {
        return Vec::new();
    }
    let mut inputs = take_human_scoring_inputs(session, now);
    // An LR2 replay delivers the edges of the milliseconds it polls now.
    let replay_now = if legacy { legacy_replay_now(session, now, input_limit) } else { now };
    append_replay_inputs(session, replay_now, input_limit, &mut inputs);
    let auto_until = if legacy { legacy_auto_until(session, now) } else { now };
    if let Some(auto) = &mut session.autoplay {
        if legacy {
            inputs.extend(
                auto.poll_edges_until(&session.chart, auto_until).into_iter().map(TimedInput::auto),
            );
        } else {
            inputs.extend(
                auto.poll_until(&session.chart, auto_until)
                    .into_iter()
                    .map(|input| TimedInput::new(input, None)),
            );
        }
    }
    let events = if legacy {
        process_legacy_timed_inputs(session, inputs, now)
    } else {
        apply_primary_inputs(session, inputs, now)
    };
    if session.autoplay.is_some() {
        apply_auto_key_release(session, now);
    }
    events
}

/// Writes a human edge to the replay with the boundary it was applied after.
pub(super) fn record_human_edge(session: &mut GameSession, timed: TimedInput) {
    let input = timed.input;
    if session.comparison_only
        || input.source != InputSource::Human
        || session.display_only_lane_mask[input.lane.index()]
    {
        return;
    }
    let lane = session
        .replay_lane_projection
        .as_ref()
        .map_or(Some(input.lane), |p| p.record_to_source[input.lane.index()]);
    if let Some(lane) = lane {
        let recorded = InputEvent { lane, ..input };
        if session.scoring_closed_at.is_some() {
            session.replay_recorder.record_post_settlement(recorded, timed.applied_after);
        } else {
            session.replay_recorder.record_after(
                recorded,
                timed.applied_after,
                session.judge.is_legacy(),
            );
        }
    }
}

/// Player-specific effects of an input. The order in which passage, key state,
/// mines, judgements and hold timers see it is shared by live play and both replays.
pub(super) trait InputScoring {
    type Event;
    type Outcome;
    fn stopped(&self) -> bool;
    fn has_mines(&self) -> bool;
    fn advance_to_input(
        &mut self,
        first: TimedInput,
        has_mines: bool,
        events: &mut Vec<Self::Event>,
    ) -> TimeUs;
    fn judge_edge(&mut self, edge: TimedInput, now: TimeUs) -> (InputEvent, Self::Outcome);
    fn pass_mines(&mut self, time: TimeUs) -> Vec<Self::Event>;
    fn apply_judgement(&mut self, input: InputEvent, outcome: Self::Outcome) -> Vec<Self::Event>;
    fn update_hold(&mut self, time: TimeUs);
}

pub(super) fn apply_timed_inputs<S: InputScoring>(
    player: &mut S,
    mut inputs: Vec<TimedInput>,
    now: TimeUs,
) -> Vec<S::Event> {
    let mut events = Vec::new();
    if inputs.is_empty() {
        return events;
    }
    inputs.sort_by_key(TimedInput::order);
    let has_mines = player.has_mines();
    for group in inputs.chunk_by(TimedInput::same_input_time) {
        if player.stopped() {
            break;
        }
        let time = player.advance_to_input(group[0], has_mines, &mut events);
        if player.stopped() {
            break;
        }
        // A mine at this timestamp sees the final held state before the input
        // judgements affect the gauge. Earlier mines saw the previous state.
        let outcomes: Vec<_> = group.iter().map(|&edge| player.judge_edge(edge, now)).collect();
        if has_mines {
            events.extend(player.pass_mines(time));
        }
        for (edge, (input, outcome)) in group.iter().zip(outcomes) {
            if player.stopped() {
                break;
            }
            events.extend(player.apply_judgement(input, outcome));
            if input.source == InputSource::Human
                && let Some(collected_at) = edge.collected_at
            {
                super::latency::judged(collected_at);
            }
        }
        player.update_hold(time);
    }
    events
}

impl InputScoring for GameSession {
    type Event = JudgementEvent;
    type Outcome = EvaluatedInput;
    fn stopped(&self) -> bool {
        self.state == PlayState::Failed || self.play_end_reached()
    }
    fn has_mines(&self) -> bool {
        self.judge.has_mines(&self.chart)
    }

    fn advance_to_input(
        &mut self,
        first: TimedInput,
        has_mines: bool,
        events: &mut Vec<JudgementEvent>,
    ) -> TimeUs {
        let before = first.before_input();
        let time = first.delivery_time();
        let hold = self.conditional.processed_time.map_or(time, |last| time.max(last));
        if uses_ordered_inputs(self) || self.judge.has_hcn(&self.chart) {
            events.extend(super::conditional::advance_time(self, before));
            if self.state == PlayState::Playing {
                events.extend(apply_hcn_gauge(self, hold));
            }
        } else {
            super::frame::sync_judge_windows(self, before);
            if has_mines {
                events.extend(process_mine_passes(self, before));
            }
            if self.state == PlayState::Playing {
                events.extend(process_misses(self, before));
            }
        }
        // Use the edge's own rank even if a late delivery crosses a rank change.
        super::frame::sync_judge_windows(self, first.input.time);
        hold
    }

    fn judge_edge(&mut self, timed: TimedInput, now: TimeUs) -> (InputEvent, EvaluatedInput) {
        queue_comparison_inputs(self, std::slice::from_ref(&timed));
        record_human_edge(self, timed);
        let mut input = timed.input;
        if input.source == InputSource::Replay {
            input = project_replay_input(self, input);
        }
        if !self.comparison_only {
            update_recent_inputs(self, &[input], now);
        }
        let outcome = evaluate_session_input(self, input, None);
        update_lane_edge(self, input, timed.analog, true);
        (input, outcome)
    }

    fn pass_mines(&mut self, time: TimeUs) -> Vec<JudgementEvent> {
        process_mine_passes(self, time)
    }

    fn apply_judgement(
        &mut self,
        input: InputEvent,
        outcome: EvaluatedInput,
    ) -> Vec<JudgementEvent> {
        apply_input_outcome(self, input, outcome)
    }

    fn update_hold(&mut self, time: TimeUs) {
        if uses_ordered_inputs(self) || self.judge.has_hcn(&self.chart) {
            update_hcn_lane_timers(self, time);
            if self.lane_hcn_timer.iter().any(Option::is_some) {
                self.last_hcn_gauge_at = Some(time);
            }
            self.conditional.processed_time = Some(time);
        }
    }
}

pub(super) fn queue_comparison_inputs(session: &mut GameSession, group: &[TimedInput]) {
    if group.is_empty() {
        return;
    }
    for comparison in &mut session.comparisons {
        let other = &comparison.session;
        if other.scoring_closed_at.is_some() {
            continue;
        }
        // A replay can deliver several completed updates together. Respect
        // the earlier settlement of each rule, even with multiple comparisons.
        // Keep one boundary for the whole group of simultaneous edges.
        let legacy = other.judge.is_legacy();
        let processed = other.conditional.processed_time;
        let previous = processed.max(comparison.inputs.last().map(TimedInput::delivery_time));
        if group[0].input.source == InputSource::Replay
            && !group[0].continues_late_batch
            && let Some(at) = group[0].applied_after
        {
            let through = if session.judge.is_legacy() && !legacy {
                let poll = TimeUs(at.0.div_euclid(1000) * 1000);
                previous.map_or(poll, |t| t.max(poll))
            } else {
                at
            };
            super::comparison::settle_before_repoll(comparison, through, group[0].passive_before);
            if comparison.session.scoring_closed_at.is_some() {
                continue;
            }
        }
        for &timed in group {
            let mut edge = TimedInput { collected_at: None, ..timed };
            if session.judge.is_legacy() {
                // LR2 encodes repeated polls as ms+0, ms+1, ... . The suffix
                // gives their order, not elapsed microseconds on this judge.
                let poll = edge.applied_after.map(|at| TimeUs(at.0.div_euclid(1000) * 1000));
                edge.applied_after = previous.max(poll).filter(|&at| at >= edge.input.time);
            } else if legacy {
                set_comparison_repoll(&mut edge, comparison);
            }
            comparison.inputs.push(edge);
        }
    }
}

pub(super) fn process_session_input(
    session: &mut GameSession,
    input: InputEvent,
) -> Vec<JudgementEvent> {
    let outcome = evaluate_session_input(session, input, None);
    apply_input_outcome(session, input, outcome)
}

/// Keep the exact press alongside its pending judgement. Looking up an input
/// by lane and time is ambiguous when a replay has several edges at one time.
pub(super) struct EvaluatedInput {
    pub(super) outcome: JudgeOutcome,
    pub(super) skin_press: Option<(usize, JudgementEvent)>,
}

pub(super) fn evaluate_session_input(
    session: &mut GameSession,
    input: InputEvent,
    auto_note: Option<NoteId>,
) -> EvaluatedInput {
    let skin_press = (!session.comparison_only && input.kind == InputKind::Press)
        .then_some(session.pending_skin_events.len());
    if !session.comparison_only {
        push_skin_runtime_event(session, SkinRuntimeEventKind::Input(input));
    }
    let judge_time = if input.source == InputSource::Auto {
        input.time
    } else {
        session.timing_map.reflected_judge_time(input.time)
    };
    let (mut outcome, press) = session.judge.process_input_with_auto_note(
        &session.chart,
        input,
        judge_time,
        auto_note,
        session.play_keysound_on_miss,
    );
    if !session.comparison_only
        && input.kind == InputKind::Press
        && outcome.events.is_empty()
        && outcome.keysounds.is_empty()
        && !outcome.consumed_input
        && !hold_note_passing_at(session, input.lane, input.time)
        && !session.chart.metadata.free_zones.iter().any(|zone| {
            zone.lane == input.lane && input.time >= zone.start_time && input.time <= zone.end_time
        })
        && let Some(note_id) = fallback_keysound_note_id(session, input.lane, judge_time)
    {
        outcome.keysounds.push(KeySoundEvent {
            note_id,
            time: input.time,
            trigger: KeySoundTrigger::Fallback,
        });
    }
    EvaluatedInput { outcome, skin_press: skin_press.zip(press) }
}

pub(super) fn apply_input_outcome(
    session: &mut GameSession,
    input: InputEvent,
    EvaluatedInput { outcome, skin_press }: EvaluatedInput,
) -> Vec<JudgementEvent> {
    // 判定・記録・発音には補正済み input.time を維持し、表示は打鍵時刻と判定時刻の遅い方から
    // 始める。正のオフセットで判定時刻まで保留した入力も、アニメーションを途中から始めない。
    // 処理時の now ではなく入力の時刻を使い、入力配送や描画の遅延を引き継ぐ。
    // Replay / Auto は譜面時刻が確定済みなので現在の profile offset を引かない。
    let display_time = (input.source == InputSource::Human).then(|| {
        TimeUs(input.time.0.max(input.time.0.saturating_sub(session.offsets.input_offset_us)))
    });
    let press_judgement_note = outcome.press_judgement_note;
    let events = apply_judge_outcome_with_display_time(session, outcome, display_time);
    // Zone filtering, display-only lanes and gauge death may remove or unscore the event.
    if let Some((index, press)) = skin_press
        && events.contains(&press)
    {
        session.pending_skin_events[index].press_judgement = Some((press.judge, press.side));
    }
    if input.source == InputSource::Human
        && input.kind == InputKind::Press
        && !session.display_only_lane_mask[input.lane.index()]
        && let Some(note_id) = press_judgement_note
        && let Some(event) =
            events.iter().find(|event| event.lane == input.lane && event.note_id == Some(note_id))
    {
        apply_input_offset_auto_adjust(session, event.delta);
    }
    events
}

fn hold_note_passing_at(session: &GameSession, lane: Lane, time: TimeUs) -> bool {
    session.judge.hcn_pairs_at(&session.chart, time).any(|(_, pair)| {
        pair.lane == lane
            && matches!(
                pair.mode.unwrap_or(session.chart.metadata.long_note_mode),
                LongNoteMode::Hcn | LongNoteMode::Hln
            )
            && time.0 >= pair.start_time.0
            && time.0 < pair.end_time.0
    })
}

fn fallback_keysound_note_id(session: &GameSession, lane: Lane, time: TimeUs) -> Option<NoteId> {
    if session.judge.core.representative_long(lane).is_some() {
        return None;
    }

    let notes = session.chart.notes_for_lane(lane);
    let mut candidate = notes
        .iter()
        .find(|note| is_fallback_playable_note(note) && !is_processed_long_start(session, note));

    for note in notes {
        if note.time.0 >= time.0 {
            break;
        }
        match note.kind {
            NoteKind::Invisible => candidate = Some(note),
            NoteKind::Tap | NoteKind::LongStart if !is_processed_long_start(session, note) => {
                if candidate.is_none_or(|current| current.time.0 <= note.time.0) {
                    candidate = Some(note);
                }
            }
            NoteKind::Tap
            | NoteKind::LongEnd
            | NoteKind::Mine
            | NoteKind::LongStart
            | NoteKind::Potion
            | NoteKind::DummyTap
            | NoteKind::DummyLongStart
            | NoteKind::DummyLongEnd
            | NoteKind::DummyMine
            | NoteKind::DummyPotion
            | NoteKind::FreeZoneEnd => {}
        }
    }

    candidate.map(|note| note.id)
}

fn is_fallback_playable_note(note: &NoteEvent) -> bool {
    matches!(note.kind, NoteKind::Tap | NoteKind::LongStart)
}

fn is_processed_long_start(session: &GameSession, note: &NoteEvent) -> bool {
    note.kind == NoteKind::LongStart && session.judge.core.judged_notes.contains_key(&note.id)
}

pub fn process_mine_passes(session: &mut GameSession, audio_now: TimeUs) -> Vec<JudgementEvent> {
    let mut lane_keyon_started_at = [None; LANE_COUNT];
    for &lane in session.chart.layout_key_mode().active_lanes() {
        let idx = lane.index();
        let Some(keyon_started_at) = session.scoring_keyon(idx) else {
            continue;
        };
        if session.autoplay.as_ref().is_some_and(|autoplay| autoplay.is_lane_enabled(lane)) {
            continue;
        }
        lane_keyon_started_at[idx] = Some(keyon_started_at);
    }

    let reflected_time = session
        .timing_map
        .bpm_reflection_at(audio_now)
        .map(|point| bmz_chart::timing::reflect_time(audio_now, point.time));
    let outcome = session.judge.process_mine_passes_at(
        &session.chart,
        audio_now,
        reflected_time,
        &lane_keyon_started_at,
    );
    apply_judge_outcome(session, outcome)
}

pub fn process_misses(session: &mut GameSession, audio_now: TimeUs) -> Vec<JudgementEvent> {
    session.judge.core.auto_lanes =
        session.autoplay.as_ref().map_or([false; LANE_COUNT], |auto| auto.lane_mask());
    let judge_time = session.timing_map.reflected_judge_time(audio_now);
    let auto_lanes = session.autoplay.as_ref();
    let outcome = session.judge.process_misses_at(
        &session.chart,
        audio_now,
        |lane| {
            if auto_lanes.is_some_and(|auto| auto.is_lane_enabled(lane)) {
                audio_now
            } else {
                judge_time
            }
        },
        session.play_keysound_on_miss,
    );
    apply_judge_outcome(session, outcome)
}
use super::*;
